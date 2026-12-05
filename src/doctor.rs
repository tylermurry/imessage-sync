//! Diagnostics for `doctor` and `status`. Nothing here reads or prints message
//! bodies, senders, or attachment names.

use crate::config;
use crate::db::{DbError, MessagesDb};
use crate::export::verify_identity;
use crate::fsutil;
use crate::paths::{AppPaths, LAUNCH_AGENT_LABEL};
use crate::state;
use std::fmt;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Status::Ok => "  ok ",
            Status::Warn => " warn",
            Status::Fail => " FAIL",
        })
    }
}

#[derive(Debug, Clone)]
pub struct Check {
    pub status: Status,
    pub name: &'static str,
    pub detail: String,
}

fn check(status: Status, name: &'static str, detail: impl Into<String>) -> Check {
    Check {
        status,
        name,
        detail: detail.into(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentState {
    NotInstalled,
    InstalledNotLoaded,
    Loaded {
        pid: Option<u32>,
        last_exit: Option<String>,
    },
    Unknown(String),
}

impl fmt::Display for AgentState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AgentState::NotInstalled => {
                write!(f, "not installed (run ~/.imessage-sync/install.sh)")
            }
            AgentState::InstalledNotLoaded => {
                write!(f, "plist installed but not loaded (rerun install.sh)")
            }
            AgentState::Loaded { pid, last_exit } => {
                match pid {
                    Some(p) => write!(f, "loaded and running (pid {p})")?,
                    None => write!(f, "loaded, not currently running")?,
                }
                match last_exit.as_deref() {
                    Some("77") if pid.is_none() => write!(
                        f,
                        "; cannot read Messages: give imessage-sync Full Disk Access, then rerun install.sh"
                    )?,
                    Some(code) => write!(f, "; last exit: {code}")?,
                    None => {}
                }
                Ok(())
            }
            AgentState::Unknown(m) => write!(f, "unknown ({m})"),
        }
    }
}

pub fn agent_state(paths: &AppPaths) -> AgentState {
    if !paths.plist_path().exists() {
        return AgentState::NotInstalled;
    }
    // SAFETY: getuid has no failure modes.
    let uid = unsafe { libc::getuid() };
    let target = format!("gui/{uid}/{LAUNCH_AGENT_LABEL}");
    let out = Command::new(paths.launchctl())
        .arg("print")
        .arg(&target)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match out {
        Err(e) => AgentState::Unknown(format!("cannot run launchctl: {}", e.kind())),
        Ok(o) if !o.status.success() => AgentState::InstalledNotLoaded,
        Ok(o) => {
            let text = String::from_utf8_lossy(&o.stdout);
            let field = |name: &str| {
                text.lines()
                    .map(str::trim)
                    .find_map(|l| l.strip_prefix(name).map(|v| v.trim().to_string()))
            };
            AgentState::Loaded {
                pid: field("pid = ").and_then(|v| v.parse().ok()),
                last_exit: field("last exit code = "),
            }
        }
    }
}

fn mode_of(path: &std::path::Path) -> Option<u32> {
    std::fs::metadata(path)
        .ok()
        .map(|m| m.permissions().mode() & 0o777)
}

pub fn run_doctor(paths: &AppPaths) -> Vec<Check> {
    let mut checks = Vec::new();

    // Application directory.
    match mode_of(&paths.app_dir) {
        None => checks.push(check(
            Status::Fail,
            "app directory",
            format!("{} does not exist", paths.app_dir.display()),
        )),
        Some(m) if m & 0o077 != 0 => checks.push(check(
            Status::Warn,
            "app directory",
            format!(
                "{} has mode {m:o}; expected 700 (run: chmod 700 \"{}\")",
                paths.app_dir.display(),
                paths.app_dir.display()
            ),
        )),
        Some(_) => checks.push(check(
            Status::Ok,
            "app directory",
            paths.app_dir.display().to_string(),
        )),
    }

    // Executable location (Full Disk Access is granted per executable path).
    if let Ok(exe) = std::env::current_exe() {
        let exe_c = std::fs::canonicalize(&exe).unwrap_or(exe);
        let expected = std::fs::canonicalize(paths.binary_path()).unwrap_or(paths.binary_path());
        if exe_c == expected {
            checks.push(check(
                Status::Ok,
                "executable",
                expected.display().to_string(),
            ));
        } else {
            checks.push(check(
                Status::Warn,
                "executable",
                format!(
                    "running {} but the LaunchAgent uses {}; Full Disk Access must be granted to the latter",
                    exe_c.display(),
                    paths.binary_path().display()
                ),
            ));
        }
    }

    // Configuration and output directory.
    let cfg = match config::load(paths) {
        Ok(c) => {
            checks.push(check(
                Status::Ok,
                "config",
                paths.config_path().display().to_string(),
            ));
            if let Some(m) = mode_of(&paths.config_path()).filter(|m| m & 0o077 != 0) {
                checks.push(check(
                    Status::Warn,
                    "config permissions",
                    format!(
                        "mode {m:o}; expected 600 (run: chmod 600 \"{}\")",
                        paths.config_path().display()
                    ),
                ));
            }
            match config::prepare_output_dir(&c, paths) {
                Err(e) => checks.push(check(Status::Fail, "output directory", e.0)),
                Ok(dir) => match fsutil::write_temp(&dir, b"") {
                    Ok(probe) => {
                        let _ = std::fs::remove_file(probe);
                        checks.push(check(
                            Status::Ok,
                            "output directory",
                            format!("{} is writable", dir.display()),
                        ));
                    }
                    Err(e) => checks.push(check(
                        Status::Fail,
                        "output directory",
                        format!("{} is not writable: {e}", dir.display()),
                    )),
                },
            }
            Some(c)
        }
        Err(e) => {
            checks.push(check(Status::Fail, "config", e.0));
            None
        }
    };

    // Messages database.
    let db_path = cfg
        .as_ref()
        .map(|c| c.messages_db_path.clone())
        .unwrap_or_else(|| paths.default_messages_db());
    let mut meta = None;
    match MessagesDb::open(&db_path) {
        Ok(db) => {
            checks.push(check(
                Status::Ok,
                "Messages database access",
                format!("{} opened read-only", db_path.display()),
            ));
            let s = &db.schema;
            checks.push(check(
                Status::Ok,
                "Messages schema",
                format!(
                    "supported (plain text: {}, rich text: {}, participants: {}, attachment metadata: {})",
                    yes(s.msg_text), yes(s.msg_attributed_body), yes(s.chat_handle_join), yes(s.attachments)
                ),
            ));
            match db.snapshot().and_then(|snap| snap.meta()) {
                Ok(m) => meta = Some(m),
                Err(e) => checks.push(check(Status::Fail, "Messages snapshot", e.to_string())),
            }
        }
        Err(e @ DbError::PermissionDenied(_)) => {
            // Full Disk Access is per program: Terminal may lack it while the
            // background agent (which is what matters) has it.
            if matches!(agent_state(paths), AgentState::Loaded { pid: Some(_), .. }) {
                checks.push(check(
                    Status::Warn,
                    "Messages database access",
                    "Terminal can't read Messages, but the background agent is running, so it has access. This is fine.",
                ));
            } else {
                checks.push(check(
                    Status::Fail,
                    "Messages database access",
                    format!("{e} If running from Terminal, Terminal also needs Full Disk Access."),
                ));
            }
        }
        Err(e @ DbError::UnsupportedSchema(_)) => {
            checks.push(check(Status::Ok, "Messages database access", "readable"));
            checks.push(check(Status::Fail, "Messages schema", e.to_string()));
        }
        Err(e) => checks.push(check(
            Status::Fail,
            "Messages database access",
            e.to_string(),
        )),
    }

    // Contacts (optional).
    if cfg.as_ref().is_some_and(|c| c.use_contacts) {
        let (_, r) = crate::contacts::ContactBook::load_for_home(&paths.home);
        let (status, detail) = if r.stores_read > 0 {
            (
                Status::Ok,
                format!(
                    "{} contact(s) with phone numbers or emails; names will replace raw numbers",
                    r.contacts
                ),
            )
        } else if r.permission_denied {
            (
                Status::Warn,
                "cannot read Contacts from here (Terminal may lack Full Disk Access); exports will show phone numbers instead of names".to_string(),
            )
        } else if r.stores_found == 0 {
            (
                Status::Warn,
                "no Contacts found on this Mac; exports will show phone numbers. Turn on Contacts in iCloud on this Mac to get names.".to_string(),
            )
        } else {
            (
                Status::Warn,
                "Contacts database layout not recognized; exports will show phone numbers"
                    .to_string(),
            )
        };
        checks.push(check(status, "Contacts", detail));
    }

    // State.
    match state::load(&paths.state_path()) {
        Ok(None) => checks.push(check(
            Status::Warn,
            "state",
            "no state.json yet; the first run will establish a baseline",
        )),
        Ok(Some(st)) => {
            let ident = meta.as_ref().map(|m| verify_identity(&st, m));
            match ident {
                Some(Err(e)) => checks.push(check(Status::Fail, "state", e.to_string())),
                _ => checks.push(check(
                    Status::Ok,
                    "state",
                    format!("checkpoint ROWID {}", st.last_scanned_rowid),
                )),
            }
        }
        Err(e) => checks.push(check(Status::Fail, "state", e.to_string())),
    }

    // LaunchAgent.
    let agent = agent_state(paths);
    let status = match agent {
        AgentState::Loaded { .. } => Status::Ok,
        _ => Status::Warn,
    };
    checks.push(check(status, "LaunchAgent", agent.to_string()));
    if let Ok(plist) = std::fs::read_to_string(paths.plist_path()) {
        let bin = paths.binary_path();
        if !plist.contains(&*bin.to_string_lossy()) {
            checks.push(check(
                Status::Warn,
                "LaunchAgent plist",
                format!("does not reference {}; rerun install.sh", bin.display()),
            ));
        }
    }
    checks
}

fn yes(b: bool) -> &'static str {
    if b {
        "yes"
    } else {
        "no"
    }
}

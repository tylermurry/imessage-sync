//! Resolution of the fixed filesystem locations used by the application.

use std::ffi::{CStr, OsString};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

/// launchd label for the per-user LaunchAgent.
pub const LAUNCH_AGENT_LABEL: &str = "com.local.imessage-sync";

/// Environment variable that overrides the application directory
/// (`~/.imessage-sync`). Intended for tests and advanced use only.
pub const APP_DIR_ENV: &str = "IMESSAGE_SYNC_DIR";

/// Environment variable that overrides the `launchctl` executable used by
/// `status`/`doctor`. Intended for tests only.
pub const LAUNCHCTL_ENV: &str = "IMESSAGE_SYNC_LAUNCHCTL";

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub home: PathBuf,
    pub app_dir: PathBuf,
}

impl AppPaths {
    pub fn new(home: impl Into<PathBuf>, app_dir: impl Into<PathBuf>) -> Self {
        AppPaths {
            home: home.into(),
            app_dir: app_dir.into(),
        }
    }

    /// Resolve the real home directory and the application directory.
    pub fn from_env() -> Result<Self, String> {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .or_else(passwd_home)
            .ok_or_else(|| "cannot determine the home directory (HOME is unset)".to_string())?;
        if !home.is_absolute() {
            return Err(format!(
                "home directory must be an absolute path, got {}",
                home.display()
            ));
        }
        let app_dir = std::env::var_os(APP_DIR_ENV)
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".imessage-sync"));
        Ok(AppPaths { home, app_dir })
    }

    pub fn config_path(&self) -> PathBuf {
        self.app_dir.join("config.toml")
    }

    pub fn state_path(&self) -> PathBuf {
        self.app_dir.join("state.json")
    }

    pub fn lock_path(&self) -> PathBuf {
        self.app_dir.join("imessage-sync.lock")
    }

    pub fn binary_path(&self) -> PathBuf {
        self.app_dir.join("imessage-sync")
    }

    pub fn plist_path(&self) -> PathBuf {
        self.home
            .join("Library/LaunchAgents")
            .join(format!("{LAUNCH_AGENT_LABEL}.plist"))
    }

    pub fn messages_dir(&self) -> PathBuf {
        self.home.join("Library/Messages")
    }

    pub fn default_messages_db(&self) -> PathBuf {
        self.messages_dir().join("chat.db")
    }

    pub fn launchctl(&self) -> OsString {
        std::env::var_os(LAUNCHCTL_ENV).unwrap_or_else(|| OsString::from("launchctl"))
    }
}

/// Look up the home directory from the password database.
fn passwd_home() -> Option<PathBuf> {
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: all pointers reference live, correctly sized buffers.
    let rc = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut pwd,
            buf.as_mut_ptr(),
            buf.len(),
            &mut result,
        )
    };
    if rc != 0 || result.is_null() || pwd.pw_dir.is_null() {
        return None;
    }
    // SAFETY: pw_dir is a NUL-terminated string inside `buf`.
    let bytes = unsafe { CStr::from_ptr(pwd.pw_dir) }.to_bytes().to_vec();
    if bytes.is_empty() {
        return None;
    }
    Some(PathBuf::from(OsString::from_vec(bytes)))
}

/// Lexically normalise a path (remove `.` and resolve `..`) without touching
/// the filesystem.
pub fn lexical_normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Canonicalise if the path exists, otherwise normalise lexically.
pub fn best_effort_canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| lexical_normalize(path))
}

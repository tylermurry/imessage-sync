//! `imessage-sync` command-line entry point.

use imessage_sync::config::{self, Config};
use imessage_sync::db::DbError;
use imessage_sync::doctor::{self, Status};
use imessage_sync::export::{self, SyncError};
use imessage_sync::lock;
use imessage_sync::paths::AppPaths;
use imessage_sync::signals;
use imessage_sync::state;
use imessage_sync::timeutil::format_iso_utc;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};
use tracing::{error, info, warn};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Exit code of `run` when macOS denies access to the Messages database.
const EXIT_NO_ACCESS: u8 = 77;

const USAGE: &str = "\
imessage-sync — export new local Messages as immutable Markdown batches

USAGE:
    imessage-sync <COMMAND>

COMMANDS:
    run                      Poll continuously (used by the LaunchAgent)
    export-once              Run one collection cycle and exit
    status                   Show configuration, checkpoint and agent status
    doctor                   Diagnose permissions, schema, output and agent setup
    install                  Install/update and start the LaunchAgent (runs install.sh)
    uninstall                Stop and remove the LaunchAgent (keeps all data)
    check-config             Validate config.toml and exit
    recover --rebaseline     After a database reset: continue from the newest message
    recover --all-history    After a database reset: export all messages again
    --version                Print the version
    --help                   Print this help
";

fn init_logging(level: tracing::Level) {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(level)
        .with_target(false)
        .with_ansi(false)
        .try_init();
}

fn install_panic_hook() {
    // Never echo panic payloads (they could, in principle, carry data).
    std::panic::set_hook(Box::new(|info| {
        let loc = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_default();
        eprintln!("imessage-sync: internal error at {loc}");
    }));
}

fn main() -> ExitCode {
    install_panic_hook();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("--help");
    match cmd {
        "--version" | "-V" | "version" => {
            println!("imessage-sync {VERSION}");
            ExitCode::SUCCESS
        }
        "--help" | "-h" | "help" => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            let paths = match AppPaths::from_env() {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::from(78);
                }
            };
            match cmd {
                "run" => cmd_run(&paths),
                "export-once" => cmd_export_once(&paths),
                "status" => cmd_status(&paths),
                "doctor" => cmd_doctor(&paths),
                "check-config" => cmd_check_config(&paths),
                "install" => cmd_script(&paths, "install", &args[1..]),
                "uninstall" => cmd_script(&paths, "uninstall", &args[1..]),
                "recover" => cmd_recover(&paths, &args[1..]),
                other => {
                    eprintln!("error: unknown command '{other}'\n\n{USAGE}");
                    ExitCode::from(64)
                }
            }
        }
    }
}

fn load_config_or_exit(paths: &AppPaths) -> Result<Config, ExitCode> {
    config::load(paths).map_err(|e| {
        eprintln!("error: {e}");
        ExitCode::from(78)
    })
}

fn acquire_lock(paths: &AppPaths) -> Result<lock::InstanceLock, ExitCode> {
    lock::acquire(&paths.lock_path()).map_err(|e| {
        eprintln!("error: {e}");
        ExitCode::from(75)
    })
}

fn cmd_check_config(paths: &AppPaths) -> ExitCode {
    match config::load(paths).and_then(|c| config::prepare_output_dir(&c, paths).map(|d| (c, d))) {
        Ok((_, dir)) => {
            println!("config ok; output directory: {}", dir.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(78)
        }
    }
}

fn cmd_export_once(paths: &AppPaths) -> ExitCode {
    let cfg = match load_config_or_exit(paths) {
        Ok(c) => c,
        Err(code) => return code,
    };
    init_logging(cfg.log_level);
    signals::install();
    let _lock = match acquire_lock(paths) {
        Ok(l) => l,
        Err(code) => return code,
    };
    match export::run_cycle(&cfg, paths, signals::flag()) {
        Ok(r) => {
            if r.baseline_established && cfg.initial_sync == config::InitialSync::FromNow {
                println!("First run: baseline established. Historical messages are intentionally not exported (initial_sync = \"from_now\"). Send yourself a new message and run export-once again.");
            } else {
                println!(
                    "Exported {} message(s) in {} file(s) to {}{}",
                    r.messages_exported,
                    r.files_published,
                    cfg.output_dir.display(),
                    if r.duplicates_skipped > 0 {
                        format!(
                            " ({} already-exported message(s) skipped)",
                            r.duplicates_skipped
                        )
                    } else {
                        String::new()
                    }
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(exit_code_for(&e))
        }
    }
}

fn exit_code_for(e: &SyncError) -> u8 {
    match e {
        SyncError::Config(_) => 78,
        SyncError::Interrupted => 130,
        _ => 1,
    }
}

fn cmd_run(paths: &AppPaths) -> ExitCode {
    let cfg = match load_config_or_exit(paths) {
        Ok(c) => c,
        Err(code) => return code,
    };
    init_logging(cfg.log_level);
    signals::install();
    let _lock = match acquire_lock(paths) {
        Ok(l) => l,
        Err(code) => return code,
    };
    info!(
        version = VERSION,
        poll_interval_seconds = cfg.poll_interval_seconds,
        "imessage-sync started"
    );
    let interval = Duration::from_secs(cfg.poll_interval_seconds);
    while !signals::requested() {
        let started = Instant::now();
        match export::run_cycle(&cfg, paths, signals::flag()) {
            Ok(_) => {}
            Err(SyncError::Interrupted) => break,
            Err(e @ SyncError::Db(DbError::PermissionDenied(_))) => {
                // Distinct exit code so install.sh/status can say "grant Full
                // Disk Access"; launchd restarts the agent (throttled).
                error!("{e}");
                return ExitCode::from(EXIT_NO_ACCESS);
            }
            Err(e @ (SyncError::ResetDetected(_) | SyncError::State(_))) => {
                error!("{e}");
            }
            Err(e) => warn!("{e}"),
        }
        while !signals::requested() && started.elapsed() < interval {
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    info!("imessage-sync stopped");
    ExitCode::SUCCESS
}

fn cmd_status(paths: &AppPaths) -> ExitCode {
    println!("imessage-sync {VERSION}");
    println!("App directory:  {}", paths.app_dir.display());
    let mut ok = true;
    match config::load(paths) {
        Ok(c) => {
            println!("Config:         valid");
            println!("Output folder:  {}", c.output_dir.display());
            println!("Poll interval:  {}s", c.poll_interval_seconds);
        }
        Err(e) => {
            ok = false;
            println!("Config:         INVALID — {e}");
        }
    }
    match state::load(&paths.state_path()) {
        Ok(None) => println!("Checkpoint:     none yet (first run will establish a baseline)"),
        Ok(Some(st)) => {
            println!("Checkpoint:     message ROWID {}", st.last_scanned_rowid);
            if let Some(t) = st.baseline_at {
                println!("Baseline set:   {}", format_iso_utc(t));
            }
            match st.last_export_at {
                Some(t) => println!("Last export:    {}", format_iso_utc(t)),
                None => println!("Last export:    none yet"),
            }
            println!("Conversations:  {} with exports", st.conversations.len());
        }
        Err(e) => {
            ok = false;
            println!("Checkpoint:     ERROR — {e}");
        }
    }
    println!("LaunchAgent:    {}", doctor::agent_state(paths));
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn cmd_doctor(paths: &AppPaths) -> ExitCode {
    let checks = doctor::run_doctor(paths);
    let mut failed = false;
    for c in &checks {
        println!("[{}] {}: {}", c.status, c.name, c.detail);
        failed |= c.status == Status::Fail;
    }
    if failed {
        println!("\nSome checks failed. See README \"Troubleshooting\".");
        ExitCode::from(1)
    } else {
        println!("\nNo blocking problems found.");
        ExitCode::SUCCESS
    }
}

fn cmd_recover(paths: &AppPaths, args: &[String]) -> ExitCode {
    let all_history = match args.first().map(String::as_str) {
        Some("--rebaseline") => false,
        Some("--all-history") => true,
        _ => {
            eprintln!("usage: imessage-sync recover --rebaseline | --all-history");
            return ExitCode::from(64);
        }
    };
    let cfg = match load_config_or_exit(paths) {
        Ok(c) => c,
        Err(code) => return code,
    };
    init_logging(cfg.log_level);
    let _lock = match acquire_lock(paths) {
        Ok(l) => l,
        Err(code) => return code,
    };
    match export::recover(&cfg, paths, all_history) {
        Ok(st) => {
            println!(
                "State reset. New checkpoint: message ROWID {}{}",
                st.last_scanned_rowid,
                if all_history {
                    " (all locally available messages will be exported)"
                } else {
                    ""
                }
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

fn cmd_script(paths: &AppPaths, action: &str, extra: &[String]) -> ExitCode {
    // Prefer the script next to this executable (works from the extracted
    // folder), then the installed copy.
    let beside = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.join("install.sh")));
    let script = beside
        .filter(|p| p.is_file())
        .unwrap_or_else(|| paths.app_dir.join("install.sh"));
    if !script.is_file() {
        eprintln!(
            "error: install.sh not found next to the executable or in {}",
            paths.app_dir.display()
        );
        return ExitCode::from(1);
    }
    match Command::new("/bin/bash")
        .arg(&script)
        .arg(action)
        .args(extra)
        .status()
    {
        Ok(s) if s.success() => ExitCode::SUCCESS,
        Ok(s) => ExitCode::from(s.code().unwrap_or(1).clamp(1, 255) as u8),
        Err(e) => {
            eprintln!("error: cannot run {}: {e}", script.display());
            ExitCode::from(1)
        }
    }
}

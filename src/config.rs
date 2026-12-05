//! `config.toml` loading and validation.

use crate::fsutil;
use crate::paths::{best_effort_canonical, lexical_normalize, AppPaths};
use serde::Deserialize;
use std::fmt;
use std::path::{Path, PathBuf};

/// Marker used in the shipped configuration so that the application refuses
/// to start until the user chooses an output directory.
pub const PLACEHOLDER_MARKER: &str = "CHANGE_ME";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitialSync {
    FromNow,
    AllHistory,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub output_dir: PathBuf,
    pub poll_interval_seconds: u64,
    pub recent_guid_limit: usize,
    pub reconciliation_window_hours: u64,
    pub initial_sync: InitialSync,
    pub log_level: tracing::Level,
    pub messages_db_path: PathBuf,
    /// Show names from the Mac's Contacts instead of raw numbers/emails.
    pub use_contacts: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    output_dir: Option<String>,
    poll_interval_seconds: Option<u64>,
    recent_guid_limit: Option<usize>,
    reconciliation_window_hours: Option<u64>,
    initial_sync: Option<String>,
    log_level: Option<String>,
    use_contacts: Option<bool>,
    /// Advanced/testing: alternative Messages database path.
    messages_db_path: Option<String>,
}

fn err(msg: impl Into<String>) -> ConfigError {
    ConfigError(msg.into())
}

/// Expand a leading `~` or `~/` to the user's home directory.
pub fn expand_tilde(raw: &str, home: &Path) -> PathBuf {
    if raw == "~" {
        home.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(raw)
    }
}

pub fn load(paths: &AppPaths) -> Result<Config, ConfigError> {
    let path = paths.config_path();
    let text = std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            err(format!(
                "configuration file not found at {}. Copy config.example.toml there and set output_dir.",
                path.display()
            ))
        } else {
            err(format!("cannot read {}: {e}", path.display()))
        }
    })?;
    parse_str(&text, paths)
}

pub fn parse_str(text: &str, paths: &AppPaths) -> Result<Config, ConfigError> {
    let raw: RawConfig =
        toml::from_str(text).map_err(|e| err(format!("config.toml is not valid: {e}")))?;

    let output_raw = raw.output_dir.ok_or_else(|| {
        err("output_dir is missing from config.toml. Set it to a local folder, e.g. output_dir = \"~/Documents/iMessageSyncOutput\"")
    })?;
    let output_raw = output_raw.trim();
    if output_raw.is_empty() || output_raw.contains(PLACEHOLDER_MARKER) {
        return Err(err(
            "output_dir has not been configured yet. Edit ~/.imessage-sync/config.toml and set output_dir to a local folder, e.g. output_dir = \"~/Documents/iMessageSyncOutput\"",
        ));
    }
    let output_dir = expand_tilde(output_raw, &paths.home);
    if !output_dir.is_absolute() {
        return Err(err(format!(
            "output_dir must be an absolute path or start with ~/ (got \"{output_raw}\")"
        )));
    }
    let output_dir = lexical_normalize(&output_dir);
    check_not_forbidden(&output_dir, paths)?;

    let poll_interval_seconds = raw.poll_interval_seconds.unwrap_or(60);
    if !(5..=86_400).contains(&poll_interval_seconds) {
        return Err(err("poll_interval_seconds must be between 5 and 86400"));
    }
    let recent_guid_limit = raw.recent_guid_limit.unwrap_or(100);
    if !(1..=100_000).contains(&recent_guid_limit) {
        return Err(err("recent_guid_limit must be between 1 and 100000"));
    }
    let reconciliation_window_hours = raw.reconciliation_window_hours.unwrap_or(24);
    if reconciliation_window_hours > 24 * 30 {
        return Err(err("reconciliation_window_hours must be between 0 and 720"));
    }
    let initial_sync = match raw.initial_sync.as_deref().unwrap_or("from_now") {
        "from_now" => InitialSync::FromNow,
        "all_history" => InitialSync::AllHistory,
        other => {
            return Err(err(format!(
                "initial_sync must be \"from_now\" or \"all_history\" (got \"{other}\")"
            )))
        }
    };
    let log_level = match raw
        .log_level
        .as_deref()
        .unwrap_or("info")
        .to_ascii_lowercase()
        .as_str()
    {
        "error" => tracing::Level::ERROR,
        "warn" | "warning" => tracing::Level::WARN,
        "info" => tracing::Level::INFO,
        "debug" => tracing::Level::DEBUG,
        "trace" => tracing::Level::TRACE,
        other => {
            return Err(err(format!(
                "log_level must be one of error, warn, info, debug, trace (got \"{other}\")"
            )))
        }
    };
    let messages_db_path = match raw.messages_db_path {
        Some(p) => {
            let p = expand_tilde(p.trim(), &paths.home);
            if !p.is_absolute() {
                return Err(err("messages_db_path must be absolute"));
            }
            p
        }
        None => paths.default_messages_db(),
    };

    Ok(Config {
        output_dir,
        poll_interval_seconds,
        recent_guid_limit,
        reconciliation_window_hours,
        initial_sync,
        log_level,
        messages_db_path,
        use_contacts: raw.use_contacts.unwrap_or(true),
    })
}

fn is_within(path: &Path, base: &Path) -> bool {
    path == base || path.starts_with(base)
}

fn check_not_forbidden(output: &Path, paths: &AppPaths) -> Result<(), ConfigError> {
    let app = lexical_normalize(&paths.app_dir);
    let messages = lexical_normalize(&paths.messages_dir());
    let app_c = best_effort_canonical(&paths.app_dir);
    let messages_c = best_effort_canonical(&paths.messages_dir());
    let out_c = best_effort_canonical(output);
    for (candidate, base) in [
        (output, &app),
        (output, &messages),
        (&out_c, &app_c),
        (&out_c, &messages_c),
    ] {
        if is_within(candidate, base) {
            return Err(err(format!(
                "output_dir must not be inside {} (got {})",
                base.display(),
                output.display()
            )));
        }
    }
    let home_c = best_effort_canonical(&paths.home);
    if out_c == home_c {
        return Err(err(
            "output_dir must be a dedicated folder, not the home directory itself",
        ));
    }
    Ok(())
}

/// Create the output directory if needed and re-validate its resolved
/// (symlink-free) location. Returns the canonical path.
pub fn prepare_output_dir(cfg: &Config, paths: &AppPaths) -> Result<PathBuf, ConfigError> {
    fsutil::create_private_dir_all(&cfg.output_dir).map_err(|e| {
        err(format!(
            "cannot create output_dir {}: {e}",
            cfg.output_dir.display()
        ))
    })?;
    let canonical = std::fs::canonicalize(&cfg.output_dir).map_err(|e| {
        err(format!(
            "cannot resolve output_dir {}: {e}",
            cfg.output_dir.display()
        ))
    })?;
    if !canonical.is_dir() {
        return Err(err(format!(
            "output_dir {} is not a directory",
            canonical.display()
        )));
    }
    check_not_forbidden(&canonical, paths)?;
    Ok(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> AppPaths {
        AppPaths::new("/Users/test", "/Users/test/.imessage-sync")
    }

    #[test]
    fn defaults_and_tilde() {
        let c = parse_str("output_dir = \"~/Out\"", &paths()).unwrap();
        assert_eq!(c.output_dir, PathBuf::from("/Users/test/Out"));
        assert_eq!(c.poll_interval_seconds, 60);
        assert_eq!(c.recent_guid_limit, 100);
        assert_eq!(c.reconciliation_window_hours, 24);
        assert_eq!(c.initial_sync, InitialSync::FromNow);
        assert!(c.use_contacts);
        assert_eq!(
            c.messages_db_path,
            PathBuf::from("/Users/test/Library/Messages/chat.db")
        );
    }

    #[test]
    fn rejects_bad_paths() {
        for bad in [
            "output_dir = \"CHANGE_ME\"",
            "output_dir = \"relative/dir\"",
            "output_dir = \"~/.imessage-sync/out\"",
            "output_dir = \"~/Library/Messages\"",
            "output_dir = \"~/Out/../.imessage-sync\"",
            "output_dir = \"~\"",
            "poll_interval_seconds = 60",
        ] {
            assert!(parse_str(bad, &paths()).is_err(), "{bad}");
        }
    }

    #[test]
    fn rejects_bad_values() {
        assert!(parse_str("output_dir=\"/x/y\"\ninitial_sync=\"yesterday\"", &paths()).is_err());
        assert!(parse_str("output_dir=\"/x/y\"\npoll_interval_seconds=0", &paths()).is_err());
        assert!(parse_str("output_dir=\"/x/y\"\nunknown_key=1", &paths()).is_err());
        let c = parse_str(
            "output_dir=\"/x/y\"\ninitial_sync=\"all_history\"",
            &paths(),
        )
        .unwrap();
        assert_eq!(c.initial_sync, InitialSync::AllHistory);
    }
}

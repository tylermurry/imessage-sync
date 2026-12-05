//! iMessage Sync: export new local macOS Messages as immutable Markdown batches.
//!
//! Library crate backing the `imessage-sync` binary. Modules are split by
//! concern so each can be tested against synthetic fixtures.

pub mod attributed;
pub mod config;
pub mod contacts;
pub mod db;
pub mod doctor;
pub mod export;
pub mod fsutil;
pub mod lock;
pub mod markdown;
pub mod model;
pub mod paths;
pub mod signals;
pub mod state;
pub mod timeutil;

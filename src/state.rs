//! `state.json`: identifiers and checkpoints only.
//!
//! The state never contains message bodies, sender names, phone numbers,
//! participant lists, excerpts, or attachment information. Conversation
//! checkpoints are keyed by a hash of the conversation id (because 1:1 chat
//! GUIDs embed phone numbers/emails), and `recent_guids` holds
//! `<conversation-key>/<message-guid>` pairs.

use crate::fsutil;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

pub const STATE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DatabaseIdentity {
    /// One-way hash of the Messages database's unique identifier, or `null`
    /// if the database exposes none.
    pub fingerprint: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationCheckpoint {
    pub last_message_rowid: i64,
    /// UTC Unix milliseconds.
    pub last_message_timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct State {
    pub schema_version: u32,
    #[serde(default)]
    pub database_identity: DatabaseIdentity,
    pub last_scanned_rowid: i64,
    #[serde(default)]
    pub recent_guids: Vec<String>,
    #[serde(default)]
    pub conversations: BTreeMap<String, ConversationCheckpoint>,
    /// UTC Unix milliseconds of the last cycle that published files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_export_at: Option<i64>,
    /// UTC Unix milliseconds when the baseline was established.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_at: Option<i64>,
}

impl State {
    pub fn new(baseline_rowid: i64, fingerprint: Option<String>, now_ms: i64) -> State {
        State {
            schema_version: STATE_SCHEMA_VERSION,
            database_identity: DatabaseIdentity { fingerprint },
            last_scanned_rowid: baseline_rowid,
            recent_guids: Vec::new(),
            conversations: BTreeMap::new(),
            last_export_at: None,
            baseline_at: Some(now_ms),
        }
    }

    /// Append dedup keys, keeping only the newest `limit` entries.
    pub fn remember(&mut self, keys: impl IntoIterator<Item = String>, limit: usize) {
        self.recent_guids.extend(keys);
        if self.recent_guids.len() > limit {
            let excess = self.recent_guids.len() - limit;
            self.recent_guids.drain(0..excess);
        }
    }
}

pub fn dedup_key(conversation_key: &str, guid: &str) -> String {
    format!("{conversation_key}/{guid}")
}

#[derive(Debug)]
pub enum StateLoadError {
    Unreadable(io::Error),
    Corrupt(String),
    TooNew(u32),
}

impl std::fmt::Display for StateLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StateLoadError::Unreadable(e) => write!(f, "cannot read state.json: {e}"),
            StateLoadError::Corrupt(m) => write!(
                f,
                "state.json is corrupt ({m}). It was not modified. Restore it from a backup or run `imessage-sync recover --rebaseline`."
            ),
            StateLoadError::TooNew(v) => write!(
                f,
                "state.json has schema_version {v}, newer than this build supports ({STATE_SCHEMA_VERSION}). Use the newer imessage-sync release."
            ),
        }
    }
}

pub fn load(path: &Path) -> Result<Option<State>, StateLoadError> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(StateLoadError::Unreadable(e)),
    };
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|e| StateLoadError::Corrupt(format!("invalid JSON at line {}", e.line())))?;
    let version = value
        .get("schema_version")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| StateLoadError::Corrupt("missing schema_version".into()))?;
    if version > STATE_SCHEMA_VERSION as u64 {
        return Err(StateLoadError::TooNew(version as u32));
    }
    let state: State = serde_json::from_value(value)
        .map_err(|_| StateLoadError::Corrupt("unexpected structure".into()))?;
    Ok(Some(state))
}

pub fn save(path: &Path, state: &State) -> io::Result<()> {
    let mut json = serde_json::to_vec_pretty(state).map_err(io::Error::other)?;
    json.push(b'\n');
    fsutil::replace_atomic(path, &json)
}

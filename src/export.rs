//! One collection cycle: snapshot → batch per conversation → durable publish
//! → state advance.
//!
//! Delivery semantics are *at-least-once*: the global ROWID checkpoint only
//! advances after every batch of the cycle is durably published. If a cycle
//! stops part-way (write error or shutdown signal), the dedup keys of the
//! batches that *were* published are journaled into `recent_guids` (IDs only)
//! so a retry skips them while the bounded list still holds them. If the final
//! state write fails, the next run re-exports the same messages into new files
//! (duplicates are possible; loss is not).

use crate::config::{self, Config, InitialSync};
use crate::contacts::ContactBook;
use crate::db::{DbError, DbMeta, MessagesDb};
use crate::fsutil;
use crate::markdown;
use crate::model::{self, BuildStats, ConversationBatch};
use crate::paths::AppPaths;
use crate::state::{self, ConversationCheckpoint, State, StateLoadError};
use crate::timeutil::{format_compact_utc, now_unix_ms};
use std::collections::HashSet;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use tracing::{debug, info, warn};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CycleReport {
    pub baseline_established: bool,
    pub baseline_rowid: Option<i64>,
    pub new_rows: usize,
    pub messages_exported: usize,
    pub files_published: usize,
    pub duplicates_skipped: usize,
    pub undecodable_bodies: usize,
    pub stale_temps_removed: usize,
}

#[derive(Debug)]
pub enum SyncError {
    Config(String),
    Db(DbError),
    ResetDetected(String),
    State(String),
    StateWrite(io::Error),
    OutputWrite(io::Error),
    Interrupted,
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SyncError::Config(m) => write!(f, "configuration error: {m}"),
            SyncError::Db(e) => write!(f, "{e}"),
            SyncError::ResetDetected(m) => write!(
                f,
                "the Messages database appears to have been reset or rebuilt ({m}). Nothing was exported and the checkpoint was not changed. Run `imessage-sync recover --rebaseline` to continue from the current newest message, or `imessage-sync recover --all-history` to export everything again."
            ),
            SyncError::State(m) => write!(f, "{m}"),
            SyncError::StateWrite(e) => write!(
                f,
                "exported files were published but state.json could not be updated ({}). The next run will export these messages again (possible duplicates, no loss).",
                e.kind()
            ),
            SyncError::OutputWrite(e) => write!(
                f,
                "writing to the output directory failed ({e}). The checkpoint was not advanced; the messages will be retried."
            ),
            SyncError::Interrupted => {
                write!(f, "stopped by signal before the cycle completed; remaining messages will be exported on the next run")
            }
        }
    }
}

impl std::error::Error for SyncError {}

impl From<DbError> for SyncError {
    fn from(e: DbError) -> Self {
        SyncError::Db(e)
    }
}

fn load_state(paths: &AppPaths) -> Result<Option<State>, SyncError> {
    state::load(&paths.state_path()).map_err(|e: StateLoadError| SyncError::State(e.to_string()))
}

/// Compare the stored checkpoint against the live database. Any sign that the
/// database was replaced or rebuilt is an error that requires explicit
/// recovery, so new messages are never silently skipped.
pub fn verify_identity(st: &State, meta: &DbMeta) -> Result<(), SyncError> {
    if let (Some(stored), Some(live)) = (&st.database_identity.fingerprint, &meta.fingerprint) {
        if stored != live {
            return Err(SyncError::ResetDetected(
                "database identifier changed".into(),
            ));
        }
    }
    if st.database_identity.fingerprint.is_some() && meta.fingerprint.is_none() {
        return Err(SyncError::ResetDetected(
            "database identifier disappeared".into(),
        ));
    }
    let high_water = meta.sequence.unwrap_or(0).max(meta.max_rowid);
    if high_water < st.last_scanned_rowid {
        return Err(SyncError::ResetDetected(format!(
            "message ROWID high-water mark {high_water} is below checkpoint {}",
            st.last_scanned_rowid
        )));
    }
    Ok(())
}

fn batch_file_name(conv_key: &str, now_ms: i64, batch_id: &str) -> String {
    format!("{conv_key}_{}_{batch_id}.md", format_compact_utc(now_ms))
}

fn publish_batch(out_dir: &Path, batch: &ConversationBatch) -> io::Result<PathBuf> {
    let batch_id = fsutil::random_uuid_v4()?;
    let now = now_unix_ms();
    let body = markdown::render(&batch.conversation, &batch.messages);
    let name = batch_file_name(&batch.conversation.key(), now, &batch_id);
    fsutil::publish_file(out_dir, &name, body.as_bytes())
}

/// Run one safe collection cycle. The caller must hold the instance lock.
pub fn run_cycle(
    cfg: &Config,
    paths: &AppPaths,
    shutdown: &AtomicBool,
) -> Result<CycleReport, SyncError> {
    let mut report = CycleReport::default();
    let out_dir = config::prepare_output_dir(cfg, paths).map_err(|e| SyncError::Config(e.0))?;
    report.stale_temps_removed = fsutil::cleanup_stale_temps(&out_dir);
    if report.stale_temps_removed > 0 {
        warn!(
            count = report.stale_temps_removed,
            "removed incomplete temporary export files from an interrupted run"
        );
    }

    let existing = load_state(paths)?;
    let db = MessagesDb::open(&cfg.messages_db_path)?;
    let snap = db.snapshot()?;
    let meta = snap.meta()?;
    let state_path = paths.state_path();

    let mut st = match existing {
        Some(st) => st,
        None => match cfg.initial_sync {
            InitialSync::FromNow => {
                let st = State::new(meta.max_rowid, meta.fingerprint.clone(), now_unix_ms());
                state::save(&state_path, &st).map_err(SyncError::StateWrite)?;
                info!(
                    baseline_rowid = meta.max_rowid,
                    "first run (initial_sync = from_now): baseline established; no history exported"
                );
                report.baseline_established = true;
                report.baseline_rowid = Some(meta.max_rowid);
                return Ok(report);
            }
            InitialSync::AllHistory => {
                info!("first run (initial_sync = all_history): exporting all locally available messages");
                report.baseline_established = true;
                report.baseline_rowid = Some(0);
                let st = State::new(0, meta.fingerprint.clone(), now_unix_ms());
                state::save(&state_path, &st).map_err(SyncError::StateWrite)?;
                st
            }
        },
    };

    verify_identity(&st, &meta)?;
    let mut dirty = false;
    if st.database_identity.fingerprint.is_none() && meta.fingerprint.is_some() {
        st.database_identity.fingerprint = meta.fingerprint.clone();
        dirty = true;
    }

    if meta.max_rowid <= st.last_scanned_rowid {
        drop(snap);
        if dirty {
            state::save(&state_path, &st).map_err(SyncError::StateWrite)?;
        }
        debug!("no new messages");
        return Ok(report);
    }

    let raw = snap.read_range(st.last_scanned_rowid, meta.max_rowid)?;
    drop(snap);
    report.new_rows = raw.messages.len();

    let mut stats = BuildStats::default();
    let mut batches = model::build_batches(raw, &mut stats);
    report.undecodable_bodies = stats.undecodable_bodies;
    if stats.undecodable_bodies > 0 {
        warn!(
            count = stats.undecodable_bodies,
            "some message bodies use an unsupported rich-text encoding; exported with a placeholder"
        );
    }
    if stats.unassigned_messages > 0 {
        warn!(
            count = stats.unassigned_messages,
            "some messages have no conversation membership; exported to an 'unassigned' conversation"
        );
    }

    // Overlap deduplication against the bounded recent list.
    let recent: HashSet<&str> = st.recent_guids.iter().map(String::as_str).collect();
    for b in &mut batches {
        let key = b.conversation.key();
        let before = b.messages.len();
        b.messages
            .retain(|m| !recent.contains(state::dedup_key(&key, &m.guid).as_str()));
        report.duplicates_skipped += before - b.messages.len();
    }
    batches.retain(|b| !b.messages.is_empty());

    if cfg.use_contacts && !batches.is_empty() {
        let (book, r) = ContactBook::load_for_home(&paths.home);
        if r.stores_failed > 0 || (r.stores_found == 0 && r.permission_denied) {
            warn_contacts_once(&r);
        }
        debug!(
            stores = r.stores_read,
            contacts = r.contacts,
            "contacts loaded"
        );
        model::apply_contacts(&mut batches, &book);
    }

    let mut published_keys: Vec<String> = Vec::new();
    let mut checkpoints: Vec<(String, ConversationCheckpoint)> = Vec::new();
    for batch in &batches {
        if shutdown.load(Ordering::SeqCst) {
            journal_partial(&state_path, &mut st, published_keys, cfg.recent_guid_limit);
            return Err(SyncError::Interrupted);
        }
        match publish_batch(&out_dir, batch) {
            Ok(_) => {
                let key = batch.conversation.key();
                published_keys.extend(
                    batch
                        .messages
                        .iter()
                        .map(|m| state::dedup_key(&key, &m.guid)),
                );
                let last = batch
                    .messages
                    .iter()
                    .max_by_key(|m| m.rowid)
                    .expect("batch is non-empty");
                let ts = batch
                    .messages
                    .iter()
                    .filter_map(|m| m.timestamp_ms)
                    .max()
                    .unwrap_or(0);
                checkpoints.push((
                    key,
                    ConversationCheckpoint {
                        last_message_rowid: last.rowid,
                        last_message_timestamp: ts,
                    },
                ));
                report.files_published += 1;
                report.messages_exported += batch.messages.len();
            }
            Err(e) => {
                journal_partial(&state_path, &mut st, published_keys, cfg.recent_guid_limit);
                return Err(SyncError::OutputWrite(e));
            }
        }
    }

    st.last_scanned_rowid = meta.max_rowid;
    st.remember(published_keys, cfg.recent_guid_limit);
    for (key, cp) in checkpoints {
        let entry = st.conversations.entry(key).or_default();
        entry.last_message_rowid = entry.last_message_rowid.max(cp.last_message_rowid);
        entry.last_message_timestamp = entry.last_message_timestamp.max(cp.last_message_timestamp);
    }
    if report.files_published > 0 {
        st.last_export_at = Some(now_unix_ms());
    }
    state::save(&state_path, &st).map_err(SyncError::StateWrite)?;
    info!(
        new_rows = report.new_rows,
        messages = report.messages_exported,
        files = report.files_published,
        duplicates_skipped = report.duplicates_skipped,
        checkpoint = st.last_scanned_rowid,
        "export cycle complete"
    );
    Ok(report)
}

/// Contacts problems are not fatal (export continues with raw numbers), so
/// only warn once per process instead of every poll.
fn warn_contacts_once(r: &crate::contacts::LoadReport) {
    static WARNED: AtomicBool = AtomicBool::new(false);
    if WARNED.swap(true, Ordering::SeqCst) {
        return;
    }
    if r.permission_denied {
        warn!("cannot read Contacts (permission denied); exporting phone numbers/emails instead of names");
    } else {
        warn!(
            failed = r.stores_failed,
            "some Contacts databases could not be read; names may be missing"
        );
    }
}

/// Record the dedup keys of already-published batches without advancing the
/// ROWID checkpoint, so a retry does not re-emit them. Best effort.
fn journal_partial(path: &Path, st: &mut State, keys: Vec<String>, limit: usize) {
    if keys.is_empty() {
        return;
    }
    st.remember(keys, limit);
    if let Err(e) = state::save(path, st) {
        warn!(error = %e.kind(), "could not journal published batch IDs; a retry may duplicate them");
    }
}

/// Explicit recovery after a database reset: write a fresh state that starts
/// from the current newest message (`all_history = false`) or from zero.
pub fn recover(cfg: &Config, paths: &AppPaths, all_history: bool) -> Result<State, SyncError> {
    let db = MessagesDb::open(&cfg.messages_db_path)?;
    let meta = db.snapshot()?.meta()?;
    let baseline = if all_history { 0 } else { meta.max_rowid };
    let st = State::new(baseline, meta.fingerprint, now_unix_ms());
    state::save(&paths.state_path(), &st).map_err(SyncError::StateWrite)?;
    Ok(st)
}

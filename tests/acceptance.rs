//! Acceptance tests (spec §13) against synthetic SQLite fixtures only.

mod common;

use common::{set_mode, Env, Fixture, Msg, BASE_UNIX_S};
use imessage_sync::attributed::encode_for_tests;
use imessage_sync::db::{DbError, MessagesDb};
use imessage_sync::doctor::{run_doctor, Status};
use imessage_sync::export::SyncError;
use imessage_sync::fsutil;
use imessage_sync::lock::{self, LockError};
use imessage_sync::model::conversation_key;
use rusqlite::params;
use std::fs;

fn baseline_all_history(env: &Env) {
    env.write_config("initial_sync = \"all_history\"");
}

/// (file name, contents) of the single exported file containing `needle`.
fn file_with(env: &Env, needle: &str) -> (String, String) {
    env.md_files()
        .into_iter()
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read_to_string(&p).unwrap(),
            )
        })
        .find(|(_, md)| md.contains(needle))
        .unwrap()
}

/// The `### ` message headings in order.
fn headings(md: &str) -> Vec<String> {
    md.lines()
        .filter(|l| l.starts_with("### "))
        .map(str::to_string)
        .collect()
}

// 1
#[test]
fn first_run_from_now_exports_no_history_and_sets_baseline() {
    let env = Env::new(Fixture::Modern);
    env.insert(Msg::new("G-OLD-1", "old one", 1, 1));
    let r2 = env.insert(Msg::new("G-OLD-2", "old two", 2, 2));
    let report = env.cycle().unwrap();
    assert!(report.baseline_established);
    assert!(env.md_files().is_empty());
    let st = env.state();
    assert_eq!(st.last_scanned_rowid, r2);
    assert!(st.database_identity.fingerprint.is_some());

    env.insert(Msg::new("G-NEW-1", "brand new", 1, 1));
    let report = env.cycle().unwrap();
    assert_eq!(report.messages_exported, 1);
    let all = env.md_contents().join("\n");
    assert!(all.contains("brand new"));
    assert!(!all.contains("old one") && !all.contains("old two"));
}

// 2
#[test]
fn all_history_exports_existing_messages() {
    let env = Env::new(Fixture::Modern);
    baseline_all_history(&env);
    env.insert(Msg::new("G-1", "history one", 1, 1));
    env.insert(Msg::new("G-2", "history two", 2, 2));
    let report = env.cycle().unwrap();
    assert!(report.baseline_established);
    assert_eq!(report.messages_exported, 2);
    assert_eq!(env.md_files().len(), 2);
    assert_eq!(env.state().last_scanned_rowid, 2);
}

// 3
#[test]
fn two_messages_in_one_chat_produce_one_file() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    env.insert(Msg::new("G-A", "first", 1, 1));
    env.insert(
        Msg::new("G-B", "second", 1, 1)
            .at(BASE_UNIX_S + 60)
            .outgoing(),
    );
    let report = env.cycle().unwrap();
    assert_eq!(report.files_published, 1);
    let files = env.md_files();
    assert_eq!(files.len(), 1);
    let md = fs::read_to_string(&files[0]).unwrap();
    // a clean transcript: title first, no front matter or metadata comments
    assert!(md.starts_with("# Conversation: +15550100001\n"), "{md}");
    assert!(!md.contains("<!--") && !md.contains("---") && !md.contains("G-A"));
    let h = headings(&md);
    assert_eq!(h.len(), 2);
    assert_eq!(h[0], "### 2026-12-05T16:42:00Z — +15550100001");
    assert_eq!(h[1], "### 2026-12-05T16:43:00Z — Me");
    // filename shape: chat-<16 hex>_<compact utc>_<uuid>.md, no raw identifiers
    let name = files[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with(&conversation_key("iMessage;-;+15550100001")));
    assert!(!name.contains("5550100001"));
    assert_eq!(
        name.len(),
        "chat-0123456789abcdef_20261205T170000Z_550e8400-e29b-41d4-a716-446655440000.md".len()
    );
}

// 4
#[test]
fn separate_chats_produce_separate_files_and_group_identity_is_kept() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    env.insert(Msg::new("G-DM", "direct hello", 1, 1));
    env.insert(Msg::new("G-GRP", "group hello", 2, 1));
    env.insert(Msg::new("G-SMS", "sms hello", 3, 4));
    let report = env.cycle().unwrap();
    assert_eq!(report.files_published, 3);
    // conversation identity is carried by the hashed file-name prefix
    let (group_name, group) = file_with(&env, "group hello");
    assert!(group_name.starts_with(&conversation_key("iMessage;+;chat000000000000000001")));
    assert!(group.contains("# Conversation: Family"));
    assert!(group.contains("- +15550100002") && group.contains("- friend@example.com"));
    assert!(!group.contains("direct hello"));
    let (dm_name, dm) = file_with(&env, "direct hello");
    assert!(dm_name.starts_with(&conversation_key("iMessage;-;+15550100001")));
    assert!(!dm.contains("group hello"));
    // same number over SMS is a separate conversation
    let (sms_name, _) = file_with(&env, "sms hello");
    assert!(sms_name.starts_with(&conversation_key("SMS;-;+15550100001")));
}

#[test]
fn message_in_multiple_chats_is_exported_in_each() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    let mut m = Msg::new("G-MULTI", "in two chats", 1, 1);
    m.chats = vec![1, 2];
    env.insert(m);
    let report = env.cycle().unwrap();
    assert_eq!(report.files_published, 2);
    assert!(env
        .md_contents()
        .iter()
        .all(|md| md.contains("in two chats")));
}

#[test]
fn message_without_chat_is_not_lost() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    let mut m = Msg::new("G-ORPHAN", "orphaned text", 1, 1);
    m.chats.clear();
    env.insert(m);
    env.cycle().unwrap();
    let (name, md) = file_with(&env, "orphaned text");
    assert!(name.starts_with(&conversation_key("unassigned:+15550100001")));
    assert!(md.contains("# Conversation: Messages without a conversation"));
}

// 5
#[test]
fn delayed_message_with_older_timestamp_but_new_rowid_is_exported() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    env.insert(Msg::new("G-NOW", "current", 1, 1));
    env.cycle().unwrap();
    // arrives later (new ROWID) but carries a timestamp from a day earlier
    env.insert(Msg::new("G-LATE", "late arrival", 1, 1).at(BASE_UNIX_S - 86_400));
    let report = env.cycle().unwrap();
    assert_eq!(report.messages_exported, 1);
    assert!(env
        .md_contents()
        .iter()
        .any(|m| m.contains("late arrival") && m.contains("2026-12-04T16:42:00Z")));
}

// 6
#[test]
fn equal_timestamps_do_not_drop_messages_and_order_by_rowid() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    env.insert(Msg::new("G-E1", "same time one", 1, 1));
    env.insert(Msg::new("G-E2", "same time two", 1, 1));
    env.insert(Msg::new("G-E3", "same time three", 1, 1).outgoing());
    // and an earlier timestamp inserted last sorts first
    env.insert(Msg::new("G-E0", "earliest", 1, 1).at(BASE_UNIX_S - 5));
    env.cycle().unwrap();
    let md = env.md_contents().join("\n");
    let pos = |s: &str| md.find(s).unwrap();
    assert!(pos("earliest") < pos("same time one"));
    assert!(pos("same time one") < pos("same time two"));
    assert!(pos("same time two") < pos("same time three"));
    assert_eq!(headings(&md).len(), 4);
}

// 7
#[test]
fn repeated_polls_without_changes_produce_no_files() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    env.insert(Msg::new("G-1", "one", 1, 1));
    env.cycle().unwrap();
    let state_before = env.state_bytes();
    for _ in 0..3 {
        let r = env.cycle().unwrap();
        assert_eq!(r.files_published, 0);
    }
    assert_eq!(env.md_files().len(), 1);
    assert_eq!(
        env.state_bytes(),
        state_before,
        "no-op polls must not rewrite state"
    );
}

// 8
#[test]
fn deleting_a_published_file_does_not_cause_reexport() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    env.insert(Msg::new("G-1", "consumed downstream", 1, 1));
    env.cycle().unwrap();
    for f in env.md_files() {
        fs::remove_file(f).unwrap();
    }
    env.cycle().unwrap();
    env.cycle().unwrap();
    assert!(env.md_files().is_empty());
}

// 9
#[test]
fn failed_file_write_does_not_advance_checkpoint() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    let before = env.state().last_scanned_rowid;
    env.insert(Msg::new("G-1", "must not be lost", 1, 1));
    fs::create_dir_all(&env.out_dir).unwrap();
    set_mode(&env.out_dir, 0o500);
    let err = env.cycle().unwrap_err();
    set_mode(&env.out_dir, 0o700);
    assert!(matches!(err, SyncError::OutputWrite(_)), "{err}");
    assert_eq!(env.state().last_scanned_rowid, before);
    assert!(env.md_files().is_empty());
    let r = env.cycle().unwrap();
    assert_eq!(r.messages_exported, 1);
    assert!(env.md_contents()[0].contains("must not be lost"));
}

// 10
#[test]
fn state_write_failure_never_loses_messages_at_least_once() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    let before = env.state().last_scanned_rowid;
    env.insert(Msg::new("G-1", "survives state failure", 1, 1));
    set_mode(&env.paths.app_dir, 0o500);
    let err = env.cycle().unwrap_err();
    set_mode(&env.paths.app_dir, 0o700);
    assert!(matches!(err, SyncError::StateWrite(_)), "{err}");
    assert_eq!(
        env.md_files().len(),
        1,
        "file was published before the state write"
    );
    assert_eq!(
        env.state().last_scanned_rowid,
        before,
        "checkpoint not advanced"
    );
    // Restart: documented at-least-once behaviour re-exports the message.
    let r = env.cycle().unwrap();
    assert_eq!(r.messages_exported, 1);
    let files = env.md_contents();
    assert_eq!(files.len(), 2);
    assert!(files.iter().all(|m| m.contains("survives state failure")));
    assert!(env.state().last_scanned_rowid > before);
    // No leftover temp files in the app directory.
    let leftovers: Vec<_> = fs::read_dir(&env.paths.app_dir)
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(fsutil::TEMP_PREFIX)
        })
        .collect();
    assert!(leftovers.is_empty());
}

#[test]
fn journaled_ids_prevent_reexport_after_partial_publish() {
    // Simulates a crash after one batch was published: its dedup keys were
    // journaled but the ROWID checkpoint did not advance.
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    env.insert(Msg::new("G-PUB", "already published", 1, 1));
    env.insert(Msg::new("G-PENDING", "still pending", 2, 1));
    let mut st = env.state();
    st.remember(
        [imessage_sync::state::dedup_key(
            &conversation_key("iMessage;-;+15550100001"),
            "G-PUB",
        )],
        100,
    );
    imessage_sync::state::save(&env.paths.state_path(), &st).unwrap();
    let r = env.cycle().unwrap();
    assert_eq!(r.duplicates_skipped, 1);
    assert_eq!(r.messages_exported, 1);
    let all = env.md_contents().join("\n");
    assert!(all.contains("still pending") && !all.contains("already published"));
}

// 11
#[test]
fn interrupted_temp_write_never_exposes_partial_markdown() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    // A process killed mid-write leaves only a temp file, never a .md.
    let partial = fsutil::write_temp(&env.out_dir, b"---\nschema_version: 1\npartial").unwrap();
    assert!(!partial.to_string_lossy().ends_with(".md"));
    assert!(env.md_files().is_empty());
    env.insert(Msg::new("G-1", "after crash", 1, 1));
    let r = env.cycle().unwrap();
    assert_eq!(r.stale_temps_removed, 1);
    assert!(!partial.exists());
    assert_eq!(env.all_files_in_out().len(), 1);
    assert!(env.md_contents()[0].ends_with("```\n\n"));
}

#[test]
fn shutdown_signal_before_publish_stops_safely() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    let before = env.state().last_scanned_rowid;
    env.insert(Msg::new("G-1", "pending at shutdown", 1, 1));
    let stop = std::sync::atomic::AtomicBool::new(true);
    let err = imessage_sync::export::run_cycle(&env.config(), &env.paths, &stop).unwrap_err();
    assert!(matches!(err, SyncError::Interrupted));
    assert_eq!(env.state().last_scanned_rowid, before);
    assert!(env.all_files_in_out().is_empty());
    assert_eq!(env.cycle().unwrap().messages_exported, 1);
}

// 12 (library level; the CLI/log variant is in tests/cli.rs)
#[test]
fn state_and_config_contain_no_content() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    let mut m = Msg::new("G-PRIV", "SECRET-BODY-TEXT", 1, 1);
    m.attachments = vec![("IMG_SECRET.HEIC", "image/heic")];
    env.insert(m);
    env.insert(Msg::new("G-PRIV2", "SECRET-GROUP-TEXT", 2, 3));
    env.cycle().unwrap();
    let state = String::from_utf8(env.state_bytes().unwrap()).unwrap();
    let config = fs::read_to_string(env.paths.config_path()).unwrap();
    for needle in [
        "SECRET",
        "5550100001",
        "5550100002",
        "friend@example.com",
        "IMG_SECRET",
        "Attachments",
        "Family",
    ] {
        assert!(!state.contains(needle), "state leaked {needle}");
        assert!(!config.contains(needle), "config leaked {needle}");
    }
    // attachment metadata only, never paths
    let md = env.md_contents().join("\n");
    assert!(md.contains("- Attachment: `IMG_SECRET.HEIC` (image/heic; not exported)"));
    assert!(!md.contains("Library/Messages/Attachments"));
    // the app directory only contains the expected files
    let mut names: Vec<String> = fs::read_dir(&env.paths.app_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, vec!["config.toml", "state.json"]);
    let mode = fs::metadata(env.paths.state_path()).unwrap().permissions();
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(mode.mode() & 0o777, 0o600);
}

// 13
#[test]
fn database_is_opened_read_only_and_never_modified() {
    let mut env = Env::new(Fixture::Legacy);
    baseline_all_history(&env);
    env.insert(Msg::new("L-1", "legacy hello", 1, 1));
    env.close_writer();
    let db_dir = env.db_path.parent().unwrap().to_path_buf();
    let before = fs::read(&env.db_path).unwrap();
    let r = env.cycle().unwrap();
    assert_eq!(r.messages_exported, 1);
    // no sidecar files (-wal, -shm, -journal) were created next to the DB
    let names: Vec<String> = fs::read_dir(&db_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["chat.db"]);
    assert_eq!(fs::read(&env.db_path).unwrap(), before);
    // writes through our connection are rejected
    let db = MessagesDb::open(&env.db_path).unwrap();
    assert!(db
        .connection()
        .execute("INSERT INTO handle (id) VALUES ('x')", [])
        .is_err());
    assert!(db.connection().execute_batch("CREATE TABLE t (x)").is_err());
}

#[test]
fn reads_committed_wal_changes_while_writer_is_active() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    // writer keeps the WAL open (like Messages.app); rows live only in WAL
    env.insert(Msg::new("G-WAL", "from the wal", 1, 1));
    assert!(env.db_path.with_file_name("chat.db-wal").exists());
    let r = env.cycle().unwrap();
    assert_eq!(r.messages_exported, 1);
}

#[test]
fn legacy_second_precision_dates_convert() {
    let env = Env::new(Fixture::Legacy);
    env.cycle().unwrap();
    env.insert(Msg::new("L-2", "legacy text", 1, 1));
    env.cycle().unwrap();
    let md = env.md_contents().join("\n");
    assert!(md.contains("### 2026-12-05T16:42:00Z — +15550100009"));
}

// 14
#[test]
fn unicode_markdown_and_multiline_text_remain_intact() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    let tricky = "Héllo 👋🏽 日本語 — *bold* _it_ [link](x) <b>html</b>\n---\n### Fake heading\n```\nfenced\n```\n<!-- comment\n\n  indented line\nlast line";
    env.insert(Msg::new("G-U", tricky, 1, 1));
    env.insert(Msg::new("G-U2", "second", 1, 1).at(BASE_UNIX_S + 1));
    env.cycle().unwrap();
    let md = env.md_contents().remove(0);
    assert!(md.contains(tricky), "text must appear verbatim");
    // structure: the title comes first and there are exactly two real headings
    assert!(md.starts_with("# Conversation: "));
    let real_headings: Vec<_> = headings(&md)
        .into_iter()
        .filter(|h| h.starts_with("### 2026"))
        .collect();
    assert_eq!(real_headings.len(), 2);
    // the injected heading only occurs inside a fence that is longer than any
    // backtick run in the text
    assert!(md.contains("````text\n"));
    let fence_start = md.find("````text\n").unwrap();
    assert!(!md[..fence_start].contains("Fake heading"));
}

#[test]
fn rich_text_and_missing_text_handling() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    let mut rich = Msg::new("G-RICH", "", 1, 1);
    rich.text = None;
    rich.attributed = Some(encode_for_tests("decoded rich ✓"));
    env.insert(rich);
    let mut bad = Msg::new("G-BAD", "", 1, 1);
    bad.text = None;
    bad.attributed = Some(b"\x00\x01garbage-no-marker".to_vec());
    env.insert(bad);
    let mut att = Msg::new("G-ATT", "\u{FFFC}", 1, 1);
    att.attachments = vec![("photo.jpg", "image/jpeg")];
    env.insert(att);
    let mut tap = Msg::new("G-TAP", "Loved “hi”", 1, 1);
    tap.associated_type = 2000;
    env.insert(tap);
    let r = env.cycle().unwrap();
    assert_eq!(r.messages_exported, 4);
    assert_eq!(r.undecodable_bodies, 1);
    let md = env.md_contents().join("\n");
    assert!(md.contains("decoded rich ✓"));
    assert!(md
        .contains("_[Text unavailable: rich-text body could not be decoded by imessage-sync v1]_"));
    assert!(!md.contains("garbage-no-marker"));
    assert!(md.contains("_[No text: attachment only]_"));
    // reactions are exported like any other message
    assert!(md.contains("Loved “hi”"));
}

// 15
#[test]
fn unsupported_schema_fails_without_checkpoint_change() {
    let env = Env::new(Fixture::Unsupported);
    let err = env.cycle().unwrap_err();
    assert!(
        matches!(err, SyncError::Db(DbError::UnsupportedSchema(_))),
        "{err}"
    );
    assert!(env.state_bytes().is_none(), "no baseline written");
    assert!(err.to_string().contains("message.guid"));
}

// 16
#[test]
fn database_identity_change_requires_explicit_recovery() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    env.insert(Msg::new("G-1", "one", 1, 1));
    env.cycle().unwrap();
    let saved = env.state_bytes();
    env.writer()
        .execute(
            "UPDATE _SqliteDatabaseProperties SET value = 'REBUILT-DB' WHERE key = '_UniqueIdentifier'",
            [],
        )
        .unwrap();
    env.insert(Msg::new("G-2", "after rebuild", 1, 1));
    let err = env.cycle().unwrap_err();
    assert!(matches!(err, SyncError::ResetDetected(_)), "{err}");
    assert_eq!(env.state_bytes(), saved);
    assert_eq!(env.md_files().len(), 1);
    // explicit recovery from the newest message onward
    imessage_sync::export::recover(&env.config(), &env.paths, false).unwrap();
    env.insert(Msg::new("G-3", "after recovery", 1, 1));
    let r = env.cycle().unwrap();
    assert_eq!(r.messages_exported, 1);
}

#[test]
fn rowid_regression_is_detected_on_legacy_schema() {
    let env = Env::new(Fixture::Legacy);
    baseline_all_history(&env);
    env.insert(Msg::new("L-1", "a", 1, 1));
    env.insert(Msg::new("L-2", "b", 1, 1));
    env.cycle().unwrap();
    // database replaced by one with fewer rows
    env.writer().execute("DELETE FROM message", []).unwrap();
    env.insert(Msg::new("L-NEW", "new db", 1, 1));
    // new rowid 1 < checkpoint 2 (no AUTOINCREMENT here)
    let err = env.cycle().unwrap_err();
    assert!(matches!(err, SyncError::ResetDetected(_)), "{err}");
    imessage_sync::export::recover(&env.config(), &env.paths, true).unwrap();
    let r = env.cycle().unwrap();
    assert_eq!(r.messages_exported, 1);
}

#[test]
fn deleting_newest_message_with_autoincrement_is_not_a_reset() {
    let env = Env::new(Fixture::Modern);
    env.cycle().unwrap();
    let id = env.insert(Msg::new("G-1", "to delete", 1, 1));
    env.cycle().unwrap();
    env.writer()
        .execute(
            "DELETE FROM chat_message_join WHERE message_id = ?1",
            params![id],
        )
        .unwrap();
    env.writer()
        .execute("DELETE FROM message WHERE ROWID = ?1", params![id])
        .unwrap();
    assert!(env.cycle().is_ok());
    assert_eq!(env.md_files().len(), 1, "deletion does not remove exports");
}

// 17
#[test]
fn second_instance_cannot_acquire_lock() {
    let env = Env::new(Fixture::Modern);
    let first = lock::acquire(&env.paths.lock_path()).unwrap();
    assert!(matches!(
        lock::acquire(&env.paths.lock_path()),
        Err(LockError::AlreadyRunning)
    ));
    drop(first);
    assert!(lock::acquire(&env.paths.lock_path()).is_ok());
}

// 18
#[test]
fn doctor_reports_denied_database_and_unwritable_output() {
    let env = Env::new(Fixture::Modern);
    fs::create_dir_all(&env.out_dir).unwrap();
    set_mode(&env.db_path, 0o000);
    set_mode(&env.out_dir, 0o500);
    let checks = run_doctor(&env.paths);
    set_mode(&env.db_path, 0o644);
    set_mode(&env.out_dir, 0o700);
    let find = |name: &str| checks.iter().find(|c| c.name == name).unwrap().clone();
    let db = find("Messages database access");
    assert_eq!(db.status, Status::Fail);
    assert!(db.detail.contains("Full Disk Access"), "{}", db.detail);
    let out = find("output directory");
    assert_eq!(out.status, Status::Fail);
    assert!(out.detail.contains("not writable"));

    let healthy = run_doctor(&env.paths);
    assert!(
        healthy
            .iter()
            .filter(|c| { !matches!(c.name, "LaunchAgent" | "executable" | "state" | "Contacts") })
            .all(|c| c.status == Status::Ok),
        "{healthy:?}"
    );
}

#[test]
fn placeholder_config_prevents_collection() {
    let env = Env::new(Fixture::Modern);
    fs::write(
        env.paths.config_path(),
        "output_dir = \"~/CHANGE_ME/iMessageSyncOutput\"\n",
    )
    .unwrap();
    assert!(imessage_sync::config::load(&env.paths).is_err());
}

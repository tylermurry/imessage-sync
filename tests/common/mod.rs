//! Shared helpers: build synthetic Messages databases from the SQL fixtures in
//! `tests/fixtures/` inside a throwaway directory. Never touches real data.
#![allow(dead_code)]

use imessage_sync::config::{self, Config};
use imessage_sync::export::{self, CycleReport, SyncError};
use imessage_sync::paths::AppPaths;
use imessage_sync::state::{self, State};
use imessage_sync::timeutil::APPLE_EPOCH_UNIX_SECS;
use rusqlite::{params, Connection};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub const BASE_UNIX_S: i64 = 1_796_488_920; // 2026-12-05T16:42:00Z

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fixture {
    Modern,
    Legacy,
    Unsupported,
}

pub struct Env {
    pub tmp: tempfile::TempDir,
    pub paths: AppPaths,
    pub db_path: PathBuf,
    pub out_dir: PathBuf,
    pub fixture: Fixture,
    pub writer: Option<Connection>,
}

pub struct Msg<'a> {
    pub guid: &'a str,
    pub text: Option<&'a str>,
    pub chats: Vec<i64>,
    pub handle: i64,
    pub from_me: bool,
    pub unix_s: i64,
    pub attributed: Option<Vec<u8>>,
    pub attachments: Vec<(&'a str, &'a str)>,
    pub associated_type: i64,
    pub item_type: i64,
}

impl<'a> Msg<'a> {
    pub fn new(guid: &'a str, text: &'a str, chat: i64, handle: i64) -> Msg<'a> {
        Msg {
            guid,
            text: Some(text),
            chats: vec![chat],
            handle,
            from_me: false,
            unix_s: BASE_UNIX_S,
            attributed: None,
            attachments: Vec::new(),
            associated_type: 0,
            item_type: 0,
        }
    }
    pub fn at(mut self, unix_s: i64) -> Self {
        self.unix_s = unix_s;
        self
    }
    pub fn outgoing(mut self) -> Self {
        self.from_me = true;
        self
    }
}

fn fixture_sql(f: Fixture) -> String {
    let name = match f {
        Fixture::Modern => "modern_schema.sql",
        Fixture::Legacy => "legacy_schema.sql",
        Fixture::Unsupported => "unsupported_schema.sql",
    };
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap()
}

impl Env {
    pub fn new(fixture: Fixture) -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let app_dir = home.join(".imessage-sync");
        fs::create_dir_all(&app_dir).unwrap();
        fs::set_permissions(&app_dir, fs::Permissions::from_mode(0o700)).unwrap();
        let db_dir = tmp.path().join("db");
        fs::create_dir_all(&db_dir).unwrap();
        let db_path = db_dir.join("chat.db");
        let conn = Connection::open(&db_path).unwrap();
        if fixture == Fixture::Modern {
            // Simulate the Messages app: WAL mode with a live writer.
            conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        }
        conn.execute_batch(&fixture_sql(fixture)).unwrap();
        let out_dir = tmp.path().join("out");
        let env = Env {
            paths: AppPaths::new(&home, &app_dir),
            tmp,
            db_path,
            out_dir,
            fixture,
            writer: Some(conn),
        };
        env.write_config("");
        env
    }

    pub fn home(&self) -> &Path {
        &self.paths.home
    }

    pub fn write_config(&self, extra: &str) {
        let text = format!(
            "output_dir = \"{}\"\nmessages_db_path = \"{}\"\nlog_level = \"debug\"\n{extra}\n",
            self.out_dir.display(),
            self.db_path.display()
        );
        fs::write(self.paths.config_path(), text).unwrap();
        fs::set_permissions(self.paths.config_path(), fs::Permissions::from_mode(0o600)).unwrap();
    }

    pub fn config(&self) -> Config {
        config::load(&self.paths).unwrap()
    }

    pub fn writer(&self) -> &Connection {
        self.writer.as_ref().expect("writer closed")
    }

    pub fn close_writer(&mut self) {
        self.writer.take();
    }

    fn apple_date(&self, unix_s: i64) -> i64 {
        let apple = unix_s - APPLE_EPOCH_UNIX_SECS;
        if self.fixture == Fixture::Legacy {
            apple
        } else {
            apple * 1_000_000_000
        }
    }

    pub fn insert(&self, m: Msg<'_>) -> i64 {
        let c = self.writer();
        let date = self.apple_date(m.unix_s);
        if self.fixture == Fixture::Legacy {
            c.execute(
                "INSERT INTO message (guid, text, handle_id, service, date, is_from_me) VALUES (?1, ?2, ?3, 'SMS', ?4, ?5)",
                params![m.guid, m.text, if m.from_me { 0 } else { m.handle }, date, m.from_me as i64],
            )
            .unwrap();
        } else {
            c.execute(
                "INSERT INTO message (guid, text, handle_id, service, date, is_from_me, attributedBody, cache_has_attachments, associated_message_type, item_type)
                 VALUES (?1, ?2, ?3, 'iMessage', ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    m.guid,
                    m.text,
                    if m.from_me { 0 } else { m.handle },
                    date,
                    m.from_me as i64,
                    m.attributed,
                    (!m.attachments.is_empty()) as i64,
                    m.associated_type,
                    m.item_type
                ],
            )
            .unwrap();
        }
        let rowid = c.last_insert_rowid();
        for chat in &m.chats {
            c.execute(
                "INSERT INTO chat_message_join (chat_id, message_id) VALUES (?1, ?2)",
                params![chat, rowid],
            )
            .unwrap();
        }
        for (i, (name, mime)) in m.attachments.iter().enumerate() {
            c.execute(
                "INSERT INTO attachment (guid, filename, mime_type, transfer_name) VALUES (?1, ?2, ?3, ?4)",
                params![
                    format!("{}-att-{i}", m.guid),
                    format!("~/Library/Messages/Attachments/ab/12/{name}"),
                    mime,
                    name
                ],
            )
            .unwrap();
            let att = c.last_insert_rowid();
            c.execute(
                "INSERT INTO message_attachment_join (message_id, attachment_id) VALUES (?1, ?2)",
                params![rowid, att],
            )
            .unwrap();
        }
        rowid
    }

    pub fn cycle(&self) -> Result<CycleReport, SyncError> {
        let stop = AtomicBool::new(false);
        export::run_cycle(&self.config(), &self.paths, &stop)
    }

    pub fn md_files(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = match fs::read_dir(&self.out_dir) {
            Ok(rd) => rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "md"))
                .collect(),
            Err(_) => Vec::new(),
        };
        v.sort();
        v
    }

    pub fn all_files_in_out(&self) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(&self.out_dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    pub fn md_contents(&self) -> Vec<String> {
        self.md_files()
            .iter()
            .map(|p| fs::read_to_string(p).unwrap())
            .collect()
    }

    pub fn state(&self) -> State {
        state::load(&self.paths.state_path())
            .unwrap()
            .expect("state exists")
    }

    pub fn state_bytes(&self) -> Option<Vec<u8>> {
        fs::read(self.paths.state_path()).ok()
    }
}

/// Create a synthetic Contacts store under the test home. `source` puts it in
/// `Sources/<source>/` like an iCloud/Exchange account; `None` is "On My Mac".
/// `people` are (first, last, phone-or-email) tuples.
pub fn add_contacts_store(
    home: &Path,
    source: Option<&str>,
    people: &[(&str, &str, &str)],
) -> PathBuf {
    let mut dir = home.join("Library/Application Support/AddressBook");
    if let Some(src) = source {
        dir = dir.join("Sources").join(src);
    }
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("AddressBook-v22.abcddb");
    let conn = Connection::open(&path).unwrap();
    let sql = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/contacts_schema.sql"),
    )
    .unwrap();
    conn.execute_batch(&sql).unwrap();
    for (i, (first, last, handle)) in people.iter().enumerate() {
        let pk = i as i64 + 1;
        conn.execute(
            "INSERT INTO ZABCDRECORD (Z_PK, Z_ENT, ZFIRSTNAME, ZLASTNAME) VALUES (?1, 19, ?2, ?3)",
            params![pk, first, last],
        )
        .unwrap();
        if handle.contains('@') {
            conn.execute(
                "INSERT INTO ZABCDEMAILADDRESS (ZOWNER, ZADDRESS) VALUES (?1, ?2)",
                params![pk, handle],
            )
            .unwrap();
        } else {
            conn.execute(
                "INSERT INTO ZABCDPHONENUMBER (ZOWNER, ZFULLNUMBER) VALUES (?1, ?2)",
                params![pk, handle],
            )
            .unwrap();
        }
    }
    path
}

pub fn set_mode(p: &Path, mode: u32) {
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
}

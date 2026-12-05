//! Read-only, schema-adaptive access to the Messages database.
//!
//! The database is opened with `SQLITE_OPEN_READ_ONLY` (never `immutable`,
//! which is unsafe while Messages has an active WAL) plus `PRAGMA query_only`.
//! Each poll reads inside a single short `BEGIN … ROLLBACK` read transaction so
//! all queries see one consistent snapshot that includes committed WAL frames.
//!
//! Apple publishes no stable schema. [`Schema::detect`] inspects
//! `sqlite_master` / `PRAGMA table_info` and the SQL below only references
//! optional columns that were detected. Missing required structure fails with
//! [`DbError::UnsupportedSchema`] instead of producing wrong output.
//!
//! Errors never include SQLite error messages verbatim (only codes), and no
//! query ever interpolates message data: all values are bound parameters.

use crate::fsutil::sha256_hex;
use rusqlite::types::ValueRef;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, Row};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug)]
pub enum DbError {
    NotFound(PathBuf),
    /// Usually means Full Disk Access has not been granted.
    PermissionDenied(PathBuf),
    Open(String),
    UnsupportedSchema(Vec<String>),
    Query(String),
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DbError::NotFound(p) => write!(
                f,
                "Messages database not found at {}. Open Messages on this Mac and sign in first.",
                p.display()
            ),
            DbError::PermissionDenied(p) => write!(
                f,
                "access to {} was denied (operation not permitted). Grant Full Disk Access to the imessage-sync executable (and to Terminal when running it manually); see README \"Permissions\".",
                p.display()
            ),
            DbError::Open(m) => write!(f, "cannot open the Messages database: {m}"),
            DbError::UnsupportedSchema(missing) => write!(
                f,
                "unsupported Messages database schema (missing: {}). No messages were exported and no checkpoint was advanced.",
                missing.join(", ")
            ),
            DbError::Query(m) => write!(f, "reading the Messages database failed: {m}"),
        }
    }
}

impl std::error::Error for DbError {}

/// Describe a rusqlite error without echoing SQLite's free-text message.
fn describe(e: &rusqlite::Error) -> String {
    match e {
        rusqlite::Error::SqliteFailure(err, _) => {
            format!("SQLite {:?} (code {})", err.code, err.extended_code)
        }
        rusqlite::Error::InvalidColumnType(idx, _, ty) => {
            format!("unexpected column type {ty} at index {idx}")
        }
        _ => "SQLite access error".to_string(),
    }
}

fn q(e: rusqlite::Error) -> DbError {
    DbError::Query(describe(&e))
}

fn classify_io(path: &Path, e: &io::Error) -> DbError {
    if e.kind() == io::ErrorKind::NotFound {
        DbError::NotFound(path.to_path_buf())
    } else if e.kind() == io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(libc::EPERM) {
        DbError::PermissionDenied(path.to_path_buf())
    } else {
        DbError::Open(format!("{:?}", e.kind()))
    }
}

/// Columns/tables discovered at open time.
#[derive(Debug, Clone, Default)]
pub struct Schema {
    pub msg_text: bool,
    pub msg_attributed_body: bool,
    pub msg_service: bool,
    pub msg_associated_message_type: bool,
    pub msg_item_type: bool,
    pub msg_cache_has_attachments: bool,
    pub chat_guid: bool,
    pub chat_display_name: bool,
    pub chat_identifier: bool,
    pub chat_style: bool,
    pub chat_handle_join: bool,
    pub attachments: bool,
    pub attachment_transfer_name: bool,
    pub attachment_mime_type: bool,
    pub db_properties: bool,
    pub sqlite_sequence: bool,
}

fn table_columns(conn: &Connection, table: &str) -> Result<Option<HashSet<String>>, DbError> {
    let exists: Option<String> = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![table],
            |r| r.get(0),
        )
        .optional()
        .map_err(q)?;
    if exists.is_none() {
        return Ok(None);
    }
    // `table` is always one of our own constant identifiers.
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info(\"{table}\")"))
        .map_err(q)?;
    let cols = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(q)?
        .collect::<Result<HashSet<_>, _>>()
        .map_err(q)?;
    Ok(Some(cols))
}

impl Schema {
    pub fn detect(conn: &Connection) -> Result<Schema, DbError> {
        let mut missing = Vec::new();
        let message = table_columns(conn, "message")?;
        let chat = table_columns(conn, "chat")?;
        let cmj = table_columns(conn, "chat_message_join")?;
        let handle = table_columns(conn, "handle")?;
        let chj = table_columns(conn, "chat_handle_join")?;
        let attachment = table_columns(conn, "attachment")?;
        let maj = table_columns(conn, "message_attachment_join")?;

        let mut need = |cols: &Option<HashSet<String>>, table: &str, required: &[&str]| match cols {
            None => missing.push(format!("table {table}")),
            Some(c) => {
                for col in required {
                    if !c.contains(*col) {
                        missing.push(format!("{table}.{col}"));
                    }
                }
            }
        };
        need(
            &message,
            "message",
            &["guid", "date", "is_from_me", "handle_id"],
        );
        need(&chat, "chat", &[]);
        need(&cmj, "chat_message_join", &["chat_id", "message_id"]);
        need(&handle, "handle", &["id"]);

        let has =
            |cols: &Option<HashSet<String>>, c: &str| cols.as_ref().is_some_and(|s| s.contains(c));
        let schema = Schema {
            msg_text: has(&message, "text"),
            msg_attributed_body: has(&message, "attributedBody"),
            msg_service: has(&message, "service"),
            msg_associated_message_type: has(&message, "associated_message_type"),
            msg_item_type: has(&message, "item_type"),
            msg_cache_has_attachments: has(&message, "cache_has_attachments"),
            chat_guid: has(&chat, "guid"),
            chat_display_name: has(&chat, "display_name"),
            chat_identifier: has(&chat, "chat_identifier"),
            chat_style: has(&chat, "style"),
            chat_handle_join: has(&chj, "chat_id") && has(&chj, "handle_id"),
            attachments: has(&maj, "message_id")
                && has(&maj, "attachment_id")
                && attachment.is_some(),
            attachment_transfer_name: has(&attachment, "transfer_name"),
            attachment_mime_type: has(&attachment, "mime_type"),
            db_properties: table_columns(conn, "_SqliteDatabaseProperties")?
                .is_some_and(|c| c.contains("key") && c.contains("value")),
            sqlite_sequence: table_columns(conn, "sqlite_sequence")?.is_some(),
        };
        if message.is_some() && !schema.msg_text && !schema.msg_attributed_body {
            missing.push("message.text or message.attributedBody".into());
        }
        if !missing.is_empty() {
            return Err(DbError::UnsupportedSchema(missing));
        }
        Ok(schema)
    }
}

/// Non-content facts about the database at snapshot time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbMeta {
    pub max_rowid: i64,
    /// AUTOINCREMENT high-water mark for `message`, if available.
    pub sequence: Option<i64>,
    /// One-way hash of the database's unique identifier, if available.
    pub fingerprint: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MessageRow {
    pub rowid: i64,
    pub guid: String,
    pub text: Option<String>,
    pub attributed_body: Option<Vec<u8>>,
    pub date_raw: i64,
    pub is_from_me: bool,
    pub sender_handle: Option<String>,
    pub service: Option<String>,
    pub associated_message_type: i64,
    pub item_type: i64,
    pub has_attachments_flag: bool,
}

#[derive(Debug, Clone)]
pub struct ChatRow {
    pub rowid: i64,
    pub guid: Option<String>,
    pub display_name: Option<String>,
    pub chat_identifier: Option<String>,
    pub style: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct AttachmentRow {
    pub transfer_name: Option<String>,
    pub mime_type: Option<String>,
}

/// Everything needed to export a range of new messages.
#[derive(Debug, Default)]
pub struct RawRange {
    pub messages: Vec<MessageRow>,
    /// message rowid -> chat rowids (sorted, deduplicated)
    pub memberships: HashMap<i64, Vec<i64>>,
    /// chat rowid -> chat row (absent if the join references a missing chat)
    pub chats: HashMap<i64, ChatRow>,
    /// chat rowid -> participant handles in database order
    pub participants: HashMap<i64, Vec<String>>,
    /// message rowid -> attachments metadata
    pub attachments: HashMap<i64, Vec<AttachmentRow>>,
}

fn text_of(row: &Row<'_>, idx: usize) -> rusqlite::Result<Option<String>> {
    Ok(match row.get_ref(idx)? {
        ValueRef::Null => None,
        ValueRef::Text(b) => Some(String::from_utf8_lossy(b).into_owned()),
        ValueRef::Blob(b) => Some(String::from_utf8_lossy(b).into_owned()),
        ValueRef::Integer(i) => Some(i.to_string()),
        ValueRef::Real(f) => Some(f.to_string()),
    })
}

fn int_of(row: &Row<'_>, idx: usize) -> rusqlite::Result<i64> {
    Ok(match row.get_ref(idx)? {
        ValueRef::Integer(i) => i,
        ValueRef::Real(f) => f as i64,
        ValueRef::Text(b) => std::str::from_utf8(b)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0),
        _ => 0,
    })
}

fn blob_of(row: &Row<'_>, idx: usize) -> rusqlite::Result<Option<Vec<u8>>> {
    Ok(match row.get_ref(idx)? {
        ValueRef::Blob(b) if !b.is_empty() => Some(b.to_vec()),
        _ => None,
    })
}

pub struct MessagesDb {
    conn: Connection,
    pub schema: Schema,
    pub path: PathBuf,
}

impl MessagesDb {
    /// Open the database strictly read-only and detect its schema.
    pub fn open(path: &Path) -> Result<MessagesDb, DbError> {
        fs::metadata(path).map_err(|e| classify_io(path, &e))?;
        // Opening the file distinguishes a TCC (Full Disk Access) denial from
        // an SQLite-level problem.
        File::open(path).map_err(|e| classify_io(path, &e))?;
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| match &e {
            rusqlite::Error::SqliteFailure(f, _)
                if matches!(
                    f.code,
                    rusqlite::ErrorCode::PermissionDenied
                        | rusqlite::ErrorCode::AuthorizationForStatementDenied
                ) =>
            {
                DbError::PermissionDenied(path.to_path_buf())
            }
            _ => DbError::Open(describe(&e)),
        })?;
        conn.busy_timeout(Duration::from_secs(5))
            .map_err(|e| DbError::Open(describe(&e)))?;
        conn.pragma_update(None, "query_only", true)
            .map_err(|e| DbError::Open(describe(&e)))?;
        let schema = Schema::detect(&conn)?;
        Ok(MessagesDb {
            conn,
            schema,
            path: path.to_path_buf(),
        })
    }

    /// Exposed for tests asserting that writes are rejected.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Start a read transaction; all reads through the returned snapshot see
    /// one consistent view of the database. Dropping it ends the transaction.
    pub fn snapshot(&self) -> Result<Snapshot<'_>, DbError> {
        self.conn.execute_batch("BEGIN DEFERRED").map_err(q)?;
        Ok(Snapshot { db: self })
    }
}

pub struct Snapshot<'a> {
    db: &'a MessagesDb,
}

impl Drop for Snapshot<'_> {
    fn drop(&mut self) {
        let _ = self.db.conn.execute_batch("ROLLBACK");
    }
}

impl Snapshot<'_> {
    pub fn meta(&self) -> Result<DbMeta, DbError> {
        let conn = &self.db.conn;
        let max_rowid: i64 = conn
            .query_row("SELECT COALESCE(MAX(ROWID), 0) FROM message", [], |r| {
                r.get(0)
            })
            .map_err(q)?;
        let sequence = if self.db.schema.sqlite_sequence {
            conn.query_row(
                "SELECT seq FROM sqlite_sequence WHERE name = 'message'",
                [],
                |r| int_of(r, 0),
            )
            .optional()
            .map_err(q)?
        } else {
            None
        };
        let fingerprint = if self.db.schema.db_properties {
            conn.query_row(
                "SELECT value FROM _SqliteDatabaseProperties WHERE key = '_UniqueIdentifier'",
                [],
                |r| text_of(r, 0),
            )
            .optional()
            .map_err(q)?
            .flatten()
            .filter(|v| !v.is_empty())
            .map(|v| format!("props-sha256:{}", &sha256_hex(v.as_bytes())[..32]))
        } else {
            None
        };
        Ok(DbMeta {
            max_rowid,
            sequence,
            fingerprint,
        })
    }

    /// Read messages with `after < ROWID <= upto` plus their chats,
    /// participants and attachment metadata.
    pub fn read_range(&self, after: i64, upto: i64) -> Result<RawRange, DbError> {
        let conn = &self.db.conn;
        let s = &self.db.schema;
        let col = |present: bool, expr: &'static str| if present { expr } else { "NULL" };
        let sql = format!(
            "SELECT m.ROWID, m.guid, {text}, {ab}, m.date, m.is_from_me, h.id, {svc}, {assoc}, {item}, {att}
             FROM message m LEFT JOIN handle h ON h.ROWID = m.handle_id
             WHERE m.ROWID > ?1 AND m.ROWID <= ?2
             ORDER BY m.ROWID",
            text = col(s.msg_text, "m.text"),
            ab = col(s.msg_attributed_body, "m.attributedBody"),
            svc = col(s.msg_service, "m.service"),
            assoc = col(s.msg_associated_message_type, "m.associated_message_type"),
            item = col(s.msg_item_type, "m.item_type"),
            att = col(s.msg_cache_has_attachments, "m.cache_has_attachments"),
        );
        let mut out = RawRange::default();
        {
            let mut stmt = conn.prepare(&sql).map_err(q)?;
            let rows = stmt
                .query_map(params![after, upto], |r| {
                    let rowid: i64 = r.get(0)?;
                    Ok(MessageRow {
                        rowid,
                        guid: text_of(r, 1)?
                            .filter(|g| !g.is_empty())
                            .unwrap_or_else(|| format!("rowid:{rowid}")),
                        text: text_of(r, 2)?,
                        attributed_body: blob_of(r, 3)?,
                        date_raw: int_of(r, 4)?,
                        is_from_me: int_of(r, 5)? != 0,
                        sender_handle: text_of(r, 6)?.filter(|h| !h.is_empty()),
                        service: text_of(r, 7)?.filter(|v| !v.is_empty()),
                        associated_message_type: int_of(r, 8)?,
                        item_type: int_of(r, 9)?,
                        has_attachments_flag: int_of(r, 10)? != 0,
                    })
                })
                .map_err(q)?;
            for row in rows {
                out.messages.push(row.map_err(q)?);
            }
        }
        if out.messages.is_empty() {
            return Ok(out);
        }

        let chat_sql = format!(
            "SELECT cmj.message_id, cmj.chat_id, c.ROWID, {guid}, {name}, {ident}, {style}
             FROM chat_message_join cmj LEFT JOIN chat c ON c.ROWID = cmj.chat_id
             WHERE cmj.message_id > ?1 AND cmj.message_id <= ?2",
            guid = col(s.chat_guid, "c.guid"),
            name = col(s.chat_display_name, "c.display_name"),
            ident = col(s.chat_identifier, "c.chat_identifier"),
            style = col(s.chat_style, "c.style"),
        );
        {
            let mut stmt = conn.prepare(&chat_sql).map_err(q)?;
            let mut rows = stmt.query(params![after, upto]).map_err(q)?;
            while let Some(r) = rows.next().map_err(q)? {
                let message_id: i64 = r.get(0).map_err(q)?;
                let chat_id: i64 = r.get(1).map_err(q)?;
                out.memberships.entry(message_id).or_default().push(chat_id);
                let chat_exists = !matches!(r.get_ref(2).map_err(q)?, ValueRef::Null);
                if chat_exists && !out.chats.contains_key(&chat_id) {
                    let style = match r.get_ref(6).map_err(q)? {
                        ValueRef::Null => None,
                        _ => Some(int_of(r, 6).map_err(q)?),
                    };
                    out.chats.insert(
                        chat_id,
                        ChatRow {
                            rowid: chat_id,
                            guid: text_of(r, 3).map_err(q)?.filter(|v| !v.is_empty()),
                            display_name: text_of(r, 4)
                                .map_err(q)?
                                .filter(|v| !v.trim().is_empty()),
                            chat_identifier: text_of(r, 5).map_err(q)?.filter(|v| !v.is_empty()),
                            style,
                        },
                    );
                }
            }
        }
        for v in out.memberships.values_mut() {
            v.sort_unstable();
            v.dedup();
        }

        if s.chat_handle_join {
            let mut stmt = conn
                .prepare(
                    "SELECT h.id FROM chat_handle_join chj JOIN handle h ON h.ROWID = chj.handle_id
                     WHERE chj.chat_id = ?1 ORDER BY h.ROWID",
                )
                .map_err(q)?;
            let mut chat_ids: Vec<i64> = out.chats.keys().copied().collect();
            chat_ids.sort_unstable();
            for chat_id in chat_ids {
                let mut seen = HashSet::new();
                let mut list = Vec::new();
                let mut rows = stmt.query(params![chat_id]).map_err(q)?;
                while let Some(r) = rows.next().map_err(q)? {
                    if let Some(h) = text_of(r, 0).map_err(q)?.filter(|h| !h.is_empty()) {
                        if seen.insert(h.clone()) {
                            list.push(h);
                        }
                    }
                }
                out.participants.insert(chat_id, list);
            }
        }

        if s.attachments {
            let sql = format!(
                "SELECT maj.message_id, {name}, {mime}
                 FROM message_attachment_join maj JOIN attachment a ON a.ROWID = maj.attachment_id
                 WHERE maj.message_id > ?1 AND maj.message_id <= ?2
                 ORDER BY maj.message_id, a.ROWID",
                name = col(s.attachment_transfer_name, "a.transfer_name"),
                mime = col(s.attachment_mime_type, "a.mime_type"),
            );
            let mut stmt = conn.prepare(&sql).map_err(q)?;
            let mut rows = stmt.query(params![after, upto]).map_err(q)?;
            while let Some(r) = rows.next().map_err(q)? {
                let message_id: i64 = r.get(0).map_err(q)?;
                out.attachments
                    .entry(message_id)
                    .or_default()
                    .push(AttachmentRow {
                        transfer_name: text_of(r, 1).map_err(q)?,
                        mime_type: text_of(r, 2).map_err(q)?,
                    });
            }
        }
        Ok(out)
    }
}

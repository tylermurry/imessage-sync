//! Optional name lookup from the Mac's local Contacts databases.
//!
//! Contacts keeps one Core Data SQLite store per account under
//! `~/Library/Application Support/AddressBook/` (the top-level
//! `AddressBook-v22.abcddb` plus `Sources/<id>/AddressBook-v22.abcddb`). They
//! are opened strictly read-only, like the Messages database. The same Full
//! Disk Access permission covers them; no separate Contacts prompt is needed.
//!
//! Apple documents no schema, so tables/columns are checked before use and any
//! store that does not match is skipped. If nothing can be read, export
//! continues with raw phone numbers/emails.
//!
//! Names are only ever written into exported Markdown, never into state,
//! logs, or filenames.

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Phone numbers stored with/without a country code are matched on their last
/// this-many digits when there is no exact digit match.
const SUFFIX_DIGITS: usize = 10;

/// A lookup value: `None` marks a number/email that maps to several different
/// names, which is left unresolved rather than guessed.
type Entry = Option<String>;

#[derive(Debug, Default, Clone)]
pub struct ContactBook {
    phones: HashMap<String, Entry>,
    phone_suffixes: HashMap<String, Entry>,
    emails: HashMap<String, Entry>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LoadReport {
    /// Contacts stores found on disk.
    pub stores_found: usize,
    /// Stores read successfully.
    pub stores_read: usize,
    /// Stores that could not be opened or did not match the expected layout.
    pub stores_failed: usize,
    /// Any failure was a permission denial (Full Disk Access).
    pub permission_denied: bool,
    /// Distinct named contacts with at least one phone/email.
    pub contacts: usize,
}

fn is_store_name(name: &str) -> bool {
    name.starts_with("AddressBook-v") && name.ends_with(".abcddb")
}

fn stores_in(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), std::io::Error> {
    for entry in std::fs::read_dir(dir)?.flatten() {
        let name = entry.file_name();
        if name.to_str().is_some_and(is_store_name) && entry.path().is_file() {
            out.push(entry.path());
        }
    }
    Ok(())
}

/// Locate every Contacts store for the user. Returns the paths found and
/// whether listing was denied by macOS privacy protection.
pub fn find_stores(home: &Path) -> (Vec<PathBuf>, bool) {
    let base = home.join("Library/Application Support/AddressBook");
    let mut out = Vec::new();
    let mut denied = false;
    let mut note = |r: Result<(), std::io::Error>| {
        if let Err(e) = r {
            if e.kind() == std::io::ErrorKind::PermissionDenied
                || e.raw_os_error() == Some(libc::EPERM)
            {
                denied = true;
            }
        }
    };
    note(stores_in(&base, &mut out));
    match std::fs::read_dir(base.join("Sources")) {
        Ok(rd) => {
            for entry in rd.flatten() {
                if entry.path().is_dir() {
                    note(stores_in(&entry.path(), &mut out));
                }
            }
        }
        Err(e) => note(Err(e)),
    }
    out.sort();
    (out, denied)
}

/// Phone numbers: digits only. Emails: trimmed, lowercased.
fn normalize_email(s: &str) -> Option<String> {
    let s = s.trim().to_lowercase();
    let s = s.strip_prefix("mailto:").unwrap_or(&s).to_string();
    (s.contains('@') && s.len() > 2).then_some(s)
}

fn digits(s: &str) -> Option<String> {
    let d: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    (!d.is_empty()).then_some(d)
}

fn suffix(d: &str) -> Option<&str> {
    (d.len() >= SUFFIX_DIGITS).then(|| &d[d.len() - SUFFIX_DIGITS..])
}

fn insert(map: &mut HashMap<String, Entry>, key: String, name: &str) {
    match map.get(&key) {
        None => {
            map.insert(key, Some(name.to_string()));
        }
        Some(Some(existing)) if existing != name => {
            map.insert(key, None);
        }
        _ => {}
    }
}

fn text(v: ValueRef<'_>) -> Option<String> {
    match v {
        ValueRef::Text(b) => {
            let s = String::from_utf8_lossy(b).trim().to_string();
            (!s.is_empty()).then_some(s)
        }
        _ => None,
    }
}

fn columns(conn: &Connection, table: &str) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
    let cols = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<Result<HashSet<_>, _>>()?;
    Ok(cols)
}

/// Compose a display name: "First Last", else nickname, else organization.
/// Records flagged "show as company" use the organization first.
fn display_name(
    first: Option<String>,
    middle: Option<String>,
    last: Option<String>,
    nick: Option<String>,
    org: Option<String>,
    is_company: bool,
) -> Option<String> {
    if is_company {
        if let Some(o) = &org {
            return Some(o.clone());
        }
    }
    let _ = middle; // middle names are omitted for brevity
    let person = [first, last]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    if !person.is_empty() {
        return Some(person);
    }
    nick.or(org)
}

impl ContactBook {
    pub fn is_empty(&self) -> bool {
        self.phones.is_empty() && self.emails.is_empty()
    }

    /// Load all Contacts stores for `home`.
    pub fn load_for_home(home: &Path) -> (ContactBook, LoadReport) {
        let (stores, denied) = find_stores(home);
        let (book, mut report) = ContactBook::load(&stores);
        report.permission_denied |= denied;
        (book, report)
    }

    pub fn load(stores: &[PathBuf]) -> (ContactBook, LoadReport) {
        let mut book = ContactBook::default();
        let mut report = LoadReport {
            stores_found: stores.len(),
            ..LoadReport::default()
        };
        let mut named = HashSet::new();
        for path in stores {
            match book.load_store(path, &mut named) {
                Ok(()) => report.stores_read += 1,
                Err(e) => {
                    report.stores_failed += 1;
                    if let rusqlite::Error::SqliteFailure(f, _) = &e {
                        if matches!(
                            f.code,
                            rusqlite::ErrorCode::PermissionDenied
                                | rusqlite::ErrorCode::CannotOpen
                                | rusqlite::ErrorCode::AuthorizationForStatementDenied
                        ) && std::fs::File::open(path).is_err()
                        {
                            report.permission_denied = true;
                        }
                    }
                }
            }
        }
        report.contacts = named.len();
        (book, report)
    }

    fn load_store(&mut self, path: &Path, named: &mut HashSet<String>) -> rusqlite::Result<()> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_secs(2))?;
        conn.pragma_update(None, "query_only", true)?;
        conn.execute_batch("BEGIN DEFERRED")?;
        let result = self.read_store(&conn, path, named);
        let _ = conn.execute_batch("ROLLBACK");
        result
    }

    fn read_store(
        &mut self,
        conn: &Connection,
        path: &Path,
        named: &mut HashSet<String>,
    ) -> rusqlite::Result<()> {
        let rec = columns(conn, "ZABCDRECORD")?;
        if !rec.contains("Z_PK") {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let col = |c: &'static str| if rec.contains(c) { c } else { "NULL" };
        let sql = format!(
            "SELECT Z_PK, {}, {}, {}, {}, {}, {} FROM ZABCDRECORD",
            col("ZFIRSTNAME"),
            col("ZMIDDLENAME"),
            col("ZLASTNAME"),
            col("ZNICKNAME"),
            col("ZORGANIZATION"),
            col("ZDISPLAYFLAGS"),
        );
        let mut names: HashMap<i64, String> = HashMap::new();
        {
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let flags = match r.get_ref(6)? {
                    ValueRef::Integer(i) => i,
                    _ => 0,
                };
                if let Some(name) = display_name(
                    text(r.get_ref(1)?),
                    text(r.get_ref(2)?),
                    text(r.get_ref(3)?),
                    text(r.get_ref(4)?),
                    text(r.get_ref(5)?),
                    flags & 1 == 1,
                ) {
                    names.insert(r.get(0)?, name);
                }
            }
        }

        let mut found_any_table = false;
        let phone_cols = columns(conn, "ZABCDPHONENUMBER")?;
        if phone_cols.contains("ZOWNER") && phone_cols.contains("ZFULLNUMBER") {
            found_any_table = true;
            let mut stmt = conn.prepare("SELECT ZOWNER, ZFULLNUMBER FROM ZABCDPHONENUMBER")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let ValueRef::Integer(owner) = r.get_ref(0)? else {
                    continue;
                };
                let (Some(name), Some(d)) = (
                    names.get(&owner),
                    text(r.get_ref(1)?).and_then(|n| digits(&n)),
                ) else {
                    continue;
                };
                named.insert(format!("{}#{owner}", path.display()));
                if let Some(s) = suffix(&d) {
                    insert(&mut self.phone_suffixes, s.to_string(), name);
                }
                insert(&mut self.phones, d, name);
            }
        }
        let email_cols = columns(conn, "ZABCDEMAILADDRESS")?;
        if email_cols.contains("ZOWNER") && email_cols.contains("ZADDRESS") {
            found_any_table = true;
            let mut stmt = conn.prepare("SELECT ZOWNER, ZADDRESS FROM ZABCDEMAILADDRESS")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let ValueRef::Integer(owner) = r.get_ref(0)? else {
                    continue;
                };
                let (Some(name), Some(e)) = (
                    names.get(&owner),
                    text(r.get_ref(1)?).and_then(|a| normalize_email(&a)),
                ) else {
                    continue;
                };
                named.insert(format!("{}#{owner}", path.display()));
                insert(&mut self.emails, e, name);
            }
        }
        if !found_any_table {
            return Err(rusqlite::Error::InvalidQuery);
        }
        Ok(())
    }

    /// Name for a Messages handle (phone number or email), if exactly one
    /// contact matches.
    pub fn name_for(&self, handle: &str) -> Option<&str> {
        if handle.contains('@') {
            let e = normalize_email(handle)?;
            return self.emails.get(&e)?.as_deref();
        }
        let d = digits(handle)?;
        if let Some(entry) = self.phones.get(&d) {
            return entry.as_deref();
        }
        self.phone_suffixes.get(suffix(&d)?)?.as_deref()
    }

    /// Build a book directly (tests).
    pub fn from_pairs<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> ContactBook {
        let mut book = ContactBook::default();
        for (handle, name) in pairs {
            if let Some(e) = normalize_email(handle).filter(|_| handle.contains('@')) {
                insert(&mut book.emails, e, name);
            } else if let Some(d) = digits(handle) {
                if let Some(s) = suffix(&d) {
                    insert(&mut book.phone_suffixes, s.to_string(), name);
                }
                insert(&mut book.phones, d, name);
            }
        }
        book
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_formats_and_country_codes() {
        let book = ContactBook::from_pairs([
            ("(555) 010-0001", "Jane Doe"),
            ("+44 20 7946 0000", "London Office"),
            ("Friend@Example.com", "Pat Friend"),
            ("12345", "Short Code"),
        ]);
        assert_eq!(book.name_for("+15550100001"), Some("Jane Doe"));
        assert_eq!(book.name_for("5550100001"), Some("Jane Doe"));
        assert_eq!(book.name_for("+442079460000"), Some("London Office"));
        assert_eq!(book.name_for("friend@example.com"), Some("Pat Friend"));
        assert_eq!(book.name_for("12345"), Some("Short Code"));
        assert_eq!(book.name_for("+15550109999"), None);
        assert_eq!(book.name_for("other@example.com"), None);
        assert_eq!(book.name_for(""), None);
    }

    #[test]
    fn conflicting_names_are_not_guessed() {
        let book = ContactBook::from_pairs([
            ("+1 555 010 0003", "Home Line A"),
            ("+1 (555) 010-0003", "Home Line B"),
            ("+1 555 010 0004", "Same Person"),
            ("555 010 0004", "Same Person"),
            ("+1 555 010 0005", "Exact Match"),
            ("555 010 0005", "Local Copy"),
        ]);
        assert_eq!(book.name_for("+15550100003"), None);
        assert_eq!(book.name_for("5550100003"), None);
        assert_eq!(book.name_for("+15550100004"), Some("Same Person"));
        // an exact digit match beats an ambiguous country-code-less match
        assert_eq!(book.name_for("+15550100005"), Some("Exact Match"));
    }

    #[test]
    fn display_name_rules() {
        let s = |v: &str| Some(v.to_string());
        assert_eq!(
            display_name(s("Jane"), None, s("Doe"), None, None, false),
            s("Jane Doe")
        );
        assert_eq!(
            display_name(None, None, None, s("JD"), s("Acme"), false),
            s("JD")
        );
        assert_eq!(
            display_name(s("Jane"), None, None, None, s("Acme"), true),
            s("Acme")
        );
        assert_eq!(display_name(None, None, None, None, None, false), None);
    }
}

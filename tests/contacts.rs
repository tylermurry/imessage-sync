//! Contact-name lookup against synthetic AddressBook stores.

mod common;

use common::{add_contacts_store, Env, Fixture, Msg};
use imessage_sync::doctor::{run_doctor, Status};
use std::fs;

fn people() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        ("Jane", "Doe", "(555) 010-0001"),
        ("Pat", "Friend", "Friend@Example.com"),
    ]
}

#[test]
fn names_replace_raw_numbers_but_handles_are_kept() {
    let env = Env::new(Fixture::Modern);
    add_contacts_store(env.home(), None, &people());
    env.cycle().unwrap();
    env.insert(Msg::new("G-DM", "direct hello", 1, 1));
    env.insert(Msg::new("G-GRP", "group hello", 2, 3));
    env.cycle().unwrap();
    let all = env.md_contents();
    let dm = all.iter().find(|m| m.contains("direct hello")).unwrap();
    assert!(dm.contains("### 2026-12-05T16:42:00Z — Jane Doe"), "{dm}");
    assert!(dm.starts_with("# Conversation: Jane Doe\n"));
    assert!(dm.contains("- Jane Doe (+15550100001)"));
    let group = all.iter().find(|m| m.contains("group hello")).unwrap();
    assert!(group.contains("— Pat Friend"));
    assert!(group.contains("- Pat Friend (friend@example.com)"));
    assert!(group.contains("- +15550100002"), "unknown numbers stay raw");
    assert!(group.contains("# Conversation: Family"), "chat name wins");
    // names never reach state or filenames
    let state = String::from_utf8(env.state_bytes().unwrap()).unwrap();
    assert!(!state.contains("Jane") && !state.contains("Pat"));
    for f in env.md_files() {
        let n = f.file_name().unwrap().to_string_lossy().into_owned();
        assert!(!n.contains("Jane") && !n.contains("5550100001"));
    }
}

#[test]
fn stores_from_all_accounts_are_merged() {
    let env = Env::new(Fixture::Modern);
    add_contacts_store(env.home(), None, &[("Jane", "Doe", "+1 555 010 0001")]);
    add_contacts_store(
        env.home(),
        Some("ABCD-1234"),
        &[("Pat", "Friend", "friend@example.com")],
    );
    env.cycle().unwrap();
    env.insert(Msg::new("G-1", "one", 2, 1));
    env.insert(Msg::new("G-2", "two", 2, 3));
    env.cycle().unwrap();
    let md = env.md_contents().join("\n");
    assert!(md.contains("— Jane Doe") && md.contains("— Pat Friend"));
}

#[test]
fn unnamed_group_is_titled_with_contact_names() {
    let env = Env::new(Fixture::Modern);
    add_contacts_store(env.home(), None, &people());
    env.writer()
        .execute("UPDATE chat SET display_name = '' WHERE ROWID = 2", [])
        .unwrap();
    env.cycle().unwrap();
    env.insert(Msg::new("G-1", "hi all", 2, 1));
    env.cycle().unwrap();
    let md = env.md_contents().remove(0);
    assert!(
        md.contains("# Conversation: Jane Doe, +15550100002, Pat Friend"),
        "{md}"
    );
}

#[test]
fn contacts_can_be_turned_off() {
    let env = Env::new(Fixture::Modern);
    add_contacts_store(env.home(), None, &people());
    env.write_config("use_contacts = false");
    env.cycle().unwrap();
    env.insert(Msg::new("G-1", "hello", 1, 1));
    env.cycle().unwrap();
    let md = env.md_contents().remove(0);
    assert!(md.contains("— +15550100001"));
    assert!(!md.contains("Jane"));
}

#[test]
fn unreadable_or_unknown_contacts_fall_back_to_numbers() {
    let env = Env::new(Fixture::Modern);
    // a store with an unrecognized layout
    let dir = env.home().join("Library/Application Support/AddressBook");
    fs::create_dir_all(&dir).unwrap();
    rusqlite::Connection::open(dir.join("AddressBook-v22.abcddb"))
        .unwrap()
        .execute_batch("CREATE TABLE something_else (x)")
        .unwrap();
    env.cycle().unwrap();
    env.insert(Msg::new("G-1", "still exported", 1, 1));
    let r = env.cycle().unwrap();
    assert_eq!(r.messages_exported, 1);
    assert!(env.md_contents()[0].contains("— +15550100001"));
    let doctor = run_doctor(&env.paths);
    let c = doctor.iter().find(|c| c.name == "Contacts").unwrap();
    assert_eq!(c.status, Status::Warn);
}

#[test]
fn contacts_store_is_not_modified() {
    let env = Env::new(Fixture::Modern);
    let store = add_contacts_store(env.home(), None, &people());
    let before = fs::read(&store).unwrap();
    env.cycle().unwrap();
    env.insert(Msg::new("G-1", "hello", 1, 1));
    env.cycle().unwrap();
    assert_eq!(fs::read(&store).unwrap(), before);
    let names: Vec<String> = fs::read_dir(store.parent().unwrap())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["AddressBook-v22.abcddb"]);
    let doctor = run_doctor(&env.paths);
    let c = doctor.iter().find(|c| c.name == "Contacts").unwrap();
    assert_eq!(c.status, Status::Ok, "{}", c.detail);
}

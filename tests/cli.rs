//! End-to-end tests of the compiled binary against synthetic fixtures.

mod common;

use common::{Env, Fixture, Msg};
use std::process::{Command, Output};

fn run(env: &Env, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_imessage-sync"))
        .args(args)
        .env("HOME", env.home())
        .env_remove("IMESSAGE_SYNC_DIR")
        .env("IMESSAGE_SYNC_LAUNCHCTL", "/usr/bin/false")
        .output()
        .unwrap()
}

#[test]
fn version_matches_cargo() {
    let env = Env::new(Fixture::Modern);
    let out = run(&env, &["--version"]);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!("imessage-sync {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn logs_and_output_never_contain_message_content() {
    let env = Env::new(Fixture::Modern);
    common::add_contacts_store(env.home(), None, &[("Jane", "Secretname", "+15550100001")]);
    let first = run(&env, &["export-once"]);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(String::from_utf8_lossy(&first.stdout).contains("baseline established"));

    let mut m = Msg::new("G-LOG", "SECRET-BODY-TEXT", 1, 1);
    m.attachments = vec![("IMG_SECRET.HEIC", "image/heic")];
    env.insert(m);
    let mut bad = Msg::new("G-LOG2", "", 2, 3);
    bad.text = None;
    bad.attributed = Some(b"SECRET-BINARY-BLOB".to_vec());
    env.insert(bad);

    let out = run(&env, &["export-once"]); // log_level = debug in the test config
    assert!(out.status.success());
    let status = run(&env, &["status"]);
    let doctor = run(&env, &["doctor"]);
    let mut text = String::new();
    for o in [&first, &out, &status, &doctor] {
        text.push_str(&String::from_utf8_lossy(&o.stdout));
        text.push_str(&String::from_utf8_lossy(&o.stderr));
    }
    assert!(text.contains("export cycle complete"));
    for needle in [
        "SECRET",
        "5550100001",
        "friend@example.com",
        "IMG_SECRET",
        "Secretname",
        "Family",
    ] {
        assert!(
            !text.contains(needle),
            "CLI output leaked {needle}:\n{text}"
        );
    }
    assert!(String::from_utf8_lossy(&status.stdout).contains("Checkpoint:     message ROWID 2"));
}

#[test]
fn second_process_is_refused_while_lock_is_held() {
    let env = Env::new(Fixture::Modern);
    let _held = imessage_sync::lock::acquire(&env.paths.lock_path()).unwrap();
    let out = run(&env, &["export-once"]);
    assert_eq!(out.status.code(), Some(75));
    assert!(String::from_utf8_lossy(&out.stderr).contains("already running"));
    assert!(
        env.state_bytes().is_none(),
        "no state written by the refused process"
    );
}

#[test]
fn run_loop_stops_cleanly_on_sigterm() {
    let env = Env::new(Fixture::Modern);
    let mut child = Command::new(env!("CARGO_BIN_EXE_imessage-sync"))
        .arg("run")
        .env("HOME", env.home())
        .env_remove("IMESSAGE_SYNC_DIR")
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // wait for the first cycle to establish the baseline
    for _ in 0..100 {
        if env.state_bytes().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(env.state_bytes().is_some());
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let status = child.wait().unwrap();
    assert!(status.success(), "clean exit (launchd will not restart)");
}

#[test]
fn invalid_config_is_rejected_with_actionable_error() {
    let env = Env::new(Fixture::Modern);
    std::fs::write(env.paths.config_path(), "output_dir = \"~/CHANGE_ME/x\"\n").unwrap();
    let out = run(&env, &["export-once"]);
    assert_eq!(out.status.code(), Some(78));
    assert!(String::from_utf8_lossy(&out.stderr).contains("output_dir has not been configured"));
    let out = run(&env, &["check-config"]);
    assert_eq!(out.status.code(), Some(78));
}

#[test]
fn run_exits_77_when_messages_access_is_denied() {
    let env = Env::new(Fixture::Modern);
    common::set_mode(&env.db_path, 0o000);
    let out = run(&env, &["run"]);
    common::set_mode(&env.db_path, 0o644);
    assert_eq!(out.status.code(), Some(77));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Full Disk Access"));
}

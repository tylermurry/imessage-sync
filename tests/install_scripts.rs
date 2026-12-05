//! LaunchAgent install/uninstall idempotence (spec §13.19) using a fake
//! `launchctl` that records calls and simulates loaded/unloaded state.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FAKE_LAUNCHCTL: &str = r#"#!/bin/bash
echo "$*" >> "$FAKE_LAUNCHCTL_LOG"
case "$1" in
  print)     [[ -f "$FAKE_LAUNCHCTL_STATE" ]] ;;
  bootstrap) if [[ -f "$FAKE_LAUNCHCTL_STATE" ]]; then echo "Bootstrap failed: 5: Input/output error" >&2; exit 5; fi
             [[ -f "$3" ]] || exit 2; touch "$FAKE_LAUNCHCTL_STATE" ;;
  bootout)   [[ -f "$FAKE_LAUNCHCTL_STATE" ]] || exit 3; rm -f "$FAKE_LAUNCHCTL_STATE" ;;
  kickstart) [[ -f "$FAKE_LAUNCHCTL_STATE" ]] ;;
  *) exit 64 ;;
esac
"#;

struct Setup {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    extracted: PathBuf,
    fake: PathBuf,
    log: PathBuf,
    state: PathBuf,
}

fn copy(src: &Path, dst: &Path, mode: u32) {
    fs::copy(src, dst).unwrap();
    fs::set_permissions(dst, fs::Permissions::from_mode(mode)).unwrap();
}

fn setup() -> Setup {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    // simulate the extracted ZIP somewhere else (e.g. ~/Downloads)
    let extracted = tmp.path().join("Downloads/.imessage-sync");
    populate_download(&extracted, &tmp.path().join("Out"));
    let fake = tmp.path().join("fake-launchctl");
    fs::write(&fake, FAKE_LAUNCHCTL).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    Setup {
        log: tmp.path().join("launchctl.log"),
        state: tmp.path().join("loaded"),
        _tmp: tmp,
        home,
        extracted,
        fake,
    }
}

/// Simulate unzipping a release download.
fn populate_download(extracted: &Path, out: &Path) {
    fs::create_dir_all(extracted).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    copy(
        Path::new(env!("CARGO_BIN_EXE_imessage-sync")),
        &extracted.join("imessage-sync"),
        0o755,
    );
    for f in ["install.sh", "uninstall.sh"] {
        copy(&root.join("packaging").join(f), &extracted.join(f), 0o755);
    }
    copy(
        &root.join("packaging/launchd.plist.template"),
        &extracted.join("launchd.plist.template"),
        0o644,
    );
    copy(&root.join("README.md"), &extracted.join("README.md"), 0o644);
    copy(&root.join("LICENSE"), &extracted.join("LICENSE"), 0o644);
    fs::write(
        extracted.join("config.toml"),
        format!("output_dir = \"{}\"\n", out.display()),
    )
    .unwrap();
}

fn run_script(s: &Setup, script: &Path, args: &[&str]) -> Output {
    let out = Command::new("/bin/bash")
        .arg(script)
        .args(args)
        .env("HOME", &s.home)
        .env_remove("IMESSAGE_SYNC_DIR")
        .env("IMESSAGE_SYNC_LAUNCHCTL", &s.fake)
        .env("FAKE_LAUNCHCTL_LOG", &s.log)
        .env("FAKE_LAUNCHCTL_STATE", &s.state)
        .output()
        .unwrap();
    out
}

fn log(s: &Setup) -> String {
    fs::read_to_string(&s.log).unwrap_or_default()
}

#[test]
fn install_is_idempotent_and_uninstall_keeps_data() {
    let s = setup();
    let app = s.home.join(".imessage-sync");
    let plist = s
        .home
        .join("Library/LaunchAgents/com.local.imessage-sync.plist");

    // first install from the extracted folder copies files and starts the agent
    let out = run_script(&s, &s.extracted.join("install.sh"), &[]);
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(app.join("imessage-sync").is_file());
    assert!(!s.extracted.exists(), "unzipped download is cleaned up");
    assert!(s.state.exists(), "agent loaded");
    let text = fs::read_to_string(&plist).unwrap();
    let home_real = fs::canonicalize(&s.home).unwrap();
    assert!(text.contains(&format!(
        "<string>{}/.imessage-sync/imessage-sync</string>",
        home_real.display()
    )));
    assert!(text.contains("<key>SuccessfulExit</key>"));
    assert!(!text.contains("__"));
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&app), 0o700);
    assert_eq!(mode(&app.join("config.toml")), 0o600);
    assert_eq!(mode(&app.join("imessage-sync")), 0o755);
    assert!(
        !app.join("state.json").exists(),
        "installer never creates state"
    );
    let uid = unsafe { libc::getuid() };
    assert!(log(&s).contains(&format!(
        "bootstrap gui/{uid} {}/Library/LaunchAgents/com.local.imessage-sync.plist",
        home_real.display()
    )));
    assert!(log(&s).contains(&format!("kickstart -k gui/{uid}/com.local.imessage-sync")));

    // user edits config and the app creates state; reinstall/upgrade keeps both
    fs::write(
        app.join("config.toml"),
        format!(
            "output_dir = \"{}\"\npoll_interval_seconds = 30\n",
            s.home.join("Out2").display()
        ),
    )
    .unwrap();
    fs::write(
        app.join("state.json"),
        "{\"schema_version\":1,\"last_scanned_rowid\":7}",
    )
    .unwrap();
    fs::write(&s.log, "").unwrap();
    populate_download(&s.extracted, &s.home.join("ignored"));
    let out = run_script(&s, &s.extracted.join("install.sh"), &["install"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        log(&s).contains("bootout"),
        "already-loaded agent is booted out first"
    );
    assert!(fs::read_to_string(app.join("config.toml"))
        .unwrap()
        .contains("poll_interval_seconds = 30"));
    assert!(fs::read_to_string(app.join("state.json"))
        .unwrap()
        .contains("\"last_scanned_rowid\":7"));
    assert!(s.state.exists());

    // install from the installed copy (the README path) also works
    let out = run_script(&s, &app.join("install.sh"), &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // status
    let out = run_script(&s, &app.join("install.sh"), &["status"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("Agent:         loaded"));

    // uninstall twice: stops agent, removes plist, keeps data
    for _ in 0..2 {
        let out = run_script(&s, &app.join("uninstall.sh"), &[]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!plist.exists());
        assert!(!s.state.exists());
        for f in ["imessage-sync", "config.toml", "state.json", "install.sh"] {
            assert!(app.join(f).exists(), "{f} kept");
        }
    }
}

#[test]
fn install_refuses_placeholder_config() {
    let s = setup();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("config.example.toml"),
        s.extracted.join("config.toml"),
    )
    .unwrap();
    let out = run_script(&s, &s.extracted.join("install.sh"), &[]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("config.toml is not ready"));
    assert!(!s
        .home
        .join("Library/LaunchAgents/com.local.imessage-sync.plist")
        .exists());
    assert!(!s.state.exists());
}

//! `flynnos-copy check`: a missing, old or failed copy is a non-zero exit;
//! and the unit file fails, rather than skips, when a file is missing.

use flynnos_copy::check::{age, keep_last_good};
use flynnos_copy::state::{LAST_GOOD_FILE, LastRun};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn state(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fcopy-age-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("flynnos.toml"),
        format!("[copy]\nstate_dir = \"{}\"\n", d.display()),
    )
    .unwrap();
    d
}

fn record(dir: &Path, file: &str, status: &str, hours_ago: u64) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let at = now - hours_ago * 3600;
    std::fs::write(
        dir.join(file),
        format!(
            r#"{{"format":"copy-last/1","status":"{status}","mode":"write","marker":"m:1","counts":{{}},"error":null,"at":{at}}}"#
        ),
    )
    .unwrap();
}

fn check(dir: &Path) -> (Option<i32>, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_flynnos-copy"))
        .args(["check", "--config"])
        .arg(dir.join("flynnos.toml"))
        .output()
        .unwrap();
    (o.status.code(), String::from_utf8(o.stdout).unwrap())
}

#[test]
fn a_missing_stale_or_failed_copy_is_a_failure() {
    let d = state("all");
    let (code, out) = check(&d);
    assert_eq!(code, Some(1));
    assert!(out.contains("no_good_copy"), "{out}");

    // an upgraded machine has only last.json
    record(&d, "last.json", "ok", 1);
    assert_eq!(check(&d).0, Some(0));

    record(&d, "last.json", "ok", 48);
    record(&d, "last-good.json", "ok", 48);
    let (code, out) = check(&d);
    assert_eq!(code, Some(1));
    assert!(out.contains("good_copy_stale"), "{out}");

    record(&d, "last-good.json", "ok", 2);
    record(&d, "last.json", "failed", 1);
    let (code, out) = check(&d);
    assert_eq!(code, Some(1));
    assert!(out.contains("last_run_failed"), "{out}");
    assert!(!out.contains("good_copy_stale"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

fn run(status: &str, mode: &str, at: u64) -> LastRun {
    LastRun {
        status: status.into(),
        mode: mode.into(),
        marker: "m:1".into(),
        counts: Default::default(),
        error: None,
        at,
    }
}

#[test]
fn a_good_copy_from_the_future_is_a_problem() {
    let d = state("future");
    let now = 1_000_000;
    keep_last_good(&d, &run("ok", "write", now + 3600), 0).unwrap();
    assert!(age(&d, now, 36).ok());
    keep_last_good(&d, &run("ok", "write", now + 3601), 0).unwrap();
    assert_eq!(age(&d, now, 36).problems, ["good_copy_in_future"]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn only_a_successful_write_run_moves_the_last_good_record() {
    let d = state("keep");
    let good = || LastRun::load(&d.join(LAST_GOOD_FILE)).unwrap();
    keep_last_good(&d, &run("failed", "write", 100), 1).unwrap();
    keep_last_good(&d, &run("ok", "verify", 100), 0).unwrap();
    assert_eq!(good(), None);
    keep_last_good(&d, &run("ok", "write", 200), 0).unwrap();
    keep_last_good(&d, &run("failed", "write", 300), 1).unwrap();
    keep_last_good(&d, &run("hand_edit", "write", 300), 4).unwrap();
    keep_last_good(&d, &run("ok", "verify", 300), 0).unwrap();
    assert_eq!(good().map(|r| r.at), Some(200));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_unit_is_never_skipped_in_silence() {
    let unit = include_str!("../../../scripts/flynnos-copy.service");
    assert!(!unit.lines().any(|l| l.starts_with("Condition")), "{unit}");
}

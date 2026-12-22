//! `flynnos-copy check`: a missing, old or failed copy is a non-zero exit;
//! and the unit file fails, rather than skips, when a file is missing.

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

#[test]
fn the_unit_is_never_skipped_in_silence() {
    let unit = include_str!("../../../scripts/flynnos-copy.service");
    assert!(!unit.lines().any(|l| l.starts_with("Condition")), "{unit}");
}

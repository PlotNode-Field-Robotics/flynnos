//! FT-1393: facts that stand (Mac updates waiting, units already failed)
//! are told once, again when they change or after a day, also across a
//! restart. A lost or damaged memory means telling, never silence.
//! Synthetic data only.

use std::path::{Path, PathBuf};
use std::time::Duration;

use kora_core::Event;
use tentacle::collectors::mac_system::{MacSystem, SuPrefs, Update};
use tentacle::collectors::systemd::{Tracker, UnitState, parse_show};

const T0: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("tentacle-rm-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

// ---------- systemd units ----------

fn unit(active: &str, since: &str) -> UnitState {
    UnitState {
        id: "pg-web.service".into(),
        active: active.into(),
        result: if active == "failed" {
            "exit-code".into()
        } else {
            "success".into()
        },
        restarts: 0,
        since: since.into(),
    }
}

/// A Tentacle that has just started, with this memory.
fn start(memory: &Path) -> Tracker {
    Tracker::new().with_memory(memory.to_path_buf())
}

fn poll(t: &mut Tracker, now: i64, u: UnitState) -> Vec<String> {
    let mut out = Vec::new();
    t.update("DV-0", now, &[u], 3, 600_000, &mut out);
    out.into_iter().map(|e| e.message).collect()
}

const FAILED: &str = "Failed with result 'exit-code'.";

#[test]
fn a_unit_already_failed_is_not_told_again_after_a_restart_until_a_day_passed() {
    let m = tmp("again").join("systemd.failed");
    assert_eq!(poll(&mut start(&m), T0, unit("failed", "a")), [FAILED]);
    let mut t = start(&m);
    assert!(poll(&mut t, T0 + HOUR, unit("failed", "a")).is_empty());
    assert!(poll(&mut t, T0 + 2 * HOUR, unit("failed", "a")).is_empty());
    assert!(poll(&mut start(&m), T0 + 23 * HOUR, unit("failed", "a")).is_empty());
    // a day after it was told: again, by a running or a new Tentacle
    assert_eq!(poll(&mut t, T0 + 24 * HOUR, unit("failed", "a")), [FAILED]);
    assert!(poll(&mut start(&m), T0 + 25 * HOUR, unit("failed", "a")).is_empty());
    assert_eq!(
        poll(&mut start(&m), T0 + 48 * HOUR, unit("failed", "a")),
        [FAILED]
    );
}

#[test]
fn a_new_failure_is_told_at_once() {
    let m = tmp("new").join("systemd.failed");
    let mut t = start(&m);
    assert!(poll(&mut t, T0, unit("active", "a")).is_empty());
    assert_eq!(poll(&mut t, T0 + MIN, unit("failed", "b")), [FAILED]);
    // recovered and failed again while watched, even with the same stamp
    poll(&mut t, T0 + 2 * MIN, unit("active", "c"));
    assert_eq!(poll(&mut t, T0 + 3 * MIN, unit("failed", "b")), [FAILED]);
    // failed again between two polls
    assert_eq!(poll(&mut t, T0 + 4 * MIN, unit("failed", "d")), [FAILED]);
    // recovered and failed again while no Tentacle ran
    assert_eq!(
        poll(&mut start(&m), T0 + 5 * MIN, unit("failed", "e")),
        [FAILED]
    );
    // recovered while none ran, then fails under the new one
    let mut t = start(&m);
    poll(&mut t, T0 + 6 * MIN, unit("active", "f"));
    assert_eq!(poll(&mut t, T0 + 7 * MIN, unit("failed", "e")), [FAILED]);
}

#[test]
fn a_quieted_unit_still_says_when_it_recovers() {
    let m = tmp("recover").join("systemd.failed");
    poll(&mut start(&m), T0, unit("failed", "a"));
    let mut t = start(&m);
    assert!(poll(&mut t, T0 + MIN, unit("failed", "a")).is_empty());
    assert_eq!(
        poll(&mut t, T0 + 2 * MIN, unit("active", "b")),
        ["unit left the failed state"]
    );
}

#[test]
fn a_lost_or_damaged_unit_memory_means_telling() {
    let d = tmp("damaged");
    let m = d.join("systemd.failed");
    poll(&mut start(&m), T0, unit("failed", "a"));
    for text in ["", "not json", "{\"pg-web.service\":3}"] {
        std::fs::write(&m, text).unwrap();
        assert_eq!(
            poll(&mut start(&m), T0 + MIN, unit("failed", "a")),
            [FAILED],
            "{text:?}"
        );
    }
    std::fs::remove_file(&m).unwrap();
    assert_eq!(
        poll(&mut start(&m), T0 + MIN, unit("failed", "a")),
        [FAILED]
    );
    // a time from a clock since set back says nothing
    assert_eq!(
        poll(&mut start(&m), T0 - 48 * HOUR, unit("failed", "a")),
        [FAILED]
    );
}

#[test]
fn the_state_change_stamps_are_read() {
    let u = parse_show(
        "Id=pg-web.service\nActiveState=failed\n\
         StateChangeTimestamp=Fri 2027-01-15 08:00:00 UTC\n\
         StateChangeTimestampMonotonic=123456\n",
    );
    assert_eq!(u[0].since, "Fri 2027-01-15 08:00:00 UTC;123456;");
}

// ---------- Mac updates ----------

fn mac(memory: &Path) -> MacSystem {
    MacSystem::new(
        Duration::from_secs(300),
        vec![],
        3,
        Duration::from_secs(600),
    )
    .with_memory(memory.to_path_buf())
}

fn waiting(out: Vec<Event>) -> usize {
    out.iter()
        .filter(|e| e.field("state") == Some("waiting"))
        .count()
}

fn prefs(m: &mut MacSystem, now: i64, n: u64) -> usize {
    let p = SuPrefs {
        available: Some(n),
        ..SuPrefs::default()
    };
    let mut out = Vec::new();
    m.prefs_events("DV-0", now, &p, &mut out);
    waiting(out)
}

fn list(m: &mut MacSystem, now: i64, labels: &[&str]) -> usize {
    let l: Vec<Update> = labels
        .iter()
        .map(|l| Update {
            label: (*l).to_string(),
            restart: false,
            recommended: true,
        })
        .collect();
    let mut out = Vec::new();
    m.list_events("DV-0", now, &l, &mut out);
    waiting(out)
}

#[test]
fn waiting_mac_updates_are_told_once_across_restarts() {
    let f = tmp("mac").join("mac_system.waiting");
    let mut m = mac(&f);
    assert_eq!(prefs(&mut m, T0, 2), 1);
    assert_eq!(list(&mut m, T0 + HOUR, &["a-1", "b-2"]), 1);
    // a restart: the same count and the same list say nothing
    let mut m = mac(&f);
    assert_eq!(prefs(&mut m, T0 + 2 * HOUR, 2), 0);
    assert_eq!(list(&mut m, T0 + 3 * HOUR, &["b-2", "a-1"]), 0);
    // a change is told at once
    assert_eq!(list(&mut m, T0 + 4 * HOUR, &["a-1", "c-3"]), 1);
    assert_eq!(prefs(&mut mac(&f), T0 + 5 * HOUR, 3), 1);
    // and after a day, again
    assert_eq!(prefs(&mut mac(&f), T0 + 28 * HOUR, 3), 0);
    assert_eq!(prefs(&mut mac(&f), T0 + 29 * HOUR, 3), 1);
    assert_eq!(list(&mut mac(&f), T0 + 30 * HOUR, &["a-1", "c-3"]), 1);
    // nothing waiting forgets: the next one is news
    let mut m = mac(&f);
    assert_eq!(prefs(&mut m, T0 + 31 * HOUR, 0), 0);
    assert_eq!(prefs(&mut mac(&f), T0 + 32 * HOUR, 3), 1);
}

#[test]
fn a_lost_or_damaged_mac_memory_means_telling() {
    let d = tmp("macdamaged");
    let f = d.join("mac_system.waiting");
    assert_eq!(prefs(&mut mac(&f), T0, 1), 1);
    for text in ["", "not json", "{\"count\":\"x\"}"] {
        std::fs::write(&f, text).unwrap();
        assert_eq!(prefs(&mut mac(&f), T0 + MIN, 1), 1, "{text:?}");
    }
    std::fs::remove_file(&f).unwrap();
    assert_eq!(prefs(&mut mac(&f), T0 + MIN, 1), 1);
    // a time from a clock since set back says nothing
    assert_eq!(prefs(&mut mac(&f), T0 - 48 * HOUR, 1), 1);
}

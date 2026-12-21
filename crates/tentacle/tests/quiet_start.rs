//! FT-1385: a Tentacle that has just started says nothing about what is not
//! there and nothing it already told a short while ago.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kora_core::Event;
use tentacle::collectors::packages::{self, Manager, Pending};
use tentacle::collectors::{Collector, Poll, Polled, Sink, States, not_present};
use tentacle::util::run_cmd;

struct Failing(String);

impl Poll for Failing {
    fn name(&self) -> &'static str {
        "smart"
    }
    fn interval(&self) -> Duration {
        Duration::from_millis(20)
    }
    fn poll(&mut self, _: &str, _: i64, _: &mut Vec<Event>) -> Result<(), String> {
        Err(self.0.clone())
    }
}

/// Run a polled collector for a moment; what its state says afterwards.
fn state_after(err: String) -> (bool, Option<String>) {
    let (tx, _rx) = mpsc::sync_channel(16);
    let stop = Arc::new(AtomicBool::new(false));
    let states: States = Arc::new(Mutex::new(BTreeMap::new()));
    let mut sink = Sink::new(
        "smart",
        "DV-0",
        600,
        tx,
        Arc::clone(&stop),
        Arc::clone(&states),
        Arc::new(AtomicU64::new(0)),
    );
    let s2 = Arc::clone(&stop);
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        s2.store(true, Ordering::Relaxed);
    });
    Polled(Failing(err)).run(&mut sink).unwrap();
    t.join().unwrap();
    let m = states.lock().unwrap();
    let st = m.get("smart").expect("a state");
    (st.ok, st.error.clone())
}

#[test]
fn a_program_that_is_not_installed_is_not_a_stalled_collector() {
    // The real error text of a missing program.
    let e = run_cmd(
        &["pg-no-such-program-installed".into()],
        Duration::from_secs(2),
    )
    .expect_err("cannot start");
    assert!(not_present(&e), "{e}");
    let (ok, why) = state_after(e);
    assert!(ok, "idle is fine, not stalled");
    assert!(why.unwrap().starts_with("not present"));
    // Any other failure still stalls the collector.
    for e in [
        "smartctl: exited with 2",
        "smartctl: cannot start: permission denied",
    ] {
        assert!(!not_present(e), "{e}");
        let (ok, why) = state_after(e.to_string());
        assert!(!ok, "{e}");
        assert_eq!(why.as_deref(), Some(e));
    }
}

fn pending() -> Pending {
    Pending {
        updates: 235,
        security: 228,
        kept_back: 3,
        ..Pending::default()
    }
}

#[test]
fn standing_facts_are_told_apart_from_new_trouble() {
    let evs = packages::events("DV-0", 1_000, Manager::Apt, &pending(), true, true);
    let standing: Vec<&str> = evs
        .iter()
        .filter(|e| packages::is_standing(e))
        .map(|e| e.message.as_str())
        .collect();
    assert_eq!(
        standing,
        [
            "235 updates pending",
            "228 security updates pending",
            "3 packages have been kept back",
            "*** System restart required ***"
        ]
    );
    // What stays: the sample and an interrupted dpkg, which is trouble.
    let rest: Vec<&str> = evs
        .iter()
        .filter(|e| !packages::is_standing(e))
        .map(|e| e.message.as_str())
        .collect();
    assert_eq!(rest.len(), 2, "{rest:?}");
    assert!(rest.iter().any(|m| m.starts_with("dpkg was interrupted")));
}

#[test]
fn a_restart_does_not_repeat_what_was_told_but_a_change_or_a_day_does() {
    let key = packages::facts_key(&pending(), true);
    let t = 1_800_000_000_000;
    // Told an hour ago, same facts: quiet.
    assert!(packages::already_told(Some((&key, t - 3_600_000)), &key, t));
    // Told 25 hours ago: told again.
    assert!(!packages::already_told(
        Some((&key, t - 25 * 3_600_000)),
        &key,
        t
    ));
    // One more update, or the reboot done, or never told: told.
    let mut p = pending();
    p.updates += 1;
    assert!(!packages::already_told(
        Some((&key, t - 1_000)),
        &packages::facts_key(&p, true),
        t
    ));
    assert!(!packages::already_told(
        Some((&key, t - 1_000)),
        &packages::facts_key(&pending(), false),
        t
    ));
    assert!(!packages::already_told(None, &key, t));
    // A clock that went back does not keep it quiet for ever.
    assert!(!packages::already_told(Some((&key, t + 1_000)), &key, t));
}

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

/// Fails after `ok_polls` good ones.
struct WorksThenFails {
    ok_polls: u32,
    err: String,
}

impl Poll for WorksThenFails {
    fn name(&self) -> &'static str {
        "smart"
    }
    fn interval(&self) -> Duration {
        Duration::from_millis(20)
    }
    fn poll(&mut self, _: &str, _: i64, _: &mut Vec<Event>) -> Result<(), String> {
        if self.ok_polls > 0 {
            self.ok_polls -= 1;
            return Ok(());
        }
        Err(self.err.clone())
    }
}

/// Asks for a stop in the middle of its last poll, so a test counts polls
/// and never waits for a time to pass.
struct StopAfter<P: Poll> {
    poll: P,
    polls_left: u32,
    stop: Arc<AtomicBool>,
}

impl<P: Poll> Poll for StopAfter<P> {
    fn name(&self) -> &'static str {
        self.poll.name()
    }
    fn interval(&self) -> Duration {
        self.poll.interval()
    }
    fn poll(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        self.polls_left = self.polls_left.saturating_sub(1);
        if self.polls_left == 0 {
            self.stop.store(true, Ordering::Relaxed);
        }
        self.poll.poll(device, now_ms, out)
    }
}

/// Run a polled collector once; what its state says afterwards.
fn state_after(err: String) -> (bool, Option<String>) {
    state_after_polls(Failing(err), 1)
}

/// What the state says after exactly `polls` polls.
fn state_after_polls<P: Poll + 'static>(poll: P, polls: u32) -> (bool, Option<String>) {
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
    Polled(StopAfter {
        poll,
        polls_left: polls,
        stop,
    })
    .run(&mut sink)
    .unwrap();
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

#[test]
fn a_collector_that_worked_and_lost_its_program_is_stalled() {
    let e = run_cmd(
        &["pg-no-such-program-installed".into()],
        Duration::from_secs(2),
    )
    .expect_err("cannot start");
    // two good polls, then three that cannot start the program
    let (ok, why) = state_after_polls(
        WorksThenFails {
            ok_polls: 2,
            err: e.clone(),
        },
        5,
    );
    assert!(!ok, "it was there and is gone: that is a stall");
    assert_eq!(why.as_deref(), Some(e.as_str()));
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

#[test]
fn the_same_count_of_other_packages_is_news() {
    let apt = |a: &str, b: &str| {
        packages::parse_apt(&format!(
            "Inst {a} [1.0] (1.1 Debian-Security:12/stable-security [amd64])\nInst {b} [2.0] (2.1 Debian:12/stable [amd64])\n"
        ))
    };
    let one = apt("pg-libfoo", "pg-libbar");
    assert_eq!(one.updates, 2);
    assert_eq!(one.names, ["pg-libfoo", "pg-libbar"]);
    let same_other_order = apt("pg-libbar", "pg-libfoo");
    assert_eq!(
        packages::facts_key(&one, false),
        packages::facts_key(&same_other_order, false),
        "the same packages in another order are the same facts"
    );
    let other = apt("pg-libfoo", "pg-libbaz");
    assert_eq!(other.updates, one.updates);
    let t = 1_800_000_000_000;
    assert!(!packages::already_told(
        Some((&packages::facts_key(&one, false), t - 1_000)),
        &packages::facts_key(&other, false),
        t
    ));
    // dnf and pacman name their packages too.
    assert_eq!(
        packages::dnf_check_names("pg-kernel.x86_64 6.1 updates\npg-glibc.x86_64 2.4 updates\n"),
        ["pg-kernel.x86_64", "pg-glibc.x86_64"]
    );
    assert_eq!(
        packages::pacman_names("pg-linux 6.1-1 -> 6.1-2\n"),
        ["pg-linux"]
    );
}

/// A real fault in the first minutes after a start is still planned: only the
/// standing package facts and the not-installed collectors are quiet.
#[test]
fn a_unit_failing_right_after_a_start_still_plans() {
    use kora_core::{Severity, Source};
    use tentacle::pipeline::{Out, Pipeline, Settings};
    let mut p = Pipeline::new(Settings::new("DV-0"), 0).expect("pipeline");
    let e = Event::new(
        "DV-0",
        Source::Systemd,
        1_000,
        Severity::Warning,
        "Failed with result 'exit-code'.",
    )
    .with_unit("pg-web.service");
    let out = p.process(e, 1_500);
    let planned: Vec<String> = out
        .iter()
        .filter_map(|o| match o {
            Out::WouldHave(w) => Some(w.playbook.clone()),
            Out::Event(_) => None,
        })
        .collect();
    assert!(planned.contains(&"unit_failed".to_string()), "{planned:?}");
}

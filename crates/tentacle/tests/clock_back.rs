//! FT-1722: a clock that was ahead and is then set back. Nothing waits for
//! as long as it was wrong: each timer runs again within its normal
//! interval. Synthetic data only.

use std::time::Duration;

use kora_core::{Event, Severity, Source};
use tentacle::collectors::mac_system::{Checks, LaunchJob, MacSystem};
use tentacle::collectors::systemd::{Tracker, UnitState};
use tentacle::pipeline::{Out, Pipeline, Settings};

const T0: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const AHEAD: i64 = T0 + 48 * HOUR;

fn line(t: i64, msg: &str) -> Event {
    Event::new("DV-0", Source::Journal, t, Severity::Error, msg)
}

fn said(out: &[Out], msg: &str) -> Vec<u64> {
    out.iter()
        .filter_map(|o| match o {
            Out::Event(e) if e.message == msg => Some(u64::from(e.count)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_line_is_not_taken_for_a_repeat_of_one_from_the_wrong_clock() {
    let mut p = Pipeline::new(Settings::new("DV-0"), T0).unwrap();
    let msg = "the pump reported a fault";
    assert_eq!(said(&p.process(line(AHEAD, msg), AHEAD), msg).len(), 1);
    assert_eq!(said(&p.process(line(T0, msg), T0), msg).len(), 1);
}

#[test]
fn an_open_window_is_closed_once_the_clock_is_back() {
    let mut p = Pipeline::new(Settings::new("DV-0"), T0).unwrap();
    let msg = "the pump reported a fault";
    p.process(line(AHEAD, msg), AHEAD);
    p.process(line(AHEAD, msg), AHEAD);
    assert_eq!(said(&p.tick(T0), msg).len(), 1, "the summary");
}

#[test]
fn the_new_line_warm_up_is_counted_from_the_corrected_time() {
    let mut s = Settings::new("DV-0");
    s.warmup_ms = HOUR;
    let mut p = Pipeline::new(s, AHEAD).unwrap();
    p.tick(T0);
    let t = T0 + HOUR;
    let out = p.process(line(t, "a line never seen before"), t);
    assert!(
        out.iter()
            .any(|o| matches!(o, Out::WouldHave(w) if w.playbook == "new_template")),
        "{out:?}"
    );
}

#[test]
fn the_mac_checks_are_due_again() {
    let mut m = MacSystem::new(
        Duration::from_secs(300),
        vec![],
        3,
        Duration::from_secs(600),
    );
    m.take_due(AHEAD);
    let all = m.take_due(T0);
    assert_eq!(
        all,
        Checks {
            prefs: true,
            posture: true,
            disk: true,
            list: true,
        }
    );
    assert!(!m.take_due(T0 + MIN).prefs, "then on its interval");
    assert!(m.take_due(T0 + HOUR).prefs);
}

#[test]
fn a_launchd_crash_loop_is_said_again() {
    let mut m = MacSystem::new(
        Duration::from_secs(300),
        vec![],
        3,
        Duration::from_secs(600),
    );
    let mut loops = |from: i64| {
        let mut out = Vec::new();
        for (i, runs) in [10, 11, 12, 13].into_iter().enumerate() {
            let job = LaunchJob {
                runs: Some(runs),
                last_exit: Some(1),
                ..LaunchJob::default()
            };
            m.launchd_events(
                "DV-0",
                from + MIN * i as i64,
                "org.example.job",
                Some(&job),
                &mut out,
            );
        }
        out.len()
    };
    assert_eq!(loops(AHEAD), 1);
    assert_eq!(loops(T0), 1);
}

#[test]
fn a_unit_restart_loop_is_counted_from_the_corrected_time() {
    let mut t = Tracker::new();
    let mut poll = |now: i64, restarts: u64| {
        let u = UnitState {
            id: "pg-web.service".into(),
            active: "activating".into(),
            restarts,
            ..UnitState::default()
        };
        let mut out = Vec::new();
        t.update("DV-0", now, &[u], 3, 600_000, &mut out);
        out.len()
    };
    poll(AHEAD, 0);
    poll(T0, 10);
    // the readings from the wrong clock are gone, so these count alone
    assert_eq!(poll(T0 + MIN, 11), 0);
    assert_eq!(poll(T0 + 2 * MIN, 13), 1);
}

//! FT-1356 on the device: the update marker and the timer files are read
//! into event fields, and the planner then stays quiet only for the
//! update's own noise. Synthetic data only.

use std::path::PathBuf;

use kora_core::planner::{FIELD_TIMER_JOB, FIELD_UPDATE_STARTED_MS};
use kora_core::{Event, Severity, Source};
use tentacle::pipeline::{Out, Pipeline, Settings};
use tentacle::update_quiet::{TimerJobs, is_timer_job, timer_jobs, update_started_ms};

const START_S: i64 = 1_797_000_000;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("tentacle-uq-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn plans(o: &[Out]) -> Vec<String> {
    o.iter()
        .filter_map(|x| match x {
            Out::WouldHave(w) => Some(w.playbook.clone()),
            Out::Event(_) => None,
        })
        .collect()
}

fn events(o: &[Out]) -> Vec<&Event> {
    o.iter()
        .filter_map(|x| match x {
            Out::Event(e) => Some(e),
            Out::WouldHave(_) => None,
        })
        .collect()
}

fn pipe(marker: Option<PathBuf>, unit_dirs: Vec<PathBuf>) -> Pipeline {
    let mut s = Settings::new("DV-0");
    s.update_marker = marker;
    s.unit_dirs = unit_dirs;
    Pipeline::new(s, 0).unwrap()
}

fn failed(unit: &str, result: &str, t_ms: i64) -> Event {
    Event::new(
        "DV-0",
        Source::Systemd,
        t_ms,
        Severity::Error,
        format!("{unit}: Failed with result '{result}'."),
    )
    .with_unit(unit)
}

fn stalled(t_ms: i64) -> Event {
    Event::new(
        "DV-0",
        Source::App,
        t_ms,
        Severity::Error,
        "collector systemd stalled: systemctl: timed out after 20s",
    )
    .with_field("collector", "systemd")
}

#[test]
fn the_marker_is_plain_seconds_or_nothing() {
    let d = tmp("marker");
    let m = d.join("tentacle-update");
    assert_eq!(update_started_ms(&m), None, "no file");
    std::fs::write(&m, format!("{START_S}\n")).unwrap();
    assert_eq!(update_started_ms(&m), Some(START_S * 1000));
    for junk in ["", "soon", "-5", "12x", "99999999999999999999", "1.5"] {
        std::fs::write(&m, junk).unwrap();
        assert_eq!(update_started_ms(&m), None, "{junk:?}");
    }
}

#[test]
fn a_timer_names_the_service_it_starts() {
    let d = tmp("timers");
    std::fs::write(d.join("backup.timer"), "[Timer]\nOnCalendar=daily\n").unwrap();
    std::fs::write(
        d.join("sync.timer"),
        "[Timer]\nOnCalendar=hourly\nUnit=sync-worker.service\n",
    )
    .unwrap();
    std::fs::write(d.join("daemon.service"), "[Service]\nExecStart=/bin/x\n").unwrap();
    let jobs = timer_jobs(&[d, PathBuf::from("/nonexistent-dir-for-test")]);
    assert!(jobs.contains("backup.service"));
    assert!(jobs.contains("sync-worker.service"));
    assert!(!jobs.contains("daemon.service"));
    assert!(!jobs.contains("sync.service"));
}

#[test]
fn an_update_makes_the_stall_and_the_stop_timeout_quiet_and_only_those() {
    let d = tmp("pipe");
    let m = d.join("tentacle-update");
    std::fs::write(&m, START_S.to_string()).unwrap();
    let now = START_S * 1000 + 120_000; // two minutes in
    let mut p = pipe(Some(m), Vec::new());

    let out = p.process(stalled(now), now);
    assert!(
        !plans(&out).contains(&"collector_stalled".to_string()),
        "{:?}",
        plans(&out)
    );
    // The event itself is still recorded, and says why it was quiet.
    let ev = events(&out);
    assert!(ev.iter().any(|e| {
        e.message.contains("stalled")
            && e.field(FIELD_UPDATE_STARTED_MS) == Some((START_S * 1000).to_string().as_str())
    }));

    // systemd says the stop timed out, then the unit "fails with timeout"
    let stop_line = Event::new(
        "DV-0",
        Source::Systemd,
        now,
        Severity::Warning,
        "tentacle.service: State 'stop-sigterm' timed out. Killing.",
    )
    .with_unit("tentacle.service");
    p.process(stop_line, now);
    let now = now + 1000;
    let out = p.process(failed("tentacle.service", "timeout", now), now);
    assert!(
        !plans(&out).contains(&"unit_failed".to_string()),
        "{:?}",
        plans(&out)
    );

    // The new Tentacle failing with its own error is still planned.
    // (a minute later: the same line inside the dedup window is one event)
    let now = now + 60_000;
    let out = p.process(failed("tentacle.service", "exit-code", now), now);
    assert!(
        plans(&out).contains(&"unit_failed".to_string()),
        "{:?}",
        plans(&out)
    );
    // So is another service.
    let now = now + 60_000;
    let out = p.process(failed("jellyfin.service", "timeout", now), now);
    assert!(
        plans(&out).contains(&"unit_failed".to_string()),
        "{:?}",
        plans(&out)
    );
}

#[test]
fn the_quiet_ends_by_itself_and_is_off_without_a_marker() {
    let d = tmp("ends");
    let m = d.join("tentacle-update");
    std::fs::write(&m, START_S.to_string()).unwrap();
    // 11 minutes after the start the same stall is planned again.
    let late = START_S * 1000 + 11 * 60_000;
    let mut p = pipe(Some(m.clone()), Vec::new());
    let out = p.process(stalled(late), late);
    assert!(
        plans(&out).contains(&"collector_stalled".to_string()),
        "{:?}",
        plans(&out)
    );
    // A marker that is not there: nothing is quiet.
    let now = START_S * 1000 + 120_000;
    let mut p = pipe(Some(d.join("missing")), Vec::new());
    let out = p.process(stalled(now), now);
    assert!(plans(&out).contains(&"collector_stalled".to_string()));
    // No marker configured at all.
    let mut p = pipe(None, Vec::new());
    let out = p.process(failed("tentacle.service", "timeout", now), now);
    assert!(plans(&out).contains(&"unit_failed".to_string()));
}

#[test]
fn a_log_line_cannot_forge_the_marker_or_the_timer_flag() {
    let d = tmp("forge");
    let mut p = pipe(Some(d.join("missing")), vec![d]);
    let now = START_S * 1000;
    let e = stalled(now).with_field(FIELD_UPDATE_STARTED_MS, now.to_string());
    let out = p.process(e, now);
    assert!(plans(&out).contains(&"collector_stalled".to_string()));
    assert!(
        events(&out)
            .iter()
            .all(|e| e.field(FIELD_UPDATE_STARTED_MS).is_none())
    );
    let e = failed("daemon.service", "exit-code", now).with_field(FIELD_TIMER_JOB, "yes");
    let out = p.process(e, now);
    assert!(
        events(&out)
            .iter()
            .all(|e| e.field(FIELD_TIMER_JOB).is_none())
    );
}

#[test]
fn a_timer_job_that_failed_on_its_own_error_is_restarted_once_on_the_device() {
    let d = tmp("job");
    std::fs::write(d.join("nightly.timer"), "[Timer]\nOnCalendar=daily\n").unwrap();
    let mut p = pipe(None, vec![d]);
    let step = 11 * 60_000;
    let mut restarts = 0;
    let mut escalated = 0;
    for i in 0..4 {
        let t = START_S * 1000 + i * step;
        let out = p.process(failed("nightly.service", "exit-code", t), t);
        for o in &out {
            if let Out::WouldHave(w) = o
                && w.playbook == "unit_failed"
            {
                if w.actions.iter().any(|a| a.verb == "restart_unit") {
                    restarts += 1;
                }
                if w.escalated {
                    escalated += 1;
                }
            }
        }
    }
    assert_eq!(restarts, 1);
    assert_eq!(escalated, 1);
}

#[test]
fn a_timeout_with_no_stop_line_before_it_is_not_quiet() {
    // A new Tentacle that never starts times out on start: no stop line.
    let d = tmp("startto");
    let m = d.join("tentacle-update");
    std::fs::write(&m, START_S.to_string()).unwrap();
    let now = START_S * 1000 + 120_000;
    let mut p = pipe(Some(m), Vec::new());
    let out = p.process(failed("tentacle.service", "timeout", now), now);
    assert!(
        plans(&out).contains(&"unit_failed".to_string()),
        "{:?}",
        plans(&out)
    );
    // A stop line from long ago does not mark a later failure either.
    let d = tmp("oldstop");
    let m = d.join("tentacle-update");
    std::fs::write(&m, START_S.to_string()).unwrap();
    let mut p = pipe(Some(m), Vec::new());
    let stop_line = Event::new(
        "DV-0",
        Source::Systemd,
        now,
        Severity::Warning,
        "tentacle.service: State 'stop-sigterm' timed out. Killing.",
    )
    .with_unit("tentacle.service");
    p.process(stop_line, now);
    let later = now + 5 * 60_000;
    let out = p.process(failed("tentacle.service", "timeout", later), later);
    assert!(
        plans(&out).contains(&"unit_failed".to_string()),
        "{:?}",
        plans(&out)
    );
}

#[test]
fn a_log_line_cannot_set_the_stop_timeout_mark() {
    let d = tmp("forgestop");
    let m = d.join("tentacle-update");
    std::fs::write(&m, START_S.to_string()).unwrap();
    let now = START_S * 1000 + 120_000;
    let mut p = pipe(Some(m), Vec::new());
    let e = failed("tentacle.service", "timeout", now).with_field("stop_timeout", "yes");
    let out = p.process(e, now);
    assert!(
        plans(&out).contains(&"unit_failed".to_string()),
        "{:?}",
        plans(&out)
    );
}

#[test]
fn the_marker_read_is_capped() {
    let d = tmp("bigmarker");
    let m = d.join("tentacle-update");
    // only the first 64 bytes are read: a number far into a big file is not seen
    let mut text = vec![b' '; 10_000];
    text.extend(START_S.to_string().into_bytes());
    std::fs::write(&m, text).unwrap();
    assert_eq!(update_started_ms(&m), None);
}

#[test]
fn only_timer_files_count_and_templates_are_found() {
    let d = tmp("tpl");
    // many non-timer files must not use up the limit
    for i in 0..2500 {
        std::fs::write(d.join(format!("x{i}.service")), "").unwrap();
    }
    std::fs::write(d.join("tpl@.timer"), "[Timer]\nOnCalendar=daily\n").unwrap();
    std::fs::write(d.join("inst@one.timer"), "[Timer]\nOnCalendar=daily\n").unwrap();
    let jobs = timer_jobs(&[d]);
    assert!(
        is_timer_job(&jobs, "tpl@abc.service"),
        "an instance of the template"
    );
    assert!(is_timer_job(&jobs, "inst@one.service"));
    assert!(!is_timer_job(&jobs, "inst@two.service"));
    assert!(!is_timer_job(&jobs, "other@abc.service"));
    assert!(!is_timer_job(&jobs, "tpl.service"));
}

#[test]
fn the_timer_list_is_read_once_a_minute_not_per_event() {
    let d = tmp("cache");
    std::fs::write(d.join("a.timer"), "[Timer]\n").unwrap();
    let cached = TimerJobs::new(vec![d.clone()], std::time::Duration::from_secs(60));
    assert!(cached.is_job("a.service"));
    std::fs::write(d.join("b.timer"), "[Timer]\n").unwrap();
    assert!(
        !cached.is_job("b.service"),
        "still the list from a moment ago"
    );
    let fresh = TimerJobs::new(vec![d], std::time::Duration::ZERO);
    assert!(fresh.is_job("b.service"), "a zero time to live reads again");
}

#[test]
fn the_installer_writes_the_marker_before_it_restarts_the_service() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("dist/install.sh");
    let text = std::fs::read_to_string(path).unwrap();
    let marker = text
        .find("/run/tentacle-update")
        .expect("install.sh writes the marker");
    let restart = text
        .find("systemctl try-restart tentacle.service")
        .expect("install.sh restarts the service");
    assert!(marker < restart, "the marker must exist before the restart");
    assert!(
        text.contains("date +%s"),
        "seconds, as the Tentacle reads it"
    );
}

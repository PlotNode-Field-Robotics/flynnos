//! Fewer false and repeated suggestions, from the device (FT-1559, FT-1564,
//! FT-1565, FT-1566, FT-1579). Synthetic data only.

use std::collections::BTreeMap;

use kora_core::wire::CollectorState;
use kora_core::{Event, Severity, Source};
use tentacle::collectors::docker::{RECREATE_WAIT_MS, StopFilter, parse_event};
use tentacle::collectors::{CollectorChange, CollectorWatch, RECOVERED_AFTER_MS, STALL_AFTER_MS};
use tentacle::conditions::Conditions;
use tentacle::pipeline::{Out, Pipeline, Settings};
use tentacle::probe::{Facts, ProbeCfg, Prober};

const T0: i64 = 1_800_000_000_000;
const SEC: i64 = 1000;
const MIN: i64 = 60 * SEC;
const HOUR: i64 = 60 * MIN;

// ---------- FT-1559: the memory floor ----------

#[test]
fn a_memory_reminder_with_other_numbers_is_the_same_thing() {
    let mut c = Conditions::default();
    let mut said = Vec::new();
    for i in 0..5 {
        c.memory_used("DV-0", T0 + i * MIN, 93.0, &mut said);
    }
    c.memory_used("DV-0", T0 + 25 * HOUR, 97.0, &mut said);
    assert_eq!(said.len(), 2);
    assert_ne!(said[0].event.message, said[1].event.message);
    assert_eq!(said[0].event.fingerprint, said[1].event.fingerprint);
}

// ---------- FT-1564 ----------

/// Look once a second from `from` to `to`, with one collector ok or not.
fn watch(w: &mut CollectorWatch, ok: bool, from: i64, to: i64) -> Vec<CollectorChange> {
    let states = BTreeMap::from([(
        "apps".to_string(),
        CollectorState {
            ok,
            last_event_ms: None,
            error: (!ok).then(|| "no answer".to_string()),
        },
    )]);
    (0..)
        .map(|i| from + i * SEC)
        .take_while(|t| *t < to)
        .flat_map(|t| w.look(&states, T0 + t))
        .collect()
}

#[test]
fn one_failed_read_is_never_reported() {
    let mut w = CollectorWatch::default();
    assert!(watch(&mut w, true, 0, MIN).is_empty());
    assert!(watch(&mut w, false, MIN, 3 * MIN).is_empty());
    assert!(watch(&mut w, true, 3 * MIN, 30 * MIN).is_empty());
}

#[test]
fn a_collector_that_stays_broken_is_reported_once_and_then_runs_again() {
    let mut w = CollectorWatch::default();
    let said = watch(&mut w, false, 0, STALL_AFTER_MS + HOUR);
    assert_eq!(
        said,
        vec![CollectorChange::Stalled {
            name: "apps".into(),
            why: "no answer".into()
        }]
    );
    let t = STALL_AFTER_MS + HOUR;
    assert_eq!(
        watch(&mut w, true, t, t + RECOVERED_AFTER_MS + MIN),
        vec![CollectorChange::Running {
            name: "apps".into()
        }]
    );
}

#[test]
fn a_collector_that_starts_and_fails_over_and_over_is_still_reported() {
    let mut w = CollectorWatch::default();
    let mut said = Vec::new();
    for i in 0..10 {
        let t = i * 2 * MIN;
        said.extend(watch(&mut w, true, t, t + 10 * SEC));
        said.extend(watch(&mut w, false, t + 10 * SEC, t + 2 * MIN));
    }
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(matches!(said[0], CollectorChange::Stalled { .. }));
}

// ---------- FT-1565 ----------

fn docker(action: &str, exit: Option<&str>, signal: Option<&str>) -> Event {
    let mut attrs = serde_json::json!({"name": "web"});
    if let Some(c) = exit {
        attrs["exitCode"] = c.into();
    }
    if let Some(s) = signal {
        attrs["signal"] = s.into();
    }
    let line = serde_json::json!({
        "Type": "container", "Action": action, "Actor": {"Attributes": attrs},
        "time": T0 / 1000,
    });
    parse_event("DV-0", line.to_string().as_bytes()).unwrap()
}

fn die_of(out: &[Event]) -> &Event {
    out.iter()
        .find(|e| e.fields.get("action").map(String::as_str) == Some("die"))
        .expect("a die event")
}

#[test]
fn a_143_after_a_stop_is_marked_and_one_from_nowhere_is_not() {
    let mut f = StopFilter::default();
    f.push(docker("kill", None, Some("15")), T0);
    let out = f.push(docker("die", Some("143"), None), T0 + SEC);
    assert_eq!(
        die_of(&out)
            .fields
            .get("requested_stop")
            .map(String::as_str),
        Some("yes")
    );
    let out = f.push(docker("die", Some("143"), None), T0 + HOUR);
    assert!(!die_of(&out).fields.contains_key("requested_stop"));
    // a reload signal is not a stop
    f.push(docker("kill", None, Some("1")), T0 + 2 * HOUR);
    let out = f.push(docker("die", Some("143"), None), T0 + 2 * HOUR + SEC);
    assert!(!die_of(&out).fields.contains_key("requested_stop"));
}

#[test]
fn a_recreate_marks_the_die_and_a_stop_that_stays_down_does_not() {
    let mut f = StopFilter::default();
    f.push(docker("kill", None, Some("9")), T0);
    assert!(f.push(docker("die", Some("137"), None), T0).is_empty());
    let out = f.push(docker("start", None, None), T0 + 5 * SEC);
    assert_eq!(
        die_of(&out).fields.get("recreated").map(String::as_str),
        Some("yes")
    );
    f.push(docker("kill", None, Some("9")), T0 + HOUR);
    assert!(
        f.push(docker("die", Some("137"), None), T0 + HOUR)
            .is_empty()
    );
    assert!(f.due(T0 + HOUR + SEC).is_empty());
    let out = f.due(T0 + HOUR + RECREATE_WAIT_MS);
    assert!(!die_of(&out).fields.contains_key("recreated"));
}

#[test]
fn a_crash_with_a_restart_policy_is_sent_at_once_unmarked() {
    let mut f = StopFilter::default();
    let out = f.push(docker("die", Some("1"), None), T0);
    assert!(!die_of(&out).fields.contains_key("recreated"));
}

#[cfg(unix)]
#[test]
fn a_die_held_when_the_tentacle_stops_is_handed_over() {
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;
    use tentacle::collectors::docker::Docker;
    use tentacle::collectors::{Collector, Sink, States};

    let dir = std::env::temp_dir().join(format!("tfa-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("d.sock");
    let server = UnixListener::bind(&path).unwrap();
    let (tx, rx) = mpsc::sync_channel(16);
    let stop = Arc::new(AtomicBool::new(false));
    let mut sink = Sink::new(
        "docker",
        "DV-0",
        100,
        tx,
        Arc::clone(&stop),
        States::new(Mutex::default()),
        Arc::new(AtomicU64::new(0)),
    );
    let mut docker = Docker::new(path.to_string_lossy().into_owned());
    let take = docker.on_stop().expect("docker holds events");
    let t = std::thread::spawn(move || docker.run(&mut sink));
    let (mut s, _) = server.accept().unwrap();
    let line = |action: &str, attrs: serde_json::Value| {
        serde_json::json!({
            "Type": "container", "Action": action,
            "Actor": {"Attributes": attrs}, "time": T0 / 1000,
        })
        .to_string()
    };
    let kill = line("kill", serde_json::json!({"name": "web", "signal": "9"}));
    let die = line("die", serde_json::json!({"name": "web", "exitCode": "137"}));
    s.write_all(format!("HTTP/1.1 200 OK\r\n\r\n{kill}\n").as_bytes())
        .unwrap();
    let first = rx.recv_timeout(Duration::from_secs(10)).expect("the kill");
    assert_eq!(first.event.fields["action"], "kill");
    // Docker has sent the die, and the collector may not have read it yet
    s.write_all(format!("{die}\n").as_bytes()).unwrap();
    stop.store(true, Ordering::Relaxed);
    // taken at once, as the agent does: it waits for the last read
    let held = take();
    assert_eq!(die_of(&held).fields["exit_code"], "137");
    t.join().unwrap().unwrap();
    assert!(rx.try_recv().is_err(), "not sent from a stopping collector");
    assert!(take().is_empty(), "handed over once");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The collector is held right after the reply head (it waits for the state
/// lock), with the die beyond its first read: it can only get it by reading
/// what is left after it has seen the stop. (Linux: the socket takes it all.)
#[cfg(target_os = "linux")]
#[test]
fn a_die_still_in_the_socket_at_the_stop_is_read() {
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use tentacle::collectors::docker::Docker;
    use tentacle::collectors::{Collector, Sink, States};

    let dir = std::env::temp_dir().join(format!("tfl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("d.sock");
    let server = UnixListener::bind(&path).unwrap();
    let (tx, rx) = mpsc::sync_channel(16);
    let stop = Arc::new(AtomicBool::new(false));
    let states = States::new(Mutex::default());
    let mut sink = Sink::new(
        "docker",
        "DV-0",
        100,
        tx,
        Arc::clone(&stop),
        Arc::clone(&states),
        Arc::new(AtomicU64::new(0)),
    );
    let mut docker = Docker::new(path.to_string_lossy().into_owned());
    let take = docker.on_stop().expect("docker holds events");
    let held_up = states.lock().unwrap();
    let t = std::thread::spawn(move || docker.run(&mut sink));
    let (mut s, _) = server.accept().unwrap();
    let line = |action: &str, attrs: serde_json::Value| {
        serde_json::json!({
            "Type": "container", "Action": action,
            "Actor": {"Attributes": attrs}, "time": T0 / 1000,
        })
        .to_string()
    };
    let kill = line("kill", serde_json::json!({"name": "web", "signal": "9"}));
    let die = line("die", serde_json::json!({"name": "web", "exitCode": "137"}));
    // one read of the collector's is 16 KiB: the die lies past it
    let filler = " ".repeat(20 * 1024);
    s.write_all(format!("HTTP/1.1 200 OK\r\n\r\n{kill}\n{filler}\n{die}\n").as_bytes())
        .unwrap();
    // time for it to read the head and stop at the lock
    std::thread::sleep(std::time::Duration::from_secs(1));
    stop.store(true, Ordering::Relaxed);
    drop(held_up);
    t.join().unwrap().unwrap();
    assert_eq!(
        rx.try_recv().expect("the kill").event.fields["action"],
        "kill"
    );
    assert_eq!(die_of(&take()).fields["exit_code"], "137");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- FT-1566 ----------

#[cfg(unix)]
#[test]
fn fifty_restarts_unchanged_for_ten_minutes_is_not_a_loop() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("tentacle-fa-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ctl = dir.join("systemctl");
    std::fs::write(&ctl, "#!/bin/sh\necho 50\n").unwrap();
    std::fs::set_permissions(&ctl, std::fs::Permissions::from_mode(0o755)).unwrap();
    let facts = Facts::default();
    for i in 0..20 {
        facts.note_restarts("old.service", T0 + i * 30 * SEC, 50);
    }
    let cfg = ProbeCfg {
        systemctl: ctl.to_string_lossy().into_owned(),
        docker_socket: dir.join("docker.sock"),
        root: dir.clone(),
        proc_root: dir.join("proc"),
        sys_root: dir.join("sys"),
    };
    let p = Prober::new(cfg, facts);
    assert_eq!(
        p.answer("unit_restarts_above:old.service:3", T0 + 10 * MIN),
        Some(false)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn restarts_are_counted_over_ten_minutes_with_at_least_and_resets() {
    let f = Facts::default();
    let asked = |n, at| f.restarted_at_least("a.service", n, at);
    assert_eq!(asked(3, T0), None, "no history");
    f.note_restarts("a.service", T0, 50);
    f.note_restarts("a.service", T0 + MIN, 52);
    assert_eq!(asked(3, T0 + MIN), None, "too short to say no");
    assert_eq!(asked(2, T0 + MIN), Some(true), "at least, not above");
    // reset-failed: the counter starts again from zero
    f.note_restarts("a.service", T0 + 2 * MIN, 1);
    assert_eq!(asked(3, T0 + 2 * MIN), Some(true));
    // ten quiet minutes later the old climb is gone
    for i in 0..=20 {
        f.note_restarts("a.service", T0 + 20 * MIN + i * 30 * SEC, 1);
    }
    assert_eq!(asked(1, T0 + 30 * MIN), Some(false));
}

// ---------- FT-1579 ----------

fn memory_trends(os: Option<&str>) -> usize {
    let mut s = Settings::new("DV-0");
    s.warmup_ms = 0;
    s.os = os.map(str::to_string);
    let mut p = Pipeline::new(s, T0).unwrap();
    let mut found = 0;
    // 25 hours, rising from 80 % to 89 %
    for n in 0..=150 {
        let t = T0 + n * 10 * MIN;
        let e = Event::new("DV-0", Source::Metrics, t, Severity::Info, "metrics sample")
            .with_field("sample", "metrics")
            .with_field("mem_used_pct", format!("{:.2}", 80.0 + 0.06 * n as f64));
        found += p
            .process(e, t)
            .iter()
            .filter(|o| {
                matches!(o, Out::Event(e)
                    if e.fields.get("detector").map(String::as_str) == Some("trend"))
            })
            .count();
    }
    found
}

#[test]
fn a_mac_gets_no_memory_trend_and_linux_still_does() {
    assert_eq!(memory_trends(Some("macos")), 0);
    assert!(memory_trends(None) > 0);
}

/// FT-1722: a clock set back neither holds a die for hours nor takes a
/// later one for a stop that was asked for.
#[test]
fn a_clock_set_back_does_not_hold_a_die() {
    let ahead = T0 + 48 * HOUR;
    let mut f = StopFilter::default();
    f.push(docker("kill", None, Some("9")), ahead);
    assert!(f.push(docker("die", Some("137"), None), ahead).is_empty());
    assert!(!die_of(&f.due(T0)).fields.contains_key("recreated"));
    f.push(docker("kill", None, Some("15")), ahead);
    let out = f.push(docker("die", Some("143"), None), T0);
    assert!(!die_of(&out).fields.contains_key("requested_stop"));
}

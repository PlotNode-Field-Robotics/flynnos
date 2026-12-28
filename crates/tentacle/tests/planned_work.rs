//! FT-1367 on the device: planned work. The marker only root may write
//! (here: only the test's own user) is believed; anything else is not. A
//! log line cannot carry it. It quiets what the work explains and nothing
//! else, and a unit still failed when the work ends is said again.
//! Synthetic data only; every path is a temporary directory.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use kora_core::planned::{FIELD_AFTER_WINDOW, FIELD_PLANNED, Window};
use kora_core::{Event, Severity, Source};
use tentacle::pipeline::{Out, Pipeline, Settings};
use tentacle::planned_marker::{Owner, read, read_any};
use tentacle::probe::{Facts, ProbeCfg, Prober};

const T0: i64 = 1_797_000_000_000;
const MIN: i64 = 60_000;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("tentacle-pw-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
    d
}

fn me(dir: &Path) -> u32 {
    std::fs::metadata(dir).unwrap().uid()
}

fn window(what: &str, units: &[&str], start: i64, end: i64) -> Window {
    Window {
        who: "install".into(),
        what: what.into(),
        device: String::new(),
        units: units.iter().map(|u| (*u).to_string()).collect(),
        start_ms: start,
        end_ms: end,
    }
}

fn write_marker(dir: &Path, text: &str, mode: u32) -> PathBuf {
    let p = dir.join("tentacle-planned");
    std::fs::write(&p, text).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
    p
}

// ---------- the marker file ----------

#[test]
fn a_good_marker_is_read_while_in_force_only() {
    let d = tmp("good");
    let w = window("update", &["tentacle.service"], T0, T0 + 10 * MIN);
    let p = write_marker(&d, &w.to_text(), 0o644);
    let got = read(&p, Owner::Uid(me(&d)), T0 + MIN).expect("a window");
    assert_eq!(got.what, "update");
    assert_eq!(got.units, vec!["tentacle.service".to_string()]);
    assert!(
        read(&p, Owner::Uid(me(&d)), T0 + 10 * MIN).is_none(),
        "ended"
    );
    assert!(
        read(&p, Owner::Uid(me(&d)), T0 - 10 * MIN).is_none(),
        "not started"
    );
}

#[test]
fn a_marker_that_not_only_root_could_have_written_is_not_believed() {
    let d = tmp("untrusted");
    let w = window("update", &[], T0, T0 + 10 * MIN);
    let now = T0 + MIN;
    let mine = Owner::Uid(me(&d));
    // someone else owns it (here: a user that is not the owner)
    let p = write_marker(&d, &w.to_text(), 0o644);
    assert!(read(&p, Owner::Uid(me(&d) + 1), now).is_none());
    // group or others can write it
    for mode in [0o664, 0o666, 0o622, 0o646] {
        let p = write_marker(&d, &w.to_text(), mode);
        assert!(read(&p, mine, now).is_none(), "{mode:o}");
    }
    // a link is not a file
    let real = d.join("real");
    std::fs::write(&real, w.to_text()).unwrap();
    let link = d.join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(read(&link, mine, now).is_none());
    // a link to a perfectly good file is still refused (opened with
    // O_NOFOLLOW), and so is one swapped in for the marker
    let good = write_marker(&d, &w.to_text(), 0o644);
    assert!(read(&good, mine, now).is_some());
    let moved = d.join("moved");
    std::fs::rename(&good, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &good).unwrap();
    assert!(read(&good, mine, now).is_none());
    assert!(read_any(&good, mine).is_none());
    // a folder that is a link to a good folder is no folder
    let real_dir = tmp("realdir");
    write_marker(&real_dir, &w.to_text(), 0o644);
    let dir_link = d.join("dirlink");
    std::os::unix::fs::symlink(&real_dir, &dir_link).unwrap();
    assert!(read(&dir_link.join("tentacle-planned"), mine, now).is_none());
    // a pipe where the marker should be does not hold the reader
    let fifo = d.join("fifo");
    let c = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0);
    assert!(read(&fifo, mine, now).is_none());
    // a folder anyone can write to
    let open = tmp("open");
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
    let p = write_marker(&open, &w.to_text(), 0o644);
    assert!(read(&p, Owner::Uid(me(&open)), now).is_none());
    // no file
    assert!(read(&d.join("nope"), mine, now).is_none());
}

#[test]
fn a_marker_that_is_odd_is_no_marker() {
    let d = tmp("odd");
    let now = T0 + MIN;
    let mine = Owner::Uid(me(&d));
    let good = window("update", &[], T0, T0 + 10 * MIN).to_text();
    for (name, text) in [
        ("empty", String::new()),
        ("not a marker", "hello\n".to_string()),
        ("old plain seconds", format!("{}\n", T0 / 1000)),
        ("unknown kind", good.replace("what=update", "what=party")),
        ("repeated key", format!("{good}what=update\n")),
        ("unknown key", format!("{good}extra=1\n")),
        (
            "no end",
            good.lines()
                .filter(|l| !l.starts_with("end="))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        (
            "an end that never comes",
            good.replace(
                &format!("end={}", (T0 + 10 * MIN) / 1000),
                &format!("end={}", (T0 + 24 * 60 * MIN) / 1000),
            ),
        ),
        ("too long", format!("{good}{}", "x".repeat(6000))),
    ] {
        let p = write_marker(&d, &text, 0o644);
        assert!(read(&p, mine, now).is_none(), "{name}");
    }
}

// ---------- the pipeline ----------

fn fake_systemctl(dir: &Path) -> String {
    let p = dir.join("systemctl");
    let script = "#!/bin/sh\n\
        for a in \"$@\"; do last=\"$a\"; done\n\
        case \"$last\" in\n\
          failed.service) echo failed;;\n\
          hang.service) sleep 30;;\n\
          *) echo inactive;;\n\
        esac\n";
    std::fs::write(&p, script).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p.to_string_lossy().into_owned()
}

fn pipe(d: &Path, marker: Option<&Path>) -> Pipeline {
    let mut s = Settings::new("DV-0");
    s.prober = Some(Prober::new(
        ProbeCfg {
            systemctl: fake_systemctl(d),
            docker_socket: d.join("docker.sock"),
            root: d.to_path_buf(),
            proc_root: d.join("proc"),
            sys_root: d.join("sys"),
        },
        Facts::default(),
    ));
    s.planned_marker = marker.map(Path::to_path_buf);
    s.planned_owner = Owner::Uid(me(d));
    Pipeline::new(s, 0).unwrap()
}

fn stall(t: i64) -> Event {
    Event::new(
        "DV-0",
        Source::App,
        t,
        Severity::Error,
        "collector systemd stalled: systemctl: timed out after 20s",
    )
    .with_field("collector", "systemd")
}

fn plan_of(o: &[Out], pb: &str) -> bool {
    o.iter()
        .any(|x| matches!(x, Out::WouldHave(w) if w.playbook == pb))
}

fn events(o: &[Out]) -> Vec<&Event> {
    o.iter()
        .filter_map(|x| match x {
            Out::Event(e) => Some(e),
            Out::WouldHave(_) => None,
        })
        .collect()
}

#[test]
fn the_stall_a_planned_update_makes_is_quiet_then_not() {
    let d = tmp("stall");
    let w = window("update", &["tentacle.service"], T0, T0 + 10 * MIN);
    let m = write_marker(&d, &w.to_text(), 0o644);
    let mut p = pipe(&d, Some(&m));
    let o = p.process(stall(T0 + 2 * MIN), T0 + 2 * MIN);
    assert!(!plan_of(&o, "collector_stalled"), "quiet inside the window");
    let e = events(&o)[0].clone();
    assert!(e.field(FIELD_PLANNED).is_some(), "stamped for Kora too");
    // the same stall after the window: planned
    let mut p = pipe(&d, Some(&m));
    let o = p.process(stall(T0 + 11 * MIN), T0 + 11 * MIN);
    assert!(plan_of(&o, "collector_stalled"));
}

#[test]
fn a_log_line_cannot_make_planned_work() {
    let d = tmp("forge");
    // no marker at all: a line that carries the field is not believed
    let w = window("update", &[], T0, T0 + 10 * MIN);
    let mut p = pipe(&d, None);
    let o = p.process(stall(T0).with_field(FIELD_PLANNED, w.to_field()), T0 + MIN);
    assert!(plan_of(&o, "collector_stalled"));
    assert!(events(&o)[0].field(FIELD_PLANNED).is_none());
    // and nobody can claim it was a second look
    let o = p.process(
        stall(T0 + 2 * MIN).with_field(FIELD_AFTER_WINDOW, "yes"),
        T0 + 2 * MIN,
    );
    assert!(events(&o)[0].field(FIELD_AFTER_WINDOW).is_none());
}

#[test]
fn a_marker_that_not_only_root_wrote_quiets_nothing_in_the_pipeline() {
    let d = tmp("untrusted-pipe");
    let w = window("update", &[], T0, T0 + 10 * MIN);
    let m = write_marker(&d, &w.to_text(), 0o666);
    let mut p = pipe(&d, Some(&m));
    let o = p.process(stall(T0 + MIN), T0 + MIN);
    assert!(plan_of(&o, "collector_stalled"));
}

fn timeout_lines(unit: &str, t: i64) -> Vec<Event> {
    vec![
        Event::new(
            "DV-0",
            Source::Systemd,
            t,
            Severity::Warning,
            format!("{unit}: State 'stop-sigterm' timed out. Killing."),
        )
        .with_unit(unit),
        Event::new(
            "DV-0",
            Source::Systemd,
            t + 1000,
            Severity::Error,
            format!("{unit}: Failed with result 'timeout'."),
        )
        .with_unit(unit),
    ]
}

fn feed(p: &mut Pipeline, lines: Vec<Event>, now: i64) -> Vec<Out> {
    let mut all = Vec::new();
    for e in lines {
        all.extend(p.process(e, now));
    }
    all
}

#[test]
fn a_real_fault_in_the_window_is_still_planned() {
    let d = tmp("real");
    let w = window("device_job", &["failed.service"], T0, T0 + 10 * MIN);
    let m = write_marker(&d, &w.to_text(), 0o644);
    let mut p = pipe(&d, Some(&m));
    let now = T0 + 2 * MIN;
    // a crash of the unit the work names: not a stop timeout, so not noise
    let crash = Event::new(
        "DV-0",
        Source::Systemd,
        now,
        Severity::Error,
        "failed.service: Failed with result 'signal'.",
    )
    .with_unit("failed.service");
    assert!(plan_of(&p.process(crash, now), "unit_failed"));
    // a stop timeout of a unit the work does not name
    let o = feed(&mut p, timeout_lines("other.service", now), now);
    assert!(plan_of(&o, "unit_failed"));
}

#[test]
fn a_unit_still_failed_when_the_work_ends_is_said_again() {
    let d = tmp("still");
    let end = T0 + 10 * MIN;
    let w = window("device_job", &["failed.service", "fine.service"], T0, end);
    let m = write_marker(&d, &w.to_text(), 0o644);
    let mut p = pipe(&d, Some(&m));
    let now = T0 + 2 * MIN;
    let mut o = feed(&mut p, timeout_lines("failed.service", now), now);
    o.extend(feed(&mut p, timeout_lines("fine.service", now), now));
    assert!(!plan_of(&o, "unit_failed"), "quiet while the work goes on");
    // nothing before the end
    let early = p.tick(end - MIN);
    assert!(events(&early).is_empty());
    // at the end: the unit that is still failed is reported, the other is not
    let late = p.tick(end + 1);
    let again: Vec<&Event> = events(&late);
    assert_eq!(again.len(), 1, "{again:?}");
    assert_eq!(again[0].unit.as_deref(), Some("failed.service"));
    assert_eq!(again[0].field(FIELD_AFTER_WINDOW), Some("yes"));
    assert!(again[0].field(FIELD_PLANNED).is_none());
    assert!(
        plan_of(&late, "unit_failed"),
        "and planned, with its checks"
    );
    // and only once
    assert!(events(&p.tick(end + MIN)).is_empty());
}

/// The same pipeline after a restart: a new one, given the saved state as
/// the Tentacle reads it back from its state file.
fn restarted(old: &Pipeline, d: &Path, marker: &Path) -> Pipeline {
    let json = serde_json::to_vec(&old.state().unwrap()).unwrap();
    let mut p = pipe(d, Some(marker));
    let problems = p.restore(serde_json::from_slice(&json).unwrap());
    assert!(problems.is_empty(), "{problems:?}");
    p
}

#[test]
fn what_planned_work_kept_quiet_is_still_looked_at_after_a_restart() {
    // the update restarts the Tentacle itself, so the list must survive
    let d = tmp("restart");
    let end = T0 + 10 * MIN;
    let w = window("update", &["failed.service"], T0, end);
    let m = write_marker(&d, &w.to_text(), 0o644);
    let mut p = pipe(&d, Some(&m));
    let now = T0 + 2 * MIN;
    let o = feed(&mut p, timeout_lines("failed.service", now), now);
    assert!(!plan_of(&o, "unit_failed"));
    let mut p = restarted(&p, &d, &m);
    assert!(events(&p.tick(end - MIN)).is_empty());
    let late = p.tick(end + 1);
    let again = events(&late);
    assert_eq!(again.len(), 1, "{again:?}");
    assert_eq!(again[0].unit.as_deref(), Some("failed.service"));
    assert!(plan_of(&late, "unit_failed"));
    // and once only, even across another restart
    let mut p = restarted(&p, &d, &m);
    assert!(events(&p.tick(end + MIN)).is_empty());
}

#[test]
fn a_stall_the_work_made_is_said_again_if_it_is_still_stalled_at_the_end() {
    let d = tmp("stall-end");
    let end = T0 + 10 * MIN;
    let w = window("update", &["tentacle.service"], T0, end);
    let m = write_marker(&d, &w.to_text(), 0o644);
    let mut p = pipe(&d, Some(&m));
    let o = p.process(stall(T0 + 2 * MIN), T0 + 2 * MIN);
    assert!(!plan_of(&o, "collector_stalled"));
    // across a restart too
    let mut p = restarted(&p, &d, &m);
    assert!(events(&p.tick(end - MIN)).is_empty());
    let late = p.tick(end + 1);
    let again = events(&late);
    assert_eq!(again.len(), 1, "{again:?}");
    assert_eq!(again[0].field("collector"), Some("systemd"));
    assert_eq!(again[0].field(FIELD_AFTER_WINDOW), Some("yes"));
    assert!(plan_of(&late, "collector_stalled"), "and planned");
    assert!(events(&p.tick(end + MIN)).is_empty(), "once");
}

#[test]
fn a_stall_that_cleared_by_itself_is_not_said_again() {
    let d = tmp("stall-gone");
    let end = T0 + 10 * MIN;
    let w = window("update", &["tentacle.service"], T0, end);
    let m = write_marker(&d, &w.to_text(), 0o644);
    let mut p = pipe(&d, Some(&m));
    p.process(stall(T0 + 2 * MIN), T0 + 2 * MIN);
    let back = Event::new(
        "DV-0",
        Source::App,
        T0 + 5 * MIN,
        Severity::Notice,
        "collector systemd running again",
    )
    .with_field("collector", "systemd");
    p.process(back, T0 + 5 * MIN);
    assert!(events(&p.tick(end + 1)).is_empty());
    // a log line that only says so does not clear it
    let mut p = pipe(&d, Some(&m));
    p.process(stall(T0 + 2 * MIN), T0 + 2 * MIN);
    let fake = Event::new(
        "DV-0",
        Source::Journal,
        T0 + 5 * MIN,
        Severity::Notice,
        "collector systemd running again",
    )
    .with_field("collector", "systemd");
    p.process(fake, T0 + 5 * MIN);
    assert_eq!(events(&p.tick(end + 1)).len(), 1);
}

#[test]
fn a_unit_that_cannot_be_checked_at_the_end_is_reported_not_dropped() {
    let d = tmp("nocheck");
    let end = T0 + 10 * MIN;
    let w = window("update", &["failed.service"], T0, end);
    let m = write_marker(&d, &w.to_text(), 0o644);
    let mut p = pipe(&d, Some(&m));
    let now = T0 + 2 * MIN;
    feed(&mut p, timeout_lines("failed.service", now), now);
    // the Tentacle restarts and systemctl is missing by the end (as on a
    // broken box): a fresh prober with nothing cached
    let json = serde_json::to_vec(&p.state().unwrap()).unwrap();
    let mut st = Settings::new("DV-0");
    st.prober = Some(Prober::new(
        ProbeCfg {
            systemctl: d.join("no-such-systemctl").to_string_lossy().into_owned(),
            docker_socket: d.join("docker.sock"),
            root: d.to_path_buf(),
            proc_root: d.join("proc"),
            sys_root: d.join("sys"),
        },
        Facts::default(),
    ));
    st.planned_marker = Some(m.clone());
    st.planned_owner = Owner::Uid(me(&d));
    let mut p = Pipeline::new(st, 0).unwrap();
    assert!(p.restore(serde_json::from_slice(&json).unwrap()).is_empty());
    let late = p.tick(end + 1);
    let again = events(&late);
    assert_eq!(again.len(), 1, "{again:?}");
    assert!(
        again[0]
            .message
            .contains("could not check when the planned work ended"),
        "{}",
        again[0].message
    );
    assert_eq!(again[0].field(FIELD_AFTER_WINDOW), Some("yes"));
    // a unit that answers fine is still dropped
    let d = tmp("fine");
    let w = window("update", &["fine.service"], T0, end);
    let m = write_marker(&d, &w.to_text(), 0o644);
    let mut p = pipe(&d, Some(&m));
    feed(&mut p, timeout_lines("fine.service", now), now);
    assert!(events(&p.tick(end + 1)).is_empty());
}

#[test]
fn a_hung_systemctl_at_the_end_is_reported_too() {
    let d = tmp("hung");
    let end = T0 + 10 * MIN;
    let w = window("update", &["hang.service"], T0, end);
    let m = write_marker(&d, &w.to_text(), 0o644);
    let mut p = pipe(&d, Some(&m));
    let now = T0 + 2 * MIN;
    feed(&mut p, timeout_lines("hang.service", now), now);
    let t = std::time::Instant::now();
    let late = p.tick(end + 1);
    assert!(t.elapsed() < std::time::Duration::from_secs(15));
    let again = events(&late);
    assert_eq!(again.len(), 1, "{again:?}");
    assert!(again[0].message.contains("could not check"));
}

/// FT-1722: a window kept by a clock that was 48 hours ahead.
#[test]
fn a_window_from_a_wrong_clock_does_not_hold_a_failure_after_it_is_set_back() {
    let d = tmp("clockback");
    let ahead = T0 + 48 * 60 * MIN;
    let w = window("device_job", &["failed.service"], ahead, ahead + 10 * MIN);
    let m = write_marker(&d, &w.to_text(), 0o644);
    let mut p = pipe(&d, Some(&m));
    let now = ahead + 2 * MIN;
    feed(&mut p, timeout_lines("failed.service", now), now);
    let late = p.tick(T0);
    let again = events(&late);
    assert!(
        again
            .iter()
            .any(|e| e.field(FIELD_AFTER_WINDOW) == Some("yes")),
        "{again:?}"
    );
}

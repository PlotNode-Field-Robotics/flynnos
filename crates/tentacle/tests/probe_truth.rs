//! The device probe tells the truth (FT-1361, FT-1369, FT-1109, FT-1377).
//! Synthetic journal and unified-log lines only; the field shapes are the
//! ones `journalctl -o json` really writes for systemd and for the Docker
//! journald log driver.

use kora_core::wire::Mode;
use kora_core::{Event, Severity, Source};
use serde_json::{Value, json};
use tentacle::collectors::journal::{self, parse_line};
use tentacle::collectors::oslog;
use tentacle::collectors::rollup::Rollup;
use tentacle::pipeline::{Out, Pipeline, Settings};

fn parse(v: Value) -> Event {
    parse_line("DV-0", v.to_string().as_bytes()).unwrap().event
}

// ---------- FT-1369: who wrote the line ----------

/// What the real system manager writes: `_PID=1`, `init.scope`.
fn pid1(unit: &str) -> Value {
    json!({
        "MESSAGE": format!("{unit}: Failed with result 'exit-code'."), "PRIORITY": "3",
        "SYSLOG_IDENTIFIER": "systemd", "_PID": "1", "_COMM": "systemd", "_UID": "0",
        "_EXE": "/usr/lib/systemd/systemd", "_SYSTEMD_UNIT": "init.scope",
        "_TRANSPORT": "journal", "UNIT": unit,
    })
}

#[test]
fn unit_is_trusted_from_the_real_system_manager() {
    let e = parse(pid1("sonarr.service"));
    assert_eq!(e.source, Source::Systemd);
    assert_eq!(e.unit.as_deref(), Some("sonarr.service"));
}

#[test]
fn a_program_that_calls_itself_systemd_does_not_pick_the_unit() {
    // Claims the identifier and a UNIT=, from its own service.
    let e = parse(json!({
        "MESSAGE": "sshd.service: Failed with result 'exit-code'.", "PRIORITY": "3",
        "SYSLOG_IDENTIFIER": "systemd", "UNIT": "sshd.service",
        "_PID": "4242", "_COMM": "evil", "_UID": "1000",
        "_SYSTEMD_UNIT": "evil.service", "_TRANSPORT": "journal",
    }));
    assert_eq!(e.source, Source::Journal);
    assert_eq!(
        e.unit.as_deref(),
        Some("evil.service"),
        "its own unit stands"
    );
    // No PID: a bare forged line.
    let e = parse(json!({
        "MESSAGE": "x", "SYSLOG_IDENTIFIER": "systemd", "UNIT": "sshd.service",
        "USER_UNIT": "sshd.service",
    }));
    assert_eq!(e.source, Source::Journal);
    assert_ne!(e.unit.as_deref(), Some("sshd.service"));
    // _PID=1 without the manager's own scope is not enough either.
    let mut v = pid1("sshd.service");
    v["_SYSTEMD_UNIT"] = json!("evil.service");
    let e = parse(v);
    assert_eq!(e.source, Source::Journal);
    assert_eq!(e.unit.as_deref(), Some("evil.service"));
}

fn user_manager(uid: &str, unit: &str) -> Value {
    json!({
        "MESSAGE": format!("Started {unit}."), "PRIORITY": "6",
        "SYSLOG_IDENTIFIER": "systemd", "_PID": "532004", "_COMM": "systemd", "_UID": uid,
        "_EXE": "/usr/lib/systemd/systemd", "_SYSTEMD_UNIT": format!("user@{uid}.service"),
        "_SYSTEMD_USER_UNIT": "init.scope", "_TRANSPORT": "journal", "USER_UNIT": unit,
    })
}

#[test]
fn user_unit_is_trusted_only_from_a_real_user_manager() {
    let e = parse(user_manager("1000", "app.service"));
    assert_eq!(e.source, Source::Systemd);
    assert_eq!(e.unit.as_deref(), Some("app.service"));

    // Each thing a forger cannot reproduce, taken away in turn.
    for (field, bad) in [
        ("_COMM", json!("evil")),
        ("_SYSTEMD_USER_UNIT", json!("evil.service")),
        ("_UID", json!("0")),
        ("_SYSTEMD_UNIT", json!("session-3.scope")),
        ("_SYSTEMD_UNIT", json!("user@.service")),
    ] {
        let mut v = user_manager("1000", "app.service");
        v[field] = bad;
        let e = parse(v);
        assert_eq!(e.source, Source::Journal, "{field}");
        assert_ne!(e.unit.as_deref(), Some("app.service"), "{field}");
    }
}

fn docker_line(msg: &str, prio: &str) -> Value {
    json!({
        "MESSAGE": msg, "PRIORITY": prio, "SYSLOG_IDENTIFIER": "app_batmon",
        "CONTAINER_NAME": "app_batmon", "CONTAINER_ID": "0123456789ab",
        "_COMM": "dockerd", "_EXE": "/usr/bin/dockerd", "_SYSTEMD_UNIT": "docker.service",
        "_UID": "0", "_TRANSPORT": "journal",
    })
}

#[test]
fn a_container_name_counts_only_from_the_docker_log_driver() {
    let e = parse(docker_line("13:16:38 INFO [x] fine", "3"));
    assert_eq!(e.container.as_deref(), Some("app_batmon"));

    // The same fields from another program: no container, and its level
    // is not re-read as a container's.
    for (field, bad) in [
        ("_COMM", json!("evil")),
        ("_SYSTEMD_UNIT", json!("evil.service")),
    ] {
        let mut v = docker_line("something went wrong", "3");
        v[field] = bad;
        let e = parse(v);
        assert_eq!(e.container, None, "{field}");
        assert_eq!(e.severity, Severity::Error, "{field}: the priority stands");
    }
    // Nothing from a sender at all.
    let e = parse(json!({ "MESSAGE": "x", "CONTAINER_NAME": "sonarr", "PRIORITY": "3" }));
    assert_eq!(e.container, None);
    assert_eq!(e.severity, Severity::Error);
}

// ---------- FT-1361: INFO is not an error ----------

#[test]
fn info_lines_after_a_time_are_not_errors() {
    for (m, want) in [
        (
            "13:16:38 INFO [sampling] connected bms pack_1!",
            Severity::Info,
        ),
        ("13:16:38 DEBUG [sampling] poll", Severity::Debug),
        ("13:16:38 WARNING [sampling] retrying", Severity::Warning),
        ("13:16:38 ERROR [sampling] lost the bus", Severity::Error),
    ] {
        let e = parse(docker_line(m, "3"));
        assert_eq!(e.severity, want, "{m}");
        assert!(
            !e.fields.contains_key("level_guess"),
            "{m}: the word decided"
        );
    }
}

#[test]
fn error_stream_lines_with_no_level_word_are_info_unless_they_name_a_failure() {
    let e = parse(docker_line("pack_3917 volt=[3.31, 3.30, 3.32] soc=88", "3"));
    assert_eq!(e.severity, Severity::Info);
    assert_eq!(
        e.fields.get("level_guess").map(String::as_str),
        Some("stream_error_no_level"),
        "the guess is marked, so these lines can still be counted"
    );
    // Real failures with no level word still count as errors.
    for m in [
        "connection refused by upstream",
        "Segmentation fault",
        "ValueError: bad reading",
        "Unable to open the serial port",
        "could not resolve the broker host",
        "No such file or directory: /data/cal.json",
        "Traceback (most recent call last):",
        "Out of memory: killed process 77",
    ] {
        let e = parse(docker_line(m, "3"));
        assert_eq!(e.severity, Severity::Error, "{m}");
        assert!(!e.fields.contains_key("level_guess"), "{m}");
    }
    // The stdout stream (priority 6) and a real warning are left alone.
    assert_eq!(parse(docker_line("served", "6")).severity, Severity::Info);
    assert_eq!(
        parse(docker_line("served", "4")).severity,
        Severity::Warning
    );
    // A critical stream line is never lowered.
    assert_eq!(
        parse(docker_line("served", "2")).severity,
        Severity::Critical
    );
}

#[test]
fn failure_words_are_matched_without_regard_to_case_or_colour() {
    assert!(journal::names_a_failure(
        "\u{1b}[31mCONNECTION REFUSED\u{1b}[0m"
    ));
    assert!(!journal::names_a_failure("pack_3917 volt=[3.31]"));
}

// ---------- FT-1109: a stalled collector only records ----------

#[test]
fn a_stalled_collector_plans_nothing_but_a_record() {
    let mut s = Settings::new("DV-0");
    s.warmup_ms = 0;
    let mut p = Pipeline::new(s, 0).unwrap();
    let out = p.process(
        Event::new(
            "DV-0",
            Source::App,
            1,
            Severity::Error,
            "collector systemd stalled: systemctl: timed out after 45s",
        )
        .with_field("collector", "systemd"),
        1,
    );
    let mut saw = false;
    for o in &out {
        if let Out::WouldHave(w) = o
            && w.playbook == "collector_stalled"
        {
            saw = true;
            assert_eq!(w.mode, Mode::Warn);
            assert!(!w.actions.is_empty());
            for a in &w.actions {
                assert_eq!(a.verb, "record", "{a} is not a record");
            }
        }
    }
    assert!(saw, "the stall is still recorded");
}

// ---------- FT-1377: the Mac's sleep and sandbox chatter ----------

fn mac(process: &str, kind: &str, msg: &str) -> Event {
    let line = json!({
        "eventType": "logEvent", "eventMessage": msg, "messageType": kind,
        "processImagePath": format!("/usr/libexec/{process}"), "processID": 1,
        "timestamp": "2026-01-02 03:04:05.000000+0000",
    });
    oslog::parse_line("DV-0", line.to_string().as_bytes()).unwrap()
}

#[test]
fn mac_sleep_and_sandbox_chatter_is_counted_not_forwarded() {
    let mut r = Rollup::new(oslog::quiet_rules(), false, oslog::QUIET_WINDOW_S);
    let chatter = [
        mac(
            "powerd",
            "Default",
            "Cancelling notification display wake 0",
        ),
        mac(
            "powerd",
            "Default",
            "Process Claude.44554 Created NoDisplaySleepAssertion \"Capturing\" age:00:00:00  id:21474873414 [System: PrevIdle PrevDisp]",
        ),
        mac(
            "powerd",
            "Default",
            "Process Claude.44554 Released NoDisplaySleepAssertion \"Capturing\" age:00:00:00  id:21474873414 [System: PrevIdle]",
        ),
        mac(
            "kernel",
            "Error",
            "Sandbox: contactsd(64538) deny(1) mach-lookup com.apple.tccd.system",
        ),
        mac(
            "kernel",
            "Error",
            "4 duplicate reports for Sandbox: imagent(1002) deny(1) mach-lookup com.apple.contactsd.persistence",
        ),
        mac(
            "kernel",
            "Error",
            "1 duplicate report for Sandbox: duetexpertd(67805) deny(1) user-preference-read com.apple.triald",
        ),
        mac(
            "kernel",
            "Error",
            "Sandbox: imagent(1002) deny(1) user-preference-write com.apple.messages.commsafety",
        ),
    ];
    for e in &chatter {
        assert!(r.add(e, 1_000), "{}", e.message);
    }
    // One summary per kind, with the count.
    let out = r.flush("DV-0", 1_000 + 300_000, false);
    let total: u64 = out
        .iter()
        .map(|e| e.fields["rolled"].parse::<u64>().unwrap())
        .sum();
    assert_eq!(total, chatter.len() as u64, "every line is counted");
    assert!(
        out.iter()
            .any(|e| e.message.starts_with("mac power assertions: 3 lines"))
    );
    assert!(
        out.iter()
            .any(|e| e.message.starts_with("mac sandbox denials: 4 lines"))
    );
}

#[test]
fn similar_real_mac_lines_still_get_through() {
    let mut r = Rollup::new(oslog::quiet_rules(), false, oslog::QUIET_WINDOW_S);
    for e in [
        // Real sleep, wake and shutdown lines are not bookkeeping.
        mac(
            "powerd",
            "Default",
            "Entering Sleep state due to 'Clamshell Sleep'",
        ),
        mac("powerd", "Default", "Wake reason: EC.LidOpen (User)"),
        mac("powerd", "Default", "Previous shutdown cause: 5"),
        // An assertion line that names a failure.
        mac(
            "powerd",
            "Default",
            "Process X Created PreventSystemSleepAssertion failed",
        ),
        // A denial from a process that is not on the list, another
        // operation, another service, a write, or an exec.
        mac(
            "kernel",
            "Error",
            "Sandbox: unknownproc(5) deny(1) mach-lookup com.apple.tccd.system",
        ),
        mac(
            "kernel",
            "Error",
            "Sandbox: contactsd(5) deny(1) file-write-create /etc/hosts",
        ),
        mac(
            "kernel",
            "Error",
            "Sandbox: contactsd(5) deny(1) mach-lookup com.example.agent",
        ),
        mac(
            "kernel",
            "Error",
            "Sandbox: flynnosd(87324) deny(1) forbidden-exec-sugid",
        ),
        mac(
            "kernel",
            "Error",
            "2 duplicate reports for Sandbox: flynnosd(87324) deny(1) forbidden-exec-sugid",
        ),
        // A fault, and a line that is not from the kernel's sandbox.
        mac(
            "kernel",
            "Fault",
            "Sandbox: contactsd(5) deny(1) mach-lookup com.apple.tccd.system",
        ),
        mac("sshd", "Error", "send failed: Invalid argument"),
    ] {
        assert!(!r.add(&e, 1_000), "{} was swallowed", e.message);
    }
}

// ---------- FT-1362: trend warnings need a day of history ----------

const T0: i64 = 1_800_000_000_000;
const STEP: i64 = 10 * 60 * 1000;

fn disk(t: i64, pct: f64) -> Event {
    Event::new("DV-0", Source::Metrics, t, Severity::Info, "disk sample")
        .with_field("sample", "disk")
        .with_field("mount", "/mnt/media")
        .with_field("used_pct", format!("{pct:.2}"))
}

fn pipeline() -> Pipeline {
    let mut s = Settings::new("DV-0");
    s.warmup_ms = 0;
    Pipeline::new(s, T0).unwrap()
}

/// Feed one sample; did a trend warning come out?
fn feed(p: &mut Pipeline, n: i64, pct: f64) -> bool {
    let t = T0 + n * STEP;
    p.process(disk(t, pct), t).iter().any(|o| {
        matches!(o, Out::Event(e) if e.fields.get("detector").map(String::as_str) == Some("trend"))
    })
}

/// A slow, steady fill: 0.06 points per 10 minutes from `start`.
fn fill(start: f64, n: i64) -> f64 {
    start + 0.06 * n as f64
}

#[test]
fn a_burst_or_a_download_is_not_a_trend() {
    let mut p = pipeline();
    // Two hours from 60% to 92%: the old rule said "full in 3 days".
    for n in 0..13 {
        assert!(!feed(&mut p, n, 60.0 + 2.6 * n as f64), "sample {n}");
    }
    // Even a dozen hours of it says nothing: no day of history yet.
    for n in 13..72 {
        assert!(
            !feed(&mut p, n, 92.0 + 0.03 * (n - 13) as f64),
            "sample {n}"
        );
    }
}

#[test]
fn a_sawtooth_never_warns_even_after_days() {
    let mut p = pipeline();
    // Fills 70 to 90 over 4 hours, a cleanup drops it, again and again.
    for n in 0..(4 * 144) {
        let phase = (n % 24) as f64;
        assert!(!feed(&mut p, n, 70.0 + phase * 0.85), "sample {n}");
    }
}

#[test]
fn a_slow_fill_below_the_floor_says_nothing() {
    let mut p = pipeline();
    // 40% to about 52% in a day and a half; the line would reach 95 well
    // inside a week, but nothing is near full.
    for n in 0..220 {
        assert!(!feed(&mut p, n, fill(40.0, n)), "sample {n}");
    }
}

#[test]
fn a_real_slow_fill_still_warns_after_a_day() {
    let mut p = pipeline();
    let mut first = None;
    for n in 0..220 {
        if feed(&mut p, n, fill(78.0, n)) && first.is_none() {
            first = Some(n);
        }
    }
    let first = first.expect("a steady fill into the high 80s must warn");
    assert!(first >= 143, "not before a day of samples: sample {first}");
}

#[test]
fn the_history_survives_a_restart() {
    let mut p = pipeline();
    for n in 0..120 {
        assert!(!feed(&mut p, n, fill(78.0, n)));
    }
    // A release restarts the Tentacle: state out as the file, state in.
    let json = serde_json::to_string(&p.state().unwrap()).unwrap();
    let mut q = pipeline();
    let problems = q.restore(serde_json::from_str(&json).unwrap());
    assert!(problems.is_empty(), "{problems:?}");
    let mut warned = false;
    for n in 120..220 {
        warned |= feed(&mut q, n, fill(78.0, n));
    }
    assert!(warned, "the restored history reached a day");

    // The same run with the history lost at the restart never gets there.
    let mut lost = pipeline();
    let mut warned = false;
    for n in 120..220 {
        warned |= feed(&mut lost, n, fill(78.0, n));
    }
    assert!(!warned, "100 samples are not a day");
}

#[test]
fn a_state_file_from_an_older_tentacle_still_loads() {
    let mut p = pipeline();
    for n in 0..3 {
        feed(&mut p, n, 50.0);
    }
    let mut v = serde_json::to_value(p.state().unwrap()).unwrap();
    v.as_object_mut().unwrap().remove("series");
    let mut q = pipeline();
    let problems = q.restore(serde_json::from_value(v).unwrap());
    assert!(problems.is_empty(), "{problems:?}");
}

#[test]
fn a_long_silence_starts_the_history_again() {
    let mut p = pipeline();
    for n in 0..150 {
        feed(&mut p, n, fill(78.0, n));
    }
    // The device was off for 6 hours; the next samples start a new history.
    for n in 186..200 {
        assert!(!feed(&mut p, n, fill(78.0, n)), "sample {n}");
    }
}

#[test]
fn a_damaged_history_is_dropped_not_trusted() {
    let mut p = pipeline();
    for n in 0..3 {
        feed(&mut p, n, 50.0);
    }
    let mut v = serde_json::to_value(p.state().unwrap()).unwrap();
    // Points out of order.
    v["series"]["disk_used_pct|/mnt/media"]["points"] =
        serde_json::json!([[T0 + 2 * STEP, 50.0], [T0, 50.0]]);
    let mut q = pipeline();
    let problems = q.restore(serde_json::from_value(v).unwrap());
    assert_eq!(problems.len(), 1, "{problems:?}");
}

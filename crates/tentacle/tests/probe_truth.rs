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

// ---------- review round: scope, real failure wording, guessed lines ----------

#[test]
fn units_carry_the_scope_of_the_manager_that_wrote_them() {
    let sys = parse(pid1("docker.service"));
    assert_eq!(sys.field("unit_scope"), Some("system"));
    let user = parse(user_manager("1000", "docker.service"));
    assert_eq!(user.unit.as_deref(), Some("docker.service"));
    assert_eq!(user.field("unit_scope"), Some("user:1000"));
    // A plain service line is about a system unit.
    let line = parse(json!({
        "MESSAGE": "x", "_SYSTEMD_UNIT": "ssh.service", "_TRANSPORT": "stdout",
    }));
    assert_eq!(line.field("unit_scope"), Some("system"));
    // The kernel has no unit and no scope.
    let k = parse(json!({ "MESSAGE": "x", "_TRANSPORT": "kernel" }));
    assert_eq!(k.field("unit_scope"), None);
}

fn would_haves(out: &[Out]) -> Vec<String> {
    out.iter()
        .filter_map(|o| match o {
            Out::WouldHave(w) => Some(w.playbook.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_user_unit_named_like_a_system_unit_does_not_trigger_system_playbooks() {
    let failed = |scope: Option<&str>| {
        let mut e = Event::new(
            "DV-0",
            Source::Systemd,
            1,
            Severity::Error,
            "docker.service: Failed with result 'exit-code'.",
        )
        .with_unit("docker.service");
        if let Some(s) = scope {
            e = e.with_field("unit_scope", s);
        }
        e
    };
    let mut p = pipeline();
    let sys = would_haves(&p.process(failed(Some("system")), 1));
    assert!(sys.contains(&"unit_failed".to_string()), "{sys:?}");
    let mut p = pipeline();
    let user = would_haves(&p.process(failed(Some("user:1000")), 1));
    assert!(!user.contains(&"unit_failed".to_string()), "{user:?}");
}

#[test]
fn real_failure_wording_keeps_a_level_less_error_line_an_error() {
    for m in [
        "listen tcp 0.0.0.0:8080: bind: address already in use",
        "accept: too many open files",
        "dial tcp 10.0.0.9:1883: connect: no route to host",
        "lookup broker.example: Name or service not known",
        "rpc error: context deadline exceeded",
        "process exited with code 3",
        "main process exited, status=137/KILL",
        "Exit status 1",
        "child killed by SIGKILL",
        "caught SIGSEGV",
        "got SIGABRT",
        "read: ECONNRESET",
        "Worker was OOM killed",
        "oom",
        "goroutine 1 [running]:",
        "thread main stack backtrace:",
        "java.lang.NullPointerException",
        "worker 7 terminated unexpectedly",
        "the child process died",
        "ValueError: bad value",
        "homeassistant.exceptions.HomeAssistantError: no answer",
    ] {
        let e = parse(docker_line(m, "3"));
        assert_eq!(e.severity, Severity::Error, "{m}");
    }
    // Zero exits, and words that merely contain "oom", are not failures.
    for m in [
        "process exited with code 0",
        "status=0/SUCCESS",
        "the room is ready, zoom level 3",
        "she studied the remedied terminate_cb deathly",
        "pack_3917 volt=[3.31] soc=88",
    ] {
        let e = parse(docker_line(m, "3"));
        assert_eq!(e.severity, Severity::Info, "{m}");
    }
}

#[test]
fn a_guessed_line_from_a_warn_only_app_is_not_dropped() {
    use tentacle::collectors::quiet::Quiet;
    let q = Quiet::new(Vec::new(), Vec::new()).with_warn_only_apps(vec!["app_batmon".into()]);
    // The word INFO: routine, dropped, as before.
    let info = parse(docker_line("13:16:38 INFO [x] polled", "3"));
    assert!(q.drops(&info));
    // No level word and no failure: the level was only a guess, so the
    // line is forwarded rather than lost without trace.
    let guessed = parse(docker_line("pack_3917 volt=[3.31, 3.30]", "3"));
    assert!(guessed.fields.contains_key("level_guess"));
    assert!(!q.drops(&guessed));
}

// ---------- memory: the plain floor, with no history ----------

fn mem(t: i64, pct: f64) -> Event {
    Event::new("DV-0", Source::Metrics, t, Severity::Info, "metrics sample")
        .with_field("sample", "metrics")
        .with_field("mem_used_pct", format!("{pct:.1}"))
}

fn floor_alerts(p: &mut Pipeline, from_s: i64, pcts: &[f64]) -> Vec<i64> {
    let mut at = Vec::new();
    for (i, pct) in pcts.iter().enumerate() {
        let t = T0 + (from_s + i as i64) * 60_000;
        let hit = p.process(mem(t, *pct), t).iter().any(|o| {
            matches!(o, Out::Event(e)
                if e.fields.get("detector").map(String::as_str) == Some("memory_floor"))
        });
        if hit {
            at.push(i as i64);
        }
    }
    at
}

#[test]
fn a_fast_memory_leak_is_caught_by_the_floor_with_no_history() {
    let mut p = pipeline();
    // 60% to 99% in 40 one-minute samples: no trend could see it in time.
    let pcts: Vec<f64> = (0..40).map(|i| 60.0 + i as f64).collect();
    let at = floor_alerts(&mut p, 0, &pcts);
    // 90% is reached at sample 30; the fifth sample in a row is sample 34.
    assert_eq!(at, vec![34], "said once, after five samples");
}

#[test]
fn a_memory_blip_or_a_mac_does_not_trip_the_floor() {
    let mut p = pipeline();
    let blip = [95.0, 96.0, 70.0, 95.0, 96.0, 97.0, 70.0, 95.0, 95.0, 95.0];
    assert!(floor_alerts(&mut p, 0, &blip).is_empty());
    let mut s = Settings::new("DV-0");
    s.os = Some("macos".into());
    s.warmup_ms = 0;
    let mut mac = Pipeline::new(s, T0).unwrap();
    assert!(floor_alerts(&mut mac, 0, &[97.0; 20]).is_empty());
}

// ---------- history restarts, sampling, saved state ----------

#[test]
fn a_restarted_history_is_said_once() {
    let mut p = pipeline();
    for n in 0..5 {
        feed(&mut p, n, 50.0);
    }
    let said = |p: &mut Pipeline, n: i64| {
        let t = T0 + n * STEP;
        p.process(disk(t, 50.0), t)
            .iter()
            .filter(|o| {
                matches!(o, Out::Event(e)
                    if e.fields.get("detector").map(String::as_str) == Some("trend_history"))
            })
            .count()
    };
    assert_eq!(said(&mut p, 5), 0, "an ordinary sample says nothing");
    assert_eq!(said(&mut p, 5 + 40), 1, "a 6 h hole restarts it, once");
    assert_eq!(said(&mut p, 5 + 41), 0);
}

#[test]
fn a_sampling_setting_that_can_never_make_a_trend_is_reported() {
    use tentacle::pipeline::trend_sampling_problem as bad;
    assert!(bad("memory", 60).is_none());
    assert!(bad("disk", 300).is_none());
    assert!(bad("disk", 600).is_none());
    assert!(bad("disk", 900).unwrap().contains("96 samples a day"));
    assert!(bad("disk", 4 * 3600).unwrap().contains("never fire"));
}

#[test]
fn an_alert_time_in_the_future_is_refused() {
    let mut p = pipeline();
    for n in 0..3 {
        feed(&mut p, n, 50.0);
    }
    let mut v = serde_json::to_value(p.state().unwrap()).unwrap();
    v["series"]["disk_used_pct|/mnt/media"]["last_alert_ms"] =
        serde_json::json!(T0 + 100 * 86_400_000);
    let mut q = pipeline();
    let problems = q.restore(serde_json::from_value(v).unwrap());
    assert_eq!(problems.len(), 1, "{problems:?}");
    let back = serde_json::to_value(q.state().unwrap()).unwrap();
    assert!(back["series"]["disk_used_pct|/mnt/media"]["last_alert_ms"].is_null());
}

// ---------- FT-1377: the summary names who ----------

#[test]
fn a_mac_summary_names_the_processes_behind_the_lines() {
    let mut r = Rollup::new(oslog::quiet_rules(), false, oslog::QUIET_WINDOW_S);
    for (who, n) in [("contactsd", 3), ("imagent", 2), ("duetexpertd", 1)] {
        for _ in 0..n {
            let e = mac(
                "kernel",
                "Error",
                &format!("Sandbox: {who}(77) deny(1) mach-lookup com.apple.tccd.system"),
            );
            assert!(r.add(&e, 1_000));
        }
    }
    let out = r.flush("DV-0", 400_000, false);
    assert_eq!(out.len(), 1);
    assert!(
        out[0]
            .message
            .contains("[names: contactsd 3, imagent 2, duetexpertd 1]")
    );
    assert_eq!(
        out[0].field("who"),
        Some("contactsd 3, imagent 2, duetexpertd 1")
    );
}

#[test]
fn the_names_in_a_summary_are_few() {
    use tentacle::collectors::rollup::{RollupLine, who_of};
    assert_eq!(
        who_of("Process Claude.44554 Created X"),
        Some("Claude".into())
    );
    assert_eq!(
        who_of("3 duplicate reports for Sandbox: a(1) deny(1) x"),
        Some("a".into())
    );
    assert_eq!(who_of("nothing here"), None);
    let rule = RollupLine {
        name: "power".into(),
        identifier: "powerd".into(),
        message: "Process *".into(),
        upto: Severity::Notice,
        level: Severity::Info,
        shape: Default::default(),
    };
    let mut r = Rollup::new(vec![rule], false, 60);
    for i in 0..8 {
        let e = mac("powerd", "Default", &format!("Process proc{i}.9 Created a"));
        assert!(r.add(&e, 1_000));
    }
    let out = r.flush("DV-0", 70_000, false);
    assert!(out[0].message.contains("+3 more"), "{}", out[0].message);
}

#[test]
fn a_user_failure_does_not_swallow_the_system_failure_that_follows() {
    // One pipeline, one 30 s dedup window, the same unit and the same text:
    // the user's unit fails first, then the real system unit.
    let failed = |scope: &str| {
        Event::new(
            "DV-0",
            Source::Systemd,
            1,
            Severity::Error,
            "docker.service: Failed with result 'exit-code'.",
        )
        .with_unit("docker.service")
        .with_field("unit_scope", scope)
    };
    let user = failed("user:1000");
    let sys = failed("system");
    assert_ne!(user.fingerprint, sys.fingerprint);
    // System events keep the fingerprint they had before scopes existed.
    let bare = Event::new(
        "DV-0",
        Source::Systemd,
        1,
        Severity::Error,
        "docker.service: Failed with result 'exit-code'.",
    )
    .with_unit("docker.service");
    assert_eq!(sys.fingerprint, bare.fingerprint);
    let mut p = pipeline();
    let first = would_haves(&p.process(user, 1));
    assert!(!first.contains(&"unit_failed".to_string()), "{first:?}");
    let second = would_haves(&p.process(sys, 2));
    assert!(second.contains(&"unit_failed".to_string()), "{second:?}");
}

fn trace_lines(lines: &[&str]) -> Vec<Event> {
    let mut ctx = journal::TraceContext::default();
    lines
        .iter()
        .map(|m| {
            let mut e = parse(docker_line(m, "3"));
            ctx.apply(&mut e);
            e
        })
        .collect()
}

/// Lines with their own times (seconds), through one context.
fn timed_trace(lines: &[(i64, &str)]) -> Vec<Event> {
    let mut ctx = journal::TraceContext::default();
    lines
        .iter()
        .map(|(t, m)| {
            let mut e = parse(docker_line(m, "3"));
            e.time_ms = t * 1000;
            ctx.apply(&mut e);
            e
        })
        .collect()
}

#[test]
fn a_warning_with_a_traceback_makes_one_error_its_exception_line() {
    let ev = trace_lines(&[
        "2026-01-02 03:04:05.678 WARNING (MainThread) [homeassistant.components.x] Update failed",
        "Traceback (most recent call last):",
        "  File \"/usr/src/homeassistant/x.py\", line 10, in update",
        "    await self.fetch()",
        "File \"/usr/src/homeassistant/y.py\", line 3, in fetch",
        "homeassistant.exceptions.HomeAssistantError: no answer",
    ]);
    let errors = ev.iter().filter(|e| e.severity >= Severity::Error).count();
    assert_eq!(
        errors,
        1,
        "{:?}",
        ev.iter().map(|e| e.severity).collect::<Vec<_>>()
    );
    assert_eq!(ev[5].severity, Severity::Error);
    // Every line is still forwarded, none dropped.
    assert_eq!(ev.len(), 6);
}

#[test]
fn an_error_with_a_traceback_keeps_every_line_an_error() {
    let ev = trace_lines(&[
        "2026-01-02 03:04:05.678 ERROR (MainThread) [homeassistant.components.x] Boom",
        "Traceback (most recent call last):",
        "File \"/usr/src/homeassistant/y.py\", line 3, in fetch",
        "ValueError: bad",
    ]);
    assert!(ev.iter().all(|e| e.severity == Severity::Error));
}

#[test]
fn a_traceback_after_an_unrelated_container_line_does_not_borrow_its_level() {
    let mut ctx = journal::TraceContext::default();
    let mut other = parse(json!({
        "MESSAGE": "2026-01-02 03:04:05 WARNING x", "PRIORITY": "3",
        "_TRANSPORT": "stdout", "_COMM": "dockerd", "_SYSTEMD_UNIT": "docker.service",
        "CONTAINER_NAME": "other",
    }));
    ctx.apply(&mut other);
    let mut e = parse(docker_line("Traceback (most recent call last):", "3"));
    ctx.apply(&mut e);
    assert_eq!(e.severity, Severity::Error);
}

#[test]
fn a_crash_after_an_old_warning_keeps_its_error_level() {
    let warn = "2026-01-02 03:04:05.678 WARNING (MainThread) [x] slow";
    let crash = [
        "Traceback (most recent call last):",
        "  File \"/app/main.py\", line 9, in <module>",
        "ValueError: bad",
    ];
    // An unrelated info line in between clears the warning.
    let ev = timed_trace(&[
        (100, warn),
        (101, "2026-01-02 03:04:06 INFO (MainThread) [x] fine"),
        (102, crash[0]),
        (102, crash[1]),
        (102, crash[2]),
    ]);
    // The header and the exception line stay Error (frames are not failures alone).
    assert_eq!(ev[2].severity, Severity::Error);
    assert_eq!(ev[4].severity, Severity::Error);
    // So does a gap of more than 5 s.
    let ev = timed_trace(&[
        (100, warn),
        (20_000, crash[0]),
        (20_000, crash[1]),
        (20_000, crash[2]),
    ]);
    assert_eq!(ev[1].severity, Severity::Error);
    assert_eq!(ev[3].severity, Severity::Error);
    // A bare line that is not a traceback header also clears it.
    let ev = timed_trace(&[
        (100, warn),
        (101, "worker started"),
        (102, crash[0]),
        (102, crash[2]),
    ]);
    assert_eq!(ev[2].severity, Severity::Error);
    assert_eq!(ev[3].severity, Severity::Error);
    // Right after the warning, the header and the frames are the warning's
    // detail; the exception line keeps its own level: one Error, never none.
    let ev = timed_trace(&[
        (100, warn),
        (101, crash[0]),
        (101, crash[1]),
        (101, crash[2]),
    ]);
    assert!(ev[1..3].iter().all(|e| e.severity <= Severity::Warning));
    assert_eq!(ev[3].severity, Severity::Error);
    assert_eq!(
        ev.iter().filter(|e| e.severity >= Severity::Error).count(),
        1
    );
}

#[test]
fn a_chained_traceback_under_a_warning_errors_only_on_its_exception_lines() {
    let ev = timed_trace(&[
        (100, "2026-01-02 03:04:05.678 WARNING (MainThread) [x] slow"),
        (100, "Traceback (most recent call last):"),
        (100, "  File \"/app/a.py\", line 1, in a"),
        (100, "KeyError: 'k'"),
        (101, ""),
        (
            101,
            "During handling of the above exception, another exception occurred:",
        ),
        (101, ""),
        (101, "Traceback (most recent call last):"),
        (101, "  File \"/app/b.py\", line 2, in b"),
        (101, ""),
        (101, "    still the body"),
        (102, "RuntimeError: second"),
    ]);
    let errors: Vec<usize> = ev
        .iter()
        .enumerate()
        .filter(|(_, e)| e.severity >= Severity::Error)
        .map(|(i, _)| i)
        .collect();
    // Only the two exception lines; not the chain line or the second header.
    assert_eq!(errors, vec![3, 11]);
    // A chain line after the gap is not part of it.
    let ev = timed_trace(&[
        (100, "2026-01-02 03:04:05.678 WARNING (MainThread) [x] slow"),
        (100, "Traceback (most recent call last):"),
        (100, "KeyError: 'k'"),
        (200, "Traceback (most recent call last):"),
    ]);
    assert_eq!(ev[3].severity, Severity::Error);
}

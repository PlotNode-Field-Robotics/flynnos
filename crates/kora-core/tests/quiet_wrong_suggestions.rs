//! FT-1354 and FT-1356: plans Kora must not make (a restart of something
//! that is not a unit, of a one-off job, of a Tentacle being updated, of a
//! failing timer job again and again), and the real faults that must still
//! be planned. Synthetic data only.

use std::collections::BTreeSet;

use kora_core::Planner;
use kora_core::detect::Finding;
use kora_core::pack;
use kora_core::planner::{
    FIELD_STOP_TIMEOUT, FIELD_TIMER_JOB, FIELD_UPDATE_STARTED_MS, FLEET_UNIT, PlanContext,
    SuppressReason, UPDATE_QUIET_MS, Units, plausible_unit, transient_unit,
};
use kora_core::playbook;
use kora_core::wire::{Event, Severity, Source, WouldHave};

const DEV: &str = "DV-0";
const T0: i64 = 1_797_000_000_000;

fn ctx(now_ms: i64) -> PlanContext {
    PlanContext {
        now_ms,
        ..PlanContext::default()
    }
}

fn unit_event(unit: &str, msg: &str) -> Event {
    Event::new(DEV, Source::Systemd, T0, Severity::Error, msg).with_unit(unit)
}

fn changes_a_unit(w: &WouldHave) -> bool {
    w.actions.iter().any(|s| {
        [
            "restart_unit",
            "start_unit",
            "stop_unit",
            "reset_failed_unit",
        ]
        .contains(&s.verb.as_str())
            || (s.verb == "pause" && s.args.first().is_some_and(|k| k == "unit"))
    })
}

fn plan_of(p: &mut Planner, e: &Event, c: &PlanContext, id: &str) -> Option<WouldHave> {
    p.plan(e, c).plans.into_iter().find(|w| w.playbook == id)
}

fn why_suppressed(p: &mut Planner, e: &Event, c: &PlanContext, id: &str) -> Option<SuppressReason> {
    p.plan(e, c)
        .suppressed
        .into_iter()
        .find(|s| s.playbook == id)
        .map(|s| s.reason)
}

// ---------- FT-1354: no restart target that is not a unit ----------

fn memory_trend(subject: &str) -> Event {
    Finding::Trend {
        metric: "mem_used_pct".into(),
        subject: subject.into(),
        threshold: 95.0,
        eta_ms: 86_400_000,
    }
    .to_event(DEV, T0)
}

#[test]
fn the_memory_trend_only_reports() {
    let mut p = Planner::starter().unwrap();
    // The Tentacle's own trend is about the whole machine: subject "memory".
    let w = plan_of(
        &mut p,
        &memory_trend("memory"),
        &ctx(T0),
        "memory_leak_trend",
    )
    .expect("it still plans");
    assert!(!changes_a_unit(&w), "{:?}", w.actions);
    assert!(
        !w.actions
            .iter()
            .any(|s| s.args.iter().any(|a| a == "memory")),
        "{:?}",
        w.actions
    );
    assert!(
        w.actions.iter().all(|s| s.verb == "record"),
        "{:?}",
        w.actions
    );
    assert!(w.blocked.is_empty(), "{:?}", w.blocked);
    // Even with a real unit as subject, the playbook has nothing to restart.
    let mut p = Planner::starter().unwrap();
    let w = plan_of(
        &mut p,
        &memory_trend("jellyfin.service"),
        &ctx(T0),
        "memory_leak_trend",
    )
    .unwrap();
    assert!(!changes_a_unit(&w));
}

fn pack_with_remedy(remedy: &str) -> Planner {
    let text = format!(
        "[playbook.t]\nmatch = {{ source = \"metrics\" }}\nseverity = \"normal\"\nexplain = \"e {{subject}}\"\nremedy = [{remedy}]\nexpect = \"x\"\ncooldown = \"1m\"\nmax_tries = 2\nescalate = [\"ticket:fingerprint\"]\nmode = \"warn\"\n"
    );
    Planner::new(playbook::parse(&text).unwrap(), Vec::new())
}

#[test]
fn a_playbook_that_names_a_non_unit_has_the_step_taken_out() {
    // The mistake itself, as a playbook (FT-1354): restart the "subject".
    let mut p = pack_with_remedy("\"restart_unit:{subject}\", \"verify:unit_active:{subject}\"");
    let e = memory_trend("memory");
    let w = plan_of(&mut p, &e, &ctx(T0), "t").unwrap();
    assert!(!changes_a_unit(&w), "{:?}", w.actions);
    assert!(w.actions.is_empty(), "{:?}", w.actions);
    assert!(!w.ready());
    assert!(
        w.blocked
            .iter()
            .any(|b| b.contains("memory") && b.contains("not a known unit")),
        "{:?}",
        w.blocked
    );
    // The same playbook with a real unit keeps its restart and its check.
    let mut p = pack_with_remedy("\"restart_unit:{subject}\", \"verify:unit_active:{subject}\"");
    let w = plan_of(&mut p, &memory_trend("jellyfin.service"), &ctx(T0), "t").unwrap();
    let verbs: Vec<&str> = w.actions.iter().map(|s| s.verb.as_str()).collect();
    assert_eq!(verbs, ["restart_unit", "verify"]);
    assert!(w.blocked.is_empty());
}

#[test]
fn a_unit_this_device_does_not_have_is_taken_out_when_the_units_are_known() {
    let mut p = pack_with_remedy("\"restart_unit:{subject}\"");
    let mut c = ctx(T0);
    c.units = Units::Known(BTreeSet::from(["a.service".to_string()]));
    let w = plan_of(&mut p, &memory_trend("b.service"), &c, "t").unwrap();
    assert!(!changes_a_unit(&w));
    assert!(w.blocked.iter().any(|b| b.contains("b.service")));
    let mut p = pack_with_remedy("\"restart_unit:{subject}\"");
    let w = plan_of(&mut p, &memory_trend("a.service"), &c, "t").unwrap();
    assert!(changes_a_unit(&w));
    assert!(w.blocked.is_empty());
}

#[test]
fn no_pack_playbook_takes_a_unit_from_a_field_that_is_not_a_unit() {
    // The other trend and metric playbooks (and every other) either name a
    // fixed unit or take `{unit}` (the event's own unit); none takes a
    // metric's `{subject}` or the like.
    for pb in pack::playbooks().unwrap() {
        for t in pb.pause.iter().chain(&pb.remedy).chain(&pb.escalate) {
            let unit_arg = match t.verb.as_str() {
                "restart_unit" | "start_unit" | "stop_unit" | "reset_failed_unit" => t.args.first(),
                "pause" if t.args.first().is_some_and(|k| k == "unit") => t.args.get(1),
                _ => None,
            };
            if let Some(a) = unit_arg {
                assert!(
                    a == "{unit}" || plausible_unit(a),
                    "{}: {t} names {a}, not a unit",
                    pb.id
                );
            }
        }
    }
}

#[test]
fn what_looks_like_a_unit() {
    for ok in [
        "jellyfin.service",
        "backup.timer",
        "mnt-media.mount",
        "a.socket",
    ] {
        assert!(plausible_unit(ok), "{ok}");
    }
    for bad in [
        "memory",
        "mem_used_pct",
        ".service",
        "service",
        "x;rm",
        "<blocked>",
        "",
    ] {
        assert!(!plausible_unit(bad), "{bad}");
    }
}

// ---------- FT-1356: transient run-* units ----------

#[test]
fn only_systemds_own_transient_names_are_one_off_jobs() {
    for yes in [
        "run-p1234-i5678.service",
        "run-p1234-i5678.scope",
        "run-u42.service",
        "run-r1a2b3c.scope",
        "run-r1a2b3c.service",
    ] {
        assert!(transient_unit(yes), "{yes}");
    }
    for no in [
        "run-nightly.service",
        "run-backup-job.service",
        "runner.service",
        "run-p.service",
        "run-pabc.service",
        "run-u42-i1.service",
        "run-p1-x2.service",
        "run-p1234-i5678.timer",
        "run-.service",
        "xrun-p1.service",
    ] {
        assert!(!transient_unit(no), "{no}");
    }
}

#[test]
fn a_finished_one_off_job_is_reported_once_without_a_restart() {
    for unit in [
        "run-p1234-i5678.service",
        "run-u42.service",
        "run-r9f.scope",
    ] {
        let mut p = Planner::starter().unwrap();
        let e = unit_event(unit, &format!("{unit}: Failed with result 'exit-code'."));
        let w = plan_of(&mut p, &e, &ctx(T0), "unit_failed").expect("still reported");
        assert!(!changes_a_unit(&w), "{unit}: {:?}", w.actions);
        assert!(
            w.blocked.iter().any(|b| b.contains("one-off job")),
            "{:?}",
            w.blocked
        );
        // Reported once for this job: the same job again is inside the cooldown.
        assert!(plan_of(&mut p, &e, &ctx(T0 + 1000), "unit_failed").is_none());
    }
    // An admin's own unit that merely starts with run- is a normal unit.
    let mut p = Planner::starter().unwrap();
    let e = unit_event(
        "run-nightly.service",
        "run-nightly.service: Failed with result 'exit-code'.",
    );
    let w = plan_of(&mut p, &e, &ctx(T0), "unit_failed").unwrap();
    assert!(changes_a_unit(&w));
    assert!(w.blocked.is_empty(), "{:?}", w.blocked);
}

// ---------- FT-1354: the unit list of the device ----------

#[test]
fn a_missing_or_stale_unit_list_blocks_the_unit_step_and_says_why() {
    let mut p = Planner::starter().unwrap();
    let mut c = ctx(T0);
    c.units = Units::Unknown;
    let e = unit_event(
        "jellyfin.service",
        "jellyfin.service: Failed with result 'exit-code'.",
    );
    let w = plan_of(&mut p, &e, &c, "unit_failed").expect("still reported");
    assert!(!changes_a_unit(&w), "{:?}", w.actions);
    assert!(!w.ready());
    assert!(
        w.blocked.iter().any(|b| b.contains("missing or stale")),
        "{:?}",
        w.blocked
    );
}

#[test]
fn a_failed_unit_that_is_no_longer_loaded_is_reported_without_a_restart() {
    let mut p = Planner::starter().unwrap();
    let mut c = ctx(T0);
    c.units = Units::Known(BTreeSet::from(["other.service".to_string()]));
    let e = unit_event(
        "gone.service",
        "gone.service: Failed with result 'exit-code'.",
    );
    let w = plan_of(&mut p, &e, &c, "unit_failed").expect("still reported");
    assert!(!changes_a_unit(&w));
    assert!(w.blocked.iter().any(|b| b.contains("not loaded")));
    // and it is not silent after the tries run out: it escalates as usual
    let mut t = T0;
    let mut last = w;
    for _ in 0..3 {
        t += 11 * 60_000;
        last = plan_of(
            &mut p,
            &e,
            &{
                let mut c = ctx(t);
                c.units = Units::Known(BTreeSet::new());
                c
            },
            "unit_failed",
        )
        .unwrap();
    }
    assert!(last.escalated);
    assert!(last.actions.iter().any(|a| a.verb == "ticket"));
}

// ---------- FT-1356 review: one planner, many devices ----------

#[test]
fn one_devices_trend_does_not_silence_another() {
    let mut p = Planner::starter().unwrap();
    let on = |dev: &str| {
        Finding::Trend {
            metric: "mem_used_pct".into(),
            subject: "memory".into(),
            threshold: 95.0,
            eta_ms: 86_400_000,
        }
        .to_event(dev, T0)
    };
    let a = plan_of(&mut p, &on("DV-1"), &ctx(T0), "memory_leak_trend").expect("first device");
    assert_eq!(a.attempt, 1);
    let b = plan_of(&mut p, &on("DV-2"), &ctx(T0 + 1000), "memory_leak_trend")
        .expect("the second device is not silenced by the first");
    assert_eq!(b.attempt, 1, "its own count, not the other device's");
    // The first device is still inside its own cooldown.
    assert!(plan_of(&mut p, &on("DV-1"), &ctx(T0 + 2000), "memory_leak_trend").is_none());
    // Resolving one device leaves the other alone.
    p.resolved("memory_leak_trend", "DV-1", &a.key);
    assert!(plan_of(&mut p, &on("DV-1"), &ctx(T0 + 3000), "memory_leak_trend").is_some());
    assert!(plan_of(&mut p, &on("DV-2"), &ctx(T0 + 4000), "memory_leak_trend").is_none());
}

// ---------- FT-1356: quiet while the Tentacle is updated ----------

fn stalled() -> Event {
    Event::new(
        DEV,
        Source::App,
        T0,
        Severity::Error,
        "collector systemd stalled: systemctl: timed out after 20s",
    )
    .with_field("collector", "systemd")
}

fn updating(mut e: Event, started_ms: i64) -> Event {
    e.fields
        .insert(FIELD_UPDATE_STARTED_MS.into(), started_ms.to_string());
    e
}

const STOP_TIMEOUT: &str = "tentacle.service: Failed with result 'timeout'.";

/// The device saw systemd's stop-timeout line first and marked the failure.
fn stop_timeout_event() -> Event {
    let mut e = unit_event("tentacle.service", STOP_TIMEOUT);
    e.fields.insert(FIELD_STOP_TIMEOUT.into(), "yes".into());
    e
}

#[test]
fn the_noise_of_a_tentacle_update_is_quiet_for_the_window() {
    let started = T0 - 2 * 60_000; // stalls show about 2 minutes in
    let mut p = Planner::starter().unwrap();
    let e = updating(stalled(), started);
    assert!(plan_of(&mut p, &e, &ctx(T0), "collector_stalled").is_none());
    assert_eq!(
        why_suppressed(
            &mut Planner::starter().unwrap(),
            &e,
            &ctx(T0),
            "collector_stalled"
        ),
        Some(SuppressReason::Updating)
    );
    let e = updating(stop_timeout_event(), started);
    let mut p = Planner::starter().unwrap();
    assert!(plan_of(&mut p, &e, &ctx(T0), "unit_failed").is_none());
    assert_eq!(
        why_suppressed(&mut p, &e, &ctx(T0 + 1), "unit_failed"),
        Some(SuppressReason::Updating)
    );
}

#[test]
fn real_faults_during_and_after_an_update_still_show() {
    let started = T0 - 2 * 60_000;
    // A new Tentacle that will not start exits with its own error code.
    let e = updating(
        unit_event(
            "tentacle.service",
            "tentacle.service: Failed with result 'exit-code'.",
        ),
        started,
    );
    assert!(
        plan_of(
            &mut Planner::starter().unwrap(),
            &e,
            &ctx(T0),
            "unit_failed"
        )
        .is_some()
    );
    // Start limit reached, also not a stop timeout.
    let e = updating(
        unit_event(
            "tentacle.service",
            "tentacle.service: Failed with result 'start-limit-hit'.",
        ),
        started,
    );
    // It shows as the restart loop it is (FT-1384): the line itself proves the
    // loop, so the loop's plan covers the unit and unit_failed does not also
    // reset and restart it.
    let mut p = Planner::starter().unwrap();
    assert!(plan_of(&mut p, &e, &ctx(T0), "restart_loop").is_some());
    assert!(matches!(
        why_suppressed(&mut p, &e, &ctx(T0), "unit_failed"),
        Some(SuppressReason::Superseded { .. })
    ));
    // Another unit failing during the window, even by a timeout.
    let e = updating(
        unit_event(
            "jellyfin.service",
            "jellyfin.service: Failed with result 'timeout'.",
        ),
        started,
    );
    assert!(
        plan_of(
            &mut Planner::starter().unwrap(),
            &e,
            &ctx(T0),
            "unit_failed"
        )
        .is_some()
    );
    // The same noise after the window has ended: reported again by itself.
    let e = updating(stop_timeout_event(), started);
    let late = started + UPDATE_QUIET_MS;
    assert!(
        plan_of(
            &mut Planner::starter().unwrap(),
            &e,
            &ctx(late),
            "unit_failed"
        )
        .is_some()
    );
    assert!(
        plan_of(
            &mut Planner::starter().unwrap(),
            &updating(stalled(), started),
            &ctx(late),
            "collector_stalled"
        )
        .is_some()
    );
    // Just inside the window it is still quiet.
    assert!(
        plan_of(
            &mut Planner::starter().unwrap(),
            &updating(stalled(), started),
            &ctx(late - 1),
            "collector_stalled"
        )
        .is_none()
    );
    // No marker on the event: nothing is quiet.
    assert!(
        plan_of(
            &mut Planner::starter().unwrap(),
            &unit_event("tentacle.service", STOP_TIMEOUT),
            &ctx(T0),
            "unit_failed"
        )
        .is_some()
    );
    assert!(
        plan_of(
            &mut Planner::starter().unwrap(),
            &stalled(),
            &ctx(T0),
            "collector_stalled"
        )
        .is_some()
    );
    // A marker from the future (a skewed clock) buys no quiet.
    let e = updating(stalled(), T0 + 3_600_000);
    assert!(
        plan_of(
            &mut Planner::starter().unwrap(),
            &e,
            &ctx(T0),
            "collector_stalled"
        )
        .is_some()
    );
    // Junk in the field buys no quiet.
    let mut e = stalled();
    e.fields
        .insert(FIELD_UPDATE_STARTED_MS.into(), "soon".into());
    assert!(
        plan_of(
            &mut Planner::starter().unwrap(),
            &e,
            &ctx(T0),
            "collector_stalled"
        )
        .is_some()
    );
}

#[test]
fn only_the_systemd_stall_and_only_a_stop_timeout_are_quiet() {
    let started = T0 - 2 * 60_000;
    // A stall of any other collector fires once and would never be seen again.
    for other in ["disk", "smart", "docker", "journal"] {
        let e = updating(
            Event::new(
                DEV,
                Source::App,
                T0,
                Severity::Error,
                format!("collector {other} stalled: no poll"),
            )
            .with_field("collector", other),
            started,
        );
        assert!(
            plan_of(
                &mut Planner::starter().unwrap(),
                &e,
                &ctx(T0),
                "collector_stalled"
            )
            .is_some(),
            "{other}"
        );
    }
    // A crash, a start timeout (no stop line before it, so no stop_timeout
    // field), and a kill signal are all still planned for a new Tentacle.
    for msg in [
        "tentacle.service: Failed with result 'signal'.",
        "tentacle.service: Failed with result 'core-dump'.",
        "tentacle.service: Failed with result 'timeout'.",
    ] {
        let e = updating(unit_event("tentacle.service", msg), started);
        assert!(
            plan_of(
                &mut Planner::starter().unwrap(),
                &e,
                &ctx(T0),
                "unit_failed"
            )
            .is_some(),
            "{msg}"
        );
    }
    // The stop timeout with the device's mark is the one thing that is quiet.
    let e = updating(stop_timeout_event(), started);
    assert!(
        plan_of(
            &mut Planner::starter().unwrap(),
            &e,
            &ctx(T0),
            "unit_failed"
        )
        .is_none()
    );
    // And not a 'signal' result even with the mark.
    let mut e = updating(
        unit_event(
            "tentacle.service",
            "tentacle.service: Failed with result 'signal'.",
        ),
        started,
    );
    e.fields.insert(FIELD_STOP_TIMEOUT.into(), "yes".into());
    assert!(
        plan_of(
            &mut Planner::starter().unwrap(),
            &e,
            &ctx(T0),
            "unit_failed"
        )
        .is_some()
    );
}

// ---------- FT-1356: a timer job that failed on its own error ----------

fn timer_failure(unit: &str, result: &str, timer: bool) -> Event {
    let mut e = unit_event(unit, &format!("{unit}: Failed with result '{result}'."));
    if timer {
        e.fields.insert(FIELD_TIMER_JOB.into(), "yes".into());
    }
    e
}

#[test]
fn a_timer_job_is_restarted_once_for_its_own_error() {
    let mut p = Planner::starter().unwrap();
    let e = timer_failure("nightly-job.service", "exit-code", true);
    let step = 11 * 60_000; // unit_failed's cooldown is 10m
    let first = plan_of(&mut p, &e, &ctx(T0), "unit_failed").expect("first");
    assert!(changes_a_unit(&first));
    assert!(!first.escalated);
    // The second time is not a restart: it escalates (alert, ticket).
    let second = plan_of(&mut p, &e, &ctx(T0 + step), "unit_failed").expect("second");
    assert!(second.escalated);
    assert!(!changes_a_unit(&second), "{:?}", second.actions);
    // And after that it stays quiet, no restart ever.
    let out = p.plan(&e, &ctx(T0 + 2 * step));
    assert!(!out.plans.iter().any(changes_a_unit));
    // A service that no timer starts keeps its three tries.
    let mut p = Planner::starter().unwrap();
    let plain = timer_failure("daemon.service", "exit-code", false);
    for i in 0..3 {
        let w = plan_of(&mut p, &plain, &ctx(T0 + i * step), "unit_failed").unwrap();
        assert!(changes_a_unit(&w) && !w.escalated, "try {i}");
    }
    // A timer job that failed for another reason (a timeout) keeps them too.
    let mut p = Planner::starter().unwrap();
    let slow = timer_failure("nightly-job.service", "timeout", true);
    for i in 0..3 {
        let w = plan_of(&mut p, &slow, &ctx(T0 + i * step), "unit_failed").unwrap();
        assert!(changes_a_unit(&w) && !w.escalated, "try {i}");
    }
}

// ---------- FT-1356: our own updater failing is a record only ----------

#[test]
fn the_fleet_updater_failing_is_recorded_never_restarted_or_ticketed() {
    let mut p = Planner::starter().unwrap();
    for message in [
        format!("{FLEET_UNIT}: Failed with result 'exit-code'."),
        format!("{FLEET_UNIT}: Failed with result 'timeout'."),
        format!("{FLEET_UNIT}: Start request repeated too quickly."),
    ] {
        let e = unit_event(FLEET_UNIT, &message);
        // run after run, far past any number of tries
        for i in 0..8 {
            let out = p.plan(&e, &ctx(T0 + i * 2 * 3_600_000));
            assert!(!out.plans.is_empty(), "still seen: {message} {i}");
            for w in &out.plans {
                assert!(!w.escalated, "{message}: {:?}", w.actions);
                assert!(
                    w.actions.iter().all(|s| s.verb == "record"),
                    "{message}: {:?}",
                    w.actions
                );
                assert!(w.notes.iter().any(|n| n.contains("recorded only")));
                for text in [&w.explain, &w.expected] {
                    assert!(!text.contains("active again"), "{text}");
                }
                assert!(w.preconditions.is_empty());
            }
        }
    }
    // any other unit that fails the same way still gets its restart
    let other = "flynnos-forge-morning.service";
    let e = unit_event(other, &format!("{other}: Failed with result 'exit-code'."));
    let w = plan_of(&mut p, &e, &ctx(T0), "unit_failed").expect("planned");
    assert!(changes_a_unit(&w));
}

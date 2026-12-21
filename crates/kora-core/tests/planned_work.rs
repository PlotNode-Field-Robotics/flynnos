//! FT-1367: planned work. A window quiets only what the work explains, for
//! the device it names, until its end. A real fault in the same minutes is
//! still planned, a window that is not good is no window, and what is
//! still wrong when the window ends is planned again. Synthetic data only.

use kora_core::Planner;
use kora_core::planned::{FIELD_PLANNED, MAX_WINDOW_MS, WHATS, Window, explained_by};
use kora_core::planner::{FIELD_STOP_TIMEOUT, PlanContext, SuppressReason};
use kora_core::wire::{Event, Severity, Source, WouldHave};

const DEV: &str = "DV-3";
const T0: i64 = 1_797_000_000_000;

fn window(what: &str, units: &[&str]) -> Window {
    Window {
        who: "fleet-updater".into(),
        what: what.into(),
        device: DEV.into(),
        units: units.iter().map(|u| (*u).to_string()).collect(),
        start_ms: T0 - 60_000,
        end_ms: T0 + 9 * 60_000,
    }
}

fn ctx(now_ms: i64, windows: Vec<Window>) -> PlanContext {
    PlanContext {
        now_ms,
        windows,
        ..PlanContext::default()
    }
}

fn plan_of(e: &Event, c: &PlanContext, id: &str) -> Option<WouldHave> {
    Planner::starter()
        .unwrap()
        .plan(e, c)
        .plans
        .into_iter()
        .find(|w| w.playbook == id)
}

fn why(e: &Event, c: &PlanContext, id: &str) -> Option<SuppressReason> {
    Planner::starter()
        .unwrap()
        .plan(e, c)
        .suppressed
        .into_iter()
        .find(|s| s.playbook == id)
        .map(|s| s.reason)
}

fn stall() -> Event {
    Event::new(
        DEV,
        Source::App,
        T0,
        Severity::Error,
        "collector systemd stalled: systemctl: timed out after 20s",
    )
    .with_field("collector", "systemd")
}

fn stop_timeout(unit: &str) -> Event {
    Event::new(
        DEV,
        Source::Systemd,
        T0,
        Severity::Error,
        format!("{unit}: Failed with result 'timeout'."),
    )
    .with_unit(unit)
    .with_field(FIELD_STOP_TIMEOUT, "yes")
}

fn crash(unit: &str) -> Event {
    Event::new(
        DEV,
        Source::Systemd,
        T0,
        Severity::Error,
        format!("{unit}: Failed with result 'signal'."),
    )
    .with_unit(unit)
}

#[test]
fn the_noise_the_work_makes_is_quiet_and_says_why() {
    let c = ctx(T0, vec![window("update", &[])]);
    assert!(plan_of(&stall(), &c, "collector_stalled").is_none());
    assert_eq!(
        why(&stall(), &c, "collector_stalled"),
        Some(SuppressReason::Planned {
            who: "fleet-updater".into(),
            what: "update".into()
        })
    );
    assert!(plan_of(&stop_timeout("tentacle.service"), &c, "unit_failed").is_none());
}

#[test]
fn every_kind_of_work_quiets_the_stall_of_the_systemd_collector() {
    for what in WHATS {
        let c = ctx(T0, vec![window(what, &[])]);
        assert!(
            plan_of(&stall(), &c, "collector_stalled").is_none(),
            "{what}"
        );
    }
}

#[test]
fn a_real_fault_in_the_same_minutes_is_still_planned() {
    let c = ctx(T0, vec![window("update", &["jellyfin.service"])]);
    // a crash of the very unit the work names: a stop timeout is the noise,
    // a crash is not
    assert!(plan_of(&crash("tentacle.service"), &c, "unit_failed").is_some());
    assert!(plan_of(&crash("jellyfin.service"), &c, "unit_failed").is_some());
    // a unit the work does not touch, even with a stop timeout
    assert!(plan_of(&stop_timeout("nginx.service"), &c, "unit_failed").is_some());
    // another collector stalling is not the systemd stall
    let other = Event::new(
        DEV,
        Source::App,
        T0,
        Severity::Error,
        "collector disk stalled",
    )
    .with_field("collector", "disk");
    assert!(plan_of(&other, &c, "collector_stalled").is_some());
}

#[test]
fn a_unit_the_window_names_has_its_stop_timeout_quiet() {
    let c = ctx(T0, vec![window("device_job", &["jellyfin.service"])]);
    assert!(plan_of(&stop_timeout("jellyfin.service"), &c, "unit_failed").is_none());
    // device work that names no unit does not quiet the Tentacle's own
    assert!(plan_of(&stop_timeout("tentacle.service"), &c, "unit_failed").is_some());
}

#[test]
fn it_ends_when_the_window_ends() {
    let w = window("update", &[]);
    let end = w.end_ms;
    let c = |t| ctx(t, vec![w.clone()]);
    assert!(plan_of(&stall(), &c(end - 1), "collector_stalled").is_none());
    assert!(plan_of(&stall(), &c(end), "collector_stalled").is_some());
    // and it has not started long before its start
    assert!(plan_of(&stall(), &c(w.start_ms - 5 * 60_000), "collector_stalled").is_some());
}

#[test]
fn a_window_for_another_device_quiets_nothing() {
    let mut w = window("update", &[]);
    w.device = "DV-9".into();
    let c = ctx(T0, vec![w]);
    assert!(plan_of(&stall(), &c, "collector_stalled").is_some());
}

#[test]
fn the_device_marker_on_an_event_is_read_the_same_way() {
    let w = window("rollback", &[]);
    let mut e = stall();
    e.fields.insert(FIELD_PLANNED.into(), w.to_field());
    let c = ctx(T0, vec![]);
    assert!(plan_of(&e, &c, "collector_stalled").is_none());
    // after its end the same event is planned
    let c = ctx(w.end_ms + 1, vec![]);
    assert!(plan_of(&e, &c, "collector_stalled").is_some());
}

#[test]
fn a_marker_that_is_not_good_is_no_window() {
    let good = window("update", &[]).to_field();
    let long = Window {
        end_ms: T0 + MAX_WINDOW_MS + 60_000 + 60_000,
        ..window("update", &[])
    };
    for bad in [
        "update|fleet-updater|1|2".to_string(),
        good.replace("update", "anything"),
        good.replace('|', "/"),
        format!("{good}|extra"),
        long.to_field(),
        String::new(),
    ] {
        let mut e = stall();
        e.fields.insert(FIELD_PLANNED.into(), bad.clone());
        assert!(
            plan_of(&e, &ctx(T0, vec![]), "collector_stalled").is_some(),
            "{bad:?}"
        );
    }
}

#[test]
fn a_window_is_checked_before_it_is_believed() {
    let mut w = window("update", &[]);
    assert!(w.check().is_ok());
    w.end_ms = w.start_ms + MAX_WINDOW_MS + 1;
    assert!(w.check().is_err(), "longer than the limit");
    w.end_ms = w.start_ms;
    assert!(w.check().is_err(), "no time at all");
    let mut w = window("update", &["a b.service"]);
    assert!(w.check().is_err(), "not a unit name");
    w.units = vec![];
    w.who = "Someone Else".into();
    assert!(w.check().is_err(), "not a plain word");
    let mut w = window("update", &[]);
    w.device = "not a device".into();
    assert!(w.check().is_err());
}

#[test]
fn only_the_listed_windows_count() {
    let a = window("update", &[]);
    let mut b = window("update", &[]);
    b.device = "DV-9".into();
    let e = stall();
    assert!(explained_by([&a, &b], "collector_stalled", &e, T0).is_some());
    assert!(explained_by([&b], "collector_stalled", &e, T0).is_none());
    assert!(explained_by([&a], "unit_failed", &e, T0).is_none());
}

fn silence() -> Event {
    Event::new(
        DEV,
        Source::App,
        T0,
        Severity::Critical,
        "heartbeat missing: the Tentacle stopped sending heartbeats",
    )
    .with_field("quiet_s", "240")
    .with_field("interval_s", "60")
}

#[test]
fn a_reboot_from_the_device_tool_explains_the_silence_and_nothing_else_of_it() {
    // device work that names no unit (what `plan_reboot` writes)
    let c = ctx(T0, vec![window("device_job", &[])]);
    assert_eq!(
        why(&silence(), &c, "heartbeat_missing"),
        Some(SuppressReason::Planned {
            who: "fleet-updater".into(),
            what: "device_job".into()
        })
    );
    assert!(plan_of(&silence(), &c, "heartbeat_missing").is_none());
    // device work on named units does not make the device silent
    let c = ctx(T0, vec![window("device_job", &["a.service"])]);
    assert!(plan_of(&silence(), &c, "heartbeat_missing").is_some());
    // and a reboot is no excuse for a unit that failed on its own
    let c = ctx(T0, vec![window("device_job", &[])]);
    assert!(plan_of(&crash("a.service"), &c, "unit_failed").is_some());
    // another device's reboot quiets nothing here
    let mut other = window("device_job", &[]);
    other.device = "DV-9".into();
    assert!(plan_of(&silence(), &ctx(T0, vec![other]), "heartbeat_missing").is_some());
    // after the end it is planned
    let c = ctx(T0 + 10 * 60_000, vec![window("device_job", &[])]);
    assert!(plan_of(&silence(), &c, "heartbeat_missing").is_some());
}

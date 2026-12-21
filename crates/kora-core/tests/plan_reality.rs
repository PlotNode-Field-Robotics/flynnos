//! FT-1367: a plan is checked against reality. A problem that is already
//! gone gets a record and no fix; a check that was not answered is never
//! read as yes; a drive taken off in an orderly way is not "dropped".
//! Synthetic data only.

use std::collections::BTreeSet;

use kora_core::Planner;
use kora_core::planner::{
    FIELD_CLEAN_REMOVAL, PlanContext, SuppressReason, Units, confirm_checks_for,
};
use kora_core::wire::{CheckOutcome, Event, Severity, Source, WouldHave};

const DEV: &str = "DV-0";
const T0: i64 = 1_797_000_000_000;

fn failed(unit: &str, t: i64) -> Event {
    Event::new(
        DEV,
        Source::Systemd,
        t,
        Severity::Error,
        format!("{unit}: Failed with result 'exit-code'."),
    )
    .with_unit(unit)
}

fn ctx_with(now_ms: i64, checks: &[(&str, bool)]) -> PlanContext {
    PlanContext {
        now_ms,
        checks: checks.iter().map(|(c, v)| ((*c).to_string(), *v)).collect(),
        ..PlanContext::default()
    }
}

fn unit_failed_plan(p: &mut Planner, e: &Event, c: &PlanContext) -> WouldHave {
    p.plan(e, c)
        .plans
        .into_iter()
        .find(|w| w.playbook == "unit_failed")
        .expect("a plan")
}

fn verbs(w: &WouldHave) -> Vec<String> {
    w.actions.iter().map(ToString::to_string).collect()
}

#[test]
fn the_checks_a_plan_would_need_are_named() {
    let p = Planner::starter().unwrap();
    let e = failed("jellyfin.service", T0);
    let c = ctx_with(T0, &[]);
    let wanted = confirm_checks_for(&p, &e, &c);
    assert_eq!(wanted, vec!["unit_failed:jellyfin.service".to_string()]);
}

#[test]
fn a_problem_that_is_still_there_keeps_its_fix() {
    let mut p = Planner::starter().unwrap();
    let e = failed("jellyfin.service", T0);
    let w = unit_failed_plan(
        &mut p,
        &e,
        &ctx_with(T0, &[("unit_failed:jellyfin.service", true)]),
    );
    assert_eq!(w.preconditions[0].outcome, CheckOutcome::Passed);
    assert!(verbs(&w).contains(&"restart_unit:jellyfin.service".to_string()));
    assert!(w.ready());
}

#[test]
fn a_problem_that_is_gone_gets_a_record_and_no_fix() {
    let mut p = Planner::starter().unwrap();
    let e = failed("jellyfin.service", T0);
    let w = unit_failed_plan(
        &mut p,
        &e,
        &ctx_with(T0, &[("unit_failed:jellyfin.service", false)]),
    );
    assert_eq!(w.preconditions[0].outcome, CheckOutcome::Failed);
    assert_eq!(verbs(&w), vec!["record:unit_failed".to_string()]);
    assert!(!w.ready());
    assert!(
        w.notes.iter().any(|n| n.contains("already gone")),
        "{:?}",
        w.notes
    );
    assert!(!w.escalated);
}

#[test]
fn a_check_nobody_answered_is_never_read_as_yes() {
    let mut p = Planner::starter().unwrap();
    let e = failed("jellyfin.service", T0);
    let w = unit_failed_plan(&mut p, &e, &ctx_with(T0, &[]));
    assert_eq!(w.preconditions[0].outcome, CheckOutcome::NotRun);
    assert!(!w.ready(), "an unanswered check never makes a plan ready");
    // an answer for another unit does not count for this one
    let mut p = Planner::starter().unwrap();
    let w = unit_failed_plan(
        &mut p,
        &e,
        &ctx_with(T0, &[("unit_failed:other.service", true)]),
    );
    assert_eq!(w.preconditions[0].outcome, CheckOutcome::NotRun);
    assert!(!w.ready());
}

#[test]
fn a_gone_problem_uses_no_try_and_a_return_gets_its_full_set() {
    let mut p = Planner::starter().unwrap();
    let gone = ctx_with(T0, &[("unit_failed:jellyfin.service", false)]);
    let e = failed("jellyfin.service", T0);
    let cooldown = 10 * 60 * 1000;
    // five "gone" plans, each after the cooldown: none escalates
    for i in 0..5 {
        let mut c = gone.clone();
        c.now_ms = T0 + i * (cooldown + 1);
        let w = unit_failed_plan(&mut p, &e, &c);
        assert_eq!(verbs(&w), vec!["record:unit_failed".to_string()], "{i}");
        assert!(!w.escalated, "{i}");
    }
    // the problem comes back: a real first try with the fix, not an escalation
    let back = ctx_with(
        T0 + 6 * (cooldown + 1),
        &[("unit_failed:jellyfin.service", true)],
    );
    let w = unit_failed_plan(&mut p, &e, &back);
    assert!(!w.escalated);
    assert!(verbs(&w).contains(&"restart_unit:jellyfin.service".to_string()));
}

#[test]
fn a_gone_problem_still_keeps_the_cooldown() {
    let mut p = Planner::starter().unwrap();
    let e = failed("jellyfin.service", T0);
    let c = ctx_with(T0, &[("unit_failed:jellyfin.service", false)]);
    assert_eq!(p.plan(&e, &c).plans.len(), 1);
    let again = p.plan(&e, &ctx_with(T0 + 1000, &[]));
    assert!(again.plans.is_empty(), "inside the cooldown: one plan only");
}

#[test]
fn a_gone_problem_with_an_unknown_unit_still_says_why_nothing_else() {
    // the unit list is unknown: the fix is out of the plan for that reason,
    // and the gone problem is still a record
    let mut p = Planner::starter().unwrap();
    let e = failed("jellyfin.service", T0);
    let mut c = ctx_with(T0, &[("unit_failed:jellyfin.service", false)]);
    c.units = Units::Known(BTreeSet::new());
    let w = unit_failed_plan(&mut p, &e, &c);
    assert_eq!(verbs(&w), vec!["record:unit_failed".to_string()]);
    assert!(!w.blocked.is_empty());
}

// ---------- the 12-18 USB case ----------

fn usb_drop() -> Event {
    Event::new(
        DEV,
        Source::Kmsg,
        T0,
        Severity::Error,
        "usb 2-1: USB disconnect, device number 3",
    )
    .with_field("uuid", "0000-TEST")
    .with_field("mount", "/mnt/media")
    .with_field("label", "media")
}

fn media_ctx(now: i64) -> PlanContext {
    PlanContext {
        now_ms: now,
        roles: BTreeSet::from(["media_drive".to_string()]),
        ..PlanContext::default()
    }
}

#[test]
fn a_drive_that_dropped_still_gets_its_plan() {
    let mut p = Planner::starter().unwrap();
    let out = p.plan(&usb_drop(), &media_ctx(T0));
    assert!(out.plans.iter().any(|w| w.playbook == "usb_drive_dropped"));
}

#[test]
fn a_drive_taken_off_after_a_clean_unmount_gets_no_plan() {
    let mut p = Planner::starter().unwrap();
    let e = usb_drop().with_field(FIELD_CLEAN_REMOVAL, "yes");
    let out = p.plan(&e, &media_ctx(T0));
    assert!(
        !out.plans.iter().any(|w| w.playbook == "usb_drive_dropped"),
        "{:?}",
        out.plans
    );
    assert!(
        out.suppressed.iter().any(
            |s| s.playbook == "usb_drive_dropped" && s.reason == SuppressReason::OrderlyRemoval
        )
    );
}

#[test]
fn the_orderly_removal_quiet_is_for_the_usb_plan_only() {
    // the field on another kind of event changes nothing
    let mut p = Planner::starter().unwrap();
    let e = failed("jellyfin.service", T0).with_field(FIELD_CLEAN_REMOVAL, "yes");
    let w = unit_failed_plan(&mut p, &e, &ctx_with(T0, &[]));
    assert!(verbs(&w).contains(&"restart_unit:jellyfin.service".to_string()));
}

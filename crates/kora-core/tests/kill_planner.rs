//! Tests for planner mutants the Forge found surviving (FT-1221, FT-1223,
//! FT-1225, FT-1227): the never-touch list across every step shape, flow
//! lookup, and which tracks the planner may forget. Synthetic data only.

use kora_core::planner::{MAX_TRACKS, PlanContext, PlannerState, SuppressReason, Track};
use kora_core::playbook;
use kora_core::wire::{Event, Severity, Source};
use kora_core::{Planner, WouldHave};

const T0: i64 = 1_797_000_000_000;
const DAY: i64 = 86_400_000;

fn app_event() -> Event {
    Event::new("DV-1", Source::App, T0, Severity::Error, "something broke")
}

fn ctx(now_ms: i64) -> PlanContext {
    PlanContext {
        now_ms,
        ..PlanContext::default()
    }
}

/// One playbook `x` on app events with this `pause` and `remedy`.
fn plan_one(pause: &str, remedy: &str) -> WouldHave {
    let text = format!(
        "[playbook.x]\nmatch = {{ source = \"app\" }}\nseverity = \"low\"\nexplain = \"e\"\npause = [{pause}]\nremedy = [{remedy}]\n"
    );
    let pbs = playbook::parse(&text).expect("playbook parses");
    let mut p = Planner::new(pbs, Vec::new());
    let mut out = p.plan(&app_event(), &ctx(T0));
    assert_eq!(out.plans.len(), 1);
    out.plans.remove(0)
}

fn never_touch(w: &WouldHave) -> bool {
    w.blocked.iter().any(|b| b.contains("never-touch"))
}

#[test]
fn a_unit_verb_on_a_never_touch_unit_is_blocked() {
    for verb in [
        "restart_unit",
        "start_unit",
        "stop_unit",
        "reset_failed_unit",
    ] {
        let w = plan_one("", &format!("\"{verb}:kvmd.service\""));
        assert!(never_touch(&w), "{verb}: {:?}", w.blocked);
        assert!(!w.ready(), "{verb}");
    }
    // Another unit is fine.
    let w = plan_one("", "\"restart_unit:sonarr.service\"");
    assert!(w.blocked.is_empty(), "{:?}", w.blocked);
    assert!(w.ready());
}

#[test]
fn pausing_a_never_touch_unit_is_blocked() {
    let w = plan_one("\"unit:kvmd.service\"", "\"restart_unit:sonarr.service\"");
    assert!(never_touch(&w), "{:?}", w.blocked);
    assert!(!w.ready());
    // Pausing another unit is fine.
    let w = plan_one("\"unit:sonarr.service\"", "\"restart_unit:radarr.service\"");
    assert!(w.blocked.is_empty(), "{:?}", w.blocked);
}

#[test]
fn only_a_unit_pause_names_a_unit() {
    // A paused container or torrent client is not a unit: even with a name
    // that starts like a never-touch unit, it is not blocked.
    for pause in ["\"docker:kvmd\"", "\"torrents:kvmd\""] {
        let w = plan_one(pause, "\"restart_unit:sonarr.service\"");
        assert!(w.blocked.is_empty(), "{pause}: {:?}", w.blocked);
        assert!(w.ready(), "{pause}");
    }
}

#[test]
fn a_flow_is_found_by_name() {
    let p = Planner::starter().expect("the starter pack loads");
    let f = p.flow("nuc_media").expect("the nuc_media flow");
    assert_eq!(f.name, "nuc_media");
    assert!(p.flow("no_such_flow").is_none());
}

/// Two playbooks with different budgets; `b` allows 5 tries.
fn two_playbooks() -> Planner {
    let text = "\
[playbook.a]
match = { source = \"journal\" }
severity = \"low\"
explain = \"e\"
remedy = [\"restart_unit:x.service\"]
max_tries = 1
cooldown = \"1m\"

[playbook.b]
match = { source = \"app\" }
severity = \"low\"
explain = \"e\"
remedy = [\"restart_unit:y.service\"]
max_tries = 5
cooldown = \"1m\"
";
    Planner::new(playbook::parse(text).expect("parses"), Vec::new())
}

fn full_state(playbook: &str, tries: u32) -> PlannerState {
    let mut state = PlannerState::default();
    for i in 0..MAX_TRACKS {
        state.tracks.insert(
            format!("{playbook}|old-{i:05}"),
            Track {
                last_ms: T0 + i as i64,
                tries,
            },
        );
    }
    state
}

#[test]
fn a_track_with_all_its_tries_used_but_not_escalated_can_be_forgotten() {
    // `b` allows 5 tries. A track at exactly 5 is not escalated (escalated
    // means more than max_tries), so once it has been quiet long enough it
    // is idle and makes room; and it is judged by `b`'s own budget, not by
    // another playbook's (`a` allows 1).
    for tries in [3, 5] {
        let mut p = two_playbooks();
        p.set_state(full_state("b", tries)).expect("state");
        let out = p.plan(&app_event(), &ctx(T0 + 10 * DAY));
        assert!(
            out.suppressed
                .iter()
                .all(|s| s.reason != SuppressReason::StateFull),
            "tries {tries}: {:?}",
            out.suppressed
        );
        assert_eq!(out.plans.len(), 1, "tries {tries}");
        assert!(
            !p.state().tracks.contains_key("b|old-00000"),
            "tries {tries}: the oldest idle track went"
        );
    }
}

#[test]
fn an_escalated_track_is_never_forgotten() {
    // One past the budget: escalated, however old.
    let mut p = two_playbooks();
    p.set_state(full_state("b", 6)).expect("state");
    let out = p.plan(&app_event(), &ctx(T0 + 3650 * DAY));
    assert!(out.plans.is_empty());
    assert!(
        out.suppressed
            .iter()
            .any(|s| s.reason == SuppressReason::StateFull)
    );
    assert!(p.state().tracks.contains_key("b|old-00000"));
}

#[test]
fn a_track_still_inside_its_quiet_period_is_kept() {
    // Quiet for less than a day: not idle, so the new key is refused.
    let mut p = two_playbooks();
    p.set_state(full_state("b", 1)).expect("state");
    let out = p.plan(&app_event(), &ctx(T0 + MAX_TRACKS as i64 + DAY / 2));
    assert!(out.plans.is_empty());
    assert!(
        out.suppressed
            .iter()
            .any(|s| s.reason == SuppressReason::StateFull)
    );
}

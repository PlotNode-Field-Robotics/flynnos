//! What may run (FT-1371, FT-830): the planner holds back what the helper
//! refuses, on a PiKVM and everywhere. Synthetic data only.

use kora_core::allow::{
    HELPER_VERBS, NEVER_TOUCH_UNITS, PIKVM_UNSAFE_VERBS, step_can_run, unit_never_touched,
};
use kora_core::planner::{HELD_EXPECT, PlanContext, RECORD_ONLY_NOTE};
use kora_core::playbook;
use kora_core::wire::{Event, Severity, Source, Step};
use kora_core::{DependencyMap, Planner, WouldHave};

const T0: i64 = 1_797_000_000_000;

fn app_event() -> Event {
    Event::new("DV-1", Source::App, T0, Severity::Error, "something broke")
}

fn plan_one(remedy: &str, ctx: &PlanContext) -> WouldHave {
    let text = format!(
        "[playbook.x]\nmatch = {{ source = \"app\" }}\nseverity = \"low\"\nexplain = \"e\"\nremedy = [{remedy}]\n"
    );
    let pbs = playbook::parse(&text).expect("playbook parses");
    let mut p = Planner::new(pbs, Vec::new());
    p.plan(&app_event(), ctx).plans.remove(0)
}

fn verbs(w: &WouldHave) -> Vec<String> {
    w.actions.iter().map(ToString::to_string).collect()
}

#[test]
fn a_pikvm_never_plans_a_reboot_or_an_upgrade() {
    // the role on the event, or anywhere in the device's map
    let on_event = PlanContext {
        now_ms: T0,
        roles: ["pikvm".to_string()].into(),
        ..PlanContext::default()
    };
    let map = DependencyMap::parse(
        "[node.msd]\nkind = \"mount\"\nmatch = [\"mount=/x\"]\nroles = [\"pikvm\"]\n",
    )
    .expect("map");
    let on_device = PlanContext {
        now_ms: T0,
        device_roles: map.all_roles(),
        ..PlanContext::default()
    };
    assert!(on_device.roles.is_empty());
    for verb in PIKVM_UNSAFE_VERBS {
        assert!(!HELPER_VERBS.contains(verb), "{verb}");
        for ctx in [&on_event, &on_device] {
            let w = plan_one(&format!("\"{verb}\", \"record:x\""), ctx);
            assert_eq!(verbs(&w), ["record:x"], "{verb}");
            assert!(w.blocked.iter().any(|b| b.contains("PiKVM")), "{verb}");
            assert!(!w.ready(), "{verb}");
        }
    }
}

#[test]
fn a_never_touch_unit_is_taken_out_of_the_plan() {
    let ctx = PlanContext {
        now_ms: T0,
        ..PlanContext::default()
    };
    for prefix in NEVER_TOUCH_UNITS {
        let unit = if prefix.ends_with(['.', '@']) {
            format!("{prefix}service")
        } else {
            format!("{prefix}.service")
        };
        assert!(unit_never_touched(&unit), "{unit}");
    }
    for unit in ["ssh.service", "tentacle.service", "reboot.target"] {
        let remedy = format!("\"restart_unit:{unit}\", \"verify:unit_active:{unit}\"");
        let w = plan_one(&remedy, &ctx);
        assert!(w.actions.is_empty(), "{unit}: {:?}", w.actions);
        assert!(
            w.blocked.iter().any(|b| b.contains("never-touch")),
            "{unit}"
        );
        assert_eq!(w.expected, HELD_EXPECT, "{unit}");
    }
}

/// The device's own texts, word for word: a held unit promises nothing, and
/// the ask for a person speaks of reports, never of tries.
#[test]
fn the_texts_of_a_held_unit_and_of_an_ask() {
    let mut p = Planner::starter().expect("the pack");
    let ask = |p: &mut Planner, unit: &str| {
        let mut last = None;
        for i in 0..8 {
            let now_ms = T0 + i * 3_600_000;
            let msg = format!("{unit}: Failed with result 'exit-code'.");
            let e =
                Event::new("DV-1", Source::Systemd, now_ms, Severity::Error, msg).with_unit(unit);
            let ctx = PlanContext {
                now_ms,
                ..PlanContext::default()
            };
            let w = p
                .plan(&e, &ctx)
                .plans
                .into_iter()
                .find(|w| w.playbook == "unit_failed");
            if let Some(w) = w {
                if i == 0 {
                    let want = if unit == "dbus.service" {
                        HELD_EXPECT.to_string()
                    } else {
                        format!("{unit} is active again")
                    };
                    assert_eq!(w.expected, want);
                }
                if w.escalated {
                    last = Some(w);
                    break;
                }
            }
        }
        last.expect("asks for a person")
    };
    for unit in ["dbus.service", "nightly.service"] {
        let w = ask(&mut p, unit);
        assert_eq!(w.expected, HELD_EXPECT, "{unit}");
        assert!(
            w.notes
                .iter()
                .any(|n| n == "reported 3 times and still happening; escalating"),
            "{:?}",
            w.notes
        );
        assert!(
            w.notes.iter().all(|n| !n.contains("tried")),
            "{:?}",
            w.notes
        );
    }
}

#[test]
fn a_step_the_helper_does_not_know_blocks_the_plan() {
    let ctx = PlanContext {
        now_ms: T0,
        ..PlanContext::default()
    };
    let w = plan_one("\"spool_compact\"", &ctx);
    assert!(
        w.blocked.iter().any(|b| b.contains("cannot run")),
        "{:?}",
        w.blocked
    );
    assert!(!w.ready());
    assert!(!step_can_run(&Step::new("verify", &["http_ok", "x"])));
    assert!(step_can_run(&Step::new(
        "verify",
        &["unit_active", "a.service"]
    )));
    assert!(step_can_run(&Step::new("ticket", &["fingerprint"])));
}

#[test]
fn the_record_only_playbooks_hold_a_record_and_say_so() {
    let mut p = Planner::starter().expect("the pack");
    let marked: Vec<String> = p
        .playbooks()
        .iter()
        .filter(|pb| pb.count_returns)
        .map(|pb| pb.id.clone())
        .collect();
    assert_eq!(marked.len(), 10, "{marked:?}");
    for pb in p.playbooks().iter().filter(|pb| pb.count_returns) {
        assert!(pb.pause.is_empty(), "{}", pb.id);
        assert!(pb.remedy.iter().all(|s| s.verb == "record"), "{}", pb.id);
    }
    let e = Event::new(
        "DV-1",
        Source::App,
        T0,
        Severity::Error,
        "jellyfin http check failed: connection refused",
    );
    let ctx = PlanContext {
        now_ms: T0,
        ..PlanContext::default()
    };
    let w = p.plan(&e, &ctx).plans.remove(0);
    assert_eq!(verbs(&w), ["record:jellyfin_down"]);
    assert!(
        w.notes.iter().any(|n| n == RECORD_ONLY_NOTE),
        "{:?}",
        w.notes
    );
    assert!(w.blocked.is_empty(), "{:?}", w.blocked);
}

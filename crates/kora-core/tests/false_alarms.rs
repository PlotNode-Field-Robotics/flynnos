//! Fewer false and repeated suggestions (FT-1559, FT-1565, FT-1567,
//! FT-1579). Synthetic data only.

use std::collections::BTreeSet;

use kora_core::detect::{ChangePoint, Direction, Finding};
use kora_core::drain::{Change, Drain, template_id};
use kora_core::{Event, Planner, Severity, Source};

const T0: i64 = 1_800_000_000_000;

fn matched(e: &Event) -> Vec<String> {
    Planner::starter()
        .unwrap()
        .playbooks()
        .iter()
        .filter(|p| p.matcher.matches(e, &BTreeSet::new()))
        .map(|p| p.id.clone())
        .collect()
}

// ---------- FT-1559 ----------

fn trend(subject: &str, eta_ms: i64) -> Event {
    Finding::Trend {
        metric: "disk_used_pct".into(),
        subject: subject.into(),
        threshold: 95.0,
        eta_ms,
    }
    .to_event("DV-0", T0)
}

#[test]
fn a_new_eta_is_the_same_trend_and_another_disk_is_not() {
    let a = trend("/mnt/one", 34_200_000);
    let b = trend("/mnt/one", 30_600_000);
    assert_ne!(a.message, b.message, "the numbers stay in the message");
    assert_eq!(a.fingerprint, b.fingerprint);
    assert_ne!(a.fingerprint, trend("/mnt/two", 34_200_000).fingerprint);
}

#[test]
fn a_change_finding_keeps_one_fingerprint_per_subject_and_direction() {
    let change = |baseline: f64, direction| {
        Finding::Change {
            metric: "smart_reallocated".into(),
            subject: "drive-a".into(),
            point: ChangePoint {
                direction,
                index: 9,
                baseline,
            },
        }
        .to_event("DV-0", T0)
        .fingerprint
    };
    assert_eq!(change(1.0, Direction::Up), change(2.5, Direction::Up));
    assert_ne!(change(1.0, Direction::Up), change(1.0, Direction::Down));
}

// ---------- FT-1565 ----------

fn die(exit: Option<&str>) -> Event {
    let mut e = Event::new(
        "DV-0",
        Source::Docker,
        T0,
        Severity::Notice,
        "container die web",
    )
    .with_container("web")
    .with_field("action", "die");
    if let Some(c) = exit {
        e = e.with_field("exit_code", c);
    }
    e
}

fn died(e: &Event) -> bool {
    matched(e).iter().any(|p| p == "container_died")
}

#[test]
fn a_clean_exit_is_not_a_dead_container_and_a_failing_one_is() {
    assert!(!died(&die(Some("0"))));
    assert!(died(&die(Some("1"))));
    assert!(died(&die(Some("137"))));
    assert!(died(&die(Some("143"))), "nobody asked for this stop");
    assert!(died(&die(None)), "no exit code is not a clean one");
    assert!(!died(&die(Some("143")).with_field("requested_stop", "yes")));
    assert!(!died(&die(Some("137")).with_field("recreated", "yes")));
}

// ---------- FT-1579 ----------

#[test]
fn a_macs_memory_trend_matches_no_playbook() {
    let e = Finding::Trend {
        metric: "mem_used_pct".into(),
        subject: "memory".into(),
        threshold: 95.0,
        eta_ms: 3_600_000,
    }
    .to_event("DV-0", T0);
    assert!(matched(&e).iter().any(|p| p == "memory_leak_trend"));
    assert!(matched(&e.with_field("os", "macos")).is_empty());
}

// ---------- FT-1567 ----------

#[test]
fn a_template_that_generalises_keeps_its_id() {
    let mut d = Drain::default();
    let first = d.add("worker alpha finished the job");
    let second = d.add("worker beta finished the job");
    assert_eq!(second.change, Change::Updated);
    assert_eq!(second.id, first.id);
    assert_ne!(second.template, first.template);
    assert_eq!(
        d.match_line("worker gamma finished the job").unwrap().id,
        first.id
    );
    let back = Drain::from_json(&d.to_json().unwrap()).unwrap();
    assert_eq!(back.clusters()[0].id(), first.id, "a restart keeps it");
}

#[test]
fn two_clusters_never_share_an_id() {
    let mut d = Drain::default();
    d.add("aa bb cc dd ee");
    // generalise the first cluster away from its first text
    d.add("aa bb xx yy ee");
    d.add("aa bb pp qq rr");
    // its first text again starts a new cluster if it no longer matches
    d.add("aa bb cc dd ee");
    for i in 0..40 {
        d.add(&format!("aa bb k{i}x m{i}y n{i}z"));
        d.add("aa bb cc dd ee");
    }
    let ids: BTreeSet<String> = d.clusters().iter().map(|c| c.id()).collect();
    assert_eq!(ids.len(), d.clusters().len());
}

#[test]
fn state_saved_without_ids_loads_with_the_ids_it_reported() {
    let mut d = Drain::default();
    d.add("worker alpha finished the job");
    d.add("worker beta finished the job");
    d.add("disk is nearly full");
    let mut v: serde_json::Value = serde_json::from_str(&d.to_json().unwrap()).unwrap();
    for c in v["clusters"].as_array_mut().unwrap() {
        c.as_object_mut().unwrap().remove("id");
    }
    let old = Drain::from_json(&v.to_string()).unwrap();
    for c in old.clusters() {
        assert_eq!(c.id(), template_id(&c.template()));
    }
}

#[test]
fn old_state_with_two_equal_templates_gets_two_ids() {
    let mut d = Drain::default();
    d.add("disk is nearly full");
    d.add("a quite different line of seven whole words");
    let mut v: serde_json::Value = serde_json::from_str(&d.to_json().unwrap()).unwrap();
    let tokens = v["clusters"][0]["tokens"].clone();
    for c in v["clusters"].as_array_mut().unwrap() {
        c["tokens"] = tokens.clone();
        c.as_object_mut().unwrap().remove("id");
    }
    let old = Drain::from_json(&v.to_string()).unwrap();
    assert_ne!(old.clusters()[0].id(), old.clusters()[1].id());
}

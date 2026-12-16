//! kora-core: the watcher grant request and `Batch::check_with` (FT-821 W2).
//! All device ids are synthetic.

use std::collections::BTreeMap;

use kora_core::batch::{BATCH_DOMAIN, BATCH_V, Batch, MAX_SKEW_MS};
use kora_core::grant::{
    GRANT_DOMAIN, GRANT_PATH, GRANT_V, Grant, MAX_SUBJECTS, SCOPES, signed_message,
};
use kora_core::wire::{
    Evidence, HEARTBEAT_V, Heartbeat, Mode, Severity, Source, Step, Urgency, WOULD_HAVE_V,
    WouldHave,
};
use kora_core::{Event, Order};

const NOW: i64 = 1_800_000_000_000;

fn grant() -> Grant {
    Grant {
        v: GRANT_V,
        watcher: "DV-900".into(),
        subjects: vec!["DV-901".into(), "DV-902".into()],
        scopes: vec!["probe".into(), "ha_state".into()],
        made_ms: NOW,
    }
}

fn refused(g: &Grant) -> String {
    g.check(NOW).expect_err("should be refused")
}

#[test]
fn a_good_grant_passes_and_round_trips() {
    let g = grant();
    g.check(NOW).expect("ok");
    let json = serde_json::to_string(&g).expect("json");
    assert_eq!(serde_json::from_str::<Grant>(&json).expect("back"), g);
    assert!(g.covers("DV-901"));
    assert!(!g.covers("DV-900"));
    assert!(!g.covers("DV-9"));
    // Every listed scope is accepted.
    let mut all = grant();
    all.scopes = SCOPES.iter().map(|s| s.to_string()).collect();
    all.check(NOW).expect("all scopes");
}

#[test]
fn the_domain_tag_is_its_own() {
    assert_eq!(GRANT_DOMAIN, b"kora-grant/1\n");
    assert_ne!(GRANT_DOMAIN, BATCH_DOMAIN);
    assert!(!GRANT_DOMAIN.starts_with(BATCH_DOMAIN) && !BATCH_DOMAIN.starts_with(GRANT_DOMAIN));
    assert_eq!(GRANT_PATH, "/kora/v1/grant");
    let body = br#"{"v":1}"#;
    let m = signed_message(body);
    assert!(m.starts_with(GRANT_DOMAIN));
    assert!(m.ends_with(body));
    assert_eq!(m.len(), GRANT_DOMAIN.len() + body.len());
}

#[test]
fn unknown_fields_are_refused() {
    let json = r#"{"v":1,"watcher":"DV-900","subjects":["DV-901"],"scopes":["probe"],
        "made_ms":0,"act":true}"#;
    assert!(serde_json::from_str::<Grant>(json).is_err());
}

#[test]
fn bad_shapes_are_refused() {
    let mut g = grant();
    g.v = 2;
    assert!(refused(&g).contains("version"));

    let mut g = grant();
    g.watcher = "arcade".into();
    refused(&g);

    let mut g = grant();
    g.subjects.clear();
    refused(&g);

    let mut g = grant();
    g.subjects = (0..=MAX_SUBJECTS)
        .map(|i| format!("DV-{}", 1000 + i))
        .collect();
    refused(&g);

    let mut g = grant();
    g.subjects.push("living-room".into());
    refused(&g);

    let mut g = grant();
    g.subjects.push("DV-900".into());
    assert!(refused(&g).contains("itself"));

    let mut g = grant();
    g.subjects.push("DV-901".into());
    assert!(refused(&g).contains("twice"));

    let mut g = grant();
    g.scopes.clear();
    refused(&g);

    for bad in ["act", "order", "adb_command", "PROBE", ""] {
        let mut g = grant();
        g.scopes.push(bad.into());
        assert!(refused(&g).contains("scope list"), "{bad}");
    }

    let mut g = grant();
    g.scopes.push("probe".into());
    assert!(refused(&g).contains("twice"));

    let mut g = grant();
    g.made_ms = NOW - MAX_SKEW_MS - 1;
    refused(&g);
    g.made_ms = NOW + MAX_SKEW_MS + 1;
    refused(&g);
}

#[test]
fn errors_never_echo_request_content() {
    let mut g = grant();
    g.subjects.push("DV-1<script>".into());
    assert!(!refused(&g).contains("script"));
    let mut g = grant();
    g.scopes.push("secret-scope-canary".into());
    assert!(!refused(&g).contains("canary"));
}

// ---------------------------------------------------------- check_with

fn ev(device: &str) -> Event {
    Event::new(
        device,
        Source::Network,
        NOW,
        Severity::Warning,
        "unreachable",
    )
}

fn hb(device: &str) -> Heartbeat {
    Heartbeat {
        v: HEARTBEAT_V,
        device: device.into(),
        time_ms: NOW,
        seq: 1,
        tentacle_version: "0.0.0-test".into(),
        interval_ms: 60_000,
        uptime_s: 1,
        spool_depth: 0,
        spool_dropped: 0,
        collectors: BTreeMap::new(),
    }
}

fn wh(device: &str) -> WouldHave {
    WouldHave {
        v: WOULD_HAVE_V,
        id: "wh-1".into(),
        device: device.into(),
        playbook: "test".into(),
        mode: Mode::Warn,
        at_ms: NOW,
        key: "k".into(),
        urgency: Urgency::Urgent,
        explain: "x".into(),
        trigger: Evidence::of(&ev(device)),
        preconditions: vec![],
        actions: vec![Step::new("restart_unit", &["example.service"])],
        expected: "y".into(),
        attempt: 1,
        escalated: false,
        blocked: vec![],
        notes: vec![],
    }
}

fn batch() -> Batch {
    Batch {
        v: BATCH_V,
        device: "DV-900".into(),
        batch_id: "b-1".into(),
        sent_ms: NOW,
        events: vec![ev("DV-900")],
        heartbeats: vec![hb("DV-900")],
        would_haves: vec![],
    }
}

#[test]
fn events_about_a_subject_need_the_grant() {
    let subjects = grant().subjects;
    let mut b = batch();
    b.events.push(ev("DV-901"));
    // Without a grant it is refused as today, with the same message.
    assert_eq!(
        b.check(NOW).expect_err("no grant"),
        "event 1 is about another device"
    );
    assert!(b.check_with::<&str>(NOW, &[]).is_err());
    // With the grant's subjects it is taken.
    b.check_with(NOW, &subjects).expect("subject event");
    // A device outside the grant is still refused.
    b.events.push(ev("DV-903"));
    assert_eq!(
        b.check_with(NOW, &subjects).expect_err("not a subject"),
        "event 2 is about another device"
    );
}

#[test]
fn a_subject_never_gets_a_heartbeat_or_a_would_have() {
    let subjects = grant().subjects;
    let mut b = batch();
    b.heartbeats.push(hb("DV-901"));
    assert_eq!(
        b.check_with(NOW, &subjects).expect_err("subject heartbeat"),
        "heartbeat 1 is about another device"
    );

    let mut b = batch();
    b.would_haves.push(wh("DV-900"));
    b.check_with(NOW, &subjects).expect("own would-have");
    b.would_haves.push(wh("DV-902"));
    assert_eq!(
        b.check_with(NOW, &subjects)
            .expect_err("subject would-have"),
        "would_have 1 is about another device"
    );
}

#[test]
fn a_batch_is_still_its_own_devices() {
    // Naming a subject as the batch's device changes nothing: the batch
    // check doesn't know keys, and Kora still ties the batch device to the
    // key. Subjects only widen events, and the own-device rule stands.
    let subjects = ["DV-901"];
    let mut b = batch();
    b.check_with(NOW, &subjects).expect("plain batch");
    b.sent_ms = NOW - MAX_SKEW_MS - 1;
    assert!(b.check_with(NOW, &subjects).is_err());
}

#[test]
fn a_grant_body_is_never_an_order() {
    // A grant body doesn't parse as an order, nor a batch as a grant.
    let body = serde_json::to_vec(&grant()).expect("json");
    assert!(serde_json::from_slice::<Order>(&body).is_err());
    let b = serde_json::to_vec(&batch()).expect("json");
    assert!(serde_json::from_slice::<Grant>(&b).is_err());
}

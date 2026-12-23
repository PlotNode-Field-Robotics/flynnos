//! kora-core: the watcher grant request and `Batch::check_with` (FT-821 W2,
//! W3).
//! All device ids are synthetic.

use std::collections::BTreeMap;

use kora_core::batch::{BATCH_DOMAIN, BATCH_V, Batch, MAX_SKEW_MS, valid_device};
use kora_core::grant::{
    GRANT_DOMAIN, GRANT_PATH, GRANT_V, Grant, MAX_SUBJECTS, SCOPES, scope_for, signed_message,
};
use kora_core::wire::{
    Evidence, HEARTBEAT_V, Heartbeat, Mode, ORDER_DOMAIN, Severity, Source, Step, Urgency,
    WOULD_HAVE_V, WouldHave,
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
    for other in [BATCH_DOMAIN, ORDER_DOMAIN] {
        assert_ne!(GRANT_DOMAIN, other);
        assert!(!GRANT_DOMAIN.starts_with(other) && !other.starts_with(GRANT_DOMAIN));
    }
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

/// Each bad shape is refused by the rule meant for it: the message is
/// compared whole, so a different rule firing first fails the test.
#[test]
fn bad_shapes_are_refused() {
    fn with(f: impl FnOnce(&mut Grant)) -> String {
        let mut g = grant();
        f(&mut g);
        refused(&g)
    }
    assert_eq!(with(|g| g.v = 2), "unknown grant version 2");
    let watcher = "watcher must be a FlynnOS device id like DV-6";
    assert_eq!(with(|g| g.watcher = "arcade".into()), watcher);
    assert_eq!(with(|g| g.watcher = "DV-0900".into()), watcher);
    let count = format!("a grant names 1 to {MAX_SUBJECTS} subjects");
    assert_eq!(with(|g| g.subjects.clear()), count);
    assert_eq!(
        with(|g| {
            g.subjects = (0..=MAX_SUBJECTS)
                .map(|i| format!("DV-{}", 1000 + i))
                .collect()
        }),
        count
    );
    assert_eq!(
        with(|g| g.subjects.push("living-room".into())),
        "subject 2 is not a FlynnOS device id"
    );
    assert_eq!(
        with(|g| g.subjects.push("DV-900".into())),
        "a watcher can't watch itself"
    );
    assert_eq!(
        with(|g| g.subjects.push("DV-901".into())),
        "subject 2 is named twice"
    );
    assert_eq!(
        with(|g| g.scopes.clear()),
        "a grant names at least one scope"
    );
    for bad in ["act", "order", "adb_command", "PROBE", ""] {
        assert_eq!(
            with(|g| g.scopes.push(bad.into())),
            "scope 2 is not on the scope list",
            "{bad}"
        );
    }
    assert_eq!(
        with(|g| g.scopes.push("probe".into())),
        "scope 2 is named twice"
    );
    let skew = "made_ms is too far from Kora's clock";
    assert_eq!(with(|g| g.made_ms = NOW - MAX_SKEW_MS - 1), skew);
    assert_eq!(with(|g| g.made_ms = NOW + MAX_SKEW_MS + 1), skew);
}

/// `DV-007` and `DV-7` can't both name one device: only the canonical
/// spelling is a device id, so the one-grant-per-subject rule can't be
/// dodged by spelling a subject two ways.
#[test]
fn device_ids_have_one_spelling() {
    assert!(valid_device("DV-7"));
    assert!(valid_device("DV-10"));
    for bad in [
        "DV-007", "DV-07", "DV-0", "DV-00", "DV--7", "DV-+7", "DV-7 ",
    ] {
        assert!(!valid_device(bad), "{bad}");
    }
    assert_eq!(
        with_subject("DV-0901"),
        "subject 2 is not a FlynnOS device id"
    );
}

fn with_subject(s: &str) -> String {
    let mut g = grant();
    g.subjects.push(s.into());
    refused(&g)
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
        parked: 0,
        held: 0,
        collectors: BTreeMap::new(),
        units: None,
        state: None,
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
    let g = grant();
    let mut b = batch();
    b.events.push(ev("DV-901"));
    // Without a grant it is refused as before, with the same message.
    assert_eq!(
        b.check(NOW).expect_err("no grant"),
        "event 1 is about another device"
    );
    assert_eq!(
        b.check_with(NOW, None).expect_err("no grant"),
        "event 1 is about another device"
    );
    // With the grant it is taken.
    b.check_with(NOW, Some(&g)).expect("subject event");
    // A device outside the grant is still refused.
    b.events.push(ev("DV-903"));
    assert_eq!(
        b.check_with(NOW, Some(&g)).expect_err("not a subject"),
        "event 2 is about another device"
    );
}

#[test]
fn a_grant_for_another_watcher_widens_nothing() {
    // The grant must be the batch device's own: another watcher's grant
    // naming the same subject doesn't let this batch speak about it.
    let mut other = grant();
    other.watcher = "DV-800".into();
    let mut b = batch();
    b.events.push(ev("DV-901"));
    assert_eq!(
        b.check_with(NOW, Some(&other)).expect_err("not its grant"),
        "event 1 is about another device"
    );
}

#[test]
fn event_sources_are_bound_to_the_granted_scopes() {
    assert_eq!(scope_for(Source::Network), Some("probe"));
    assert_eq!(scope_for(Source::App), Some("ha_state"));
    assert_eq!(scope_for(Source::Metrics), Some("adb"));
    // Every scope is reachable from exactly one source, and every other
    // source maps to none.
    for scope in SCOPES {
        let from: Vec<Source> = Source::ALL
            .into_iter()
            .filter(|s| scope_for(*s) == Some(*scope))
            .collect();
        assert_eq!(from.len(), 1, "{scope}");
    }
    for s in [
        Source::Journal,
        Source::Kmsg,
        Source::Udev,
        Source::Systemd,
        Source::Docker,
        Source::Smart,
        Source::Packages,
    ] {
        assert_eq!(scope_for(s), None, "{s:?}");
    }

    // The grant holds probe and ha_state, not adb.
    let g = grant();
    assert!(g.allows(Source::Network) && g.allows(Source::App));
    assert!(!g.allows(Source::Metrics) && !g.allows(Source::Journal));
    let about = |src: Source| {
        let mut b = batch();
        b.events
            .push(Event::new("DV-901", src, NOW, Severity::Warning, "x"));
        b.check_with(NOW, Some(&g))
    };
    about(Source::Network).expect("probe");
    about(Source::App).expect("ha_state");
    for src in [
        Source::Metrics,
        Source::Journal,
        Source::Systemd,
        Source::Packages,
    ] {
        assert_eq!(
            about(src).expect_err("not granted"),
            "event 1 has a source its watcher grant does not allow",
            "{src:?}"
        );
    }
    // The watcher's own events are not bound to scopes.
    let mut b = batch();
    b.events.push(Event::new(
        "DV-900",
        Source::Journal,
        NOW,
        Severity::Info,
        "x",
    ));
    b.check_with(NOW, Some(&g)).expect("own journal event");
}

#[test]
fn a_subject_never_gets_a_heartbeat_or_a_would_have() {
    let g = grant();
    let mut b = batch();
    b.heartbeats.push(hb("DV-901"));
    assert_eq!(
        b.check_with(NOW, Some(&g)).expect_err("subject heartbeat"),
        "heartbeat 1 is about another device"
    );

    let mut b = batch();
    b.would_haves.push(wh("DV-900"));
    b.check_with(NOW, Some(&g)).expect("own would-have");
    b.would_haves.push(wh("DV-902"));
    assert_eq!(
        b.check_with(NOW, Some(&g)).expect_err("subject would-have"),
        "would_have 1 is about another device"
    );
}

#[test]
fn a_grant_keeps_every_other_batch_rule() {
    // A grant widens only which device an event may be about: the rest of
    // the batch check (here the clock skew) still applies.
    let g = grant();
    let mut b = batch();
    b.check_with(NOW, Some(&g)).expect("plain batch");
    b.sent_ms = NOW - MAX_SKEW_MS - 1;
    assert_eq!(
        b.check_with(NOW, Some(&g)).expect_err("skew"),
        "sent_ms is too far from Kora's clock"
    );
}

#[test]
fn a_batch_body_can_not_carry_its_own_grant() {
    // The subjects come from Kora's stored grant only: a batch that tries
    // to name its own subjects or grant doesn't parse.
    let mut v = serde_json::to_value(batch()).expect("json");
    v["subjects"] = serde_json::json!(["DV-901"]);
    assert!(serde_json::from_value::<Batch>(v).is_err());
    let mut v = serde_json::to_value(batch()).expect("json");
    v["grant"] = serde_json::to_value(grant()).expect("json");
    assert!(serde_json::from_value::<Batch>(v).is_err());
}

#[test]
fn a_grant_body_is_never_an_order() {
    // A grant body doesn't parse as an order, nor a batch as a grant.
    let body = serde_json::to_vec(&grant()).expect("json");
    assert!(serde_json::from_slice::<Order>(&body).is_err());
    let b = serde_json::to_vec(&batch()).expect("json");
    assert!(serde_json::from_slice::<Grant>(&b).is_err());
}

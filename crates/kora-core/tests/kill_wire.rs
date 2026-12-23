//! Tests aimed at the cargo-mutants survivors in `wire.rs` (FT-1170): each
//! asserts a limit on both sides, a match arm, or a message. Synthetic data.

use kora_core::wire::{
    CollectorState, Event, Heartbeat, MAX_FIELD_KEY, MAX_FIELD_VALUE, MAX_FIELDS, MAX_ID,
    MAX_MESSAGE, Mode, Order, Severity, Source, Step,
};

fn event() -> Event {
    Event::new("DV-1", Source::Journal, 0, Severity::Info, "x")
}

#[test]
fn limits_have_their_documented_values() {
    assert_eq!(MAX_MESSAGE, 16384);
    assert_eq!(MAX_FIELDS, 64);
    assert_eq!(MAX_FIELD_KEY, 64);
    assert_eq!(MAX_FIELD_VALUE, 1024);
    assert_eq!(MAX_ID, 256);
}

#[test]
fn syslog_priorities_map_to_severities() {
    let want = [
        (0, Severity::Critical),
        (1, Severity::Critical),
        (2, Severity::Critical),
        (3, Severity::Error),
        (4, Severity::Warning),
        (5, Severity::Notice),
        (6, Severity::Info),
        (7, Severity::Debug),
        (200, Severity::Debug),
    ];
    for (p, s) in want {
        assert_eq!(Severity::from_syslog(p), s, "priority {p}");
    }
}

#[test]
fn field_reads_each_own_value() {
    let mut e = Event::new("DV-9", Source::Journal, 0, Severity::Info, "the message")
        .with_unit("a.service")
        .with_container("web")
        .with_template("t-1")
        .with_field("pid", "42");
    assert_eq!(e.field("unit"), Some("a.service"));
    assert_eq!(e.field("container"), Some("web"));
    assert_eq!(e.field("device"), Some("DV-9"));
    assert_eq!(e.field("template"), Some("t-1"));
    assert_eq!(e.field("message"), Some("the message"));
    assert_eq!(e.field("fingerprint"), Some(e.fingerprint.as_str()));
    assert!(e.field("fingerprint").is_some_and(|f| f.starts_with("fp-")));
    assert_eq!(e.field("pid"), Some("42"));
    assert_eq!(e.field("nothing"), None);
    // A field named like an own value does not shadow it.
    e.fields.insert("device".into(), "other".into());
    assert_eq!(e.field("device"), Some("DV-9"));
}

#[test]
fn a_message_may_be_exactly_the_limit_and_no_longer() {
    let mut e = event();
    e.message = "a".repeat(MAX_MESSAGE);
    assert!(e.check().is_ok());
    e.message.push('a');
    let err = e.check().expect_err("too long");
    assert_eq!(err.message, "message too long");
}

#[test]
fn an_event_may_hold_exactly_max_fields() {
    let mut e = event();
    for i in 0..MAX_FIELDS {
        e.fields.insert(format!("k{i}"), "v".into());
    }
    assert!(e.check().is_ok());
    e.fields.insert("one-more".into(), "v".into());
    assert_eq!(e.check().expect_err("many").message, "too many fields");
}

#[test]
fn field_keys_and_values_are_limited() {
    let mut e = event();
    e.fields.insert("k".repeat(MAX_FIELD_KEY), "v".into());
    assert!(e.check().is_ok());
    let mut e = event();
    e.fields.insert("k".repeat(MAX_FIELD_KEY + 1), "v".into());
    assert_eq!(
        e.check().expect_err("long key").message,
        "bad field key length"
    );
    // An empty key is refused although it is not too long.
    let mut e = event();
    e.fields.insert(String::new(), "v".into());
    assert_eq!(
        e.check().expect_err("empty key").message,
        "bad field key length"
    );
    let mut e = event();
    e.fields.insert("k".into(), "v".repeat(MAX_FIELD_VALUE));
    assert!(e.check().is_ok());
    let mut e = event();
    e.fields.insert("k".into(), "v".repeat(MAX_FIELD_VALUE + 1));
    assert_eq!(
        e.check().expect_err("long value").message,
        "field k too long"
    );
}

#[test]
fn an_id_is_not_empty_not_too_long_and_has_no_control_characters() {
    let mut e = event();
    e.device = "d".repeat(MAX_ID);
    e.refresh_fingerprint();
    assert!(e.check().is_ok());
    e.device = "d".repeat(MAX_ID + 1);
    assert_eq!(
        e.check().expect_err("long").message,
        "device is empty or too long"
    );
    e.device = String::new();
    assert_eq!(
        e.check().expect_err("empty").message,
        "device is empty or too long"
    );
    e.device = "DV\u{7}1".into();
    assert_eq!(
        e.check().expect_err("control").message,
        "device has control characters"
    );
}

#[test]
fn an_event_error_names_the_first_40_characters_of_the_fingerprint() {
    let mut e = event();
    e.fingerprint = (0..60u8).map(|i| char::from(b'a' + i % 26)).collect();
    e.v = 99;
    let err = e.check().expect_err("version");
    let want: String = e.fingerprint.chars().take(40).collect();
    assert_eq!(err.context, format!("event {want}"));
    assert!(err.message.contains("99"));
}

#[test]
fn a_field_error_names_a_long_key_cut_at_40() {
    let mut e = event();
    let key = "k".repeat(50);
    e.fields
        .insert(key.clone(), "v".repeat(MAX_FIELD_VALUE + 1));
    let err = e.check().expect_err("long value");
    assert_eq!(err.message, format!("field {} too long", &key[..40]));
}

fn heartbeat() -> Heartbeat {
    Heartbeat {
        v: 1,
        device: "DV-1".into(),
        time_ms: 0,
        seq: 1,
        tentacle_version: "0.1.0".into(),
        interval_ms: 60_000,
        uptime_s: 1,
        spool_depth: 0,
        spool_dropped: 0,
        parked: 0,
        held: 0,
        collectors: Default::default(),
        units: None,
        state: None,
    }
}

#[test]
fn a_heartbeat_may_hold_exactly_max_collectors() {
    let mut hb = heartbeat();
    for i in 0..MAX_FIELDS {
        hb.collectors.insert(
            format!("c{i}"),
            CollectorState {
                ok: true,
                last_event_ms: None,
                error: None,
            },
        );
    }
    assert!(hb.check().is_ok());
    hb.collectors.insert(
        "one-more".into(),
        CollectorState {
            ok: true,
            last_event_ms: None,
            error: None,
        },
    );
    assert_eq!(hb.check().expect_err("many").message, "too many collectors");
}

fn order() -> Order {
    Order {
        v: 1,
        id: "ord-1".into(),
        device: "DV-1".into(),
        issued_ms: 1000,
        expires_ms: 2000,
        playbook: "unit_failed".into(),
        would_have: None,
        mode: Mode::Enforce,
        actions: vec![Step::new("restart_unit", &["a.service"])],
        nonce: "n-1".into(),
        signature: vec![1, 2, 3],
    }
}

#[test]
fn an_order_is_valid_up_to_and_including_its_expiry() {
    let o = order();
    assert!(o.check("DV-1", 2000).is_ok());
    assert_eq!(
        o.check("DV-1", 2001).expect_err("late").message,
        "order has expired"
    );
}

#[test]
fn an_order_may_expire_the_moment_it_was_issued_but_not_before() {
    let mut o = order();
    o.issued_ms = 2000;
    o.expires_ms = 2000;
    assert!(o.check("DV-1", 1500).is_ok());
    o.issued_ms = 2001;
    assert_eq!(
        o.check("DV-1", 1500).expect_err("backwards").message,
        "order expires before it was issued"
    );
}

#[test]
fn an_order_nonce_is_not_empty_and_not_too_long() {
    let mut o = order();
    o.nonce = "n".repeat(MAX_ID);
    assert!(o.check("DV-1", 1500).is_ok());
    o.nonce = "n".repeat(MAX_ID + 1);
    assert_eq!(
        o.check("DV-1", 1500).expect_err("long").message,
        "bad nonce"
    );
    o.nonce = String::new();
    assert_eq!(
        o.check("DV-1", 1500).expect_err("empty").message,
        "bad nonce"
    );
}

#[test]
fn an_order_error_names_the_first_40_characters_of_its_id() {
    let mut o = order();
    o.id = "i".repeat(60);
    let err = o.check("DV-2", 1500).expect_err("other device");
    assert_eq!(err.context, format!("order {}", "i".repeat(40)));
    o.actions = vec![Step::new("v".repeat(60), &["a"])];
    let err = o.check("DV-1", 1500).expect_err("verb");
    assert!(err.message.contains(&"v".repeat(40)), "{}", err.message);
    assert!(!err.message.contains(&"v".repeat(41)), "{}", err.message);
}

#[test]
fn a_signature_of_8192_hex_characters_reads_and_one_more_byte_does_not() {
    let mut o = order();
    o.signature = vec![0xab; 4096];
    let json = serde_json::to_string(&o).expect("json");
    let back: Order = serde_json::from_str(&json).expect("8192 hex characters");
    assert_eq!(back.signature.len(), 4096);
    o.signature = vec![0xab; 4097];
    let json = serde_json::to_string(&o).expect("json");
    assert!(serde_json::from_str::<Order>(&json).is_err());
}

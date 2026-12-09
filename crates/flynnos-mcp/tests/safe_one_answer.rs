//! FT-373: one answer for `safe`. For the same state the brief `health.safe`,
//! the brief `card.safe`, the footer's `safe:` and `get @card`'s `card.safe`
//! are equal.

use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::brief::BriefCfg;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::card::{CardKey, Seed};
use flynnos_sextant::{Door, MemOpStore, RClass, RState, Retraction, Sextant, SextantConfig};
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

struct T {
    core: Core<MemStore>,
    sx: Arc<Sextant>,
    mem: MemOpStore,
}

fn t(principals: &[&str], signed: bool) -> T {
    let clock = Arc::new(ManualClock::new(10_000_000));
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let mem = MemOpStore::new(clock.clone());
    let sx = Arc::new(
        Sextant::open(
            Box::new(mem.clone()),
            clock,
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap(),
    );
    let mut cfg = BriefCfg::default();
    cfg.principals = principals.iter().map(|s| s.to_string()).collect();
    if signed {
        cfg.card_key = Some(Arc::new(
            CardKey::from_seed(&Seed::from_bytes([7; 32])).unwrap(),
        ));
    }
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
    .with_sextant(sx.clone())
    .with_brief_cfg(cfg);
    T { core, sx, mem }
}

fn who(n: &str, door: Door) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: n.into(),
            session: format!("{n}-conn"),
        }),
        door,
        scopes: None,
    }
}

fn footer_safe(r: &rmcp::model::CallToolResult) -> String {
    let v = serde_json::to_value(&r.content).unwrap();
    let last = v.as_array().unwrap().last().unwrap()["text"]
        .as_str()
        .unwrap()
        .to_owned();
    let tail = last.split("safe:").nth(1).expect("footer has safe:");
    tail.split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap()
        .to_owned()
}

/// Briefs, then reads the card; returns the answer after asserting all four
/// places agree.
fn all_four(t: &T, w: &Ident, since: Option<&str>) -> String {
    let args = since.map_or(json!({}), |s| json!({ "since": s }));
    let r = t.core.call("brief", args.as_object().cloned(), w);
    let b = r.structured_content.clone().unwrap();
    let health = b["health"]["safe"].as_str().unwrap().to_owned();
    let card = b["card"]["safe"].as_str().unwrap().to_owned();
    let foot = footer_safe(&r);
    let sid = b["session"].as_str().unwrap();
    let g = t
        .core
        .call(
            "get",
            json!({"ids":["@card"],"session":sid}).as_object().cloned(),
            w,
        )
        .structured_content
        .unwrap();
    let at_card = g["items"][0]["fields"]["card"]["safe"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(health, card, "brief health vs brief card");
    assert_eq!(health, foot, "brief health vs footer");
    assert_eq!(health, at_card, "brief health vs get @card");
    health
}

fn open_retraction(t: &T, w: &Ident, class: RClass) {
    // a first brief mints the session
    let b = t
        .core
        .call("brief", json!({}).as_object().cloned(), w)
        .structured_content
        .unwrap();
    let sid = b["session"].as_str().unwrap().to_owned();
    t.sx.deliver_retraction(&Retraction {
        id: "r:5:FT-1".into(),
        session: sid,
        item: 1,
        class,
        seen_v: 1,
        seen_m: 1,
        now_v: 2,
        seq: 5,
        changed: vec!["status".into()],
        was: "status=a".into(),
        is: "status=b".into(),
        by: "desk-b".into(),
        state: RState::Delivered,
        delivered_ms: None,
        acked_ms: None,
    });
}

#[test]
fn all_clear_is_yes_everywhere() {
    let t = t(&[], true);
    let w = who("desk-a", Door::Local);
    assert_eq!(all_four(&t, &w, None), "yes");
    assert_eq!(all_four(&t, &w, Some("m:1")), "yes");
}

#[test]
fn a_remote_grant_is_known_in_every_place() {
    // the live bug: principals are configured, the agent is a remote grant
    let t = t(&["desk-a"], true);
    let w = who("remote-claude", Door::Remote);
    assert_eq!(all_four(&t, &w, None), "yes");
    assert_eq!(all_four(&t, &w, Some("m:1")), "yes");
}

#[test]
fn an_unknown_principal_is_partial_everywhere() {
    let t = t(&["desk-a"], true);
    let w = who("stranger", Door::Local);
    assert_eq!(all_four(&t, &w, None), "partial");
}

#[test]
fn an_unsigned_card_is_partial_everywhere() {
    let t = t(&[], false);
    let w = who("desk-a", Door::Local);
    assert_eq!(all_four(&t, &w, None), "partial");
}

#[test]
fn an_open_behavioural_retraction_is_partial_everywhere() {
    let t = t(&[], true);
    let w = who("desk-a", Door::Local);
    open_retraction(&t, &w, RClass::Behavioural);
    assert_eq!(all_four(&t, &w, None), "partial");
}

#[test]
fn an_open_safety_retraction_is_no_everywhere() {
    let t = t(&[], true);
    let w = who("desk-a", Door::Local);
    open_retraction(&t, &w, RClass::Safety);
    assert_eq!(all_four(&t, &w, None), "no");
}

#[test]
fn a_degraded_store_is_no_everywhere() {
    let t = t(&[], true);
    let w = who("desk-a", Door::Local);
    assert_eq!(all_four(&t, &w, None), "yes");
    t.mem.set_failing(true);
    // this call's own append fails and marks the store degraded
    let _ = t.core.call("brief", json!({}).as_object().cloned(), &w);
    assert_eq!(all_four(&t, &w, None), "no");
}

#[test]
fn json_shape_is_unchanged() {
    let t = t(&[], true);
    let w = who("desk-a", Door::Local);
    let b: Value = t
        .core
        .call("brief", json!({}).as_object().cloned(), &w)
        .structured_content
        .unwrap();
    assert!(b["health"]["why"].is_array());
}

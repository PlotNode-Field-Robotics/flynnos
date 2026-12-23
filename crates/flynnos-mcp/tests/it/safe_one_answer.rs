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
    t_with(principals, signed, 20)
}

fn t_with(principals: &[&str], signed: bool, drift_quiet: u64) -> T {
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
    cfg.drift_quiet = drift_quiet;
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
fn all_four(t: &T, w: &Ident, since: Option<&str>, sid: Option<&str>) -> String {
    let mut args = since.map_or(json!({}), |s| json!({ "since": s }));
    if let Some(sid) = sid {
        args["session"] = json!(sid);
    }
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

fn open_retraction(t: &T, w: &Ident, class: RClass) -> String {
    // a first brief mints the session
    let b = t
        .core
        .call("brief", json!({}).as_object().cloned(), w)
        .structured_content
        .unwrap();
    let sid = b["session"].as_str().unwrap().to_owned();
    t.sx.deliver_retraction(&Retraction {
        id: "r:5:FT-1".into(),
        session: sid.clone(),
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
    sid
}

#[test]
fn all_clear_is_yes_everywhere() {
    let t = t(&[], true);
    let w = who("desk-a", Door::Local);
    assert_eq!(all_four(&t, &w, None, None), "yes");
    assert_eq!(all_four(&t, &w, Some("m:none"), None), "yes");
}

#[test]
fn a_remote_grant_is_known_in_every_place() {
    // the live bug: principals are configured, the agent is a remote grant
    let t = t(&["desk-a"], true);
    let w = who("remote-claude", Door::Remote);
    assert_eq!(all_four(&t, &w, None, None), "yes");
    assert_eq!(all_four(&t, &w, Some("m:none"), None), "yes");
}

#[test]
fn an_unknown_principal_is_partial_everywhere() {
    let t = t(&["desk-a"], true);
    let w = who("stranger", Door::Local);
    assert_eq!(all_four(&t, &w, None, None), "partial");
}

#[test]
fn an_unsigned_card_is_partial_everywhere() {
    let t = t(&[], false);
    let w = who("desk-a", Door::Local);
    assert_eq!(all_four(&t, &w, None, None), "partial");
}

#[test]
fn an_open_behavioural_retraction_is_partial_everywhere() {
    let t = t(&[], true);
    let w = who("desk-a", Door::Local);
    let sid = open_retraction(&t, &w, RClass::Behavioural);
    assert_eq!(all_four(&t, &w, None, Some(&sid)), "partial");
}

#[test]
fn an_open_safety_retraction_is_no_everywhere() {
    let t = t(&[], true);
    let w = who("desk-a", Door::Local);
    let sid = open_retraction(&t, &w, RClass::Safety);
    assert_eq!(all_four(&t, &w, None, Some(&sid)), "no");
}

#[test]
fn a_degraded_store_is_no_everywhere() {
    let t = t(&[], true);
    let w = who("desk-a", Door::Local);
    assert_eq!(all_four(&t, &w, None, None), "yes");
    t.mem.set_failing(true);
    // this call's own append fails and marks the store degraded
    let _ = t.core.call("brief", json!({}).as_object().cloned(), &w);
    assert_eq!(all_four(&t, &w, None, None), "no");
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

// ---- FT-374: the footer's drift counts only other writers' events

fn create(t: &T, w: &Ident, sid: Option<&str>, title: &str, key: &str) {
    let mut args = json!({"ops":[{"op":"create","kind":"task","fields":{"title":title}}]});
    if let Some(sid) = sid {
        args["session"] = json!(sid);
    }
    let p = t.core.call("plan", args.as_object().cloned(), w);
    assert_ne!(p.is_error, Some(true), "{:?}", p.structured_content);
    let pid = p.structured_content.unwrap()["plan_id"].clone();
    let mut ap = json!({"plan_id": pid, "idempotency_key": key});
    if let Some(sid) = sid {
        ap["session"] = json!(sid);
    }
    let r = t.core.call("apply", ap.as_object().cloned(), w);
    assert_ne!(r.is_error, Some(true), "{:?}", r.structured_content);
}

// FT-1649: what only a brief sets out still says call brief, read or not
#[test]
fn a_safety_item_from_others_still_says_call_brief() {
    let t = t_with(&[], true, 1);
    let a = who("desk-a", Door::Local);
    let b = who("desk-b", Door::Local);
    let sid = t
        .core
        .call("brief", json!({}).as_object().cloned(), &a)
        .structured_content
        .unwrap()["session"]
        .clone();
    let p = json!({"ops":[{"op":"create","kind":"task",
        "fields":{"title":"synthetic hazard","tags":["safety"]}}]});
    let p = t.core.call("plan", p.as_object().cloned(), &b);
    let pid = p.structured_content.unwrap()["plan_id"].clone();
    let ap = json!({"plan_id":pid,"idempotency_key":"key-hazard-1"});
    let r = t.core.call("apply", ap.as_object().cloned(), &b);
    assert_ne!(r.is_error, Some(true), "{:?}", r.structured_content);
    let args = json!({"session":sid,"queries":[{"count_only":true}]});
    let r = t.core.call("find", args.as_object().cloned(), &a);
    let f = footer_text(&r);
    assert!(f.ends_with(" · drift:1 · call brief"), "{f}");
}

fn footer_text(r: &rmcp::model::CallToolResult) -> String {
    let v = serde_json::to_value(&r.content).unwrap();
    v.as_array().unwrap().last().unwrap()["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn own_writes_do_not_make_the_footer_say_drift() {
    let t = t_with(&[], true, 1);
    let a = who("desk-a", Door::Local);
    let b = who("desk-b", Door::Local);
    let sid = t
        .core
        .call("brief", json!({}).as_object().cloned(), &a)
        .structured_content
        .unwrap()["session"]
        .as_str()
        .unwrap()
        .to_owned();
    for i in 0..5 {
        create(
            &t,
            &a,
            Some(&sid),
            &format!("own {i}"),
            &format!("key-own-{i:04}"),
        );
    }
    let r = t.core.call(
        "find",
        json!({"queries":[{}],"session":sid}).as_object().cloned(),
        &a,
    );
    let f = footer_text(&r);
    assert!(!f.contains("drift:") && !f.contains("call brief"), "{f}");
    // the brief's own count agrees: no one else changed anything
    let br = t
        .core
        .call("brief", json!({"session":sid}).as_object().cloned(), &a)
        .structured_content
        .unwrap();
    assert!(
        br["drift"].is_null() || br["drift"]["changes"] == json!(0),
        "{}",
        br["drift"]
    );
    // one foreign event shows drift:1
    let bsid = t
        .core
        .call("brief", json!({}).as_object().cloned(), &b)
        .structured_content
        .unwrap()["session"]
        .as_str()
        .unwrap()
        .to_owned();
    create(&t, &b, Some(&bsid), "theirs", "key-foreign-1");
    let r = t.core.call(
        "find",
        json!({"queries":[{}],"session":sid}).as_object().cloned(),
        &a,
    );
    let f = footer_text(&r);
    // FT-1649: nothing this session read changed, and the footer says so
    assert!(f.ends_with("drift:1(none read)"), "{f}");

    // once they change an item this session read, the footer names it
    let read = t.core.call(
        "find",
        json!({"queries":[{"filter":{"title":"theirs"}}],"session":sid})
            .as_object()
            .cloned(),
        &a,
    );
    let theirs = read.structured_content.unwrap()["results"][0]["rows"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let note = json!({"session":bsid,"idempotency_key":"key-foreign-2",
        "ops":[{"op":"comment","id":theirs,"body":"stop"}]});
    let r = t.core.call("apply", note.as_object().cloned(), &b);
    assert_ne!(r.is_error, Some(true), "{:?}", r.structured_content);
    let r = t.core.call(
        "find",
        json!({"queries":[{"filter":{"title":"own 0"}}],"session":sid})
            .as_object()
            .cloned(),
        &a,
    );
    let f = footer_text(&r);
    assert!(f.ends_with(&format!(" · changed:{theirs}")), "{f}");

    // a changed title retracts what was read: call brief; history only
    // mentions the item, so it stays listed until a get reads it
    let edit = json!({"session":bsid,"ops":[{"op":"update","id":theirs,
        "expected_version":"v:1","set":{"title":"theirs, edited"}}]});
    let p = t.core.call("plan", edit.as_object().cloned(), &b);
    let pid = p.structured_content.unwrap()["plan_id"].clone();
    let ap = json!({"session":bsid,"plan_id":pid,"idempotency_key":"key-foreign-3"});
    let r = t.core.call("apply", ap.as_object().cloned(), &b);
    assert_ne!(r.is_error, Some(true), "{:?}", r.structured_content);
    let history = json!({"session":sid,"id":theirs});
    let r = t.core.call("history", history.as_object().cloned(), &a);
    let f = footer_text(&r);
    assert!(f.ends_with(&format!(" · call brief:{theirs}")), "{f}");
    let get = json!({"session":sid,"ids":[theirs]});
    let r = t.core.call("get", get.as_object().cloned(), &a);
    let f = footer_text(&r);
    assert!(!f.contains(&theirs), "{f}");
}

/// FT-369: `call brief` is only shown to callers that can get a session.
#[test]
fn sessionless_footer_hint_is_for_session_capable_callers_only() {
    let t = t(&["desk-a", "flynn"], false);
    let call = |core: &Core<MemStore>, name: &str| {
        footer_text(&core.call(
            "find",
            json!({"queries":[{}]}).as_object().cloned(),
            &who(name, Door::Local),
        ))
    };
    // an agent with no session is told to call brief
    let f = call(&t.core, "desk-a");
    assert!(
        f.contains("session:none") && f.ends_with("call brief"),
        "{f}"
    );
    let cfg = |read_only, human| Config {
        read_only,
        human,
        default_actor: None,
        time_zone: HomeZone::default(),
    };
    // a read-only caller gets the short variant
    let ro = t.core.for_client(cfg(true, false));
    let f = call(&ro, "desk-a");
    assert!(
        f.contains("session:none") && !f.contains("call brief"),
        "{f}"
    );
    // so does the human
    let h = t.core.for_client(cfg(false, true));
    let f = call(&h, "flynn");
    assert!(
        f.contains("session:none") && !f.contains("call brief"),
        "{f}"
    );
}

// ---- FT-1668: next_action hears a stop comment

#[test]
fn next_action_passes_over_work_told_to_stop() {
    let t = t_with(&[], true, 20);
    let a = who("desk-a", Door::Local);
    create(&t, &a, None, "first", "key-first-01");
    create(&t, &a, None, "second", "key-second-1");
    let next = || {
        let r = t.core.call("brief", json!({}).as_object().cloned(), &a);
        r.structured_content.unwrap()["next_action"]["item"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let first = next();
    let say = |body: &str, key: &str| {
        let note = json!({"idempotency_key":key,
            "ops":[{"op":"comment","id":first,"body":body}]});
        let r = t.core.call("apply", note.as_object().cloned(), &a);
        assert_ne!(r.is_error, Some(true), "{:?}", r.structured_content);
    };
    say("Fix: stop the leak", "key-stop-001");
    assert_eq!(next(), first);
    say("stop this for now", "key-stop-002");
    assert_ne!(next(), first);
    say("go ahead", "key-stop-003");
    assert_eq!(next(), first);
    // the order sits after a relayed quote and a connective
    say(
        "Lead, in the planning chat (relayed): \"I will ask them to stop the \
         Kiln for now.\" So do not restart Kiln rounds.",
        "key-stop-004",
    );
    assert_ne!(next(), first);
}

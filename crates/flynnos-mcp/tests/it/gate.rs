//! The freshness gate, the drift footer and the card (Stage 2 WP-G).

use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::brief::BriefCfg;
use flynnos_mcp::{Config, Core, Ident, tools};
use flynnos_platform::HomeZone;
use flynnos_sextant::gate::GateMode;
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

struct T {
    core: Core<MemStore>,
    sx: Arc<Sextant>,
}

fn t(mode: GateMode) -> T {
    let clock = Arc::new(ManualClock::new(10_000_000));
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let sx = Arc::new(
        Sextant::open(
            Box::new(MemOpStore::new(clock.clone())),
            clock,
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap(),
    );
    let mut cfg = BriefCfg::default();
    cfg.gate = mode;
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
    T { core, sx }
}

fn who(n: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: n.into(),
            session: format!("{n}-conn"),
        }),
        door: Door::Local,
        scopes: None,
    }
}

impl T {
    fn raw(&self, name: &str, args: Value, w: &Ident) -> rmcp::model::CallToolResult {
        self.core.call(name, args.as_object().cloned(), w)
    }
    fn texts(r: &rmcp::model::CallToolResult) -> Vec<String> {
        serde_json::to_value(&r.content)
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["text"].as_str().unwrap_or("").to_owned())
            .collect()
    }
}

fn footer_of(r: &rmcp::model::CallToolResult) -> String {
    T::texts(r).last().unwrap().clone()
}

#[test]
fn a_forgotten_orient_costs_one_retry_under_enforce() {
    let t = t(GateMode::Enforce);
    let a = who("desk-a");
    let args = json!({"ops":[{"op":"create","kind":"task","fields":{"title":"x"}}]});
    let r = t.raw("plan", args.clone(), &a);
    assert_eq!(r.is_error, Some(true));
    let sc = r.structured_content.clone().unwrap();
    assert_eq!(sc["error"]["code"], "orient_required");
    assert_eq!(sc["error"]["reasons"], json!(["no_session"]));
    assert!(sc.get("plan_id").is_none());
    let sid = sc["error"]["session"].as_str().unwrap().to_owned();
    assert_eq!(sc["briefing"]["session"], json!(sid));
    assert!(footer_of(&r).contains("gate:refused(no_session)"));
    assert_eq!(t.sx.counters().gate_refused, 1);
    // the retry with the handle goes through: the refusal was the orient
    let mut again = args;
    again["session"] = json!(sid);
    let r = t.raw("plan", again, &a);
    assert_ne!(r.is_error, Some(true), "{:?}", r.structured_content);
}

#[test]
fn warn_lets_the_write_through_and_says_so() {
    let t = t(GateMode::Warn);
    let a = who("desk-a");
    let p = t.raw(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"x"}}]}),
        &a,
    );
    assert_ne!(p.is_error, Some(true));
    assert!(
        footer_of(&p).contains("gate:warn(no_session)"),
        "{}",
        footer_of(&p)
    );
    assert_eq!(t.sx.counters().gate_warned, 1);
}

#[test]
fn off_never_reports() {
    let t = t(GateMode::Off);
    let a = who("desk-a");
    let p = t.raw(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"x"}}]}),
        &a,
    );
    assert!(!footer_of(&p).contains("gate:"));
    assert_eq!(t.sx.counters().gate_warned, 0);
}

#[test]
fn every_tool_ends_with_a_footer() {
    let t = t(GateMode::Warn);
    let a = who("desk-a");
    for d in tools::catalog() {
        // an empty call is an argument error for most tools: errors count too
        let r = t.raw(d.name, json!({}), &a);
        let f = footer_of(&r);
        assert!(f.starts_with("DISC:"), "{}: {f}", d.name);
        assert!(f.contains(" · session:"), "{}: {f}", d.name);
        assert!(f.chars().count() <= 160, "{}: {f}", d.name);
    }
    // after a brief the footer knows the session it minted
    let b = t.raw("brief", json!({}), &a);
    assert!(!footer_of(&b).contains("session:none"), "{}", footer_of(&b));
}

#[test]
fn the_card_is_the_same_in_get() {
    let t = t(GateMode::Warn);
    let a = who("desk-a");
    let b = t.raw("brief", json!({}), &a).structured_content.unwrap();
    let sid = b["session"].as_str().unwrap();
    let g = t
        .raw("get", json!({"ids":["@card"],"session":sid}), &a)
        .structured_content
        .unwrap();
    let f = &g["items"][0]["fields"];
    assert_eq!(f["card"]["session"], json!(sid));
    assert_eq!(f["card"]["card"], "flynnos-card/1");
    let uri = format!("flynn://orientation/card?session={sid}");
    let text = t.core.read_card(&uri, &a).ok().unwrap();
    let r: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(r["card"]["session"], f["card"]["session"]);
    assert_eq!(r["card"]["marker"], f["card"]["marker"]);
    assert!(
        t.core
            .read_card("flynn://orientation/card?x=1", &a)
            .is_err()
    );
}

#[test]
fn the_orient_refusal_starts_with_one_line_to_act_on() {
    let t = t(GateMode::Enforce);
    let r = t.raw(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"x"}}]}),
        &who("desk-b"),
    );
    let sc = r.structured_content.clone().unwrap();
    let want = "Call brief first (session missing or stale); the briefing is embedded below.";
    assert_eq!(sc["error"]["message"], json!(want));
    assert!(T::texts(&r)[0].starts_with(want), "{:?}", T::texts(&r)[0]);
    assert!(sc["briefing"].is_object());
}

/// Desk A has read FT-1, a safety item, and FT-2; desk B then changes FT-1
/// and desk A has the retraction delivered but not acknowledged. `before`
/// runs for desk A ahead of the change. Returns desk A's session handle.
fn unacked_safety(t: &T, a: &Ident, before: impl FnOnce(&str)) -> String {
    let session = |w: &Ident| {
        let b = t.raw("brief", json!({}), w).structured_content.unwrap();
        b["session"].as_str().unwrap().to_owned()
    };
    let write = |w: &Ident, sid: &str, ops: Value, key: &str| {
        let p = t.raw("plan", json!({"ops":ops,"session":sid}), w);
        assert_ne!(p.is_error, Some(true), "{:?}", p.structured_content);
        let pid = p.structured_content.unwrap()["plan_id"].clone();
        let args = json!({"plan_id":pid,"idempotency_key":key,"session":sid});
        let r = t.raw("apply", args, w);
        assert_ne!(r.is_error, Some(true), "{:?}", r.structured_content);
    };
    let sid = session(a);
    write(
        a,
        &sid,
        json!([
            {"op":"create","kind":"task","fields":{"title":"breaker","tags":["safety"]}},
            {"op":"create","kind":"task","fields":{"title":"fence"}}]),
        "k-gate-0001",
    );
    t.raw("get", json!({"ids":["FT-1","FT-2"],"session":sid}), a);
    before(&sid);
    let b = who("desk-b");
    let other = session(&b);
    write(
        &b,
        &other,
        json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"title":"breaker 30A"}}]),
        "k-gate-0002",
    );
    let brief = t
        .raw("brief", json!({"session":sid}), a)
        .structured_content
        .unwrap();
    assert_eq!(brief["retractions"][0]["item"], "FT-1", "{brief}");
    assert_eq!(brief["retractions"][0]["class"], "safety", "{brief}");
    sid
}

fn refused_for_ack(t: &T, a: &Ident, tool: &str, args: Value) {
    let r = t.raw(tool, args.clone(), a).structured_content.unwrap();
    assert_eq!(r["error"]["code"], "orient_required", "{tool} {args}: {r}");
    assert_eq!(r["error"]["reasons"], json!(["ack_safety"]), "{args}: {r}");
}

/// FT-1654: an inline link meets the same gate as a planned one.
#[test]
fn an_inline_link_to_an_unacknowledged_item_is_refused_like_a_planned_one() {
    let t = t(GateMode::Enforce);
    let a = who("desk-a");
    let sid = unacked_safety(&t, &a, |_| {});
    for (from, to) in [("FT-2", "FT-1"), ("FT-1", "FT-2")] {
        let ops = json!([{"op":"link","from":from,"type":"relates","to":to}]);
        refused_for_ack(&t, &a, "plan", json!({"ops":ops,"session":sid}));
        let args = json!({"ops":ops,"session":sid,"idempotency_key":"k-gate-0003"});
        refused_for_ack(&t, &a, "apply", args);
    }
}

/// FT-1665: a comments-only plan, and its apply, meet the same gate as the
/// `comment` tool.
#[test]
fn a_comments_only_plan_meets_the_gate_as_comment_does() {
    let t = t(GateMode::Enforce);
    let a = who("desk-a");
    let ops = json!([{"op":"comment","id":"FT-1","body":"seen"}]);
    let mut plan_id = Value::Null;
    let sid = unacked_safety(&t, &a, |sid| {
        let p = t.raw("plan", json!({"ops":ops,"session":sid}), &a);
        plan_id = p.structured_content.unwrap()["plan_id"].clone();
    });
    refused_for_ack(
        &t,
        &a,
        "comment",
        json!({"id":"FT-1","body":"seen","session":sid,"idempotency_key":"k-gate-0004"}),
    );
    refused_for_ack(&t, &a, "plan", json!({"ops":ops,"session":sid}));
    refused_for_ack(
        &t,
        &a,
        "apply",
        json!({"plan_id":plan_id,"session":sid,"idempotency_key":"k-gate-0005"}),
    );
}

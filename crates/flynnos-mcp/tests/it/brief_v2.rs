//! `brief` v2 (Stage 2 WP-F): result order, session minting, the delta basis,
//! reconcile, retractions, the budget cutter and compatibility.

use crate::common;
use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

struct T {
    core: Core<MemStore>,
    clock: Arc<ManualClock>,
}

fn t(with_sextant: bool, human: bool) -> T {
    t_window(with_sextant, human, None)
}

/// `window`: the `[sextant].peers_window_min` to run with (default when `None`).
fn t_window(with_sextant: bool, human: bool, window: Option<u32>) -> T {
    let clock = Arc::new(ManualClock::new(10_000_000));
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let ops = MemOpStore::new(clock.clone());
    let keep = clock.clone();
    let sx = Arc::new(
        Sextant::open(
            Box::new(ops),
            clock,
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap(),
    );
    let mut core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    );
    if with_sextant {
        core = core.with_sextant(sx);
    }
    if let Some(w) = window {
        let mut cfg = flynnos_mcp::brief::BriefCfg::default();
        cfg.peers_window_min = w;
        core = core.with_brief_cfg(cfg);
    }
    T { core, clock: keep }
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
    fn raw(&self, name: &str, args: Value, w: &Ident) -> (Value, String, bool) {
        let r = self.core.call(name, args.as_object().cloned(), w);
        let text = serde_json::to_value(&r.content[0]).unwrap()["text"]
            .as_str()
            .unwrap()
            .to_owned();
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            text,
            r.is_error.unwrap_or(false),
        )
    }
    fn ok(&self, name: &str, args: Value, w: &Ident) -> Value {
        let (sc, _, err) = self.raw(name, args, w);
        assert!(!err, "{name} failed: {sc}");
        sc
    }
    fn create(&self, title: &str, key: &str, w: &Ident) {
        common::RecordingDoor::new(&self.core, w.clone()).make_item(
            "task",
            json!({"title":title}),
            key,
        );
    }
}

#[test]
fn the_text_has_the_stable_block_first_in_the_exact_order() {
    let t = t(true, false);
    let a = who("desk-a");
    let (sc, text, err) = t.raw("brief", json!({}), &a);
    assert!(!err);
    assert!(
        text.starts_with("{\"v\":\"brief/2\",\"home_zone\":"),
        "{text}"
    );
    let order = [
        "\"model_v\":",
        "\"model\":",
        "\"rules_v\":",
        "\"rules\":",
        "\"goal\":",
        "\"marker\":",
        "\"session\":",
        "\"actor\":",
        "\"now_local\":",
        "\"today\":",
        "\"health\":",
        "\"retractions\":",
        "\"retractions_total\":",
        "\"you\":",
        "\"others\":",
        "\"projects\":",
        "\"decisions_since\":",
        "\"changes\":",
        "\"next\":",
        "\"counts\":",
        "\"in_progress\":",
        "\"blocked\":",
        "\"dangling_total\":",
        "\"card\":",
        "\"cut\":",
    ];
    let mut at = 0;
    for k in order {
        let i = text[at..]
            .find(k)
            .unwrap_or_else(|| panic!("{k} missing or out of order"));
        at += i + k.len();
    }
    assert!(sc["session"].as_str().unwrap().starts_with("s-1-"));
    assert_eq!(sc["rules_v"], "r-4f53cda1");
    assert_eq!(sc["rules"], json!([]));
    assert_eq!(sc["health"]["card"], "unsigned");
    assert_eq!(sc["card"]["sig"], Value::Null);
    assert_eq!(sc["cut"], json!([]));
    assert_eq!(sc["actor"]["agent"], "desk-a");
}

#[test]
fn delta_basis_session_then_principal() {
    let t = t(true, false);
    let a = who("desk-a");
    let b = who("desk-b");
    t.create("one", "key-brief-0001", &b);
    let first = t.ok("brief", json!({}), &a);
    let s1 = first["session"].as_str().unwrap().to_owned();
    t.create("two", "key-brief-0002", &b);
    // same session: counted from its cursor
    let second = t.ok("brief", json!({"session": s1}), &a);
    assert_eq!(second["changes"]["since"], first["marker"]);
    assert_eq!(second["session"], json!(s1));
    // a cold brief from the same principal picks up from the newest brief
    let cold = t.ok("brief", json!({}), &a);
    assert_ne!(cold["session"], json!(s1));
    assert_eq!(cold["changes"]["since"], second["marker"]);
    let others = cold["others"].as_array().unwrap();
    assert!(
        others
            .iter()
            .any(|o| o["session"] == json!(s1) && o["mine"] == true)
    );
    // an explicit since wins
    let ex = t.ok(
        "brief",
        json!({"since": "m:0", "session": cold["session"]}),
        &a,
    );
    assert_eq!(ex["changes"]["since"], "m:0");
}

#[test]
fn a_bad_handle_mints_a_new_session_and_says_so() {
    let t = t(true, false);
    let a = who("desk-a");
    let r = t.ok("brief", json!({"session": "s-99-zzzz"}), &a);
    assert!(r["session"].as_str().unwrap().starts_with("s-1-"));
    assert!(
        r["health"]["why"]
            .as_array()
            .unwrap()
            .contains(&json!("session_replaced"))
    );
    assert_eq!(r["health"]["safe"], "partial");
}

#[test]
fn the_owner_and_a_server_without_sessions_get_no_session() {
    let h = t(true, true);
    let flynn = who("flynn");
    let r = h.ok("brief", json!({}), &flynn);
    assert_eq!(r["session"], Value::Null);
    assert_eq!(r["actor"]["role"], "human");
    let n = t(false, false);
    let r = n.ok("brief", json!({}), &who("desk-a"));
    assert_eq!(r["session"], Value::Null);
    // legacy keys are all there
    for k in [
        "marker",
        "home_zone",
        "now_local",
        "today",
        "model",
        "counts",
        "in_progress",
        "blocked",
        "blocked_total",
        "dangling",
        "dangling_total",
        "changes",
        "next",
    ] {
        assert!(r.get(k).is_some(), "{k}");
    }
}

#[test]
fn model_is_sent_once_per_session_on_delta_calls() {
    let t = t(true, false);
    let a = who("desk-a");
    let first = t.ok("brief", json!({}), &a);
    assert!(first["model"].is_string());
    let s = first["session"].clone();
    let delta = t.ok("brief", json!({"session": s, "since": first["marker"]}), &a);
    assert!(delta.get("model").is_none());
    assert_eq!(delta["model_v"], first["model_v"]);
    // without since it is sent again
    let full = t.ok("brief", json!({"session": s}), &a);
    assert!(full["model"].is_string());
}

#[test]
fn a_change_by_someone_else_is_told_once_and_reconcile_works() {
    let t = t(true, false);
    let a = who("desk-a");
    let b = who("desk-b");
    t.create("one", "key-brief-0003", &b);
    let first = t.ok("brief", json!({}), &a);
    let s = first["session"].clone();
    assert!(first["retractions"].as_array().unwrap().is_empty());
    let v = t.ok("get", json!({"ids": ["FT-1"]}), &b)["items"][0]["v"].clone();
    let plan = t.ok(
        "plan",
        json!({"ops":[{"op":"update","id":"FT-1","expected_version":v,"set":{"title":"changed"}}]}),
        &b,
    );
    t.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"key-brief-0004"}),
        &b,
    );
    let second = t.ok(
        "brief",
        json!({"session": s, "reconcile": {"ack": ["r:1:FT-9"], "check": ["FT-1@v:1", "FT-77@v:1"], "wake": "wake-0"}}),
        &a,
    );
    let rows = second["retractions"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{second}");
    assert_eq!(rows[0]["item"], "FT-1");
    assert_eq!(rows[0]["by"], "desk-b");
    assert_eq!(second["retractions_total"], 1);
    // FT-1046: an informational row says it is shown once, and the note says
    // only ack:true rows come back
    assert_eq!(rows[0]["ack"], false, "{second}");
    assert_eq!(rows[0]["state"], "shown_once", "{second}");
    assert!(
        second["retractions_note"]
            .as_str()
            .is_some_and(|n| n.contains("shown once")),
        "{second}"
    );
    let rec = &second["reconcile"];
    assert_eq!(rec["acked"], json!([]));
    assert!(
        rec["unknown"]
            .as_array()
            .unwrap()
            .contains(&json!("r:1:FT-9"))
    );
    assert!(
        rec["unknown"]
            .as_array()
            .unwrap()
            .contains(&json!("FT-77@v:1"))
    );
    assert_eq!(rec["stale"].as_array().unwrap().len(), 1);
    assert_eq!(rec["wake"], "outdated");
    // informational: told once
    let third = t.ok("brief", json!({"session": s}), &a);
    assert!(third["retractions"].as_array().unwrap().is_empty());
    assert!(third.get("retractions_note").is_none(), "{third}");
    assert!(third.get("reconcile").is_none());
}

/// FT-1079: a version the item never reached is `ahead`, not current; a
/// wake number this server never gave is `unknown` and leaves health alone;
/// ack ids of the wrong shape get the shape; a focus id is trimmed.
#[test]
fn reconcile_says_ahead_unknown_wake_and_ack_shape() {
    let t = t(true, false);
    let a = who("desk-a");
    t.create("one", "key-brief-1079", &a);
    let first = t.ok("brief", json!({}), &a);
    let s = first["session"].clone();
    let b = t.ok(
        "brief",
        json!({"session": s, "focus": " ft-1 ", "reconcile": {
            "check": ["FT-1@v:99", "FT-1@v:1"],
            "ack": ["garbage", "r:1:FT-1"],
            "wake": "wake-99"}}),
        &a,
    );
    let rec = &b["reconcile"];
    assert_eq!(rec["current"], json!(["FT-1@v:1"]), "{rec}");
    assert_eq!(rec["ahead"], json!(["FT-1@v:99 (now v:1)"]), "{rec}");
    assert_eq!(rec["wake"], "unknown", "{rec}");
    assert!(
        rec["wake_expected"].as_str().unwrap().contains("wake-1"),
        "{rec}"
    );
    assert_eq!(rec["ack_invalid"], json!(["garbage"]), "{rec}");
    assert_eq!(rec["unknown"], json!(["r:1:FT-1"]), "{rec}");
    assert!(rec["ack_expected"].is_string(), "{rec}");
    let why = b["health"]["why"].as_array().unwrap();
    assert!(!why.contains(&json!("wake_outdated")), "{b}");
    assert_eq!(b["focus"]["id"], json!("FT-1"), "{b}");
}

#[test]
fn the_budget_trims_lists_and_names_them() {
    let t = t(true, false);
    let a = who("desk-a");
    let b = who("desk-b");
    for i in 0..30 {
        t.create(
            &format!("item number {i}"),
            &format!("key-budget-{i:04}"),
            &b,
        );
    }
    let big = t.ok("brief", json!({"limit": 50, "budget": 50000}), &a);
    assert_eq!(big["cut"], json!([]));
    let small = t.ok("brief", json!({"limit": 50, "budget": 500}), &a);
    let cut = small["cut"].as_array().unwrap();
    assert!(!cut.is_empty(), "{small}");
    assert!(small["next"].as_array().unwrap().len() < big["next"].as_array().unwrap().len());
    // totals and the never-cut block survive
    assert_eq!(small["blocked_total"], big["blocked_total"]);
    assert!(small["card"].is_object());
    assert_eq!(small["rules_v"], big["rules_v"]);
}

/// FT-1048: every cut part with a read of its own names the call.
#[test]
fn cut_parts_name_the_call_that_reads_them() {
    let t = t(true, false);
    let a = who("desk-a");
    let b = who("desk-b");
    for i in 0..30 {
        t.create(
            &format!("item number {i}"),
            &format!("key-cut-1048-{i:02}"),
            &b,
        );
    }
    let small = t.ok("brief", json!({"limit": 50, "budget": 500}), &a);
    let cut = small["cut"].as_array().unwrap();
    assert!(cut.contains(&json!("next")), "{small}");
    let reads = &small["cut_read"];
    assert_eq!(reads["next"]["tool"], "find", "{reads}");
    assert_eq!(
        reads["next"]["arguments"]["queries"][0]["filter"]["ready"], true,
        "{reads}"
    );
    // nothing cut, nothing to read
    let big = t.ok("brief", json!({"limit": 50, "budget": 50000}), &a);
    assert!(big.get("cut_read").is_none(), "{big}");
}

#[test]
fn limit_is_accepted_and_the_schema_does_not_advertise_it() {
    let t = t(true, false);
    let a = who("desk-a");
    t.create("one", "key-limit-0001", &a);
    t.create("two", "key-limit-0002", &a);
    let r = t.ok("brief", json!({"limit": 1}), &a);
    assert!(r["next"].as_array().unwrap().len() <= 1);
    let def = flynnos_mcp::tools::catalog()
        .into_iter()
        .find(|d| d.name == "brief")
        .unwrap();
    let mut props: Vec<&str> = def.schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    props.sort();
    assert_eq!(
        props,
        [
            "budget",
            "client_session",
            "focus",
            "lost_context",
            "mode",
            "model",
            "reconcile",
            "rules_v",
            "session",
            "since",
            "work"
        ]
    );
}

#[test]
fn focus_finds_an_id_and_reports_an_unknown_one() {
    let t = t(true, false);
    let a = who("desk-a");
    t.create("one", "key-focus-0001", &a);
    let r = t.ok("brief", json!({"focus": "FT-1"}), &a);
    assert_eq!(r["focus"]["id"], "FT-1");
    assert!(r["focus_items"].is_array());
    let r = t.ok("brief", json!({"focus": "no such thing"}), &a);
    assert_eq!(r["focus"]["found"], false);
}

#[test]
fn others_show_a_fresh_focus_with_its_age_and_drop_a_stale_one() {
    let t = t(true, false);
    let a = who("desk-a");
    let b = who("desk-b");
    t.create("one", "key-focus-0101", &a);
    let r = t.ok("brief", json!({"focus": "FT-1"}), &a);
    let sa = r["session"].clone();
    t.clock.advance(60_000);
    let seen = t.ok("brief", json!({}), &b);
    let row = |v: &Value| {
        v["others"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["session"] == sa)
            .cloned()
            .unwrap()
    };
    let o = row(&seen);
    assert_eq!(o["focus"], "FT-1");
    assert_eq!(o["focus_age_s"], 60);
    // keep the session live but let its focus grow old
    t.clock.advance(2 * 3600 * 1000);
    t.ok("brief", json!({"session": sa}), &a);
    let later = t.ok("brief", json!({"session": seen["session"]}), &b);
    let o = row(&later);
    // a stale focus is dropped from the row, not sent as null
    assert!(o.get("focus").is_none(), "a stale focus is not shown: {o}");
    assert!(o.get("focus_age_s").is_none(), "{o}");
}

#[test]
fn briefing_mints_and_delivers() {
    let t = t(true, false);
    let a = who("desk-a");
    let (v, text) = t.core.briefing(&a, None, 3000);
    assert!(text.starts_with("{\"v\":\"brief/2\""));
    let s = v["session"].as_str().unwrap().to_owned();
    let (v2, _) = t.core.briefing(&a, Some(&s), 3000);
    assert_eq!(v2["session"], json!(s));
}

// FT-387: an empty ledger has its own marker, so the first record (seq 0) is
// still in the delta that starts from that marker.
#[test]
fn empty_ledger_marker_is_none_and_since_it_includes_seq_zero() {
    let t = t(true, false);
    let a = who("desk-a");
    let b = who("desk-b");
    let empty = t.ok("brief", json!({}), &a);
    assert_eq!(empty["marker"], "m:none");
    assert_eq!(empty["card"]["marker"], "m:none");
    let h = t.ok("history", json!({}), &a);
    assert_eq!(h["marker"], "m:none");

    t.create("first ever", "key-ft387-0001", &b);

    let delta = t.ok("brief", json!({"since": empty["marker"]}), &a);
    assert_ne!(delta["marker"], "m:none");
    assert_eq!(delta["changes"]["since"], "m:none");
    let seqs = |v: &Value| -> Vec<u64> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|e| e["seq"].as_u64().unwrap())
            .collect()
    };
    assert!(seqs(&delta["changes"]["recent"]).contains(&0), "{delta}");

    // a marker that has seen seq 0 does not return it again
    let after = t.ok("brief", json!({"since": delta["marker"]}), &a);
    assert_eq!(after["changes"]["total"], 0);

    // history takes the same marker
    let feed = t.ok("history", json!({"since": "m:none"}), &a);
    assert_eq!(seqs(&feed["entries"])[0], 0, "{feed}");
    assert_eq!(feed["marker"], delta["marker"]);
    let none_left = t.ok("history", json!({"since": feed["marker"]}), &a);
    assert_eq!(none_left["total"], 0);
}

// FT-393: a session cursor taken on an empty ledger is "before seq 0", not 0,
// so the session's next brief still shows seq 0.
#[test]
fn session_cursor_on_empty_ledger_does_not_skip_seq_zero() {
    let t = t(true, false);
    let a = who("desk-a");
    let b = who("desk-b");
    let first = t.ok("brief", json!({}), &a);
    assert_eq!(first["marker"], "m:none");
    let s = first["session"].as_str().unwrap().to_owned();
    let row = t.core.sextant.as_ref().unwrap().session(&s).unwrap();
    assert_eq!(row.cursor, None, "no seq to point at yet");

    t.create("first ever", "key-ft393-0001", &b);

    let next = t.ok("brief", json!({"session": s}), &a);
    assert_eq!(next["changes"]["since"], "m:0", "{next}");
    let seqs: Vec<u64> = next["changes"]["recent"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["seq"].as_u64().unwrap())
        .collect();
    assert!(seqs.contains(&0), "{next}");
}

fn peer_rows(v: &Value) -> Vec<Value> {
    v["others"].as_array().unwrap().clone()
}

#[test]
fn peers_are_most_recent_first_and_never_include_the_caller() {
    let t = t(true, false);
    let (a, b, c) = (who("desk-a"), who("desk-b"), who("code"));
    let ra = t.ok("brief", json!({}), &a);
    let sa = ra["session"].as_str().unwrap().to_owned();
    t.clock.advance(60_000);
    let sb = t.ok("brief", json!({}), &b)["session"].clone();
    t.clock.advance(60_000);
    let sc = t.ok("brief", json!({}), &c)["session"].clone();
    t.clock.advance(30_000);
    let r = t.ok("brief", json!({"session": sa}), &a);
    let rows = peer_rows(&r);
    let sessions: Vec<&Value> = rows.iter().map(|o| &o["session"]).collect();
    assert_eq!(sessions, vec![&sc, &sb], "recent first, no self: {rows:?}");
    assert_eq!(rows[0]["idle_s"], 30);
    assert_eq!(rows[1]["idle_s"], 90);
    assert_eq!(rows[0]["agent"], "code");
    assert_eq!(rows[0]["door"], "local");
    assert!(rows.iter().all(|o| o["session"] != json!(sa)));
    // `mine` appears only on a session of the caller's own agent name
    assert!(rows[0].get("mine").is_none());
}

#[test]
fn a_peer_row_is_compact_and_lists_the_claims_it_holds() {
    let t = t(true, false);
    let (a, b) = (who("desk-a"), who("desk-b"));
    t.create("one", "key-peer-0001", &a);
    let sb = t.ok("brief", json!({}), &b)["session"]
        .as_str()
        .unwrap()
        .to_owned();
    let quiet = peer_rows(&t.ok("brief", json!({}), &a));
    let row = quiet.iter().find(|o| o["session"] == json!(sb)).unwrap();
    // no focus and no holds: those keys are left out, not sent as null or []
    assert!(row.get("focus").is_none() && row.get("holds").is_none());
    t.ok(
        "claim",
        json!({"ids":["FT-1"],"idempotency_key":"k-peer-0002","session": sb}),
        &b,
    );
    let rows = peer_rows(&t.ok("brief", json!({}), &a));
    let row = rows.iter().find(|o| o["session"] == json!(sb)).unwrap();
    assert_eq!(row["holds"], json!(["FT-1"]), "{row}");
}

#[test]
fn a_session_quiet_for_the_window_is_not_a_peer() {
    let t = t_window(true, false, Some(10));
    let (a, b) = (who("desk-a"), who("desk-b"));
    let sb = t.ok("brief", json!({}), &b)["session"].clone();
    let sa = t.ok("brief", json!({}), &a)["session"]
        .as_str()
        .unwrap()
        .to_owned();
    t.clock.advance(9 * 60_000);
    let r = t.ok("brief", json!({"session": sa}), &a);
    assert!(peer_rows(&r).iter().any(|o| o["session"] == sb));
    // past the 10-minute window it drops out though the sextant still counts it live
    t.clock.advance(2 * 60_000);
    let r = t.ok("brief", json!({"session": sa}), &a);
    assert!(peer_rows(&r).is_empty(), "{:?}", peer_rows(&r));
    // and it comes back the moment it is heard from
    t.ok("brief", json!({"session": sb}), &b);
    let r = t.ok("brief", json!({"session": sa}), &a);
    assert_eq!(peer_rows(&r).len(), 1);
}

#[test]
fn peers_are_capped_and_the_newest_are_kept() {
    let t = t(true, false);
    let a = who("desk-a");
    let cap = flynnos_mcp::brief::PEERS_ROWS;
    for i in 0..(cap + 3) {
        t.clock.advance(1_000);
        t.ok("brief", json!({}), &who(&format!("peer-{i}")));
    }
    let rows = peer_rows(&t.ok("brief", json!({}), &a));
    assert_eq!(rows.len(), cap);
    assert_eq!(rows[0]["agent"], format!("peer-{}", cap + 2));
}

// FT-578: a focus that does not resolve is not recorded as the session focus.
#[test]
fn an_unresolved_focus_is_not_stored_as_the_session_focus() {
    let t = t(true, false);
    let a = who("desk-a");
    let b = who("desk-b");
    t.create("one", "key-focus-0578", &a);
    let r = t.ok("brief", json!({"focus": "FT-99999"}), &a);
    assert_eq!(r["focus"]["found"], false);
    let sa = r["session"].clone();
    t.clock.advance(1_000);
    let seen = t.ok("brief", json!({}), &b);
    let row = peer_rows(&seen)
        .into_iter()
        .find(|o| o["session"] == sa)
        .expect("desk-a is a peer");
    assert!(row.get("focus").is_none(), "{row}");
}

// FT-568: a marker past the head is refused, not read as "nothing changed".
#[test]
fn a_since_marker_ahead_of_the_head_is_refused() {
    let t = t(true, false);
    let a = who("desk-a");
    t.create("one", "key-since-0568", &a);
    let head = t.ok("brief", json!({}), &a)["marker"].clone();
    let (sc, _, err) = t.raw("brief", json!({"since": "m:99999999"}), &a);
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "invalid_argument");
    assert_eq!(sc["error"]["head"], head);
    assert!(
        sc["error"]["message"]
            .as_str()
            .unwrap()
            .contains("ahead of the head")
    );
    // the head itself is fine
    t.ok("brief", json!({"since": head}), &a);
}

// FT-643: a malformed check ref or wake value is "invalid", not "unknown" or
// "outdated", and does not downgrade health.
#[test]
fn reconcile_separates_invalid_from_unknown_and_outdated() {
    let t = t(true, false);
    let a = who("desk-a");
    t.create("one", "key-recon-0643", &a);
    let s = t.ok("brief", json!({}), &a)["session"].clone();
    let r = t.ok(
        "brief",
        json!({"session": s, "reconcile": {"check": ["FT-1", "FT-1@v:1", "FT-77@v:1"], "wake": "garbage"}}),
        &a,
    );
    let rec = &r["reconcile"];
    assert_eq!(rec["invalid"], json!(["FT-1"]), "{rec}");
    assert_eq!(rec["unknown"], json!(["FT-77@v:1"]), "{rec}");
    assert_eq!(rec["current"], json!(["FT-1@v:1"]), "{rec}");
    assert_eq!(rec["wake"], "invalid");
    assert!(rec["wake_expected"].is_string());
    let why = r["health"]["why"].to_string();
    assert!(!why.contains("wake_outdated"), "{why}");
}

/// FT-558: a write by the same agent in another session still shows, marked
/// as made by the caller's helper; one by another agent carries no mark.
#[test]
fn a_change_by_your_own_helper_is_shown_and_labelled() {
    let t = t(true, false);
    let a = who("desk-a");
    let b = who("desk-b");
    t.create("one", "key-brief-0101", &a);
    t.create("two", "key-brief-0102", &a);
    let first = t.ok("brief", json!({}), &a);
    let s = first["session"].clone();
    // FT-1 is changed by desk-a's other session, FT-2 by desk-b
    for (id, who, key) in [
        ("FT-1", &a, "key-brief-0103"),
        ("FT-2", &b, "key-brief-0104"),
    ] {
        let v = t.ok("get", json!({"ids": [id]}), who)["items"][0]["v"].clone();
        let plan = t.ok(
            "plan",
            json!({"ops":[{"op":"update","id":id,"expected_version":v,"set":{"title":"changed"}}]}),
            who,
        );
        t.ok(
            "apply",
            json!({"plan_id":plan["plan_id"],"idempotency_key":key}),
            who,
        );
    }
    let second = t.ok("brief", json!({"session": s}), &a);
    let rows = second["retractions"].as_array().unwrap();
    let row = |item: &str| {
        rows.iter()
            .find(|r| r["item"] == item)
            .unwrap_or_else(|| panic!("{second}"))
    };
    assert_eq!(row("FT-1")["by"], "desk-a");
    assert_eq!(row("FT-1")["by_helper"], true, "{second}");
    assert!(row("FT-1")["by_note"].as_str().unwrap().contains("helper"));
    assert!(row("FT-2").get("by_helper").is_none(), "{second}");
}

/// FT-1053: reads scoped to one session: `you` lists only what this session
/// holds, and touched takes "session" or a session id.
#[test]
fn you_and_touched_are_this_sessions() {
    let t = t(true, false);
    let a = who("desk-a");
    t.create("one", "key-1053-0001", &a);
    t.create("two", "key-1053-0002", &a);
    let s1 = t.ok("brief", json!({}), &a)["session"]
        .as_str()
        .unwrap()
        .to_owned();
    let s2 = t.ok("brief", json!({}), &a)["session"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(s1, s2);
    t.ok(
        "claim",
        json!({"ids":["FT-1"],"idempotency_key":"k-1053-0003","session": s1}),
        &a,
    );
    t.ok(
        "comment",
        json!({"id":"FT-2","body":"seen","idempotency_key":"k-1053-0004","session": s1}),
        &a,
    );
    let b1 = t.ok("brief", json!({"session": s1}), &a);
    assert_eq!(b1["you"].as_array().unwrap().len(), 1, "{}", b1["you"]);
    let b2 = t.ok("brief", json!({"session": s2}), &a);
    assert!(b2["you"].as_array().unwrap().is_empty(), "{}", b2["you"]);
    let ids = |r: &Value| -> Vec<String> {
        let q = if r.get("results").is_some() {
            &r["results"][0]
        } else {
            r
        };
        q["rows"]
            .as_array()
            .unwrap_or_else(|| panic!("{r}"))
            .iter()
            .map(|x| x["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let mine = t.ok(
        "find",
        json!({"queries":[{"filter":{"touched":{"by":"session","since":0}}}],"session": s1}),
        &a,
    );
    assert_eq!(ids(&mine), ["FT-2"], "{mine}");
    let none = t.ok(
        "find",
        json!({"queries":[{"filter":{"touched":{"by":"session","since":0}}}],"session": s2}),
        &a,
    );
    assert!(ids(&none).is_empty(), "{none}");
    let q = if none.get("results").is_some() {
        &none["results"][0]
    } else {
        &none
    };
    assert!(q["touched_note"].is_string(), "{none}");
    let by_id = t.ok(
        "find",
        json!({"queries":[{"filter":{"touched":{"by": s1,"since":0}}}],"session": s2}),
        &a,
    );
    assert_eq!(ids(&by_id), ["FT-2"], "{by_id}");
}

/// FT-1483: the caller's own writes come after what others did, so they never
/// push a peer's change out of the rows listed.
#[test]
fn own_writes_do_not_crowd_out_a_peers_change() {
    let t = t(true, false);
    let a = who("desk-a");
    let s = t.ok("brief", json!({}), &a)["session"].clone();
    t.create("theirs", "key-ft1483-peer", &who("desk-b"));
    for i in 0..11 {
        let plan = t.ok(
            "plan",
            json!({"session": s, "ops":[{"op":"create","kind":"task","fields":{"title":format!("mine {i}")}}]}),
            &a,
        );
        t.ok(
            "apply",
            json!({"session": s, "plan_id": plan["plan_id"], "idempotency_key": format!("key-ft1483-{i:02}")}),
            &a,
        );
    }
    let r = t.ok("brief", json!({"session": s}), &a);
    let recent = r["changes"]["recent"].as_array().unwrap();
    assert_eq!(recent[0]["agent"], "desk-b", "{r}");
    assert_eq!(r["changes"]["total"], 12, "{r}");
    assert_eq!(r["changes"]["own"], 11, "{r}");
}

use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ItemStore, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use serde_json::{Value, json};
use std::sync::Arc;

struct T {
    core: Core<MemStore>,
    clock: Arc<ManualClock>,
}

fn t_with(read_only: bool) -> T {
    let clock = Arc::new(ManualClock::new(10_000_000));
    let store = ItemStore::open(
        MemStore::new(),
        Arc::new(TestSchema::default()),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    T {
        core: Core::new(
            store,
            Config {
                read_only,
                default_actor: None,
            },
        ),
        clock,
    }
}
fn t() -> T {
    t_with(false)
}
fn who(n: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: n.into(),
            session: format!("{n}-s"),
        }),
    }
}

impl T {
    /// (structuredContent, is_error, text)
    fn call(&self, name: &str, args: Value, w: &Ident) -> (Value, bool, String) {
        let r = self.core.call(name, args.as_object().cloned(), w);
        let text = serde_json::to_value(&r.content).unwrap()[0]["text"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        // the text mirror is the structured content, complete
        let sc = r.structured_content.clone().unwrap_or(Value::Null);
        assert!(
            text.contains(&sc.to_string()),
            "text mirror must carry the full structuredContent"
        );
        (sc, r.is_error.unwrap_or(false), text)
    }
    fn ok(&self, name: &str, args: Value, w: &Ident) -> Value {
        let (sc, err, text) = self.call(name, args, w);
        assert!(!err, "{name} failed: {text}");
        sc
    }
    fn apply_ops(&self, ops: Value, key: &str, w: &Ident) -> Value {
        let p = self.ok("plan", json!({"ops": ops}), w);
        self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": key}),
            w,
        )
    }
}

fn epic() -> Value {
    json!([
        {"op":"create","kind":"epic","as":"$e","fields":{"title":"Ship the thing"}},
        {"op":"for_each","values":["alpha","beta","gamma"],"template":{"op":"create","kind":"task","as":"$t{i}","parent":"$e","fields":{"title":"Do {value}","description":"green when merged"}}},
        {"op":"link","from":"$t1","type":"blocks","to":"$t2"}
    ])
}

#[test]
fn catalog_is_strict_honest_and_deterministic() {
    let t = t();
    let names: Vec<&str> = t.core.catalog.iter().map(|d| d.name).collect();
    assert_eq!(
        names,
        [
            "brief", "find", "get", "history", "plan", "apply", "claim", "release", "comment"
        ]
    );
    for d in &t.core.catalog {
        assert_eq!(
            d.schema["additionalProperties"],
            json!(false),
            "{} schema must be closed",
            d.name
        );
        assert!(
            d.description.contains("Example"),
            "{} needs a usage example",
            d.name
        );
        let tool = serde_json::to_value(d.to_tool()).unwrap();
        let a = &tool["annotations"];
        for k in [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ] {
            assert!(a.get(k).is_some(), "{} missing {k}", d.name);
        }
        assert_eq!(a["readOnlyHint"], json!(d.read_only));
        if d.write {
            assert_eq!(a["readOnlyHint"], json!(false));
            assert!(
                d.schema["required"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r == "idempotency_key"),
                "{} must require a key",
                d.name
            );
        }
    }
    let size: usize = t
        .core
        .catalog
        .iter()
        .map(|d| serde_json::to_string(&d.to_tool()).unwrap().len())
        .sum();
    assert!(size < 16_000, "tools/list is {size} bytes");
}

#[test]
fn strict_input_names_the_argument() {
    let t = t();
    let (sc, err, _) = t.call("find", json!({"limit": "5", "bogus": 1}), &who("a"));
    assert!(err);
    assert_eq!(sc["error"]["code"], "invalid_argument");
    let args: Vec<&str> = sc["error"]["argument_errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["argument"].as_str().unwrap())
        .collect();
    assert!(args.contains(&"/limit") && args.contains(&"/bogus"));
    // a write refused on input is a not_applied write-result
    let (sc, err, _) = t.call("comment", json!({"id": "T-1", "body": "x"}), &who("a"));
    assert!(err);
    assert_eq!(sc["mws"]["outcome"], "not_applied");
    assert_eq!(
        sc["mws"]["argument_errors"][0]["argument"],
        "/idempotency_key"
    );
    let (sc, _, _) = t.call("get", json!({"ids": ["nope"]}), &who("a"));
    assert_eq!(sc["error"]["argument_errors"][0]["argument"], "/ids/0");
    assert!(sc["error"]["legal_next"].is_array());
}

#[test]
fn epic_with_children_is_one_plan_and_one_apply() {
    let t = t();
    let a = who("claude");
    let p = t.ok("plan", json!({"ops": epic()}), &a);
    assert!(p["plan_id"].as_str().unwrap().starts_with("pl-"));
    assert_eq!(p["next_call"]["tool"], "apply");
    assert_eq!(p["warnings"].as_array().unwrap().len(), 0);
    assert_eq!(
        t.ok("find", json!({"count_only": true}), &a)["counts"]["total"],
        0,
        "plan wrote nothing"
    );
    let r = t.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-epic-0001"}),
        &a,
    );
    assert_eq!(r["mws"]["outcome"], "applied");
    assert_eq!(r["mws"]["shape"], "write-result/0.1");
    assert_eq!(
        r["data"]["created_ids"],
        json!(["E-1", "T-2", "T-3", "T-4"])
    );
    assert_eq!(r["data"]["created"]["$e"], "E-1");
    assert!(r["data"]["ledger"]["head"].as_str().unwrap().len() == 64);
    let w = t.ok("get", json!({"ids": ["E-1"], "view": "work"}), &a);
    assert_eq!(w["items"][0]["children"].as_array().unwrap().len(), 3);
    let w = t.ok("get", json!({"ids": ["T-3"], "view": "work"}), &a);
    assert_eq!(w["items"][0]["blocked_by"], json!(["T-2"]));
    // a refused batch: every problem at once, no plan id
    let (sc, err, _) = t.call("plan", json!({"ops": [{"op":"create","kind":"nope"},{"op":"update","id":"T-2","set":{"status":"x"}}]}), &a);
    assert!(err);
    assert!(sc.get("plan_id").is_none());
    assert!(sc["error"]["problems"].as_array().unwrap().len() >= 2);
}

#[test]
fn idempotent_replay_and_key_reuse() {
    let t = t();
    let a = who("claude");
    let p = t.ok("plan", json!({"ops": epic()}), &a);
    let args = json!({"plan_id": p["plan_id"], "idempotency_key": "key-replay-01"});
    let first = t.ok("apply", args.clone(), &a);
    let again = t.ok("apply", args.clone(), &a);
    assert_eq!(again["mws"]["replayed"], true);
    assert_eq!(
        again["data"]["created_ids"].as_array().unwrap().len(),
        first["data"]["created_ids"].as_array().unwrap().len()
    );
    assert_eq!(
        t.ok("find", json!({"count_only": true}), &a)["counts"]["total"],
        4,
        "no duplicates"
    );
    let head = t.core.store.head();
    t.ok("apply", args, &a);
    assert_eq!(t.core.store.head(), head, "a replay writes nothing");
    // same key, different request
    let p2 = t.ok(
        "plan",
        json!({"ops": [{"op":"create","kind":"epic","fields":{"title":"other"}}]}),
        &a,
    );
    let (sc, err, _) = t.call(
        "apply",
        json!({"plan_id": p2["plan_id"], "idempotency_key": "key-replay-01"}),
        &a,
    );
    assert!(err);
    assert_eq!(sc["mws"]["code"], "idempotency_key_reused");
    // the plan was not consumed by the refused call? it was not even looked at: apply it with a new key
    t.ok(
        "apply",
        json!({"plan_id": p2["plan_id"], "idempotency_key": "key-replay-02"}),
        &a,
    );
    // plans are single use
    let (sc, _, _) = t.call(
        "apply",
        json!({"plan_id": p2["plan_id"], "idempotency_key": "key-replay-03"}),
        &a,
    );
    assert_eq!(sc["mws"]["code"], "plan_not_found");
    // another agent cannot use someone else's plan
    let p3 = t.ok(
        "plan",
        json!({"ops": [{"op":"create","kind":"epic","fields":{"title":"third"}}]}),
        &a,
    );
    let (sc, _, _) = t.call(
        "apply",
        json!({"plan_id": p3["plan_id"], "idempotency_key": "key-other-01"}),
        &who("grok"),
    );
    assert_eq!(sc["mws"]["code"], "plan_not_found");
    // the key can be looked up in the ledger by the same agent after a restart-like rebuild
    let rebuilt = flynnos_mcp::interim::Interim::rebuild(&t.core.store);
    assert!(matches!(
        rebuilt.check(
            "claude",
            "key-replay-01",
            &flynnos_items::canon::hash_value(&json!({"op":"apply","plan_id": 0}))
        ),
        flynnos_mcp::interim::KeyState::Reused(_) | flynnos_mcp::interim::KeyState::Replay(_)
    ));
}

#[test]
fn concurrent_agents_conflict_with_state_who_and_a_safe_replan() {
    let t = t();
    let (a, b) = (who("claude-a"), who("claude-b"));
    t.apply_ops(
        json!([{"op":"create","kind":"task","fields":{"title":"X","description":"d"}}]),
        "key-seed-0001",
        &a,
    );
    let v1 = t.ok("get", json!({"ids": ["T-1"]}), &b)["items"][0]["v"].clone();
    // both plan against v1
    let pa = t.ok(
        "plan",
        json!({"ops": [{"op":"update","id":"T-1","expected_version":v1,"set":{"status":"doing"}}]}),
        &a,
    );
    let pb = t.ok(
        "plan",
        json!({"ops": [{"op":"update","id":"T-1","expected_version":v1,"set":{"priority":1}}]}),
        &b,
    );
    t.ok(
        "apply",
        json!({"plan_id": pa["plan_id"], "idempotency_key": "key-a-apply1"}),
        &a,
    );
    let (sc, err, text) = t.call(
        "apply",
        json!({"plan_id": pb["plan_id"], "idempotency_key": "key-b-apply1"}),
        &b,
    );
    assert!(err);
    assert_eq!(sc["mws"]["outcome"], "not_applied");
    assert_eq!(sc["mws"]["code"], "conflict");
    let c = &sc["error"]["conflicts"][0];
    assert_eq!(c["id"], "T-1");
    assert_eq!(c["changed_by"]["agent"], "claude-a");
    assert_eq!(c["changed"], json!(["/fields/status"]));
    assert_eq!(
        c["current_state"]["fields"]["status"], "doing",
        "state is JSON, not prose"
    );
    assert_eq!(sc["mws"]["conflict"]["current_version"], "v:2");
    assert_eq!(sc["mws"]["read_with"]["tool"], "get");
    assert!(text.contains("nothing was written"));
    // different fields: a ready re-plan with the new version, not a blind retry of the old body
    let replan = &sc["error"]["replan"];
    assert_eq!(replan["tool"], "plan");
    assert_eq!(replan["arguments"]["ops"][0]["expected_version"], "v:2");
    let p = t.ok("plan", replan["arguments"].clone(), &b);
    t.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-b-apply2"}),
        &b,
    );
    let it = &t.ok("get", json!({"ids": ["T-1"], "view": "full"}), &b)["items"][0];
    assert_eq!(
        (
            it["fields"]["status"].as_str(),
            it["fields"]["priority"].as_i64()
        ),
        (Some("doing"), Some(1)),
        "both writers' changes survive"
    );
    // same field: no re-plan is offered
    let v = t.ok("get", json!({"ids": ["T-1"]}), &a)["items"][0]["v"].clone();
    let pa = t.ok(
        "plan",
        json!({"ops": [{"op":"update","id":"T-1","expected_version":v,"set":{"status":"done"}}]}),
        &a,
    );
    let pb = t.ok(
        "plan",
        json!({"ops": [{"op":"update","id":"T-1","expected_version":v,"set":{"status":"todo"}}]}),
        &b,
    );
    t.ok(
        "apply",
        json!({"plan_id": pa["plan_id"], "idempotency_key": "key-a-apply3"}),
        &a,
    );
    let (sc, _, _) = t.call(
        "apply",
        json!({"plan_id": pb["plan_id"], "idempotency_key": "key-b-apply3"}),
        &b,
    );
    assert!(sc["error"]["replan"].is_null());
    assert!(
        sc["error"]["replan_note"]
            .as_str()
            .unwrap()
            .contains("same fields")
    );
    // a stale version at plan time is refused the same way, with no plan id
    let (sc, err, _) = t.call(
        "plan",
        json!({"ops": [{"op":"update","id":"T-1","expected_version":v,"set":{"status":"todo"}}]}),
        &b,
    );
    assert!(err && sc["error"]["code"] == "conflict" && sc["mws"]["outcome"] == "not_applied");
    // missing version is a typed error that says how to fix it
    let (sc, _, _) = t.call(
        "plan",
        json!({"ops": [{"op":"update","id":"T-1","set":{"status":"todo"}}]}),
        &b,
    );
    assert_eq!(sc["error"]["problems"][0]["code"], "version_required");
}

#[test]
fn leases_expire_and_stale_generations_are_refused() {
    let t = t();
    let (a, b) = (who("a"), who("b"));
    t.apply_ops(
        json!([{"op":"create","kind":"task","fields":{"title":"X","description":"d"}}]),
        "key-seed-0002",
        &a,
    );
    let c1 = t.ok(
        "claim",
        json!({"ids": ["T-1"], "ttl_s": 30, "idempotency_key": "key-claim-a1"}),
        &a,
    );
    let token = c1["data"]["token"].as_str().unwrap().to_owned();
    assert_eq!(c1["data"]["generations"]["T-1"], 1);
    // B is locked out and told who holds it
    let (sc, _, _) = t.call(
        "plan",
        json!({"ops": [{"op":"update","id":"T-1","expected_version":"v:1","set":{"priority":2}}]}),
        &b,
    );
    assert_eq!(sc["error"]["problems"][0]["code"], "locked");
    // comments are never locked
    t.ok(
        "comment",
        json!({"id": "T-1", "body": "hello from b", "idempotency_key": "key-cmt-0001"}),
        &b,
    );
    // A writes with its claim
    let p = t.ok("plan", json!({"ops": [{"op":"update","id":"T-1","expected_version":"v:1","set":{"priority":2}}], "claim": {"id": "cl-1", "token": token}}), &a);
    t.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-a-write1"}),
        &a,
    );
    // a replay while the lease is live returns the same token again
    let replay = t.ok(
        "claim",
        json!({"ids": ["T-1"], "ttl_s": 30, "idempotency_key": "key-claim-a1"}),
        &a,
    );
    assert_eq!(replay["mws"]["replayed"], true);
    assert_eq!(replay["data"]["token"], json!(token));

    // the lease runs out
    t.clock.advance(31_000);
    let (sc, _, _) = t.call("plan", json!({"ops": [{"op":"update","id":"T-1","expected_version":"v:2","set":{"priority":3}}], "claim": {"id": "cl-1", "token": token}}), &a);
    assert_eq!(sc["error"]["problems"][0]["code"], "claim_expired");
    // B takes it over: generation 2
    let c2 = t.ok(
        "claim",
        json!({"ids": ["T-1"], "idempotency_key": "key-claim-b1"}),
        &b,
    );
    assert_eq!(c2["data"]["generations"]["T-1"], 2);
    let (sc, _, _) = t.call("plan", json!({"ops": [{"op":"update","id":"T-1","expected_version":"v:2","set":{"priority":3}}], "claim": {"id": "cl-1", "token": token}}), &a);
    assert_eq!(sc["error"]["problems"][0]["code"], "stale_generation");
    let (sc, _, _) = t.call(
        "claim",
        json!({"renew": {"id": "cl-1", "token": token}, "idempotency_key": "key-claim-a2"}),
        &a,
    );
    assert_eq!(sc["mws"]["code"], "stale_generation");
    // a wrong token is not permitted; release with the right one frees the item
    let (sc, _, _) = t.call(
        "release",
        json!({"claim": "cl-2", "token": "nope", "idempotency_key": "key-rel-0001"}),
        &b,
    );
    assert_eq!(sc["mws"]["code"], "not_permitted");
    t.ok(
        "release",
        json!({"claim": "cl-2", "token": c2["data"]["token"], "idempotency_key": "key-rel-0002"}),
        &b,
    );
    t.apply_ops(
        json!([{"op":"update","id":"T-1","expected_version":"v:2","set":{"priority":3}}]),
        "key-a-write2",
        &a,
    );
    let w = t.ok("get", json!({"ids": ["T-1"], "view": "work"}), &a);
    assert_eq!(w["items"][0]["comments"]["count"], 1);
}

#[test]
fn budgets_cursors_fields_and_cost_hints() {
    let t = t();
    let a = who("a");
    let ops: Vec<Value> = (0..40).map(|i| json!({"op":"create","kind":"task","fields":{"title":format!("Task number {i} with a longish title to take some bytes up"),"description":"d","priority":i % 5}})).collect();
    t.apply_ops(json!(ops[..30]), "key-bulk-0001", &a);
    t.apply_ops(json!(ops[30..]), "key-bulk-0002", &a);
    let r = t.ok("find", json!({"limit": 200, "max_bytes": 1500}), &a);
    assert_eq!(r["counts"]["total"], 40);
    assert_eq!(r["truncated"], true);
    assert_eq!(r["narrow"]["argument"], "limit");
    assert!(r["shown"].as_u64().unwrap() < 40);
    // pages with the cursor cover everything exactly once
    let mut seen = r["rows"].as_array().unwrap().len();
    let mut cur = r["next_cursor"].as_str().map(str::to_owned);
    while let Some(c) = cur {
        let r = t.ok(
            "find",
            json!({"limit": 200, "max_bytes": 1500, "cursor": c}),
            &a,
        );
        seen += r["rows"].as_array().unwrap().len();
        cur = r["next_cursor"].as_str().map(str::to_owned);
    }
    assert_eq!(seen, 40);
    // a cursor from another query is refused
    let (sc, err, _) = t.call(
        "find",
        json!({"text": "zzz", "cursor": "cur:5:deadbeef"}),
        &a,
    );
    assert!(err && sc["error"]["code"] == "cursor_invalid");
    // field selection, filters, text
    let r = t.ok(
        "find",
        json!({"filter": {"priority": {"lte": 1}}, "fields": ["priority"], "limit": 3}),
        &a,
    );
    for row in r["rows"].as_array().unwrap() {
        assert!(row["priority"].as_i64().unwrap() <= 1);
        assert!(row.get("title").is_none());
    }
    let r = t.ok("find", json!({"text": "number 17"}), &a);
    assert!(r["counts"]["total"].as_u64().unwrap() >= 1);
    assert!(
        r["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["title"].as_str().unwrap_or("").contains("number 17"))
    );
    // cost hint
    let r = t.ok("find", json!({"limit": 10, "cost_hint": true}), &a);
    assert!(r["cost"]["approx_tokens"].as_u64().unwrap() > 0);
    assert!(!r["cost"]["cheaper"].as_array().unwrap().is_empty());
    // multi-get over budget names what was left out
    let ids: Vec<String> = (1..=30).map(|i| format!("T-{i}")).collect();
    let r = t.ok(
        "get",
        json!({"ids": ids, "view": "full", "max_bytes": 2500}),
        &a,
    );
    assert_eq!(r["truncated"], true);
    assert!(!r["omitted_ids"].as_array().unwrap().is_empty());
    assert_eq!(r["narrow"]["argument"], "ids");
    let r = t.ok(
        "get",
        json!({"ids": ["T-1", "T-999"], "view": "summary", "cost_hint": true}),
        &a,
    );
    assert_eq!(r["not_found"].as_array().unwrap().len(), 1);
    assert!(
        r["cost"]["by_view_approx_tokens"]["full"].as_u64().unwrap()
            >= r["cost"]["by_view_approx_tokens"]["summary"]
                .as_u64()
                .unwrap()
    );
}

#[test]
fn unknown_filter_key_is_an_error_not_an_empty_result() {
    let t = t();
    let (sc, err, _) = t.call("find", json!({"filter": {"nope": 1}}), &who("a"));
    assert!(err);
    assert_eq!(
        sc["error"]["argument_errors"][0]["argument"],
        "/filter/nope"
    );
}

#[test]
fn brief_history_and_the_change_feed() {
    let t = t();
    let (a, b) = (who("a"), who("b"));
    let r = t.ok("brief", json!({}), &a);
    let m0 = r["marker"].as_str().unwrap().to_owned();
    t.apply_ops(epic(), "key-brief-001", &a);
    t.ok(
        "claim",
        json!({"ids": ["T-2"], "idempotency_key": "key-brief-002"}),
        &b,
    );
    t.ok(
        "comment",
        json!({"id": "T-3", "body": "note", "idempotency_key": "key-brief-003"}),
        &a,
    );
    let r = t.ok("brief", json!({"since": m0}), &a);
    assert_eq!(r["counts"]["task"]["open"], 3);
    assert_eq!(r["in_progress"][0]["holder"], "b");
    assert_eq!(r["blocked"][0]["id"], "T-3");
    assert!(r["changes"]["total"].as_u64().unwrap() >= 5);
    // suggested next: open, unblocked, unclaimed leaves
    let next: Vec<&str> = r["next"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    assert_eq!(next, ["T-4"]);
    let h = t.ok("history", json!({"since": m0}), &a);
    let ops: Vec<&str> = h["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["op"].as_str().unwrap())
        .collect();
    assert!(ops.contains(&"create") && ops.contains(&"link"));
    assert!(h["next_since"].as_str().unwrap().starts_with("m:"));
    let h = t.ok("history", json!({"id": "T-2"}), &a);
    assert_eq!(h["entries"][0]["op"], "link");
    assert_eq!(h["entries"][0]["agent"], "a");
    let g = t.ok("get", json!({"ids": ["T-2"], "view": "history"}), &a);
    assert_eq!(g["items"][0]["history"].as_array().unwrap().len(), 2);
}

#[test]
fn read_only_mode_blocks_every_write_and_identity_is_required() {
    let t = t_with(true);
    let a = who("a");
    t.ok("brief", json!({}), &a);
    let p = t.ok(
        "plan",
        json!({"ops": [{"op":"create","kind":"epic","fields":{"title":"x"}}]}),
        &a,
    );
    for (name, args) in [
        (
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": "key-ro-00001"}),
        ),
        (
            "claim",
            json!({"ids": ["E-1"], "idempotency_key": "key-ro-00002"}),
        ),
        (
            "release",
            json!({"claim": "cl-1", "token": "x", "idempotency_key": "key-ro-00003"}),
        ),
        (
            "comment",
            json!({"id": "E-1", "body": "x", "idempotency_key": "key-ro-00004"}),
        ),
    ] {
        let (sc, err, _) = t.call(name, args, &a);
        assert!(err, "{name}");
        assert_eq!(sc["mws"]["code"], "read_only", "{name}");
        assert_eq!(sc["mws"]["outcome"], "not_applied");
    }
    assert!(t.core.store.read(|v, _| v.journal.is_empty()));
    let t = self::t();
    let (sc, err, _) = t.call(
        "comment",
        json!({"id": "E-1", "body": "x", "idempotency_key": "key-id-00001"}),
        &Ident::default(),
    );
    assert!(err);
    assert_eq!(sc["mws"]["code"], "not_permitted");
}

#[test]
fn closed_error_codes_only() {
    let t = t();
    let a = who("a");
    for (name, args) in [
        ("get", json!({"ids": ["T-9"]})),
        ("history", json!({"id": "T-9"})),
        ("history", json!({})),
        ("find", json!({"cursor": "x"})),
        ("brief", json!({"since": "x"})),
    ] {
        let (sc, err, _) = t.call(name, args, &a);
        assert!(err);
        let code = sc["error"]["code"].as_str().unwrap();
        assert!(flynnos_mcp::result::CODES.contains(&code), "{code}");
        assert!(sc["error"]["legal_next"].is_array());
    }
}

#[test]
fn claim_replay_token_and_tokenless_release() {
    let t = t();
    let (a, b) = (who("a"), who("b"));
    t.apply_ops(
        json!([{"op":"create","kind":"task","fields":{"title":"X","description":"d"}}]),
        "key-seed-0003",
        &a,
    );
    let c = t.ok(
        "claim",
        json!({"ids": ["T-1"], "ttl_s": 60, "idempotency_key": "key-claim-nt1"}),
        &a,
    );
    let token = c["data"]["token"].clone();
    let r = t.ok(
        "claim",
        json!({"ids": ["T-1"], "ttl_s": 60, "idempotency_key": "key-claim-nt1"}),
        &a,
    );
    assert_eq!(r["data"]["token"], token);
    // restart: the token is only in memory
    t.core.interim.lock().unwrap().tokens.clear();
    let r = t.ok(
        "claim",
        json!({"ids": ["T-1"], "ttl_s": 60, "idempotency_key": "key-claim-nt1"}),
        &a,
    );
    assert!(r["data"].get("token").is_none());
    let (sc, _, _) = t.call(
        "release",
        json!({"claim": "cl-1", "idempotency_key": "key-rel-nt-01"}),
        &b,
    );
    assert_eq!(sc["mws"]["code"], "not_permitted");
    t.ok(
        "release",
        json!({"claim": "cl-1", "idempotency_key": "key-rel-nt-02"}),
        &a,
    );
    assert_eq!(
        t.ok("get", json!({"ids": ["T-1"], "view": "work"}), &a)["items"][0]["claim"],
        Value::Null
    );
}

#[test]
fn unknown_tool_is_known_to_nobody_and_plans_ignore_the_clock() {
    let t = t();
    assert!(t.core.knows("find") && !t.core.knows("nope"));
    let a = who("a");
    let op = json!([{"op":"create","kind":"epic","fields":{"title":"x"}}]);
    let p1 = t.ok("plan", json!({"ops": op}), &a)["plan_id"]
        .as_str()
        .unwrap()
        .to_owned();
    t.clock.advance(5_000_000);
    let p2 = t.ok("plan", json!({"ops": op}), &a)["plan_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let n = |p: &str| p[3..].parse::<u64>().unwrap();
    assert_eq!(n(&p2), n(&p1) + 1);
}

#[test]
fn for_each_is_refused_before_it_expands_and_oversized_templates_are_refused() {
    let t = t();
    let a = who("a");
    let values: Vec<usize> = (0..100_000).collect();
    let start = std::time::Instant::now();
    let (sc, err, _) = t.call("plan", json!({"ops": [{"op":"for_each","values":values,"template":{"op":"create","kind":"epic","fields":{"title":"e {i}"}}}]}), &a);
    assert!(err);
    assert!(
        sc["error"]["problems"][0]["message"]
            .as_str()
            .unwrap()
            .contains("would expand")
    );
    assert!(start.elapsed().as_secs() < 5);
    let big = "x".repeat(9_000);
    let (sc, err, _) = t.call("plan", json!({"ops": [{"op":"for_each","values":["a"],"template":{"op":"create","kind":"epic","fields":{"title":big}}}]}), &a);
    assert!(err);
    assert!(
        sc["error"]["problems"][0]["message"]
            .as_str()
            .unwrap()
            .contains("template is larger")
    );
}

#[test]
fn an_over_budget_first_row_is_marked_truncated() {
    let t = t();
    let a = who("a");
    t.apply_ops(json!([{"op":"create","kind":"task","fields":{"title":"x","description":"d".repeat(3000)}}]), "key-trunc-001", &a);
    let r = t.ok(
        "get",
        json!({"ids": ["T-1"], "view": "full", "max_bytes": 500}),
        &a,
    );
    assert_eq!(r["items"].as_array().unwrap().len(), 1);
    assert_eq!(r["truncated"], true);
}

use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::Clock as _;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

struct T {
    core: Core<MemStore>,
    clock: Arc<ManualClock>,
}

fn t_with(read_only: bool) -> T {
    t_in(read_only, HomeZone::default())
}

fn t_in(read_only: bool, time_zone: HomeZone) -> T {
    let clock = Arc::new(ManualClock::new(10_000_000));
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    T {
        core: Core::new(
            Arc::new(tron),
            Config {
                read_only,
                human: false,
                default_actor: None,
                time_zone,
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
        door: flynnos_sextant::Door::Local,
        scopes: None,
    }
}

impl T {
    /// (structuredContent, is_error, text)
    fn call(&self, name: &str, args: Value, w: &Ident) -> (Value, bool, String) {
        if name == "find" && args.get("queries").is_none() {
            return self.find_one(args, w);
        }
        self.call_raw(name, args, w)
    }
    /// `find` takes only `queries`; most tests here ask one question, so this
    /// wraps it as a one-item list and hands back that query's result (a
    /// refused query as an error, its argument paths without /queries/0).
    fn find_one(&self, mut args: Value, w: &Ident) -> (Value, bool, String) {
        let mut wrap = serde_json::Map::new();
        for k in ["max_bytes", "cost_hint"] {
            if let Some(v) = args.as_object_mut().and_then(|m| m.remove(k)) {
                wrap.insert(k.into(), v);
            }
        }
        wrap.insert("queries".into(), json!([args]));
        let (sc, err, text) = self.call_raw("find", Value::Object(wrap), w);
        let strip = |mut v: Value| {
            if let Some(a) = v["error"]["argument_errors"].as_array_mut() {
                for e in a {
                    if let Some(p) = e["argument"].as_str() {
                        e["argument"] = json!(p.strip_prefix("/queries/0").unwrap_or(p));
                    }
                }
            }
            v
        };
        if err {
            return (strip(sc), true, text);
        }
        let mut r = sc["results"][0].clone();
        if r.get("error").is_some() {
            return (strip(r), true, text);
        }
        if let Some(c) = sc.get("cost") {
            r["cost"] = c.clone();
        }
        (r, false, text)
    }
    fn call_raw(&self, name: &str, args: Value, w: &Ident) -> (Value, bool, String) {
        let r = self.core.call(name, args.as_object().cloned(), w);
        let text = serde_json::to_value(&r.content).unwrap()[0]["text"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        // the text mirror is the structured content, complete (brief writes
        // its keys in a fixed order, so it is compared as parsed JSON)
        let sc = r.structured_content.clone().unwrap_or(Value::Null);
        assert!(
            text.contains(&sc.to_string())
                || serde_json::from_str::<Value>(&text).is_ok_and(|t| t == sc),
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
            "brief",
            "find",
            "get",
            "history",
            "recall",
            "plan",
            "apply",
            "claim",
            "release",
            "comment",
            "upload",
            "device",
            "device_copy",
            "home_assistant",
            "screen",
            "tv"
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
            if d.name.starts_with("device") || ["home_assistant", "screen", "tv"].contains(&d.name)
            {
                // a command is a new job every time, on purpose: the same
                // one twice is no retry. The hint says so, and no client
                // repeats the call by itself.
                assert_eq!(a["idempotentHint"], json!(false));
                continue;
            }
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
    // The size of tools/list is a token budget now: tests/it/budget.rs (F-023).
}

#[test]
fn strict_input_names_the_argument() {
    let t = t();
    let (sc, err, _) = t.call("find", json!({"limit": "five", "bogus": 1}), &who("a"));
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
    let (sc, err, _) = t.call("comment", json!({"id": "FT-1", "body": "x"}), &who("a"));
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
    // FT-641: no empty lists and no fixed text
    assert!(p.get("warnings").is_none(), "{p}");
    assert!(
        p.get("digest").is_none() && p.get("interim").is_none(),
        "{p}"
    );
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
    assert_eq!(r["mws"]["shape"], "write-result/0.2");
    assert_eq!(
        r["data"]["created_ids"],
        json!(["FT-1", "FT-2", "FT-3", "FT-4"])
    );
    assert_eq!(r["data"]["created"]["$e"], "FT-1");
    assert_eq!(r["data"]["ledger"]["head"].as_str().unwrap().len(), 12);
    let w = t.ok("get", json!({"ids": ["FT-1"], "view": "work"}), &a);
    assert_eq!(w["items"][0]["children"].as_array().unwrap().len(), 3);
    let w = t.ok("get", json!({"ids": ["FT-3"], "view": "work"}), &a);
    assert_eq!(w["items"][0]["blocked_by"], json!(["FT-2"]));
    // a refused batch: every problem at once, no plan id
    let (sc, err, _) = t.call("plan", json!({"ops": [{"op":"create","kind":"nope"},{"op":"update","id":"FT-2","set":{"status":"x"}}]}), &a);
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
    assert!(
        t.core
            .tron
            .key_known_after_restart("claude", "key-replay-01")
    );
}

#[test]
fn concurrent_agents_on_other_fields_both_apply_and_on_the_same_field_conflict() {
    let t = t();
    let (a, b) = (who("claude-a"), who("claude-b"));
    t.apply_ops(
        json!([{"op":"create","kind":"task","fields":{"title":"X","description":"d"}}]),
        "key-seed-0001",
        &a,
    );
    let v1 = t.ok("get", json!({"ids": ["FT-1"]}), &b)["items"][0]["v"].clone();
    // both plan against v1
    let pa = t.ok(
        "plan",
        json!({"ops": [{"op":"update","id":"FT-1","expected_version":v1,"set":{"status":"doing"}}]}),
        &a,
    );
    let pb = t.ok(
        "plan",
        json!({"ops": [{"op":"update","id":"FT-1","expected_version":v1,"set":{"priority":1}}]}),
        &b,
    );
    t.ok(
        "apply",
        json!({"plan_id": pa["plan_id"], "idempotency_key": "key-a-apply1"}),
        &a,
    );
    // different fields: B's stale plan is planned again on v:2 under the
    // lock and applies; the result says so (F-021 #3)
    let r = t.ok(
        "apply",
        json!({"plan_id": pb["plan_id"], "idempotency_key": "key-b-apply1"}),
        &b,
    );
    assert_eq!(
        r["data"]["replanned"],
        json!([{"id": "FT-1", "from": "v:1", "to": "v:2", "others_changed": ["status"]}]),
        "{r}"
    );
    let it = &t.ok("get", json!({"ids": ["FT-1"], "view": "full"}), &b)["items"][0];
    assert_eq!(
        (
            it["fields"]["status"].as_str(),
            it["fields"]["priority"].as_i64()
        ),
        (Some("doing"), Some(1)),
        "both writers' changes survive"
    );
    // a stale version at plan time is planned again too, and the preview says so
    let p = t.ok(
        "plan",
        json!({"ops": [{"op":"update","id":"FT-1","expected_version":v1,"set":{"description":"e"}}]}),
        &a,
    );
    assert_eq!(p["replanned"][0]["to"], "v:3", "{p}");
    assert_eq!(
        p["replanned"][0]["others_changed"],
        json!(["priority", "status"])
    );
    // same field: no re-plan is offered
    let v = t.ok("get", json!({"ids": ["FT-1"]}), &a)["items"][0]["v"].clone();
    let pa = t.ok(
        "plan",
        json!({"ops": [{"op":"update","id":"FT-1","expected_version":v,"set":{"status":"done"}}]}),
        &a,
    );
    let pb = t.ok(
        "plan",
        json!({"ops": [{"op":"update","id":"FT-1","expected_version":v,"set":{"status":"todo"}}]}),
        &b,
    );
    t.ok(
        "apply",
        json!({"plan_id": pa["plan_id"], "idempotency_key": "key-a-apply3"}),
        &a,
    );
    let (sc, err, text) = t.call(
        "apply",
        json!({"plan_id": pb["plan_id"], "idempotency_key": "key-b-apply3"}),
        &b,
    );
    assert!(err);
    assert_eq!(sc["mws"]["outcome"], "not_applied");
    assert_eq!(sc["mws"]["code"], "conflict");
    let c = &sc["error"]["conflicts"][0];
    assert_eq!(c["id"], "FT-1");
    assert_eq!(c["changed_by"]["agent"], "claude-a");
    // the field names are in overlap only (FT-408)
    assert!(
        c.get("changed").is_none() && c.get("wanted").is_none(),
        "{c}"
    );
    // the version the other agent's apply made, read back after it
    let now_v = t.ok("get", json!({"ids": ["FT-1"]}), &a)["items"][0]["v"].clone();
    assert_eq!(c["changed_by"]["versions"], now_v, "{c}");
    // legal_next names the conflicting item although the call had no ids
    // (FT-407); the retry with its current v comes first (FT-901)
    assert_eq!(sc["error"]["legal_next"][0]["tool"], "plan", "{sc}");
    assert!(
        sc["error"]["legal_next"][0]["args"]["ops"]
            .as_str()
            .unwrap()
            .contains("for FT-1"),
        "{sc}"
    );
    assert_eq!(
        sc["error"]["legal_next"][1]["args"]["ids"],
        json!(["FT-1"]),
        "{sc}"
    );
    // the field both changed, its value now and who wrote it
    assert_eq!(c["overlap"][0]["field"], "status");
    // its value is in current_state once, not again in the overlap row
    assert!(c["overlap"][0].get("value").is_none(), "{c}");
    assert_eq!(c["overlap"][0]["by"]["agent"], "claude-a");
    assert_eq!(
        c["current_state"]["fields"]["status"], "done",
        "state is JSON, not prose"
    );
    assert_eq!(sc["mws"]["read_with"]["tool"], "get");
    assert!(text.contains("nothing was written"));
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
        json!({"ops": [{"op":"update","id":"FT-1","expected_version":v,"set":{"status":"todo"}}]}),
        &b,
    );
    assert!(err && sc["error"]["code"] == "conflict" && sc["mws"]["outcome"] == "not_applied");
    // missing version is a typed error that says how to fix it
    let (sc, _, _) = t.call(
        "plan",
        json!({"ops": [{"op":"update","id":"FT-1","set":{"status":"todo"}}]}),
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
        json!({"ids": ["FT-1"], "ttl_s": 30, "idempotency_key": "key-claim-a1"}),
        &a,
    );
    let token = c1["data"]["token"].as_str().unwrap().to_owned();
    assert_eq!(c1["data"]["generations"]["FT-1"], 1);
    // B is locked out and told who holds it
    let (sc, _, _) = t.call(
        "plan",
        json!({"ops": [{"op":"update","id":"FT-1","expected_version":"v:1","set":{"priority":2}}]}),
        &b,
    );
    assert_eq!(sc["error"]["problems"][0]["code"], "locked");
    // comments are never locked
    t.ok(
        "comment",
        json!({"id": "FT-1", "body": "hello from b", "idempotency_key": "key-cmt-0001"}),
        &b,
    );
    // A writes with its claim
    let p = t.ok("plan", json!({"ops": [{"op":"update","id":"FT-1","expected_version":"v:1","set":{"priority":2}}], "claim": {"id": "cl-1", "token": token}}), &a);
    t.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-a-write1"}),
        &a,
    );
    // a replay while the lease is live returns the same token again
    let replay = t.ok(
        "claim",
        json!({"ids": ["FT-1"], "ttl_s": 30, "idempotency_key": "key-claim-a1"}),
        &a,
    );
    assert_eq!(replay["mws"]["replayed"], true);
    assert_eq!(replay["data"]["token"], json!(token));

    // the lease runs out
    t.clock.advance(31_000);
    let (sc, _, _) = t.call("plan", json!({"ops": [{"op":"update","id":"FT-1","expected_version":"v:2","set":{"priority":3}}], "claim": {"id": "cl-1", "token": token}}), &a);
    assert_eq!(sc["error"]["problems"][0]["code"], "claim_expired");
    // FT-1062: nobody holds the item now, so the first way on is to drop the claim
    assert!(
        sc["error"]["legal_next"][0]["why"]
            .as_str()
            .unwrap()
            .contains("without the claim"),
        "{sc}"
    );
    // a replay of the claim call after the lease ended says so
    let late = t.ok(
        "claim",
        json!({"ids": ["FT-1"], "ttl_s": 30, "idempotency_key": "key-claim-a1"}),
        &a,
    );
    assert_eq!(late["data"]["claim_state"], "expired", "{late}");
    assert!(late["data"].get("token").is_none(), "{late}");
    // B takes it over: generation 2
    let c2 = t.ok(
        "claim",
        json!({"ids": ["FT-1"], "idempotency_key": "key-claim-b1"}),
        &b,
    );
    assert_eq!(c2["data"]["generations"]["FT-1"], 2);
    // FT-1074: B is told it took over another session's lapsed lease
    assert_eq!(c2["data"]["took_over"][0]["claim"], "cl-1", "{c2}");
    assert_eq!(c2["data"]["took_over"][0]["item"], "FT-1", "{c2}");
    // and a replay says whose call it describes
    let again = t.ok(
        "claim",
        json!({"ids": ["FT-1"], "idempotency_key": "key-claim-b1"}),
        &b,
    );
    assert!(
        again["data"]["first_call"]["session"].is_string(),
        "{again}"
    );
    let (sc, _, _) = t.call("plan", json!({"ops": [{"op":"update","id":"FT-1","expected_version":"v:2","set":{"priority":3}}], "claim": {"id": "cl-1", "token": token}}), &a);
    assert_eq!(sc["error"]["problems"][0]["code"], "stale_generation");
    // FT-1074: the holder block as locked gives it, and no plain claim again
    let p0 = &sc["error"]["problems"][0];
    assert_eq!(p0["claim"], "cl-2", "{sc}");
    assert!(p0["session"].is_string(), "{sc}");
    assert!(p0["seconds_left"].is_number(), "{sc}");
    // FT-1074: the same holder block as locked
    assert!(p0["t_local"].is_string(), "{sc}");
    assert_eq!(sc["error"]["legal_next"][0]["tool"], "get", "{sc}");
    let (sc, _, _) = t.call(
        "claim",
        json!({"renew": {"id": "cl-1", "token": token}, "idempotency_key": "key-claim-a2"}),
        &a,
    );
    assert_eq!(sc["mws"]["code"], "stale_generation");
    // the renew's next step names the item, not a placeholder
    assert!(!sc.to_string().contains("<item id>"), "{sc}");
    assert!(sc.to_string().contains("\"ids\":[\"FT-1\"]"), "{sc}");
    // a wrong token is not permitted; release with the right one frees the item
    let (sc, _, _) = t.call(
        "release",
        json!({"disposition":"done","claim": "cl-2", "token": "nope", "idempotency_key": "key-rel-0001"}),
        &b,
    );
    assert_eq!(sc["mws"]["code"], "not_permitted");
    t.ok(
        "release",
        json!({"disposition":"done","claim": "cl-2", "token": c2["data"]["token"], "idempotency_key": "key-rel-0002"}),
        &b,
    );
    t.apply_ops(
        json!([{"op":"update","id":"FT-1","expected_version":"v:2","set":{"priority":3}}]),
        "key-a-write2",
        &a,
    );
    let w = t.ok("get", json!({"ids": ["FT-1"], "view": "work"}), &a);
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
        json!({"ids": ["FT-1", "FT-999"], "view": "summary", "cost_hint": true}),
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
        json!({"ids": ["FT-2"], "idempotency_key": "key-brief-002"}),
        &b,
    );
    t.ok(
        "comment",
        json!({"id": "FT-3", "body": "note", "idempotency_key": "key-brief-003"}),
        &a,
    );
    let r = t.ok("brief", json!({"since": m0}), &a);
    assert_eq!(r["counts"]["task"]["open"], 3);
    assert_eq!(r["in_progress"][0]["holder"], "b");
    assert_eq!(r["blocked"][0]["id"], "FT-3");
    assert!(r["changes"]["total"].as_u64().unwrap() >= 5);
    // suggested next: open, unblocked, unclaimed leaves
    let next: Vec<&str> = r["next"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    assert_eq!(next, ["FT-4"]);
    let h = t.ok("history", json!({"since": m0}), &a);
    let ops: Vec<&str> = h["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["op"].as_str().unwrap())
        .collect();
    assert!(ops.contains(&"create") && ops.contains(&"link"));
    assert!(h["next_since"].as_str().unwrap().starts_with("m:"));
    let h = t.ok("history", json!({"id": "FT-2"}), &a);
    // b's claim is the newest entry (FT-767), then a's link
    assert_eq!(h["entries"][0]["op"], "claim");
    assert_eq!(h["entries"][0]["agent"], "b");
    assert_eq!(h["entries"][1]["op"], "link");
    assert_eq!(h["entries"][1]["agent"], "a");
    // view history reads the same entries as the history tool, the claim
    // included (FT-896)
    let g = t.ok("get", json!({"ids": ["FT-2"], "view": "history"}), &a);
    let n = h["entries"].as_array().unwrap().len();
    assert_eq!(g["items"][0]["history"].as_array().unwrap().len(), n);
    assert_eq!(g["items"][0]["history"][0]["op"], "claim");
}

#[test]
fn links_are_records_with_ids_and_a_voided_end_is_listed_as_dangling() {
    let t = t();
    let a = who("a");
    t.apply_ops(epic(), "key-links-001", &a); // FT-2 blocks FT-3 is LK-1
    let g = t.ok("get", json!({"ids": ["FT-2"], "view": "work"}), &a);
    assert_eq!(g["items"][0]["links"][0]["lk"], "LK-1");
    assert_eq!(g["items"][0]["links"][0]["says"], "blocks");
    let g = t.ok("get", json!({"ids": ["FT-3"], "view": "work"}), &a);
    assert_eq!(g["items"][0]["linked_from"][0]["lk"], "LK-1");
    assert_eq!(g["items"][0]["linked_from"][0]["says"], "blocked by");
    assert_eq!(g["items"][0]["blocked_by"], json!(["FT-2"]));
    assert_eq!(t.ok("brief", json!({}), &a)["dangling_total"], 0);
    // voiding FT-3 hides it; the link stays stored and is listed until removed
    t.apply_ops(
        json!([{"op":"void","id":"FT-3","expected_version":"v:1"}]),
        "key-links-002",
        &a,
    );
    let b = t.ok("brief", json!({}), &a);
    assert_eq!(b["dangling_total"], 1);
    assert_eq!(b["dangling"][0]["lk"], "LK-1");
    assert_eq!(b["dangling"][0]["gone"], "FT-3");
    assert_eq!(
        b["dangling"][0]["fix"],
        json!({"op": "unlink", "link": "LK-1"})
    );
    t.apply_ops(json!([{"op":"unlink","link":"LK-1"}]), "key-links-003", &a);
    assert_eq!(t.ok("brief", json!({}), &a)["dangling_total"], 0);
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
            json!({"ids": ["FT-1"], "idempotency_key": "key-ro-00002"}),
        ),
        (
            "release",
            json!({"disposition":"done","claim": "cl-1", "token": "x", "idempotency_key": "key-ro-00003"}),
        ),
        (
            "comment",
            json!({"id": "FT-1", "body": "x", "idempotency_key": "key-ro-00004"}),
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
        json!({"id": "FT-1", "body": "x", "idempotency_key": "key-id-00001"}),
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
        ("get", json!({"ids": ["FT-9"]})),
        ("history", json!({"id": "FT-9"})),
        ("history", json!({"since": "x"})),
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
fn claim_replay_token_and_no_tokenless_release_over_mcp() {
    let t = t();
    let (a, b) = (who("a"), who("b"));
    t.apply_ops(
        json!([{"op":"create","kind":"task","fields":{"title":"X","description":"d"}}]),
        "key-seed-0003",
        &a,
    );
    let c = t.ok(
        "claim",
        json!({"ids": ["FT-1"], "ttl_s": 60, "idempotency_key": "key-claim-nt1"}),
        &a,
    );
    let token = c["data"]["token"].clone();
    let r = t.ok(
        "claim",
        json!({"ids": ["FT-1"], "ttl_s": 60, "idempotency_key": "key-claim-nt1"}),
        &a,
    );
    assert_eq!(r["data"]["token"], token);
    // restart: the token is only in memory
    t.core.tron.forget_memory();
    let r = t.ok(
        "claim",
        json!({"ids": ["FT-1"], "ttl_s": 60, "idempotency_key": "key-claim-nt1"}),
        &a,
    );
    assert!(r["data"].get("token").is_none());
    let (sc, _, _) = t.call(
        "release",
        json!({"disposition":"done","claim": "cl-1", "idempotency_key": "key-rel-nt-01"}),
        &b,
    );
    assert_eq!(sc["mws"]["code"], "not_permitted");
    // without the token only the owner may release, and an MCP caller is
    // never the owner: the holder is refused too (tickets spec §8.2.2)
    let (sc, _, _) = t.call(
        "release",
        json!({"disposition":"done","claim": "cl-1", "idempotency_key": "key-rel-nt-02"}),
        &a,
    );
    assert_eq!(sc["mws"]["code"], "not_permitted");
    // with the token it goes, with a reason kept in history
    t.ok(
        "release",
        json!({"disposition":"done","claim": "cl-1", "token": token, "reason": "done for now", "idempotency_key": "key-rel-nt-03"}),
        &a,
    );
    assert_eq!(
        t.ok("get", json!({"ids": ["FT-1"], "view": "work"}), &a)["items"][0]["claim"],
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
    // plan ids are drawn from the injected random source, not the clock, and
    // are not sequential (so one cannot be guessed from another)
    assert_ne!(n(&p2), n(&p1));
    assert_ne!(n(&p2), n(&p1) + 1);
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
        json!({"ids": ["FT-1"], "view": "full", "max_bytes": 500}),
        &a,
    );
    assert_eq!(r["items"].as_array().unwrap().len(), 1);
    assert_eq!(r["truncated"], true);
}

// ------------------------------------------------------------ batch forms (F-011 #2)

fn seeded() -> (T, Ident) {
    let t = t();
    let a = who("a");
    t.apply_ops(epic(), "key-batch-seed", &a); // FT-1, FT-2..FT-4
    (t, a)
}

#[test]
fn comment_batch_writes_every_comment_in_one_ledger_batch() {
    let (t, a) = seeded();
    let before = t.ok("brief", json!({}), &a)["marker"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = t.ok(
        "comment",
        json!({"comments": [
            {"id": "FT-2", "body": "one"}, {"id": "FT-3", "body": "two"}, {"id": "FT-2", "body": "three"}],
            "idempotency_key": "key-cbatch-001"}),
        &a,
    );
    assert_eq!(r["mws"]["outcome"], "applied");
    assert_eq!(r["mws"]["applied_count"], 3);
    assert_eq!(r["data"]["comments"].as_array().unwrap().len(), 3);
    // one receipt: a single ledger batch
    assert_eq!(r["data"]["ledger"]["records"], 5); // 3 comments + journal + seal
    assert_ne!(t.ok("brief", json!({}), &a)["marker"], before);
    let g = t.ok("get", json!({"ids": ["FT-2"], "view": "work"}), &a);
    assert!(g.to_string().contains("three"));
}

#[test]
fn comment_batch_failing_in_the_middle_writes_nothing() {
    let (t, a) = seeded();
    let marker = |t: &T| t.ok("brief", json!({}), &a)["marker"].clone();
    let m0 = marker(&t);
    let (sc, err, _) = t.call(
        "comment",
        json!({"comments": [
            {"id": "FT-2", "body": "fine"},
            {"id": "FT-99", "body": "no such item"},
            {"id": "FT-3", "body": "   "},
            {"id": "FT-4", "body": "fine too"}],
            "idempotency_key": "key-cbatch-002"}),
        &a,
    );
    assert!(err);
    assert_eq!(sc["mws"]["outcome"], "not_applied");
    let paths: Vec<&str> = sc["error"]["problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["/comments/1/id", "/comments/2/body"]);
    assert_eq!(marker(&t), m0, "the ledger did not move");
    for id in ["FT-2", "FT-3", "FT-4"] {
        let g = t.ok("get", json!({"ids": [id], "view": "work"}), &a);
        assert!(!g.to_string().contains("fine"), "{id} must have no comment");
    }
    // a bad id is refused as an argument, also before anything is written
    let (sc, err, _) = t.call(
        "comment",
        json!({"comments": [{"id": "FT-2", "body": "x"}, {"id": "nope", "body": "y"}], "idempotency_key": "key-cbatch-003"}),
        &a,
    );
    assert!(err);
    assert_eq!(
        sc["mws"]["argument_errors"][0]["argument"],
        "/comments/1/id"
    );
    assert_eq!(marker(&t), m0);
}

/// FT-599: a batch with one missing id names that id, with its prefix, and
/// the next step checks it, not the first (existing) id of the request.
#[test]
fn comment_batch_with_a_missing_id_names_that_id() {
    let (t, a) = seeded();
    let (sc, err, _) = t.call(
        "comment",
        json!({"comments": [{"id": "FT-2", "body": "ok"}, {"id": "FT-99", "body": "x"}],
            "idempotency_key": "key-cbatch-599"}),
        &a,
    );
    assert!(err);
    assert_eq!(sc["error"]["code"], "not_found");
    assert_eq!(
        sc["error"]["problems"][0]["message"],
        "item FT-99 does not exist"
    );
    let next = sc["error"]["legal_next"].to_string();
    assert!(next.contains("FT-99"), "{next}");
    assert!(!next.contains("FT-2\""), "{next}");
}

#[test]
fn comment_batch_replay_and_key_reuse() {
    let (t, a) = seeded();
    let args = json!({"comments": [{"id": "FT-2", "body": "once"}, {"id": "FT-3", "body": "twice"}], "idempotency_key": "key-cbatch-004"});
    let first = t.ok("comment", args.clone(), &a);
    let m1 = t.ok("brief", json!({}), &a)["marker"].clone();
    let again = t.ok("comment", args, &a);
    assert_eq!(again["mws"]["replayed"], true);
    assert_eq!(
        again["data"]["ledger"]["receipt"],
        first["data"]["ledger"]["receipt"]
    );
    assert_eq!(
        t.ok("brief", json!({}), &a)["marker"],
        m1,
        "a replay writes nothing"
    );
    // same key, different batch
    let (sc, err, _) = t.call(
        "comment",
        json!({"comments": [{"id": "FT-2", "body": "other"}], "idempotency_key": "key-cbatch-004"}),
        &a,
    );
    assert!(err);
    assert_eq!(sc["error"]["code"], "idempotency_key_reused");
}

#[test]
fn comment_forms_are_exclusive_and_strict() {
    let (t, a) = seeded();
    for args in [
        json!({"idempotency_key": "key-cform-001"}),
        json!({"id": "FT-2", "idempotency_key": "key-cform-002"}),
        json!({"id": "FT-2", "body": "x", "comments": [{"id": "FT-3", "body": "y"}], "idempotency_key": "key-cform-003"}),
        json!({"comments": [], "idempotency_key": "key-cform-004"}),
        json!({"comments": [{"id": "FT-2", "body": "x", "extra": 1}], "idempotency_key": "key-cform-005"}),
    ] {
        let (sc, err, _) = t.call("comment", args.clone(), &a);
        assert!(err, "{args} must be refused");
        assert_eq!(sc["error"]["code"], "invalid_argument");
    }
    let many: Vec<Value> = (0..51)
        .map(|i| json!({"id": "FT-2", "body": format!("c{i}")}))
        .collect();
    let (_, err, _) = t.call(
        "comment",
        json!({"comments": many, "idempotency_key": "key-cform-006"}),
        &a,
    );
    assert!(err, "51 comments is over the limit");
    let fifty: Vec<Value> = (0..50)
        .map(|i| json!({"id": "FT-2", "body": format!("c{i}")}))
        .collect();
    let r = t.ok(
        "comment",
        json!({"comments": fifty, "idempotency_key": "key-cform-007"}),
        &a,
    );
    assert_eq!(r["mws"]["applied_count"], 50);
}

fn claim_three(t: &T, a: &Ident) -> Vec<(String, String)> {
    let mut out = vec![];
    for (i, id) in ["FT-2", "FT-3", "FT-4"].iter().enumerate() {
        let c = t.ok(
            "claim",
            json!({"ids": [id], "ttl_s": 600, "idempotency_key": format!("key-claim-b{i}-xx")}),
            a,
        );
        out.push((
            c["data"]["claim"].as_str().unwrap().to_owned(),
            c["data"]["token"].as_str().unwrap().to_owned(),
        ));
    }
    out
}

#[test]
fn release_batch_is_all_or_nothing() {
    let (t, a) = seeded();
    let cl = claim_three(&t, &a);
    // the middle one is already released (FT-1062: that alone is not a
    // fault); the wrong token and the repeat still refuse the whole batch
    t.ok(
        "release",
        json!({"disposition":"done","claim": cl[1].0, "token": cl[1].1, "idempotency_key": "key-rbatch-001"}),
        &a,
    );
    let m0 = t.ok("brief", json!({}), &a)["marker"].clone();
    let (sc, err, _) = t.call(
        "release",
        json!({"disposition":"done","claims": [
            {"claim": cl[0].0, "token": cl[0].1},
            {"claim": cl[1].0, "token": cl[1].1},
            {"claim": cl[2].0, "token": "wrong"},
            {"claim": cl[0].0}],
            "idempotency_key": "key-rbatch-002"}),
        &a,
    );
    assert!(err);
    assert_eq!(sc["mws"]["outcome"], "not_applied");
    let paths: Vec<&str> = sc["error"]["problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["/claims/2", "/claims/3"]);
    assert_eq!(t.ok("brief", json!({}), &a)["marker"], m0);
    let g = t.ok("get", json!({"ids": ["FT-2", "FT-4"], "view": "work"}), &a);
    assert!(
        g["items"][0]["claim"].is_object() && g["items"][1]["claim"].is_object(),
        "still held"
    );
}

#[test]
fn release_batch_releases_all_and_replays() {
    let (t, a) = seeded();
    let cl = claim_three(&t, &a);
    let args = json!({"claims": [
        {"claim": cl[0].0, "token": cl[0].1}, {"claim": cl[1].0, "token": cl[1].1}, {"claim": cl[2].0, "token": cl[2].1}],
        "disposition": "done", "idempotency_key": "key-rbatch-003"});
    let r = t.ok("release", args.clone(), &a);
    assert_eq!(r["data"]["released"].as_array().unwrap().len(), 3);
    assert_eq!(r["data"]["ledger"]["records"], 5);
    for id in ["FT-2", "FT-3", "FT-4"] {
        assert_eq!(
            t.ok("get", json!({"ids": [id], "view": "work"}), &a)["items"][0]["claim"],
            Value::Null
        );
    }
    let m = t.ok("brief", json!({}), &a)["marker"].clone();
    let again = t.ok("release", args, &a);
    assert_eq!(again["mws"]["replayed"], true);
    assert_eq!(t.ok("brief", json!({}), &a)["marker"], m);
    // another agent without tokens may not release
    let b = who("b");
    let (sc, err, _) = t.call(
        "release",
        json!({"disposition":"done","claims": [{"claim": "cl-1"}], "idempotency_key": "key-rbatch-004"}),
        &b,
    );
    assert!(err);
    assert!(sc["error"]["problems"][0]["code"].is_string());
    // one form at a time
    let (_, err, _) = t.call("release", json!({"disposition":"done","claim": "cl-1", "claims": [{"claim": "cl-2"}], "idempotency_key": "key-rbatch-005"}), &a);
    assert!(err);
    let (_, err, _) = t.call(
        "release",
        json!({"disposition":"done","idempotency_key": "key-rbatch-006"}),
        &a,
    );
    assert!(err);
}

#[test]
fn history_ids_share_one_budget() {
    let (t, a) = seeded();
    for i in 0..6 {
        t.ok("comment", json!({"id": "FT-2", "body": format!("note number {i} with some padding text to take space"), "idempotency_key": format!("key-hist-b{i}-xx")}), &a);
    }
    let r = t.ok(
        "history",
        json!({"ids": ["FT-2", "FT-3", "FT-1"], "limit": 3}),
        &a,
    );
    let items = r["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(items[0]["id"], "FT-2");
    assert!(items[0]["entries"].as_array().unwrap().len() <= 3);
    // the single form is unchanged
    let one = t.ok("history", json!({"id": "FT-2"}), &a);
    assert!(one.get("items").is_none() && one["entries"].is_array());
    // a small budget: cut items say so, the ones it cannot afford are named in
    // omitted_ids, and the response stays near max_bytes
    let r = t.ok(
        "history",
        json!({"ids": ["FT-2", "FT-3", "FT-1"], "max_bytes": 900}),
        &a,
    );
    let omitted = r
        .get("omitted_ids")
        .map_or(0, |o| o.as_array().unwrap().len());
    assert_eq!(r["items"].as_array().unwrap().len() + omitted, 3);
    assert_eq!(r["truncated"], true);
    assert!(
        r.to_string().len() <= 900 + 300,
        "{} bytes",
        r.to_string().len()
    );
    // the same item twice is answered once
    let r = t.ok("history", json!({"ids": ["FT-2", "FT-2"]}), &a);
    assert_eq!(r["items"].as_array().unwrap().len(), 1);
    // unknown items are named, not fatal
    let r = t.ok("history", json!({"ids": ["FT-2", "FT-77"]}), &a);
    assert_eq!(r["not_found"].as_array().unwrap().len(), 1);
    assert_eq!(r["items"].as_array().unwrap().len(), 1);
    let (sc, err, _) = t.call("history", json!({"ids": ["FT-77"]}), &a);
    assert!(err);
    assert_eq!(sc["error"]["code"], "not_found");
    let (_, err, _) = t.call("history", json!({"ids": ["FT-2"], "since": "m:0"}), &a);
    assert!(err);
    let fifty_one: Vec<String> = (0..51).map(|_| "FT-2".to_owned()).collect();
    let (_, err, _) = t.call("history", json!({"ids": fifty_one}), &a);
    assert!(err);
}

#[test]
fn find_queries_answer_per_query_in_one_budgeted_response() {
    let (t, a) = seeded();
    let r = t.ok(
        "find",
        json!({"queries": [
            {"label": "tasks", "kinds": ["task"], "fields": ["title"]},
            {"kinds": ["epic"], "count_only": true},
            {"text": "gamma"},
            {"filter": {"nope": 1}}]}),
        &a,
    );
    let res = r["results"].as_array().unwrap();
    assert_eq!(res.len(), 4);
    assert_eq!(res[0]["label"], "tasks");
    assert_eq!(res[0]["counts"]["total"], 3);
    assert_eq!(res[1]["counts"]["total"], 1);
    assert!(res[1].get("rows").is_none());
    assert_eq!(res[2]["rows"].as_array().unwrap().len(), 1);
    // one query fails alone
    assert_eq!(r["failed"], 1);
    assert_eq!(res[3]["error"]["code"], "invalid_argument");
    assert_eq!(
        res[3]["error"]["argument_errors"][0]["argument"],
        "/queries/3/filter/nope"
    );
    assert_eq!(res[3]["query"], 3);
    // the old single form is refused: find takes only queries
    let (sc, err, _) = t.call_raw("find", json!({"kinds": ["task"]}), &a);
    assert!(err);
    let args: Vec<&str> = sc["error"]["argument_errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["argument"].as_str().unwrap())
        .collect();
    assert!(
        args.contains(&"/queries") && args.contains(&"/kinds"),
        "{args:?}"
    );
}

#[test]
fn find_queries_truncate_per_query_under_a_shared_budget() {
    let (t, a) = seeded();
    let many: Vec<Value> = (0..40)
        .map(|i| json!({"op":"create","kind":"task","fields":{"title":format!("Padding task number {i} with a longish title to take space"),"description":"d"}}))
        .collect();
    t.apply_ops(json!(many), "key-fq-seed-01", &a);
    let q = json!({"kinds": ["task"], "limit": 40});
    let r = t.ok(
        "find",
        json!({"queries": [q.clone(), q.clone(), {"kinds": ["epic"]}], "max_bytes": 3000}),
        &a,
    );
    assert_eq!(r["truncated"], true);
    let res = r["results"].as_array().unwrap();
    for x in &res[..2] {
        assert_eq!(x["truncated"], true, "a big query is cut on its own");
        assert!(x["shown"].as_u64().unwrap() < 40);
        assert!(x["next_cursor"].is_string());
    }
    // a small query behind two big ones still answers in full
    assert!(res[2].get("truncated").is_none());
    assert_eq!(res[2]["rows"].as_array().unwrap().len(), 1);
    assert!(
        r.to_string().len() < 3000 + 1500,
        "the response stays near the budget"
    );
    // a batch cursor continues the same query on its own
    let c = res[0]["next_cursor"].as_str().unwrap();
    let next = t.ok(
        "find",
        json!({"kinds": ["task"], "limit": 40, "cursor": c}),
        &a,
    );
    assert!(next["rows"].as_array().unwrap().len() > 1);
}

#[test]
fn find_queries_form_is_strict() {
    let (t, a) = seeded();
    for args in [
        json!({"queries": []}),
        json!({"queries": [{"kinds": ["task"], "bogus": 1}]}),
        json!({"queries": [{"text": "a"}], "text": "b"}),
        json!({"queries": (0..11).map(|_| json!({})).collect::<Vec<_>>()}),
    ] {
        let (sc, err, _) = t.call("find", args.clone(), &a);
        assert!(err, "{args} must be refused");
        assert_eq!(sc["error"]["code"], "invalid_argument");
    }
    let ten: Vec<Value> = (0..10).map(|_| json!({"count_only": true})).collect();
    let r = t.ok("find", json!({"queries": ten}), &a);
    assert_eq!(r["results"].as_array().unwrap().len(), 10);
}

#[test]
fn batch_tools_document_batch_examples() {
    let t = t();
    for (name, needle) in [
        ("find", "{\"queries\":["),
        ("history", "{\"ids\":["),
        ("comment", "{\"comments\":["),
        ("release", "{\"claims\":["),
        ("plan", "\"op\":\"close\""),
    ] {
        let d = t.core.catalog.iter().find(|d| d.name == name).unwrap();
        let schema = d.schema.to_string();
        let has = d.description.contains(needle) || schema.contains(needle);
        assert!(has, "{name} must document its batch form");
    }
}

#[test]
fn batch_reads_stay_within_the_budget() {
    let (t, a) = seeded();
    let many: Vec<Value> = (0..30)
        .map(|i| json!({"op":"create","kind":"task","fields":{"title":format!("Padding task number {i} with a longish title"),"description":"d"}}))
        .collect();
    t.apply_ops(json!(many), "key-fq-seed-02", &a);
    // find: 10 queries at the smallest budget
    let qs: Vec<Value> = (0..10)
        .map(|_| json!({"kinds": ["task"], "limit": 40}))
        .collect();
    let r = t.ok("find", json!({"queries": qs, "max_bytes": 500}), &a);
    let n = r.to_string().len();
    assert!(n <= 500 + 400, "find answered {n} bytes for max_bytes 500");
    assert_eq!(r["truncated"], true);
    let res = r["results"].as_array().unwrap();
    assert_eq!(
        res.len() + r["skipped_queries"].as_array().unwrap().len(),
        10
    );
    assert!(
        res.iter().all(|x| x["truncated"] == true),
        "every answered query says it was cut"
    );
    // a bigger budget: rows are cut without sending a row that does not fit
    let qs: Vec<Value> = (0..3)
        .map(|_| json!({"kinds": ["task"], "limit": 40}))
        .collect();
    let r = t.ok("find", json!({"queries": qs, "max_bytes": 2500}), &a);
    assert!(r.to_string().len() <= 2500 + 400, "{}", r.to_string().len());
    // history: 50 ids at the smallest budget
    let mut ids: Vec<String> = (2..=31).map(|i| format!("T-{i}")).collect();
    ids.extend((0..2).map(|_| "FT-1".to_owned()));
    let r = t.ok("history", json!({"ids": ids, "max_bytes": 500}), &a);
    let n = r.to_string().len();
    assert!(
        n <= 500 + 400 + 31 * 20,
        "history answered {n} bytes for max_bytes 500"
    );
    assert_eq!(r["truncated"], true);
    assert!(r["omitted_ids"].as_array().is_some_and(|o| !o.is_empty()));
}

#[test]
fn replayed_batch_release_and_comment_name_what_the_first_call_did() {
    let (t, a) = seeded();
    let cl = claim_three(&t, &a);
    let args = json!({"claims": [{"claim": cl[0].0, "token": cl[0].1}, {"claim": cl[2].0, "token": cl[2].1}], "disposition": "done", "idempotency_key": "key-rbatch-rp1"});
    let first = t.ok("release", args.clone(), &a);
    let again = t.ok("release", args, &a);
    assert_eq!(again["mws"]["replayed"], true);
    assert_eq!(again["data"]["released"], first["data"]["released"]);
    assert_eq!(again["mws"]["items"], first["mws"]["items"]);
    assert_eq!(again["mws"]["items"].as_array().unwrap().len(), 2);
    let args = json!({"comments": [{"id": "FT-2", "body": "a"}, {"id": "FT-3", "body": "b"}, {"id": "FT-2", "body": "c"}], "idempotency_key": "key-cbatch-rp2"});
    let first = t.ok("comment", args.clone(), &a);
    let again = t.ok("comment", args, &a);
    assert_eq!(again["mws"]["replayed"], true);
    assert_eq!(again["data"]["comments"], first["data"]["comments"]);
    assert_eq!(again["data"]["comments"].as_array().unwrap().len(), 3);
    assert_eq!(again["mws"]["items"], first["mws"]["items"]);
}

fn assert_within(r: &Value, max: usize, what: &str) {
    let n = r.to_string().len();
    assert!(n <= max + 64, "{what}: {n} bytes for max_bytes {max}");
}

#[test]
fn batch_responses_never_exceed_max_bytes_plus_64() {
    let (t, a) = seeded();
    let many: Vec<Value> = (0..30)
        .map(|i| json!({"op":"create","kind":"task","fields":{"title":format!("Padding task number {i} with a longish title"),"description":"d"}}))
        .collect();
    t.apply_ops(json!(many), "key-fq-seed-03", &a);
    for i in 0..8 {
        t.ok("comment", json!({"id": "FT-2", "body": format!("history padding {i}"), "idempotency_key": format!("key-hp-b{i}-xxx")}), &a);
    }
    let long = "L".repeat(70);
    for max in [500usize, 800, 2500, 12000] {
        // find: 10 queries, long labels, cost_hint, one of them refused
        let mut qs: Vec<Value> = (0..9)
            .map(|i| json!({"label": format!("{long}{i}"), "kinds": ["task"], "limit": 40}))
            .collect();
        qs.push(json!({"label": long, "filter": {"nope": 1}}));
        let (sc, err, text) = t.call(
            "find",
            json!({"queries": qs, "max_bytes": max, "cost_hint": true}),
            &a,
        );
        if err {
            // too small for this many queries: a clear error naming the minimum
            assert_eq!(sc["error"]["code"], "invalid_argument", "{text}");
            assert!(sc["error"]["minimum_max_bytes"].as_u64().unwrap() > max as u64);
        } else {
            assert_within(&sc, max, "find");
            if max >= 12000 {
                assert!(
                    sc["results"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|x| x["rows"].is_array())
                );
            }
        }
        // history: 50 ids, some unknown, some repeated
        let mut ids: Vec<String> = (2..=31).map(|i| format!("T-{i}")).collect();
        ids.extend(["FT-900", "FT-901", "FT-1", "FT-2"].map(str::to_owned));
        ids.extend((0..16).map(|i| format!("T-{}", 100 + i)));
        let (sc, err, text) = t.call("history", json!({"ids": ids, "max_bytes": max}), &a);
        if err {
            assert_eq!(sc["error"]["code"], "invalid_argument", "{text}");
            assert!(sc["error"]["minimum_max_bytes"].as_u64().unwrap() > max as u64);
        } else {
            assert_within(&sc, max, "history");
            if max >= 12000 {
                assert!(
                    sc["items"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|x| x["shown"].as_u64() > Some(0))
                );
            }
        }
    }
    // a one-query batch at 500 answers with the rows that fit
    let r = t.ok(
        "find",
        json!({"queries": [{"kinds": ["task"]}], "max_bytes": 500}),
        &a,
    );
    assert!(
        r["results"][0]["rows"]
            .as_array()
            .is_some_and(|x| !x.is_empty())
    );
    assert_within(&r, 500, "one-query find");
    // and a too-small budget is refused with the minimum, not answered over budget
    let qs: Vec<Value> = (0..10).map(|_| json!({"count_only": true})).collect();
    let (sc, err, _) = t.call(
        "find",
        json!({"queries": qs, "max_bytes": 500, "cost_hint": true}),
        &a,
    );
    let min = sc["error"]["minimum_max_bytes"].as_u64();
    if err {
        let min = min.unwrap() as usize;
        let qs: Vec<Value> = (0..10).map(|_| json!({"count_only": true})).collect();
        let r = t.ok(
            "find",
            json!({"queries": qs, "max_bytes": min, "cost_hint": true}),
            &a,
        );
        assert_within(&r, min, "find at its minimum");
    }
}

// 2026-01-15T12:00:00Z and 2026-07-15T12:00:00Z (ms since 1970 UTC).
const WINTER: i64 = 1_768_478_400_000;
const SUMMER: i64 = 1_784_116_800_000;

/// Create two items at `at` (UTC ms) and return the brief taken right after.
fn brief_at(t: &T, at: i64) -> Value {
    let a = who("a");
    t.clock.advance(at - 10_000_000);
    t.apply_ops(
        json!([
            {"op":"create","kind":"task","as":"$x","fields":{"title":"x"}},
            {"op":"create","kind":"task","as":"$y","fields":{"title":"y"}}
        ]),
        "key-zone-0001",
        &a,
    );
    t.ok("brief", json!({}), &a)
}

#[test]
fn brief_shows_phoenix_time_all_year_and_stores_utc() {
    for (at, local, today) in [
        (WINTER, "2026-01-15T05:00:00.000-07:00", "2026-01-15"),
        (SUMMER, "2026-07-15T05:00:00.000-07:00", "2026-07-15"),
    ] {
        let t = t();
        let r = brief_at(&t, at);
        assert_eq!(r["home_zone"], "America/Phoenix");
        assert_eq!(r["now_local"], local);
        assert_eq!(r["today"], today);
        let c = &r["changes"]["recent"][0];
        // The stored instant is untouched UTC milliseconds; the local text sits beside it.
        assert_eq!(c["t"], at);
        assert_eq!(c["t_local"], local);
    }
}

#[test]
fn the_date_is_the_local_date_not_the_utc_date() {
    let t = t();
    // 2026-07-15T03:00:00Z is still the 14th in Phoenix.
    let r = brief_at(&t, SUMMER - 9 * 3_600_000);
    assert_eq!(r["today"], "2026-07-14");
    assert_eq!(r["now_local"], "2026-07-14T20:00:00.000-07:00");
}

#[test]
fn another_zone_with_dst_proves_the_zone_is_not_hard_coded() {
    let ny = || HomeZone::parse("America/New_York").unwrap();
    let r = brief_at(&t_in(false, ny()), WINTER);
    assert_eq!(r["home_zone"], "America/New_York");
    assert_eq!(r["now_local"], "2026-01-15T07:00:00.000-05:00");
    let r = brief_at(&t_in(false, ny()), SUMMER);
    assert_eq!(r["now_local"], "2026-07-15T08:00:00.000-04:00");
    assert_eq!(r["changes"]["recent"][0]["t"], SUMMER);
}

#[test]
fn history_get_and_comments_carry_local_times() {
    let t = t();
    let a = who("a");
    brief_at(&t, SUMMER);
    t.ok(
        "comment",
        json!({"id": "T-1", "body": "note", "idempotency_key": "key-zone-0002"}),
        &a,
    );
    let g = t.ok("get", json!({"ids": ["FT-1"], "view": "full"}), &a);
    let it = &g["items"][0];
    assert_eq!(it["created"]["t"], SUMMER);
    assert_eq!(it["created"]["t_local"], "2026-07-15T05:00:00.000-07:00");
    assert_eq!(
        it["comments"]["last"]["t_local"],
        "2026-07-15T05:00:00.000-07:00"
    );
    let h = t.ok("history", json!({"id": "T-1"}), &a);
    assert_eq!(h["entries"][0]["t"], SUMMER);
    assert_eq!(h["entries"][0]["t_local"], "2026-07-15T05:00:00.000-07:00");
}

#[test]
fn undo_through_plan_and_apply_and_the_apply_result_names_it() {
    let t = t();
    let a = who("claude");
    t.apply_ops(
        json!([{"op":"create","kind":"task","fields":{"title":"One","status":"todo"}}]),
        "k-seed-01",
        &a,
    );
    let r = t.apply_ops(
        json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"status":"doing"}}]),
        "k-upd-001",
        &a,
    );
    let undo = r["data"]["undo"].clone();
    assert_eq!(undo["op"], json!("undo"));
    let p = t.ok(
        "plan",
        json!({"ops": [{"op": "undo", "receipt": undo["receipt"]}]}),
        &a,
    );
    assert!(
        p["preview"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["op"] == "undo")
    );
    t.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-undo-01"}),
        &a,
    );
    let g = t.ok("get", json!({"ids": ["FT-1"]}), &a);
    assert_eq!(g["items"][0]["fields"]["status"], json!("todo"));
    // someone else may not undo it
    let (sc, err, _) = t.call(
        "plan",
        json!({"ops": [{"op": "undo", "receipt": undo["receipt"]}]}),
        &who("other"),
    );
    assert!(err);
    assert!(sc.to_string().contains("not_permitted"), "{sc}");
}

#[test]
fn seen_markers_through_get_find_and_mark_seen() {
    let t = t();
    let a = who("claude");
    let f = who("flynn");
    t.apply_ops(
        json!([{"op":"create","kind":"task","fields":{"title":"One","status":"todo"}}]),
        "k-seed-02",
        &a,
    );
    let ft1 = flynnos_items::plan::parse_id(&**t.core.store.schema(), "FT-1").unwrap();
    let g = t.ok("get", json!({"ids": ["FT-1"], "seen": true}), &f);
    assert_eq!(g["items"][0]["seen"], Value::Null);
    // never seen: no `seen` key at all, not a null (FT-647)
    assert!(g["items"][0].as_object().unwrap().get("seen").is_none());
    assert_eq!(g["items"][0]["unseen"], json!(true));
    // marking is a merge-safe op applied inline: no plan, no new tool
    let m = t.ok(
        "apply",
        json!({"ops": [{"op": "mark_seen", "ids": ["FT-1"]}], "idempotency_key": "k-seen-001"}),
        &f,
    );
    assert_eq!(m["data"]["seen"]["FT-1"], json!("v:1"));
    assert_eq!(m["mws"]["outcome"], json!("applied"));
    // the same key again is a replay; a mark that moves nothing writes nothing
    let r = t.ok(
        "apply",
        json!({"ops": [{"op": "mark_seen", "ids": ["FT-1"]}], "idempotency_key": "k-seen-001"}),
        &f,
    );
    assert_eq!(r["mws"]["outcome"], json!("replayed"));
    assert_eq!(
        r["data"]["seen"], m["data"]["seen"],
        "a replay answers like the first call"
    );
    assert_eq!(r["data"]["moved"], m["data"]["moved"]);
    assert_eq!(r["data"]["ledger"], m["data"]["ledger"]);
    let r = t.ok("apply", json!({"ops": [{"op": "mark_seen", "items": {"FT-1": "v:1"}}], "idempotency_key": "k-seen-00x"}), &f);
    assert_eq!(r["mws"]["outcome"], json!("no_change"));
    // mark_seen does not mix with item ops inline; inside a plan it is refused
    let (sc, err, _) = t.call("apply", json!({"ops": [{"op": "mark_seen", "ids": ["FT-1"]}, {"op": "tag", "id": "FT-1", "tags": ["x"]}], "idempotency_key": "k-seen-00y"}), &f);
    assert!(err && sc.to_string().contains("not_supported"), "{sc}");
    let (sc, err, _) = t.call(
        "plan",
        json!({"ops": [{"op": "mark_seen", "ids": ["FT-1"]}]}),
        &f,
    );
    assert!(err && sc.to_string().contains("not_supported"), "{sc}");
    let (_, err, _) = t.call("apply", json!({"idempotency_key": "k-seen-00z"}), &f);
    assert!(err, "plan_id or ops is needed");
    let _ = ft1;
    let h = t.ok("history", json!({"id": "FT-1"}), &f);
    let g = t.ok("get", json!({"ids": ["FT-1"]}), &f);
    assert_eq!(
        g["items"][0]["v"],
        json!("v:1"),
        "marking seen bumps nothing"
    );
    assert!(g["items"][0].get("seen").is_none(), "only when asked");
    t.apply_ops(
        json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"status":"doing"},"reason":"picked it up"}]),
        "k-upd-002",
        &a,
    );
    let g = t.ok("get", json!({"ids": ["FT-1"], "seen": true}), &f);
    let it = &g["items"][0];
    assert_eq!(it["seen"], json!("v:1"));
    assert_eq!(it["unseen"], json!(true));
    let c = &it["changed_since_seen"];
    assert_eq!(c["fields"], json!(["/fields/status"]));
    assert_eq!(c["by"], json!(["claude"]));
    assert_eq!(c["changes"][0]["reasons"], json!(["picked it up"]));
    let rows = t.ok("find", json!({"seen": true}), &f);
    assert_eq!(rows["rows"][0]["unseen"], json!(true));
    assert_eq!(
        rows["rows"][0]["changed_since_seen"]["reasons"],
        json!(["picked it up"])
    );
    let many = t.ok("find", json!({"queries": [{"seen": true}, {}]}), &f);
    assert_eq!(many["results"][0]["rows"][0]["unseen"], json!(true));
    assert!(many["results"][1]["rows"][0].get("unseen").is_none());
    // the seen marker never shows in an item's history
    assert_eq!(
        h["total"],
        t.ok("history", json!({"id": "FT-1"}), &f)["total"]
            .as_u64()
            .map(|n| json!(n - 1))
            .unwrap()
    );
    // mark all seen
    t.ok(
        "apply",
        json!({"ops": [{"op": "mark_seen", "all": true}], "idempotency_key": "k-seen-002"}),
        &f,
    );
    let g = t.ok("get", json!({"ids": ["FT-1"], "seen": true}), &f);
    assert_eq!(g["items"][0]["unseen"], json!(false));
    // without an identity there is no marker
    let (sc, _, _) = t.call(
        "get",
        json!({"ids": ["FT-1"], "seen": true}),
        &Ident {
            actor: None,
            door: flynnos_sextant::Door::Local,
            scopes: None,
        },
    );
    assert!(sc.get("seen_note").is_some(), "{sc}");
}

// 2026-12-01T00:00:00-07:00 (Phoenix midnight) in ms since 1970 UTC.
const DEC1_PHX: i64 = 1_796_108_400_000;

fn make_at(t: &T, at: i64, title: &str, key: &str) {
    t.clock.advance(at - t.clock.now_ms());
    t.apply_ops(
        json!([{"op":"create","kind":"task","fields":{"title":title}}]),
        key,
        &who("a"),
    );
}

fn find_titles(t: &T, filter: Value) -> Vec<String> {
    let (r, err, text) = t.call(
        "find",
        json!({"filter": filter, "fields": ["title"], "order": "id"}),
        &who("a"),
    );
    assert!(!err, "{text}");
    r["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["title"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn find_filters_by_updated_with_ms_or_a_home_zone_date() {
    let t = t();
    // before the 1st in Phoenix (23:59:59 on the 30th), at midnight, and late on the 1st
    make_at(&t, DEC1_PHX - 1_000, "old", "key-upd-0001");
    make_at(&t, DEC1_PHX, "edge", "key-upd-0002");
    make_at(&t, DEC1_PHX + 20 * 3_600_000, "late", "key-upd-0003");
    let f = |v: Value| find_titles(&t, json!({"updated": v}));
    // a date is read in the home zone (UTC midnight would put "old" on the 1st)
    assert_eq!(f(json!({"gte": "2026-12-01"})), ["edge", "late"]);
    assert_eq!(f(json!({"gt": "2026-12-01"})), Vec::<String>::new());
    assert_eq!(f(json!({"lt": "2026-12-01"})), ["old"]);
    assert_eq!(f(json!({"lte": "2026-12-01"})), ["old", "edge", "late"]);
    assert_eq!(f(json!({"gte": DEC1_PHX})), ["edge", "late"]);
    assert_eq!(f(json!({"gt": DEC1_PHX})), ["late"]);
    assert_eq!(
        f(json!({"gte": "2026-12-01T09:00", "lt": "2026-12-02"})),
        ["late"]
    );
    assert_eq!(
        f(json!({"gte": "2026-12-01", "lt": "2026-12-01T01:00:00"})),
        ["edge"]
    );
}

#[test]
fn find_updated_refuses_a_bad_bound_and_says_what_it_takes() {
    let t = t();
    let (r, err, _) = t.call(
        "find",
        json!({"filter": {"updated": {"gte": "last week"}}}),
        &who("a"),
    );
    assert!(err);
    assert_eq!(
        r["error"]["argument_errors"][0]["argument"],
        "/filter/updated"
    );
    assert!(
        r["error"]["argument_errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("2026-12-01")
    );
    let (_, err, _) = t.call(
        "find",
        json!({"filter": {"updated": {"contains": 1}}}),
        &who("a"),
    );
    assert!(err);
}

#[test]
fn get_warns_on_unknown_fields_and_names_the_near_match() {
    let t = t();
    make_at(&t, DEC1_PHX, "x", "key-fld-0001");
    let a = who("a");
    let r = t.ok(
        "get",
        json!({"ids": ["FT-1"], "fields": ["title", "name", "titel", "zzzzzz"]}),
        &a,
    );
    let w: Vec<&str> = r["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert_eq!(w.len(), 3, "{w:?}");
    assert!(
        w.iter()
            .any(|m| m.contains("name") && m.contains("did you mean title")),
        "{w:?}"
    );
    assert!(
        w.iter()
            .any(|m| m.contains("titel") && m.contains("did you mean title")),
        "{w:?}"
    );
    assert!(
        w.iter()
            .any(|m| m.contains("zzzzzz") && !m.contains("did you mean")),
        "{w:?}"
    );
    // known names give no warnings
    let r = t.ok("get", json!({"ids": ["FT-1"], "fields": ["title"]}), &a);
    assert!(r.get("warnings").is_none());
}

#[test]
fn text_arg_says_how_words_match() {
    // FT-644: the schema itself says every word matches, as part of a word
    let def = flynnos_mcp::tools::catalog()
        .into_iter()
        .find(|d| d.name == "find")
        .unwrap();
    let schema = format!("{:?}", def.schema);
    assert!(schema.contains("Every word must match, as part of a word."));
}

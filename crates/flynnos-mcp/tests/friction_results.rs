//! The write-result friction batch (FT-349, FT-343, FT-404, FT-405) through
//! the MCP surface, on the test schema. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::{Value, json};

fn v_of(d: &RecordingDoor<'_>, id: &str) -> String {
    d.ok("get", json!({"ids":[id]}))["items"][0]["v"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn long_item(d: &RecordingDoor<'_>, key: &str) -> String {
    d.make_item(
        "task",
        json!({"title":"alpha","status":"todo","priority":2,"description":"d".repeat(400)}),
        key,
    )
}

/// FT-349: a conflict says each fact once. The item's current_state is in
/// `error.conflicts[]` only, trimmed to what the stale op wanted plus id,
/// kind, v and status; `mws` has the code, the items and the read to run,
/// not the message or the state again.
#[test]
fn a_conflict_sends_current_state_once_and_trimmed() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let b = RecordingDoor::new(&core, agent("b"));
    let id = long_item(&a, "k-fr-0001");
    let v = v_of(&a, &id);
    let pb = b.ok(
        "plan",
        json!({"ops":[{"op":"update","id":id,"expected_version":v,"set":{"status":"doing"}}]}),
    );
    a.ok(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":v,"set":{"status":"done"}}],
            "idempotency_key":"k-fr-0002"}),
    );
    let (sc, err) = b.call(
        "apply",
        json!({"plan_id":pb["plan_id"],"idempotency_key":"k-fr-0003"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "conflict");
    let text = sc.to_string();
    // one copy of the state, none in mws
    assert_eq!(text.matches("\"current_state\"").count(), 1, "{sc}");
    assert!(sc["mws"].get("conflict").is_none(), "{sc}");
    assert!(sc["mws"].get("message").is_none(), "{sc}");
    assert_eq!(sc["mws"]["shape"], "write-result/0.2");
    assert_eq!(sc["mws"]["code"], "conflict");
    assert_eq!(sc["mws"]["items"][0]["id"], json!(id));
    assert_eq!(sc["mws"]["items"][0]["version"], "v:2");
    assert_eq!(sc["mws"]["read_with"]["arguments"]["view"], "full");
    // trimmed: the wanted field and status, not the long description
    let c = &sc["error"]["conflicts"][0];
    let st = &c["current_state"];
    assert_eq!(st["id"], json!(id));
    assert_eq!(st["kind"], "task");
    assert_eq!(st["v"], "v:2");
    assert_eq!(st["fields"], json!({"status":"done"}), "{sc}");
    assert!(
        !text.contains(&"d".repeat(400)),
        "the description is not repeated"
    );
    // the overlapping field's value is in current_state, not in the row too
    assert_eq!(c["overlap"][0]["field"], "status");
    assert!(c["overlap"][0].get("value").is_none(), "{c}");
    assert!(c.get("current_version").is_none(), "{c}");
    // the ways on stay
    assert!(
        sc["error"]["legal_next"]
            .as_array()
            .is_some_and(|l| !l.is_empty())
    );
    assert!(sc["error"].get("replan").is_some());
    // the whole item is one get away
    let full = b.ok("get", json!({"ids":[id],"view":"full"}));
    assert!(full["items"][0]["fields"]["description"].is_string());
}

/// FT-349: a result for two items asks for current_state of each, once, and
/// a stale plan is refused with the same shape as a stale apply.
#[test]
fn a_conflict_on_two_items_has_one_state_per_item() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let b = RecordingDoor::new(&core, agent("b"));
    let i1 = long_item(&a, "k-fr-0010");
    let i2 = long_item(&a, "k-fr-0011");
    let (v1, v2) = (v_of(&a, &i1), v_of(&a, &i2));
    for (n, i, v) in [(1, &i1, &v1), (2, &i2, &v2)] {
        a.ok(
            "apply",
            json!({"ops":[{"op":"update","id":i,"expected_version":v,"set":{"priority":0}}],
                "idempotency_key":format!("k-fr-002{n}")}),
        );
    }
    let (sc, err) = b.call(
        "plan",
        json!({"ops":[
            {"op":"update","id":i1,"expected_version":v1,"set":{"priority":1}},
            {"op":"update","id":i2,"expected_version":v2,"set":{"priority":1}}
        ]}),
    );
    assert!(err, "{sc}");
    let text = sc.to_string();
    assert_eq!(text.matches("\"current_state\"").count(), 2, "{sc}");
    assert_eq!(sc["mws"]["items"].as_array().unwrap().len(), 2);
    for c in sc["error"]["conflicts"].as_array().unwrap() {
        assert_eq!(c["current_state"]["fields"]["status"], "todo");
        assert_eq!(c["current_state"]["fields"]["priority"], 0);
        assert!(c["current_state"]["fields"].get("description").is_none());
    }
}

/// FT-349: an apply result has `mws.items` once (no `data.touched`), the
/// ledger head as 12 hex characters, and the full head in `get @system`.
#[test]
fn an_apply_result_has_no_second_copy_and_a_short_head() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = long_item(&a, "k-fr-0030");
    let v = v_of(&a, &id);
    let r = a.ok(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":v,"set":{"status":"doing"}}],
            "idempotency_key":"k-fr-0031"}),
    );
    assert_eq!(r["mws"]["shape"], "write-result/0.2");
    assert_eq!(r["mws"]["items"][0]["id"], json!(id));
    assert_eq!(r["mws"]["items"][0]["version"], "v:2");
    assert!(r["data"].get("touched").is_none(), "{r}");
    // nothing empty is sent
    assert!(r["data"].get("warnings").is_none(), "{r}");
    assert!(r["data"].get("replanned").is_none(), "{r}");
    // FT-640: no second copy of the lone item, no constant keys, no null
    // checkpoint
    assert!(r["mws"].get("object").is_none(), "{r}");
    assert!(r["mws"].get("version_argument").is_none(), "{r}");
    assert!(r["data"]["receipt"].get("checkpoint").is_none(), "{r}");
    assert!(r["data"]["receipt"]["record_hash"].is_string(), "{r}");
    let short = r["data"]["ledger"]["head"].as_str().unwrap();
    assert_eq!(short.len(), 12, "{r}");
    assert!(short.chars().all(|c| c.is_ascii_hexdigit()));
    let sys = a.ok("get", json!({"ids":["@system"],"fields":["ledger"]}));
    let full = sys["items"][0]["fields"]["ledger"]["head"]
        .as_str()
        .unwrap();
    assert_eq!(full.len(), 64, "{sys}");
    assert!(full.starts_with(short), "{full} vs {short}");
    // a refusal says its sentence once: in error.message, not in mws
    let (sc, err) = a.call(
        "apply",
        json!({"plan_id":"pl-999","idempotency_key":"k-fr-0032"}),
    );
    assert!(err);
    assert!(sc["error"]["message"].is_string());
    assert!(sc["mws"].get("message").is_none(), "{sc}");
    assert_eq!(sc["mws"]["code"], "plan_not_found");
}

/// FT-343: one guarded field update is one call, with every guard.
#[test]
fn one_guarded_update_is_one_call_with_every_guard() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let b = RecordingDoor::new(&core, agent("b"));
    let id = long_item(&a, "k-fr-0040");
    let v = v_of(&a, &id);
    let before = a.tools().len();
    let op = json!({"op":"update","id":id,"expected_version":v,"set":{"status":"doing"},"reason":"started"});
    let r = a.ok("apply", json!({"ops":[op],"idempotency_key":"k-fr-0041"}));
    assert_eq!(a.tools()[before..], ["apply"], "one call, no plan");
    assert_eq!(r["mws"]["outcome"], "applied");
    assert_eq!(r["mws"]["items"][0]["version"], "v:2");
    assert_eq!(
        a.ok("get", json!({"ids":[id]}))["items"][0]["fields"]["status"],
        "doing"
    );
    // the same call again under the same key writes nothing
    let again = a.ok("apply", json!({"ops":[op],"idempotency_key":"k-fr-0041"}));
    assert_eq!(again["mws"]["replayed"], true);
    assert_eq!(v_of(&a, &id), "v:2");
    // guard: a stale version on a field someone changed is a conflict, and
    // the item is as it was
    let (sc, err) = b.call(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":v,"set":{"status":"done"}}],
            "idempotency_key":"k-fr-0042"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "conflict", "{sc}");
    assert_eq!(sc["error"]["conflicts"][0]["current_state"]["v"], "v:2");
    assert_eq!(v_of(&a, &id), "v:2");
    // guard: a stale version on another field is planned again and applies
    let r = b.ok(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":v,"set":{"priority":1}}],
            "idempotency_key":"k-fr-0043"}),
    );
    assert_eq!(
        r["data"]["replanned"][0]["others_changed"],
        json!(["status"])
    );
    // guard: a rule or value check still refuses (status is an enum)
    let (sc, err) = b.call(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":v_of(&b, &id),"set":{"status":"nope"}}],
            "idempotency_key":"k-fr-0044"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "invalid_argument", "{sc}");
    // guard: a claim held by another writer locks it
    let claim = a.ok("claim", json!({"ids":[id],"idempotency_key":"k-fr-0045"}));
    let (sc, err) = b.call(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":v_of(&b, &id),"set":{"priority":3}}],
            "idempotency_key":"k-fr-0046"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["problems"][0]["code"], "locked", "{sc}");
    // the holder presents its claim in the same call
    let r = a.ok(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":v_of(&a, &id),"set":{"priority":3}}],
            "claim":{"id":claim["data"]["claim"],"token":claim["data"]["token"]},
            "release_after":true,
            "idempotency_key":"k-fr-0047"}),
    );
    assert_eq!(r["mws"]["outcome"], "applied", "{r}");
    assert!(r["data"]["released"].is_object(), "{r}");
}

/// FT-343: anything that is not one guarded `set` is refused with the exact
/// plan call (FT-388), nothing written.
#[test]
fn an_update_that_does_not_qualify_goes_to_plan() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = long_item(&a, "k-fr-0050");
    let v = v_of(&a, &id);
    let upd = json!({"op":"update","id":id,"expected_version":v,"set":{"priority":1}});
    let cases: Vec<Value> = vec![
        json!([upd, upd]),
        json!([{"op":"update","id":id,"expected_version":v,"unset":["priority"]}]),
        json!([{"op":"update","id":id,"set":{"priority":1}}]),
        json!([{"op":"update","targets":{(id.clone()):v},"set":{"priority":1}}]),
        json!([{"op":"update","where":{"filter":{"status":"todo"}},"set":{"priority":1}}]),
        // a close with no version (one with a version goes inline, FT-946)
        json!([{"op":"close","id":id}]),
        // a kind change keeps its preview
        json!([{"op":"update","id":id,"expected_version":v,"set":{"kind":"idea"}}]),
    ];
    for (n, ops) in cases.into_iter().enumerate() {
        let (sc, err) = a.call(
            "apply",
            json!({"ops":ops,"idempotency_key":format!("k-fr-006{n}")}),
        );
        assert!(err, "{ops}: {sc}");
        assert_eq!(sc["error"]["code"], "not_supported", "{ops}: {sc}");
        let next = &sc["error"]["legal_next"][0];
        assert_eq!(next["tool"], "plan", "{ops}: {sc}");
        assert!(next["args"]["ops"].is_array(), "{ops}: {sc}");
    }
    assert_eq!(v_of(&a, &id), v, "nothing was written");
}

/// FT-404: only `capture` ops are left out of the 50-create limit; a plain
/// create with only subject-like fields, body and tags counts.
#[test]
fn plain_creates_count_toward_the_create_limit_but_captures_do_not() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let plain = |n: usize| -> Vec<Value> {
        (0..n)
            .map(|i| json!({"op":"create","kind":"task","fields":{"title":format!("t{i}"),"tags":["x"]}}))
            .collect()
    };
    let (sc, err) = a.call("plan", json!({"ops":plain(51)}));
    assert!(err, "51 plain creates must be refused: {sc}");
    let msg = sc["error"]["problems"][0]["message"].as_str().unwrap();
    assert!(msg.contains("too many creates: 51"), "{msg}");
    a.ok("plan", json!({"ops":plain(50)}));
    // 51 capture ops are fine: they cannot conflict
    let caps: Vec<Value> = (0..51)
        .map(|i| json!({"op":"capture","title":format!("c{i}"),"tags":["x"]}))
        .collect();
    a.ok("plan", json!({"ops":caps}));
}

/// FT-405: a version the item has not reached, sent after an earlier op of
/// the same plan wrote it, does not blame another writer and never shows a
/// backwards range; a real stale version names the writer and a forward range.
#[test]
fn an_in_plan_conflict_does_not_blame_another_writer() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let b = RecordingDoor::new(&core, agent("b"));
    let id = long_item(&a, "k-fr-0070");
    // a tag takes no version; the update after it asks for "the version
    // after the tag" (v:2) but the item is read at v:1
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[
            {"op":"tag","id":id,"tags":["x"]},
            {"op":"update","id":id,"expected_version":"v:2","set":{"priority":1}}
        ]}),
    );
    assert!(err, "{sc}");
    let m = sc["error"]["problems"][0]["message"].as_str().unwrap();
    assert!(
        m.contains(&format!("an earlier op in this plan writes {id}")),
        "{m}"
    );
    assert!(m.contains("v:1"), "{m}");
    assert!(!m.contains("changed since you read it"), "{m}");
    assert!(!m.contains("v:2..v:1"), "{m}");
    assert!(
        sc["error"]
            .get("conflicts")
            .is_none_or(|c| c.as_array().is_some_and(Vec::is_empty)),
        "{sc}"
    );
    // the same plan with the version that was read is fine
    a.ok(
        "plan",
        json!({"ops":[
            {"op":"tag","id":id,"tags":["x"]},
            {"op":"update","id":id,"expected_version":"v:1","set":{"priority":1}}
        ]}),
    );
    // a real second writer is still named, with a forward range
    for (n, s) in ["doing", "done"].into_iter().enumerate() {
        let v = v_of(&a, &id);
        a.ok(
            "apply",
            json!({"ops":[{"op":"update","id":id,"expected_version":v,"set":{"status":s}}],
                "idempotency_key":format!("k-fr-008{n}")}),
        );
    }
    let (sc, err) = b.call(
        "plan",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{"status":"todo"}}]}),
    );
    assert!(err, "{sc}");
    let c = &sc["error"]["conflicts"][0];
    assert_eq!(c["changed_by"]["agent"], "a");
    assert_eq!(c["changed_by"]["versions"], "v:2..v:3");
    // and a version from the future is the caller's mistake, not a
    // conflict: no changed_by, no re-plan, the current v named (FT-622)
    let (sc, err) = b.call(
        "plan",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:9","set":{"status":"todo"}}]}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "invalid_argument", "{sc}");
    assert!(sc["error"].get("conflicts").is_none(), "{sc}");
    assert!(sc["error"]["replan"].is_null(), "{sc}");
    assert_eq!(
        sc["error"]["problems"][0]["path"], "/ops/0/expected_version",
        "{sc}"
    );
    assert!(sc.to_string().contains("v:3"), "{sc}");
    assert!(
        sc.to_string().contains("a version it has not reached"),
        "{sc}"
    );
}

/// FT-409: an update sends no empty `created` / `created_ids`.
#[test]
fn an_update_apply_omits_empty_created() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = long_item(&a, "k-fr-0901");
    let v = v_of(&a, &id);
    let r = a.ok(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":v,"set":{"status":"done"}}],
            "idempotency_key":"k-fr-0902"}),
    );
    assert!(r["data"].get("created").is_none(), "{r}");
    assert!(r["data"].get("created_ids").is_none(), "{r}");
}

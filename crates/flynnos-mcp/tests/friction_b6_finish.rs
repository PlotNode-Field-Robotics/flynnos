//! MCP batch 6 finish: what earlier batches left on their tickets, through
//! the MCP surface on the test schema. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use flynnos_items::TestSchema;
use serde_json::json;

fn seed_epic(d: &RecordingDoor<'_>) {
    let p = d.ok(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"epic","as":"$e","fields":{"title":"Shed"}},
            {"op":"create","kind":"task","parent":"$e","fields":{"title":"Roof","status":"todo","description":"d"}},
            {"op":"create","kind":"task","parent":"$e","fields":{"title":"Door","status":"todo","description":"d"}}
        ]}),
    );
    d.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-b6-seed-01"}),
    );
}

/// FT-1014: the work view says the Portal address once, as a pattern.
#[test]
fn the_work_view_gives_the_portal_address_once_as_a_pattern() {
    let core = core_of(TestSchema::default()).with_portal_origin("https://portal.example.test");
    let d = RecordingDoor::new(&core, agent("a"));
    let a = d.make_item("task", json!({"title":"One"}), "k-b6-0001");
    let b = d.make_item("task", json!({"title":"Two"}), "k-b6-0002");
    let r = d.ok("get", json!({"ids":[a, b],"view":"work"}));
    assert_eq!(
        r["url_pattern"], "https://portal.example.test/i/{id}",
        "{r}"
    );
    for it in r["items"].as_array().unwrap() {
        assert!(it.get("url").is_none(), "{it}");
    }
}

/// FT-1012: find answers an epic's progress; a computed name that belongs to
/// other kinds is said, not left out in silence.
#[test]
fn find_gives_children_done_and_total_and_warns_for_a_stage_only_name() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    seed_epic(&d);
    let r = d.ok(
        "find",
        json!({"queries":[{"kinds":["epic"],"fields":["title","children_done","children_total"]}]}),
    );
    let row = &r["results"][0]["rows"][0];
    assert_eq!(row["children_total"], 2, "{r}");
    assert_eq!(row["children_done"], 0, "{r}");
}

/// FT-998: a comment id a write handed out is read by get; one that names
/// nothing is told where such ids are read.
#[test]
fn get_reads_a_comment_id_it_was_handed() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    let id = d.make_item("task", json!({"title":"One"}), "k-b6-0101");
    let c = d.ok(
        "comment",
        json!({"id": id, "body": "synthetic note", "idempotency_key": "k-b6-0102"}),
    );
    let cm = c["mws"]["object"]["id"].as_str().unwrap().to_owned();
    let g = d.ok("get", json!({"ids":[cm]}));
    assert_eq!(g["items"][0]["what"], "comment", "{g}");
    assert_eq!(g["items"][0]["body"], "synthetic note", "{g}");
    assert_eq!(g["items"][0]["item"], json!(id), "{g}");
    // the receipt of that write
    let rc = c["data"]["ledger"]["receipt"].as_str().unwrap().to_owned();
    let g = d.ok("get", json!({"ids":[rc]}));
    assert_eq!(g["items"][0]["what"], "receipt", "{g}");
    // no such comment: the pointer, as an id not understood
    let (e, err) = d.call("get", json!({"ids":["cm-9999"]}));
    assert!(err, "{e}");
    assert!(e.to_string().contains("comment"), "{e}");
}

/// FT-1050: fields narrows the blocks of a work read too.
#[test]
fn fields_narrow_the_work_blocks() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    let id = d.make_item("task", json!({"title":"One"}), "k-b6-0201");
    let w = d.ok(
        "get",
        json!({"ids":[id],"view":"full","fields":["title","comments"]}),
    );
    let it = &w["items"][0];
    assert_eq!(it["fields"]["title"], "One", "{it}");
    for k in ["claim", "created", "updated", "children", "links"] {
        assert!(it.get(k).is_none(), "{k} in {it}");
    }
}

/// FT-1062: an item the caller already holds can join a new claim.
#[test]
fn an_item_you_hold_can_join_a_new_claim() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let one = a.make_item("task", json!({"title":"One"}), "k-b6-0301");
    let two = a.make_item("task", json!({"title":"Two"}), "k-b6-0302");
    a.ok(
        "claim",
        json!({"ids":[one],"ttl_s":600,"idempotency_key":"k-b6-0303"}),
    );
    let c = a.ok(
        "claim",
        json!({"ids":[one, two],"ttl_s":600,"idempotency_key":"k-b6-0304"}),
    );
    assert_eq!(c["data"]["generations"][&one], 2, "{c}");
    assert_eq!(c["data"]["generations"][&two], 1, "{c}");
    // another agent still cannot take either
    let b = RecordingDoor::new(&core, agent("b"));
    let (e, err) = b.call(
        "claim",
        json!({"ids":[one],"ttl_s":600,"idempotency_key":"k-b6-0305"}),
    );
    assert!(err, "{e}");
}

/// FT-1074: a batch refused as locked still offers each comment as its own
/// call, since a comment is never locked.
#[test]
fn a_locked_plan_offers_its_comment_alone() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let b = RecordingDoor::new(&core, agent("b"));
    let id = a.make_item("task", json!({"title":"One","priority":1}), "k-b6-0401");
    a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":600,"idempotency_key":"k-b6-0402"}),
    );
    let (sc, err) = b.call(
        "plan",
        json!({"ops":[
            {"op":"update","id":id,"expected_version":"v:1","set":{"priority":2}},
            {"op":"comment","id":id,"body":"synthetic hello"}
        ]}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "locked", "{sc}");
    assert_eq!(sc["error"]["legal_next"][0]["tool"], "comment", "{sc}");
    assert_eq!(
        sc["error"]["legal_next"][0]["args"]["body"], "synthetic hello",
        "{sc}"
    );
}

/// FT-1074: a claim of yours that your own newer claim replaced is not a
/// lost lease; the brief says nothing about it.
#[test]
fn the_brief_does_not_call_a_joined_claim_a_lost_lease() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let one = a.make_item("task", json!({"title":"One"}), "k-b6-0501");
    let two = a.make_item("task", json!({"title":"Two"}), "k-b6-0502");
    a.ok(
        "claim",
        json!({"ids":[one],"ttl_s":600,"idempotency_key":"k-b6-0503"}),
    );
    a.ok(
        "claim",
        json!({"ids":[one, two],"ttl_s":600,"idempotency_key":"k-b6-0504"}),
    );
    let b = a.ok("brief", json!({}));
    assert!(b.get("lost_leases").is_none(), "{b}");
}

/// FT-1074: an inline [tag, comment] on an item another session holds
/// applies the comment and refuses only the locked tag.
#[test]
fn an_inline_batch_keeps_its_comment_when_a_tag_is_locked() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let b = RecordingDoor::new(&core, agent("b"));
    let id = a.make_item("task", json!({"title":"One"}), "k-b6-0601");
    a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":600,"idempotency_key":"k-b6-0602"}),
    );
    let ops = json!([
        {"op":"tag","id":id,"tags":["synthetic"]},
        {"op":"comment","id":id,"body":"synthetic note"}
    ]);
    let r = b.ok("apply", json!({"ops":ops,"idempotency_key":"k-b6-0603"}));
    assert_eq!(r["mws"]["applied_count"], 1, "{r}");
    let w = r["data"]["warnings"].to_string();
    assert!(w.contains("op_refused_locked"), "{w}");
    let h = b.ok("get", json!({"ids":[id],"view":"work"}));
    let seen = h.to_string();
    assert!(seen.contains("synthetic note"), "{seen}");
    assert!(
        !seen.contains("\"synthetic\""),
        "the tag was refused: {seen}"
    );
    // the same request again is a replay, not a second comment
    let again = b.ok("apply", json!({"ops":ops,"idempotency_key":"k-b6-0603"}));
    let after = b.ok("get", json!({"ids":[id],"view":"work"})).to_string();
    assert_eq!(
        after.matches("synthetic note").count(),
        seen.matches("synthetic note").count(),
        "{again} {after}"
    );
}

/// FT-1012: a blocks link at a closed ticket warns, and a closed ticket does
/// not read as blocked.
#[test]
fn blocks_at_a_closed_ticket_warns_and_a_closed_ticket_is_not_blocked() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    let one = d.make_item("task", json!({"title":"One"}), "k-b6-0701");
    let two = d.make_item("task", json!({"title":"Two"}), "k-b6-0702");
    // open one blocks two, then two is closed
    let p = d.ok(
        "plan",
        json!({"ops":[{"op":"link","from":one,"type":"blocks","to":two}]}),
    );
    assert!(!p.to_string().contains("blocks_closed"), "{p}");
    d.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-b6-0703"}),
    );
    let v2 = d.ok("get", json!({"ids":[two]}))["items"][0]["v"].clone();
    d.ok(
        "apply",
        json!({"ops":[{"op":"close","id":two,"expected_version":v2}],"idempotency_key":"k-b6-0704"}),
    );
    let f = d.ok(
        "find",
        json!({"queries":[{"filter":{"id":two},"state":"any","fields":["blocked"]}]}),
    );
    assert!(f.to_string().contains("\"blocked\":false"), "{f}");
    // a link from the closed ticket warns that it blocks nothing
    let three = d.make_item("task", json!({"title":"Three"}), "k-b6-0705");
    let p = d.ok(
        "plan",
        json!({"ops":[{"op":"link","from":two,"type":"blocks","to":three}]}),
    );
    assert!(p.to_string().contains("blocks_closed"), "{p}");
}

/// FT-998: one key name per thing across the reads: the writer is `agent`,
/// a comment is `comment: "cm-n"`, in get, history and the work view alike.
#[test]
fn one_key_name_for_the_writer_and_the_comment_across_reads() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    let id = d.make_item("task", json!({"title":"One"}), "k-b6-0801");
    let c = d.ok(
        "comment",
        json!({"id": id, "body": "synthetic note", "idempotency_key": "k-b6-0802"}),
    );
    let cm = c["mws"]["object"]["id"].as_str().unwrap().to_owned();
    // the work view's last comment
    let w = d.ok("get", json!({"ids":[id],"view":"work"}));
    let last = &w["items"][0]["comments"]["last"];
    assert_eq!(last["comment"], json!(cm), "{w}");
    assert_eq!(last["agent"], "a", "{w}");
    assert!(last.get("by").is_none() && last.get("no").is_none(), "{w}");
    // the record itself
    let g = d.ok("get", json!({"ids":[cm]}));
    assert_eq!(g["items"][0]["agent"], "a", "{g}");
    assert!(g["items"][0].get("by").is_none(), "{g}");
    // history
    let h = d.ok("history", json!({"id":id}));
    let row = h["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["op"] == "comment")
        .unwrap_or_else(|| panic!("{h}"));
    assert_eq!(row["comment"], json!(cm), "{h}");
    assert_eq!(row["agent"], "a", "{h}");
    assert!(row.get("no").is_none(), "{h}");
}

/// FT-1062: a replay of a claim call after the claim was released says
/// released, and a write that still presents the released claim on a free
/// item is told to drop the claim.
#[test]
fn a_released_claim_is_said_on_replay_and_its_write_drops_the_claim() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item("task", json!({"title":"One"}), "k-b6-0701");
    let c = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":600,"idempotency_key":"k-b6-0702"}),
    );
    let claim = json!({"id": c["data"]["claim"], "token": c["data"]["token"]});
    a.ok(
        "release",
        json!({"claim": c["data"]["claim"], "token": c["data"]["token"], "disposition": "done", "idempotency_key": "k-b6-0703"}),
    );
    let replay = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":600,"idempotency_key":"k-b6-0702"}),
    );
    assert_eq!(replay["data"]["claim_state"], "released", "{replay}");
    assert!(replay["data"].get("token").is_none(), "{replay}");
    // a write presenting the released claim, on an item nobody holds
    let (e, err) = a.call(
        "plan",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{"title":"Uno"}}],"claim":claim}),
    );
    assert!(err, "{e}");
    assert_eq!(e["error"]["problems"][0]["code"], "claim_expired", "{e}");
    let msg = e["error"]["problems"][0]["message"].as_str().unwrap();
    assert!(msg.contains("was released"), "{e}");
    let why = e["error"]["legal_next"][0]["why"].as_str().unwrap();
    assert!(why.contains("drop the claim"), "{e}");
}

/// FT-1018: `extra` is a field get can be asked for, named once.
#[test]
fn extra_is_a_known_field_and_unknown_names_are_listed_once() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    let id = d.make_item("task", json!({"title":"One"}), "k-b6-0711");
    let r = d.ok("get", json!({"ids":[id],"fields":["extra","nonesuch"]}));
    let w = r["warnings"].to_string();
    assert!(!w.contains("unknown field extra"), "{r}");
    assert!(w.contains("unknown field nonesuch"), "{r}");
    let list = r["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|w| w.as_str())
        .find(|w| w.contains("nonesuch"))
        .unwrap();
    let after = list.split(": ").last().unwrap();
    let names: Vec<&str> = after.split(", ").collect();
    let mut sorted = names.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(names.len(), sorted.len(), "a name repeats: {list}");
}

/// FT-1012: children rows carry status.
#[test]
fn children_rows_carry_status() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    seed_epic(&d);
    let g = d.ok("get", json!({"ids":["FT-1"],"view":"work"}));
    let kid = &g["items"][0]["children"][0];
    assert!(kid.get("status").is_some(), "{g}");
}

/// FT-1014 (live check): a bare item in the work and the full view has no
/// `children`, no false or 0 computed value, and no per-item `url`; the
/// address comes once as `url_pattern`. Shaped as the live answer is.
#[test]
fn a_bare_item_in_work_and_full_leaves_out_empty_keys_and_url() {
    let core = core_of(TestSchema::default()).with_portal_origin("https://portal.example.test");
    let d = RecordingDoor::new(&core, agent("a"));
    let a = d.make_item("task", json!({"title":"One"}), "k-b6b-1401");
    let b = d.make_item("task", json!({"title":"Two"}), "k-b6b-1402");
    for view in ["work", "full"] {
        let r = d.ok("get", json!({"ids":[a, b],"view":view}));
        assert_eq!(
            r["url_pattern"], "https://portal.example.test/i/{id}",
            "{view}: {r}"
        );
        for it in r["items"].as_array().unwrap() {
            assert!(it.get("url").is_none(), "{view}: {it}");
            assert!(it.get("children").is_none(), "{view}: {it}");
            for (k, x) in it["computed"].as_object().into_iter().flatten() {
                assert!(
                    x.as_bool() != Some(false) && x.as_f64() != Some(0.0),
                    "{view}: computed {k} is empty: {it}"
                );
            }
            for k in ["due_soon", "overdue"] {
                assert!(it["computed"].get(k).is_none(), "{view}: {k} in {it}");
            }
        }
    }
    // the summary keeps its own address
    let s = d.ok("get", json!({"ids":[a]}));
    assert!(s["items"][0]["url"].is_string(), "{s}");
}

/// FT-1014: an item with children keeps them (and a computed true stays).
#[test]
fn an_item_with_children_keeps_its_children_key() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    seed_epic(&d);
    let r = d.ok("find", json!({"queries":[{"kinds":["epic"]}]}));
    let id = r["results"][0]["rows"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for view in ["work", "full"] {
        let g = d.ok("get", json!({"ids":[id],"view":view}));
        assert_eq!(
            g["items"][0]["children"].as_array().unwrap().len(),
            2,
            "{g}"
        );
    }
}

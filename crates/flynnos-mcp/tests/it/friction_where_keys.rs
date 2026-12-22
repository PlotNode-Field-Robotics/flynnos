//! FT-890: a plan's where takes created and updated as find does, and an
//! unknown filter key gets a short answer, never the whole key list.
//! Synthetic data only.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn where_takes_created_and_updated() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    for k in ["k-wk-0001", "k-wk-0002"] {
        a.make_item("task", json!({"title":"alpha","status":"todo"}), k);
    }
    // the test clock is early in 1970: everything was made before 2000
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"tag","where":{"filter":{"created":{"lt":"2000-01-01"}}},"tags":["x-wk"]}]}),
    );
    assert_eq!(p["counts"]["tag"], 2, "{p}");
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"tag","where":{"filter":{"updated":{"gte":0},"title":"alpha"}},"tags":["x-wk"]}]}),
    );
    assert_eq!(p["counts"]["tag"], 2, "{p}");
    // a bad date is refused where it is
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"tag","where":{"filter":{"created":{"gte":"not a date"}}},"tags":["x-wk"]}]}),
    );
    assert!(err, "{sc}");
    assert!(
        sc.to_string().contains("/ops/0/where/filter/created"),
        "{sc}"
    );
}

#[test]
fn an_unknown_where_key_is_answered_short() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-wk-0003",
    );
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"tag","where":{"filter":{"zzqqxxww":"x"}},"tags":["x-wk"]}]}),
    );
    assert!(err, "{sc}");
    let fix = sc["error"]["problems"][0]["fix"]
        .as_str()
        .unwrap_or_default();
    assert!(fix.contains("get @kinds"), "{sc}");
    assert!(fix.len() < 400, "{fix}");
}

/// FT-1585: `{"status":{}}` held for every item, so a bulk op with it got
/// round the `"all":true` guard.
#[test]
fn an_empty_operator_object_is_refused_by_where_and_find() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-wk-0004",
    );
    for key in ["status", "title"] {
        let mut filter = serde_json::Map::new();
        filter.insert(key.into(), json!({}));
        let (sc, err) = a.call(
            "plan",
            json!({"ops":[{"op":"void","where":{"filter": filter.clone()}}]}),
        );
        assert!(err, "{sc}");
        assert!(sc.to_string().contains("invalid_argument"), "{sc}");
        assert!(
            sc.to_string()
                .contains(&format!("/ops/0/where/filter/{key}")),
            "{sc}"
        );
        let r = a.ok("find", json!({"queries":[{"filter": filter}]}));
        let e = &r["results"][0]["error"];
        assert_eq!(e["code"], "invalid_argument", "{r}");
        assert!(e.to_string().contains(&format!("/filter/{key}")), "{r}");
    }
}

/// FT-1466: the unknown-operator message names every operator that works.
#[test]
fn an_unknown_find_operator_lists_the_length_operators_too() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let r = a.ok(
        "find",
        json!({"queries":[{"filter":{"title":{"_like":"x"}}}]}),
    );
    let e = r["results"][0]["error"].to_string();
    for op in [
        "eq", "ne", "in", "lt", "lte", "gt", "gte", "exists", "contains", "len_gt", "len_lt",
    ] {
        assert!(e.contains(op), "{op} is not named: {e}");
    }
}

/// FT-1585: every text contains and follows `""`, so it picked every item
/// that has the field.
#[test]
fn an_empty_string_operator_is_refused_by_where() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-wk-0005",
    );
    for op in ["contains", "gt", "gte", "ne"] {
        let mut cond = serde_json::Map::new();
        cond.insert(op.into(), json!(""));
        let (sc, err) = a.call(
            "plan",
            json!({"ops":[{"op":"void","where":{"filter":{"title": cond}}}]}),
        );
        assert!(err, "{sc}");
        assert!(
            sc.to_string()
                .contains(&format!("/ops/0/where/filter/title/{op}")),
            "{sc}"
        );
    }
}

/// `{}` on a link key means "has such a link", in find and in where.
#[test]
fn find_link_empty_object_still_means_has_a_link() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let from = a.make_item("task", json!({"title":"alpha"}), "k-wk-0006");
    let to = a.make_item("task", json!({"title":"beta"}), "k-wk-0007");
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"link","from":from,"type":"blocks","to":to}]}),
    );
    a.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-wk-0008"}),
    );
    for (key, want) in [("link", &from), ("linked_from", &to)] {
        let mut filter = serde_json::Map::new();
        filter.insert(key.into(), json!({}));
        let r = a.ok("find", json!({"queries":[{"filter": filter.clone()}]}));
        let rows = r["results"][0]["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 1, "{r}");
        assert_eq!(rows[0]["id"], json!(want), "{r}");
        let p = a.ok(
            "plan",
            json!({"ops":[{"op":"tag","where":{"filter": filter},"tags":["x-wk"]}]}),
        );
        assert_eq!(p["counts"]["tag"], 1, "{p}");
    }
    // no pull request is linked: `{}` is accepted and finds none
    let r = a.ok("find", json!({"queries":[{"filter":{"pr":{}}}]}));
    assert_eq!(r["results"][0]["counts"]["total"], 0, "{r}");
}

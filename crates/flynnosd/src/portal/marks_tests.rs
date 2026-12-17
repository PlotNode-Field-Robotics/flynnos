//! FT-715: Flynn's marks through the real runner and TRON, below the HTTP
//! layer: one signed-in session writes, changes and voids a mark with no
//! passkey step-up, an agent is refused, and `GET /api/v1/marks` lists what is
//! live. Synthetic data only.

use super::*;
use crate::portal_marks::StoreMarks;
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_platform::HomeZone;
use flynnos_portal_api::{MarkQuery, MarkSource};
use flynnos_tron::{Tron, TronConfig};

const NOW: i64 = 1_800_000_000_000;
const SESSION: &str = "portal:s-marks-1";

// the file is a `#[cfg(test)]` module of portal.rs, but TRON's one-writer
// scan reads each file alone, so the kernel boot is marked here too
#[cfg(test)]
fn rig() -> TronCommands<MemStore> {
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
        TronConfig::default(),
        Arc::new(ManualClock::new(NOW)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    TronCommands {
        core: Arc::new(Core::new(
            Arc::new(tron),
            flynnos_mcp::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: HomeZone::default(),
            },
        )),
    }
}

/// The envelope the web app sends, run as the signed-in person.
fn send(c: &TronCommands<MemStore>, body: Value) -> CommandReply {
    let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
    c.run_as("flynn", SESSION, env)
}

fn create(c: &TronCommands<MemStore>, fields: Value, key: &str) -> CommandReply {
    send(
        c,
        json!({"v": 1, "mode": "apply", "idempotency_key": key,
        "ops": [{"op": "create", "kind": "mark", "fields": fields}]}),
    )
}

fn list(c: &TronCommands<MemStore>, target: Option<&str>) -> Value {
    StoreMarks::new(c.core.tron.reader()).list(&MarkQuery {
        target: target.map(str::to_owned),
    })
}

fn yellow(quote: &str) -> Value {
    json!({"target": "gem:item-kind/bug", "style": "yellow", "quote": quote,
        "before": "words before", "after": "words after", "section": "Fields"})
}

#[test]
fn flynn_creates_changes_and_deletes_a_mark_with_no_step_up() {
    let c = rig();
    // create: one call, no plan, the id comes back
    let r = create(&c, yellow("Synthetic words"), "k-mark-0001");
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["created"], json!(["MK-1"]));
    // change: one guarded update, one call
    let r = send(
        &c,
        json!({"v": 1, "mode": "apply", "idempotency_key": "k-mark-0002",
        "ops": [{"op": "update", "id": "MK-1", "expected_version": "v:1",
            "set": {"style": "green"}}]}),
    );
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    // a stale version is refused and nothing changes
    let r = send(
        &c,
        json!({"v": 1, "mode": "apply", "idempotency_key": "k-mark-0003",
        "ops": [{"op": "update", "id": "MK-1", "expected_version": "v:1",
            "set": {"style": "blue"}}]}),
    );
    assert_ne!(r.status, StatusCode::OK, "{}", r.body);
    let l = list(&c, None);
    assert_eq!(l["count"], 1);
    assert_eq!(l["marks"][0]["style"], "green");
    assert_eq!(l["marks"][0]["v"], "v:2");
    // delete: a void, planned and then applied
    let p = send(
        &c,
        json!({"v": 1, "mode": "plan", "idempotency_key": "k-mark-0004",
        "ops": [{"op": "void", "id": "MK-1", "expected_version": "v:2", "reason": "deleted"}]}),
    );
    assert_eq!(p.status, StatusCode::OK, "{}", p.body);
    let plan_id = p.body["plan_id"].as_str().unwrap().to_owned();
    let r = send(
        &c,
        json!({"v": 1, "mode": "apply", "idempotency_key": "k-mark-0005", "plan_id": plan_id}),
    );
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    // gone from the list, still in the ledger with its history
    let l = list(&c, None);
    assert_eq!(l["count"], 0);
    assert_eq!(l["marks"], json!([]));
    c.core.tron.reader().read(|v, _| {
        let it = v.items.values().find(|i| i.kind == "mark").unwrap();
        assert!(it.voided);
        assert_eq!(it.history.len(), 3);
    });
}

#[test]
fn a_lost_answer_does_not_make_a_second_mark() {
    let c = rig();
    let a = create(&c, yellow("Synthetic words"), "k-mark-0001");
    let b = create(&c, yellow("Synthetic words"), "k-mark-0001");
    assert_eq!(a.body["created"], json!(["MK-1"]));
    assert_eq!(b.body["replayed"], true, "{}", b.body);
    assert_eq!(b.body["created"], json!(["MK-1"]));
    assert_eq!(list(&c, None)["count"], 1);
}

#[test]
fn a_bad_mark_is_refused_and_nothing_is_written() {
    let c = rig();
    for (i, bad) in [
        json!({"target": "CDX-1", "style": "star"}),
        json!({"target": "gem:item-kind/bug", "style": "red", "quote": "w"}),
        json!({"target": "gem:item-kind/bug", "style": "yellow"}),
        json!({"target": "gem:item-kind/bug", "style": "page_note"}),
        json!({"target": "gem:item-kind/bug", "style": "star", "quote": "w"}),
    ]
    .into_iter()
    .enumerate()
    {
        let r = create(&c, bad.clone(), &format!("k-bad-000{i}"));
        assert_eq!(
            r.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}: {}",
            r.body
        );
    }
    assert_eq!(list(&c, None)["count"], 0);
}

#[test]
fn the_list_is_newest_first_with_every_field_and_filters_by_target() {
    let c = rig();
    create(&c, yellow("first"), "k-mark-0001");
    create(
        &c,
        json!({"target": "gem:mcp-tool/apply", "style": "star"}),
        "k-mark-0002",
    );
    create(
        &c,
        json!({"target": "gem:item-kind/bug", "style": "note", "quote": "third",
            "note": "Synthetic note"}),
        "k-mark-0003",
    );
    let all = list(&c, None);
    assert_eq!(
        (all["count"].as_u64(), &all["truncated"]),
        (Some(3), &json!(false))
    );
    let ids: Vec<&str> = all["marks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["MK-3", "MK-2", "MK-1"]);
    let m = &all["marks"][0];
    assert_eq!(m["target"], "gem:item-kind/bug");
    assert_eq!(
        (&m["style"], &m["quote"], &m["note"]),
        (&json!("note"), &json!("third"), &json!("Synthetic note"))
    );
    assert_eq!(m["v"], "v:1");
    assert_eq!(
        (&m["created_ms"], &m["updated_ms"]),
        (&json!(NOW), &json!(NOW))
    );
    for k in ["before", "after", "section"] {
        assert!(m[k].is_null(), "{k}");
    }
    let first = &all["marks"][2];
    assert_eq!(
        (&first["before"], &first["after"], &first["section"]),
        (
            &json!("words before"),
            &json!("words after"),
            &json!("Fields")
        )
    );
    // the filter keeps one page's marks
    let one = list(&c, Some("gem:item-kind/bug"));
    assert_eq!(one["count"], 2);
    let one = list(&c, Some("gem:mcp-tool/apply"));
    assert_eq!(one["marks"][0]["style"], "star");
    assert_eq!(list(&c, Some("gem:item-kind/idea"))["count"], 0);
}

/// An agent, the Mac app's person on the MCP and a step-up owner of another
/// kind of write are all refused: only the signed-in Portal person writes.
#[test]
fn an_agent_cannot_write_a_mark() {
    let c = rig();
    create(&c, yellow("Flynn's words"), "k-mark-0001");
    let ops = json!([{"op": "create", "kind": "mark", "fields": yellow("agent words")}]);
    let change = json!([{"op": "update", "id": "MK-1", "expected_version": "v:1",
        "set": {"quote": "changed"}}]);
    let tron = &c.core.tron;
    for who in [
        Principal::mcp("helper-a", "s-agent-1"),
        Principal::human("flynn", "s-mac-1"),
        Principal::cli("helper-a", "s-cli-1"),
        Principal::web("helper-a", "s-web-1"),
    ] {
        let name = who.agent().to_owned();
        for (i, o) in [&ops, &change].into_iter().enumerate() {
            let r = tron.apply_inline(&who, o, &format!("k-agent-{name}-{i}"));
            let Err(ApplyErr::Refused(r)) = r else {
                panic!("{name}: not refused");
            };
            assert!(
                r.problems
                    .iter()
                    .any(|p| p.message.contains("only Flynn writes a mark")),
                "{name}: {:?}",
                r.problems
            );
        }
    }
    assert_eq!(list(&c, None)["count"], 1);
    assert_eq!(list(&c, None)["marks"][0]["quote"], "Flynn's words");
}

/// The index the web app syncs never carries a mark, live or deleted, and a
/// change since a position gives no row for one.
#[test]
fn the_synced_index_has_no_marks() {
    use crate::portal_find::StoreIndex;
    use flynnos_portal_api::{IndexQuery, ItemIndex};
    let c = rig();
    let r = send(
        &c,
        json!({"v": 1, "mode": "apply", "idempotency_key": "k-cap-0001",
        "ops": [{"op": "capture", "subject": "Synthetic idea"}]}),
    );
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let idx = StoreIndex::new(c.core.tron.reader());
    let before = idx.head();
    create(&c, yellow("Synthetic words"), "k-mark-0001");
    create(&c, yellow("More words"), "k-mark-0002");
    send(
        &c,
        json!({"v": 1, "mode": "apply", "idempotency_key": "k-mark-0003",
        "ops": [{"op": "update", "id": "MK-1", "expected_version": "v:1",
            "set": {"style": "blue"}}]}),
    );
    for since in [None, Some(before)] {
        let page = idx.page(&IndexQuery {
            since,
            after: None,
            limit: 100,
        });
        let ids: Vec<&str> = page.rows.iter().map(|r| r.id.as_str()).collect();
        assert!(
            ids.iter().all(|i| i.starts_with("FT-")),
            "{since:?}: {ids:?}"
        );
        assert!(!ids.is_empty() || since.is_some());
    }
}

//! FT-715: Flynn's marks on GEM pages stay out of the brief, the change feed
//! and the ticket reads, an agent can read them but never write one, and a
//! mark Flynn voided is gone from every list but keeps its history. Synthetic
//! data only.

use crate::common;
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Done, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn rig() -> Core<MemStore> {
    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
}

fn call(core: &Core<MemStore>, name: &str, args: Value) -> Value {
    let r = core.call(name, args.as_object().cloned(), &common::agent("desk-a"));
    assert!(!r.is_error.unwrap_or(false), "{name} failed: {r:?}");
    r.structured_content.clone().unwrap()
}

/// What an agent's refused write says, as one string.
fn refused(core: &Core<MemStore>, name: &str, args: Value) -> String {
    let r = core.call(name, args.as_object().cloned(), &common::agent("desk-a"));
    assert!(r.is_error.unwrap_or(false), "{name} was not refused: {r:?}");
    format!("{r:?}")
}

/// Flynn on the Portal: the one caller that writes a mark.
fn flynn(core: &Core<MemStore>, ops: Value, key: &str) {
    let me = Principal::web_human("flynn", "portal:s-test-1");
    assert!(
        matches!(core.tron.apply_inline(&me, &ops, key), Ok(Done::Applied(_))),
        "{ops}"
    );
}

fn mark(quote: &str) -> Value {
    json!([{"op": "create", "kind": "mark", "fields": {
        "target": "gem:item-kind/bug", "style": "yellow", "quote": quote}}])
}

#[test]
fn marks_are_in_no_brief_count_change_or_ticket_read() {
    let core = rig();
    call(
        &core,
        "apply",
        json!({"ops": [{"op": "capture", "subject": "Synthetic idea"}], "idempotency_key": "k-cap-0001"}),
    );
    let before = call(&core, "brief", json!({}));
    let marker = before["marker"].clone();
    for (i, q) in ["one", "two", "three"].iter().enumerate() {
        flynn(&core, mark(q), &format!("k-mark-000{i}"));
    }

    // the brief since before the marks: nothing changed, nothing counted
    let b = call(&core, "brief", json!({"since": marker}));
    assert_eq!(b["changes"]["total"], 0, "{b}");
    assert_eq!(b["changes"]["recent"], json!([]));
    assert!(b.get("drift").is_none() || b["drift"].is_null(), "{b}");
    assert!(b["counts"].get("mark").is_none(), "{}", b["counts"]);
    assert_eq!(b["dangling_total"], 0);
    assert_eq!(b["counts"]["idea"], before["counts"]["idea"]);
    // (the model text names the kind, so look at the data, not the whole brief)
    for k in ["changes", "counts", "dangling", "needs_flynn"] {
        let t = b.get(k).map(|x| x.to_string()).unwrap_or_default();
        assert!(!t.contains("MK-"), "{k}: {t}");
    }

    // the whole change feed leaves them out; their own history is by id
    let h = call(&core, "history", json!({}));
    assert!(!h.to_string().contains("MK-"), "{h}");
    let own = call(&core, "history", json!({"id": "MK-1"}));
    assert!(own["total"].as_u64().unwrap() >= 1, "{own}");

    // a ticket read with no kind never lists them; naming the kind does
    let f = call(&core, "find", json!({"queries": [{}]})).to_string();
    assert!(f.contains("FT-1") && !f.contains("MK-"), "{f}");
    let f = call(
        &core,
        "find",
        json!({"queries": [{"kinds": ["mark"], "order": "-id"}]}),
    )
    .to_string();
    assert!(f.contains("MK-3") && f.contains("MK-1"), "{f}");
    let g = call(&core, "get", json!({"ids": ["MK-2"]})).to_string();
    assert!(g.contains("gem:item-kind/bug"), "{g}");
}

#[test]
fn an_agent_reads_marks_but_never_writes_one() {
    let core = rig();
    flynn(&core, mark("Synthetic words"), "k-mark-0001");
    let own = |text: &str| assert!(text.contains("only Flynn writes a mark"), "{text}");

    // create, by apply and by plan
    own(&refused(
        &core,
        "apply",
        json!({"ops": mark("agent words"), "idempotency_key": "k-agent-0001"}),
    ));
    own(&refused(&core, "plan", json!({"ops": mark("agent words")})));
    // change, void and tag of Flynn's mark
    own(&refused(
        &core,
        "apply",
        json!({"ops": [{"op": "update", "id": "MK-1", "expected_version": "v:1",
            "set": {"quote": "changed"}}], "idempotency_key": "k-agent-0002"}),
    ));
    own(&refused(
        &core,
        "plan",
        json!({"ops": [{"op": "void", "id": "MK-1", "expected_version": "v:1", "reason": "x"}]}),
    ));
    // a claim would lock Flynn out of his own mark; a comment is a write too
    call(
        &core,
        "apply",
        json!({"ops": [{"op": "capture", "subject": "Synthetic idea"}], "idempotency_key": "k-cap-0000"}),
    );
    for (tool, args) in [
        (
            "claim",
            json!({"ids": ["MK-1"], "idempotency_key": "k-agent-0004"}),
        ),
        (
            "claim",
            json!({"ids": ["FT-1", "MK-1"], "idempotency_key": "k-agent-0005"}),
        ),
        (
            "comment",
            json!({"id": "MK-1", "body": "synthetic-agent-comment", "idempotency_key": "k-agent-0006"}),
        ),
        (
            "comment",
            json!({"comments": [{"id": "FT-1", "body": "synthetic-batch-body"},
                {"id": "MK-1", "body": "synthetic-agent-comment"}],
                "idempotency_key": "k-agent-0007"}),
        ),
        (
            "apply",
            json!({"ops": [{"op": "comment", "id": "MK-1", "body": "synthetic-agent-comment"}],
                "idempotency_key": "k-agent-0008"}),
        ),
    ] {
        let text = refused(&core, tool, args);
        assert!(
            text.contains("only Flynn writes a mark") || text.contains("registry record"),
            "{tool}: {text}"
        );
    }
    // nothing was written by the refused batches, and Flynn's own update of the
    // mark still goes through: no claim holds it
    let t = call(&core, "get", json!({"ids": ["FT-1"], "view": "full"})).to_string();
    assert!(
        !t.contains("synthetic-batch-body") && !t.contains("cl-"),
        "{t}"
    );
    let me = Principal::web_human("flynn", "portal:s-test-1");
    let up = json!([{"op": "update", "id": "MK-1", "expected_version": "v:1",
        "set": {"style": "green"}}]);
    assert!(matches!(
        core.tron.apply_inline(&me, &up, "k-mark-upd-1"),
        Ok(Done::Applied(_))
    ));
    // the same caller writes tickets as before
    call(
        &core,
        "apply",
        json!({"ops": [{"op": "capture", "subject": "Synthetic idea"}], "idempotency_key": "k-cap-0001"}),
    );
    // and what Flynn wrote is unchanged
    let g = call(&core, "get", json!({"ids": ["MK-1"]})).to_string();
    assert!(
        g.contains("Synthetic words") && !g.contains("changed"),
        "{g}"
    );
}

#[test]
fn a_voided_mark_is_gone_from_the_lists_and_keeps_its_history() {
    let core = rig();
    flynn(&core, mark("Synthetic words"), "k-mark-0001");
    let me = Principal::web_human("flynn", "portal:s-test-1");
    let p = core
        .tron
        .plan(
            &me,
            &json!([{"op": "void", "id": "MK-1", "expected_version": "v:1", "reason": "deleted"}]),
            None,
        )
        .unwrap();
    assert!(matches!(
        core.tron.apply(&me, p.n, "k-mark-void-1"),
        Ok(Done::Applied(_))
    ));
    core.tron.reader().read(|v, _| {
        assert_eq!(flynnos_records::marks(v, None).count(), 0);
        // created and voided: both stay in the history
        assert_eq!(
            v.items
                .values()
                .find(|i| i.kind == "mark")
                .unwrap()
                .history
                .len(),
            2
        );
    });
    let f = call(&core, "find", json!({"queries": [{"kinds": ["mark"]}]})).to_string();
    assert!(!f.contains("MK-1"), "{f}");
    let own = call(&core, "history", json!({"id": "MK-1"}));
    assert_eq!(own["total"], 2, "{own}");
}

//! History and find leftovers (MCP friction, FT-336, last batch), through
//! the MCP surface on the test schema. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::{Value, json};

fn v_of(d: &RecordingDoor<'_>, id: &str) -> String {
    d.ok("get", json!({"ids":[id]}))["items"][0]["v"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// One item with `n` updates after its create.
fn item_with_updates(d: &RecordingDoor<'_>, n: u64, key: &str) -> String {
    let id = d.make_item(
        "task",
        json!({"title":"alpha","status":"todo","priority":1}),
        &format!("{key}-mk"),
    );
    for i in 0..n {
        let v = v_of(d, &id);
        d.ok(
            "apply",
            json!({"ops":[{"op":"update","id":id,"expected_version":v,"set":{"priority":(i % 3) + 2}}],
                "idempotency_key":format!("{key}-up{i}")}),
        );
    }
    id
}

fn seqs(h: &Value) -> Vec<u64> {
    h["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["seq"].as_u64().unwrap())
        .collect()
}

/// FT-581: a cut single-item history gives `next_before`, a hint that
/// names it, and paging with `before` reaches the item's first entry.
#[test]
fn a_cut_item_history_pages_back_with_next_before() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = item_with_updates(&a, 6, "k-hl-0001");
    let whole = seqs(&a.ok("history", json!({"id":id,"limit":100})));
    assert_eq!(whole.len(), 7);
    let mut got = Vec::new();
    let mut args = json!({"id":id,"limit":3});
    loop {
        let h = a.ok("history", args.clone());
        got.extend(seqs(&h));
        assert!(h.get("next_since").is_none(), "{h}");
        let Some(nb) = h.get("next_before").and_then(Value::as_str) else {
            assert!(h.get("truncated").is_none(), "{h}");
            break;
        };
        assert_eq!(h["narrow"]["argument"], "before", "{h}");
        assert!(
            h["narrow"]["hint"]
                .as_str()
                .unwrap()
                .contains("next_before"),
            "{h}"
        );
        args = json!({"id":id,"limit":3,"before":nb});
    }
    assert_eq!(got, whole, "paging back loses or repeats nothing");

    // with ids, a cut item carries its own cursor
    let h = a.ok("history", json!({"ids":[id],"limit":2}));
    let nb = h["items"][0]["next_before"].as_str().unwrap().to_owned();
    let h2 = a.ok("history", json!({"ids":[id],"limit":2,"before":nb}));
    assert_eq!(seqs(&h2["items"][0]), whole[2..4]);

    // one item with since walks forward with next_since
    let h = a.ok("history", json!({"id":id,"since":"m:none","limit":2}));
    assert_eq!(h["narrow"]["argument"], "since", "{h}");
    assert!(h["next_since"].as_str().is_some(), "{h}");
    assert!(h.get("next_before").is_none(), "{h}");

    // before needs an item and cannot go with since; a bad marker is named
    for bad in [
        json!({"before":"m:3"}),
        json!({"id":id,"since":"m:1","before":"m:3"}),
        json!({"id":id,"before":"three"}),
    ] {
        let (sc, err) = a.call("history", bad.clone());
        assert!(err, "{bad} -> {sc}");
        assert_eq!(sc["error"]["code"], "invalid_argument", "{sc}");
    }
    // ids with id: the message says what is refused
    let (sc, err) = a.call("history", json!({"ids":[id],"id":id}));
    assert!(err);
    assert!(
        sc["error"]["message"]
            .as_str()
            .unwrap()
            .contains("ids cannot be combined with id or since"),
        "{sc}"
    );
}

/// FT-767: a claim and a holder's release show in each held item's
/// history (by id, by ids and in the feed), with the note and the reason.
#[test]
fn history_shows_claims_and_releases_with_their_reasons() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let x = item_with_updates(&a, 0, "k-hl-0101");
    let y = item_with_updates(&a, 0, "k-hl-0102");
    let m0 = a.ok("history", json!({"limit":1}))["marker"].clone();
    let c = a.ok(
        "claim",
        json!({"ids":[x, y],"ttl_s":60,"note":"wiring the shed","idempotency_key":"k-hl-0103"}),
    );
    let cl = c["data"]["claim"].as_str().unwrap().to_owned();
    a.ok(
        "release",
        json!({"disposition":"done","claim":cl,"token":c["data"]["token"],"reason":"wired and tested","idempotency_key":"k-hl-0104"}),
    );
    for id in [&x, &y] {
        let h = a.ok("history", json!({"id":id}));
        let e = h["entries"].as_array().unwrap();
        assert_eq!(e[0]["op"], "release", "{h}");
        assert_eq!(e[0]["claim"], json!(cl), "{h}");
        assert_eq!(e[0]["agent"], "a", "{h}");
        assert_eq!(e[0]["reasons"], json!(["[done] wired and tested"]), "{h}");
        assert_eq!(e[1]["op"], "claim", "{h}");
        assert_eq!(e[1]["note"], "wiring the shed", "{h}");
        assert_eq!(e[1]["id"], json!(id), "{h}");
        assert!(e[1]["receipt"].as_str().unwrap().starts_with("rc-"), "{h}");
        assert!(e[0]["seq"].as_u64() > e[1]["seq"].as_u64(), "{h}");
    }
    let h = a.ok("history", json!({"ids":[x]}));
    let ops: Vec<&str> = h["items"][0]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["op"].as_str().unwrap())
        .collect();
    assert_eq!(ops, ["release", "claim", "create"], "{h}");
    // the feed after the marker: oldest first, one claim row and one
    // release row per item
    let f = a.ok("history", json!({"since":m0}));
    let ops: Vec<&str> = f["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["op"].as_str().unwrap())
        .collect();
    assert_eq!(ops, ["claim", "claim", "release", "release"], "{f}");
}

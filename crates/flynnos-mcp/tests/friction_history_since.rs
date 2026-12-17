//! History since a time (FT-962) and the history digest (FT-947), through
//! the MCP surface on the tickets plugin. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, first_created};
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

/// 2026-12-05T05:00 in the default home zone.
const T0: i64 = 1_796_472_000_000;

fn core(clock: Arc<ManualClock>) -> Core<MemStore> {
    let zone = HomeZone::default();
    let z = zone.clone();
    let plugins = flynnos_tickets::default_plugins(Arc::new(move |ms| z.date(ms))).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
        TronConfig::default(),
        clock,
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

fn cap(d: &RecordingDoor<'_>, subject: &str, key: &str) -> String {
    first_created(&d.ok(
        "apply",
        json!({"ops":[{"op":"capture","subject":subject}],"idempotency_key":key}),
    ))
}

fn ids(h: &Value) -> Vec<String> {
    h["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap().to_owned())
        .collect()
}

/// One item written at 05:00, another at 07:00 and changed after: since
/// 06:00 (or that day's date) reads like the marker between them.
fn two_writes() -> (Arc<ManualClock>, Core<MemStore>) {
    let clock = Arc::new(ManualClock::new(T0));
    let c = core(clock.clone());
    (clock, c)
}

#[test]
fn since_takes_a_time_or_a_date() {
    let (clock, c) = two_writes();
    let d = RecordingDoor::new(&c, agent("desk"));
    let early = cap(&d, "early idea", "k-hs-0001");
    let mid = d.ok("history", json!({}))["marker"].clone();
    clock.advance(2 * 3_600_000);
    let late = cap(&d, "late idea", "k-hs-0002");
    d.ok(
        "apply",
        json!({"ops":[{"op":"comment","id":late,"body":"looked at it"}],"idempotency_key":"k-hs-0003"}),
    );

    let by_marker = d.ok("history", json!({"since": mid}));
    let by_time = d.ok("history", json!({"since": "2026-12-05T06:00"}));
    assert_eq!(ids(&by_time), ids(&by_marker), "{by_time}");
    assert!(ids(&by_time).iter().all(|i| *i == late), "{by_time}");
    // with an offset, as t_local gives it
    let by_offset = d.ok("history", json!({"since": "2026-12-05T06:00:00.000-07:00"}));
    assert_eq!(ids(&by_offset), ids(&by_marker));
    // a date is the start of that day: everything
    let day = d.ok("history", json!({"since": "2026-12-05"}));
    assert!(ids(&day).contains(&early), "{day}");
    // a time after the last write: nothing
    let after = d.ok("history", json!({"since": "2026-12-06"}));
    assert_eq!(after["entries"], json!([]), "{after}");
    // brief takes the same
    d.ok("brief", json!({"since": "2026-12-05T06:00"}));
    // a bad one says what it takes
    let (e, err) = d.call("history", json!({"since": "yesterday"}));
    assert!(err);
    assert!(e.to_string().contains("2026-12-16T09:00"), "{e}");
}

#[test]
fn a_digest_sums_up_each_changed_item() {
    let (clock, c) = two_writes();
    let d = RecordingDoor::new(&c, agent("desk"));
    let _early = cap(&d, "early idea", "k-hd-0001");
    clock.advance(2 * 3_600_000);
    let late = cap(&d, "late idea", "k-hd-0002");
    for (i, b) in ["one", "two"].iter().enumerate() {
        d.ok(
            "apply",
            json!({"ops":[{"op":"comment","id":late,"body":b}],"idempotency_key":format!("k-hd-cmt-{i}")}),
        );
    }
    let v = d.ok("get", json!({"ids":[late]}))["items"][0]["v"].clone();
    let p = d.ok(
        "plan",
        json!({"ops":[{"op":"close","id":late,"expected_version":v}]}),
    );
    d.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-hd-0003"}),
    );

    let g = d.ok("history", json!({"since":"2026-12-05T06:00","digest":true}));
    assert_eq!(g["digest"], true, "{g}");
    let rows = g["items"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{g}");
    let r = &rows[0];
    assert_eq!(r["id"], late.as_str());
    assert_eq!(r["subject"], "late idea");
    assert_eq!(r["created"], true);
    assert_eq!(r["ops"]["comment"], 2, "{r}");
    assert!(r.get("closed").is_some(), "{r}");
    assert!(r["n"].as_u64().unwrap() >= 4, "{r}");
    // without since: every item
    let all = d.ok("history", json!({"digest":true}));
    assert_eq!(all["items"].as_array().unwrap().len(), 2, "{all}");
    // digest is for the feed, not one item
    for bad in [
        json!({"id":late,"digest":true}),
        json!({"ids":[late],"digest":true}),
        json!({"before":"m:3","digest":true}),
    ] {
        let (_, err) = d.call("history", bad);
        assert!(err);
    }
    // an item made in the window has no status before it
    assert!(r["status"].get("from").is_none(), "{r}");
    // a cut digest says so and how to get the rest
    let cut = d.ok("history", json!({"digest":true,"limit":1}));
    assert_eq!(cut["truncated"], true, "{cut}");
    assert_eq!(cut["narrow"]["argument"], "limit", "{cut}");
}

/// FT-989: an edit to a long text shows what changed (lines added and
/// removed, both lengths), not the whole text twice; full:true gives it
/// whole.
#[test]
fn an_edit_to_a_long_text_is_a_diff() {
    let (_clock, c) = two_writes();
    let d = RecordingDoor::new(&c, agent("desk"));
    let id = cap(&d, "long page", "k-ld-0001");
    let page: String = (0..40).map(|i| format!("line {i} of the page\n")).collect();
    let set = |body: &str, key: &str| {
        let v = d.ok("get", json!({"ids":[id]}))["items"][0]["v"].clone();
        let p = d.ok(
            "plan",
            json!({"ops":[{"op":"update","id":id,"expected_version":v,"set":{"body":body}}]}),
        );
        d.ok(
            "apply",
            json!({"plan_id":p["plan_id"],"idempotency_key":key}),
        );
    };
    set(&page, "k-ld-0002");
    let edited = page.replace("line 7 of the page", "line seven, rewritten");
    set(&edited, "k-ld-0003");

    let h = d.ok("history", json!({"id":id,"limit":1}));
    let row = &h["entries"][0];
    assert_eq!(row["op"], "update", "{row}");
    assert!(row["to"].get("body").is_none(), "{row}");
    assert!(row["from"].get("body").is_none(), "{row}");
    let t = &row["text"]["body"];
    assert_eq!(t["added"], json!(["line seven, rewritten"]), "{t}");
    assert_eq!(t["removed"], json!(["line 7 of the page"]), "{t}");
    assert_eq!(t["from_chars"], page.chars().count());
    assert_eq!(t["to_chars"], edited.chars().count());
    assert!(h.to_string().len() < 2_000, "{} bytes", h.to_string().len());
    // the call that gives it whole
    let whole = d.ok("history", row["full"]["arguments"].clone());
    let w = whole["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["seq"] == row["seq"])
        .unwrap()
        .clone();
    assert_eq!(w["to"]["body"], edited.as_str());
    assert!(w.get("text").is_none());
    // only the order changed: said so
    let mut lines: Vec<&str> = edited.lines().collect();
    lines.reverse();
    set(&lines.join("\n"), "k-ld-0006");
    let h = d.ok("history", json!({"id":id,"limit":1}));
    assert_eq!(
        h["entries"][0]["text"]["body"]["order_or_spacing"], true,
        "{h}"
    );
    // full leaves a comment row as it is
    d.ok(
        "apply",
        json!({"ops":[{"op":"comment","id":id,"body":"a note"}],"idempotency_key":"k-ld-0007"}),
    );
    let whole = d.ok("history", json!({"id":id,"full":true,"limit":1}));
    assert_eq!(whole["entries"][0]["op"], "comment", "{whole}");
    assert_eq!(whole["entries"][0]["body"], "a note", "{whole}");
    // short on both sides: from and to as before
    set("short", "k-ld-0004");
    set("tiny", "k-ld-0005");
    let h = d.ok("history", json!({"id":id,"limit":1}));
    assert_eq!(h["entries"][0]["from"]["body"], "short", "{h}");
    assert_eq!(h["entries"][0]["to"]["body"], "tiny", "{h}");
}

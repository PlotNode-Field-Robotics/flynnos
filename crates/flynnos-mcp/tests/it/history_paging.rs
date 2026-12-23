//! Paging and budgets of history reads (FT-1463, FT-1464). Synthetic data
//! only.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::{Value, json};

#[test]
fn walking_the_feed_shows_every_row_of_a_claim_on_more_items_than_the_limit() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("desk"));
    let ids: Vec<String> = (0..30)
        .map(|n| d.capture(&format!("thing {n}"), &format!("k-hp-cap-{n:02}")))
        .collect();
    let mut since = d.ok("history", json!({"limit": 100}))["marker"].clone();
    d.ok(
        "claim",
        json!({"ids": ids, "ttl_s": 600, "idempotency_key": "k-hp-claim"}),
    );

    let mut seen: Vec<String> = Vec::new();
    for _ in 0..ids.len() {
        let h = d.ok("history", json!({"since": since, "limit": 5}));
        let rows = h["entries"].as_array().unwrap();
        seen.extend(
            rows.iter()
                .filter(|r| r["op"] == "claim")
                .map(|r| r["id"].as_str().unwrap().to_owned()),
        );
        if h["truncated"] != true {
            break;
        }
        since = h["next_since"].clone();
    }
    seen.sort();
    let mut want = ids.clone();
    want.sort();
    assert_eq!(seen, want);
}

#[test]
fn get_view_history_stays_within_max_bytes_and_says_what_it_cut() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("desk"));
    let id = d.capture("much discussed", "k-hp-item");
    for n in 0..20 {
        d.ok(
            "apply",
            json!({"ops":[{"op":"comment","id":id,"body": format!("{n} {}", "word ".repeat(790))}],
                "idempotency_key": format!("k-hp-comment-{n:02}")}),
        );
    }
    let total = d.ok("history", json!({"id": id, "limit": 1}))["total"].clone();
    let total = total.as_u64().unwrap() as usize;
    for max_bytes in [1_000, 4_000, 24_000] {
        let g = d.ok(
            "get",
            json!({"ids":[id], "view":"history", "max_bytes": max_bytes}),
        );
        let size = g.to_string().len();
        assert!(size <= max_bytes, "{size} bytes for {max_bytes}");
        let item = &g["items"][0];
        let rows = item["history"].as_array().unwrap();
        assert_eq!(item["cut"]["history"]["total"], json!(total), "{item}");
        assert_eq!(item["cut"]["history"]["shown"], json!(rows.len()), "{item}");
        assert_eq!(
            item["history_omitted"].as_u64().unwrap_or(0) as usize,
            total - rows.len(),
            "{item}"
        );
        assert_eq!(item["history_more"]["tool"], "history", "{item}");
        if let Some(newest) = rows.first() {
            let body: &str = newest["body"].as_str().unwrap();
            assert!(body.starts_with("19 "), "newest first: {body}");
            assert!(
                newest["cut"]["body"]["total_chars"].as_u64().unwrap() > 3_900,
                "{newest}"
            );
        }
        assert!(max_bytes < 4_000 || !rows.is_empty(), "{item}");
        assert_eq!(g["partial_ids"], json!([Value::from(id.clone())]), "{g}");
    }
}

/// FT-1466: an item whose newest entry is over its share of the budget got no
/// rows, no cursor and no place in `omitted_ids`.
#[test]
fn history_of_ids_names_an_item_it_could_not_give_a_row_for() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("desk"));
    let big = d.capture("long one", "k-hp-big");
    let small = d.capture("short one", "k-hp-small");
    d.ok(
        "apply",
        json!({"ops":[{"op":"comment","id":big,"body": "word ".repeat(800)}],
            "idempotency_key": "k-hp-big-comment"}),
    );
    let h = d.ok("history", json!({"ids":[big, small], "max_bytes": 1_000}));
    assert_eq!(h["omitted_ids"], json!([big]), "{h}");
    assert_eq!(h["truncated"], true, "{h}");
    let items = h["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{h}");
    assert_eq!(items[0]["id"], json!(small), "{h}");
    assert!(!items[0]["entries"].as_array().unwrap().is_empty(), "{h}");
}

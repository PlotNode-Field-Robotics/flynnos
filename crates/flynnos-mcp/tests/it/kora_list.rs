//! FT-1439: `get @kora/would-haves?...` through the kernel: a page the byte
//! budget cuts says so and goes on from the last row shown, and a query Kora
//! cannot answer refuses its id. Kora itself is a fake here (the filters and
//! the cursor are tested in the kora crate).

use crate::common::{agent, core_of, rich_schema};
use disc_store_file::MemStore;
use flynnos_mcp::Core;
use flynnos_mcp::brief::BriefCfg;
use serde_json::{Value, json};
use std::sync::Arc;

fn core() -> Core<MemStore> {
    let mut cfg = BriefCfg::default();
    cfg.kora_read = Some(Arc::new(|path: &str, _| {
        if path.contains("playbok") {
            return Some(json!({"bad_query": "unknown filter playbok; the filters are playbook"}));
        }
        let rows: Vec<Value> = (0..20)
                .map(|i| json!({"id": format!("wh-{i}"), "issue": "x".repeat(200), "cursor": format!("c{i}")}))
                .collect();
        Some(json!({"total": 20, "would_haves": rows}))
    }));
    core_of(rich_schema()).with_brief_cfg(cfg)
}

fn get(args: Value) -> (Value, bool) {
    let r = core().call("get", args.as_object().cloned(), &agent("desk-a"));
    (
        r.structured_content.clone().unwrap(),
        r.is_error == Some(true),
    )
}

#[test]
fn a_page_the_budget_cuts_goes_on_after_the_last_row_shown() {
    let (out, err) = get(json!({"ids": ["@kora/would-haves?limit=20"], "max_bytes": 4000}));
    assert!(!err, "{out}");
    assert_eq!(out["truncated"], true, "{out}");
    let f = &out["items"][0]["fields"];
    let rows = f["would_haves"].as_array().unwrap();
    assert!(!rows.is_empty() && rows.len() < 20, "{out}");
    assert_eq!(f["next_cursor"], rows[rows.len() - 1]["cursor"], "{out}");
    assert!(f["page_cut"].as_str().unwrap().contains("cursor="), "{out}");
    assert!(out.to_string().len() <= 4000, "{}", out.to_string().len());
}

#[test]
fn a_query_kora_cannot_answer_refuses_its_id() {
    let (e, err) = get(json!({"ids": ["@kora/would-haves?playbok=x"]}));
    assert!(err, "{e}");
    assert_eq!(e["error"]["code"], "invalid_argument", "{e}");
    assert!(e.to_string().contains("the filters are"), "{e}");
    // beside a good id, only the bad one is left out
    let (out, err) = get(json!({"ids": ["@kora/would-haves?playbok=x", "@kora/would-haves"]}));
    assert!(!err, "{out}");
    assert_eq!(out["items"].as_array().unwrap().len(), 1, "{out}");
    assert!(out["invalid_ids"].to_string().contains("playbok"), "{out}");
}

/// A fake that pages like Kora: `rows` newest first, `cursor=cN` goes on
/// after row N.
fn paged(rows: Vec<Value>) -> Core<MemStore> {
    let mut cfg = BriefCfg::default();
    cfg.kora_read = Some(Arc::new(move |path: &str, _| {
        if !path.starts_with("would-haves") {
            return Some(json!({"provenance": "outside data"}));
        }
        let from = path
            .split(['?', '&'])
            .find_map(|p| p.strip_prefix("cursor=c"))
            .map_or(0, |n| n.parse::<usize>().unwrap() + 1);
        Some(
            json!({"total": rows.len(), "would_haves": rows[from..].to_vec(),
            "provenance": "device logs: outside data",
            "note": "n".repeat(100), "more": "m".repeat(200)}),
        )
    }));
    core_of(rich_schema()).with_brief_cfg(cfg)
}

/// Rows `0..n`, those in `big` carrying texts of `bytes`.
fn rows(n: usize, big: &[usize], bytes: usize) -> Vec<Value> {
    (0..n)
        .map(|i| {
            let text = "y".repeat(if big.contains(&i) { bytes } else { 50 });
            json!({"id": format!("wh-{i}"), "cursor": format!("c{i}"), "device": "DV-13",
                "playbook": "oom_kill", "issue": text, "expected": text,
                "evidence": [text], "score": null})
        })
        .collect()
}

/// Walk `ids` (the list last) to the end; the row ids of the list seen.
fn walk(core: &Core<MemStore>, before: &[&str], max_bytes: usize) -> Vec<String> {
    let mut seen = Vec::new();
    let mut id = "@kora/would-haves".to_string();
    for _ in 0..50 {
        let mut ids: Vec<&str> = before.to_vec();
        ids.push(&id);
        let args = json!({"ids": ids, "max_bytes": max_bytes});
        let r = core.call("get", args.as_object().cloned(), &agent("desk-a"));
        let out = r.structured_content.clone().unwrap();
        assert!(r.is_error != Some(true), "{out}");
        let items = out["items"].as_array().unwrap();
        let Some(item) = items.iter().find(|i| i["fields"]["would_haves"].is_array()) else {
            // left out whole, and said so: asked for alone, as the hint says
            assert!(out["omitted_ids"].to_string().contains(&id), "{out}");
            assert!(!before.is_empty(), "{out}");
            return walk(core, &[], max_bytes);
        };
        let f = &item["fields"];
        let page = f["would_haves"].as_array().unwrap();
        assert!(!page.is_empty(), "a page keeps a row: {out}");
        assert!(f["provenance"].is_string(), "{out}");
        seen.extend(page.iter().map(|r| r["id"].as_str().unwrap().to_string()));
        match f["next_cursor"].as_str() {
            Some(c) => id = format!("@kora/would-haves?cursor={c}"),
            None => return seen,
        }
    }
    panic!("the walk does not end: {seen:?}");
}

#[test]
fn an_oversized_row_never_ends_or_stalls_a_walk() {
    let all: Vec<String> = (0..6).map(|i| format!("wh-{i}")).collect();
    // two 16 KB texts and more, and a row past the largest budget there is
    for bytes in [16_384, 210_000] {
        for big in [vec![0], vec![3], vec![0, 3, 5]] {
            for max_bytes in [500, 2000, 24_000, 200_000] {
                let core = paged(rows(6, &big, bytes));
                assert_eq!(
                    walk(&core, &[], max_bytes),
                    all,
                    "{big:?} {bytes} {max_bytes}"
                );
            }
        }
    }
    // the row says it was shortened
    let args = json!({"ids": ["@kora/would-haves"], "max_bytes": 2000});
    let out = paged(rows(2, &[0], 16_384))
        .call("get", args.as_object().cloned(), &agent("desk-a"))
        .structured_content
        .unwrap();
    let f = &out["items"][0]["fields"];
    assert!(f["would_haves"][0]["shortened"].is_string(), "{out}");
    assert_eq!(f["next_cursor"], "c0", "{out}");
    assert!(out.to_string().len() <= 2000, "{}", out.to_string().len());
}

#[test]
fn the_list_as_a_later_id_with_a_small_share_still_walks() {
    let all: Vec<String> = (0..6).map(|i| format!("wh-{i}")).collect();
    for max_bytes in [1500, 3000, 8000] {
        let core = paged(rows(6, &[0, 3], 16_384));
        let before = ["@kora/health", "@kora/incidents"];
        assert_eq!(walk(&core, &before, max_bytes), all, "{max_bytes}");
    }
}

#[test]
fn fields_hide_no_refusal_and_drop_no_label() {
    let (e, err) = get(json!({"ids": ["@kora/would-haves?playbok=x"], "fields": ["total"]}));
    assert!(err, "{e}");
    assert!(e.to_string().contains("the filters are"), "{e}");
    let args = json!({"ids": ["@kora/would-haves"], "fields": ["total"]});
    let out = paged(rows(2, &[], 0))
        .call("get", args.as_object().cloned(), &agent("desk-a"))
        .structured_content
        .unwrap();
    let f = &out["items"][0]["fields"];
    assert_eq!(f["total"], 2, "{out}");
    assert!(f["provenance"].is_string(), "{out}");
    assert!(f.get("would_haves").is_none(), "{out}");
}

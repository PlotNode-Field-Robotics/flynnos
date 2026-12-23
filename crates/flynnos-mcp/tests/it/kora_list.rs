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

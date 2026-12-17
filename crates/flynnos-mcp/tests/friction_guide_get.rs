//! FT-988: the syntax guide the server instructions name opens through
//! get, for a client with tools only. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn the_syntax_guide_reads_through_get() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let g = a.ok(
        "get",
        json!({"ids":["@guide/syntax", "flynn://guide/syntax"]}),
    );
    let items = g["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{g}");
    for it in items {
        let t = it["fields"]["text"].as_str().unwrap_or_default();
        assert!(t.contains("for_each"), "{g}");
    }
    assert!(flynnos_mcp::wake::WAKE_CONTRACT.contains("get @guide/syntax"));
}

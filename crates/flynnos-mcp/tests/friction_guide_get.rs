//! FT-988: the syntax guide the server instructions name opens through
//! get, for a client with tools only. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn the_syntax_guide_reads_through_get() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    // Both names open the guide. Asked together they are one item (FT-1080:
    // a repeated id is answered once), so each name is read on its own.
    for id in ["@guide/syntax", "flynn://guide/syntax"] {
        let g = a.ok("get", json!({ "ids": [id] }));
        let items = g["items"].as_array().unwrap();
        assert_eq!(items.len(), 1, "{g}");
        let t = items[0]["fields"]["text"].as_str().unwrap_or_default();
        assert!(t.contains("for_each"), "{g}");
    }
    let both = a.ok(
        "get",
        json!({"ids":["@guide/syntax", "flynn://guide/syntax"]}),
    );
    assert_eq!(both["items"].as_array().unwrap().len(), 1, "{both}");
    assert!(flynnos_mcp::wake::WAKE_CONTRACT.contains("get @guide/syntax"));
}

//! FT-1077: every size refusal names the three limits (200 ops, 50
//! creates, 100 links), so a big import learns its batch size at once.
//! Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn size_refusals_name_all_three_limits() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let values: Vec<String> = (0..201).map(|n| format!("t{n}")).collect();
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"for_each","values":values,"template":{"op":"create","kind":"task","fields":{"title":"{value}","status":"todo"}}}]}),
    );
    assert!(err, "{sc}");
    let text = sc["error"].to_string();
    assert!(text.contains("at most 50 creates"), "{sc}");
    // 201 plain ops: the argument check says the same numbers
    let ops: Vec<_> = (0..201)
        .map(|n| json!({"op":"capture","subject":format!("idea {n}")}))
        .collect();
    let (sc, err) = a.call("plan", json!({"ops":ops}));
    assert!(err, "{sc}");
    let text = sc.to_string();
    assert!(
        text.contains("200") && text.contains("50") && text.contains("100"),
        "{sc}"
    );
}

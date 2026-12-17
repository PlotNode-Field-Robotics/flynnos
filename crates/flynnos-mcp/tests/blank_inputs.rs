//! Edge inputs that used to be taken silently (FT-1080): a comment with no
//! visible character, an idempotency key of spaces, and the same id asked
//! twice in one get. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn a_comment_with_nothing_to_see_is_refused() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-blank-0001",
    );
    for (n, body) in [
        "\u{200B} \u{200B}",
        "\u{FEFF}",
        "  \n\t ",
        "\u{2060}\u{00AD}",
        "\u{E0041}\u{E0042}",
        "\u{2800}",
    ]
    .into_iter()
    .enumerate()
    {
        let (sc, err) = a.call(
            "comment",
            json!({"id": id, "body": body, "idempotency_key": format!("k-blank-c-{}", n)}),
        );
        assert!(err, "{body:?}: {sc}");
        // nor beside a plan
        let (sc, err) = a.call(
            "apply",
            json!({"ops":[{"op":"comment","id":id,"body":body}],
                "idempotency_key": format!("k-blank-i-{}", n)}),
        );
        assert!(err, "{body:?} inline: {sc}");
        let (sc, err) = a.call(
            "comment",
            json!({"comments":[{"id": id, "body": body}],
                "idempotency_key": format!("k-blank-m-{}", n)}),
        );
        assert!(err, "{body:?} batch: {sc}");
    }
    // a word with a zero-width space beside it is a word
    a.ok(
        "comment",
        json!({"id": id, "body": "ok\u{200B}", "idempotency_key": "k-blank-0002"}),
    );
}

#[test]
fn a_key_of_spaces_or_hidden_characters_is_refused() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-blank-0011",
    );
    for key in [
        "        ",
        "\u{200B}\u{200B}\u{200B}\u{200B}\u{200B}\u{200B}\u{200B}\u{200B}",
    ] {
        let (sc, err) = a.call(
            "comment",
            json!({"id": id, "body": "a note", "idempotency_key": key}),
        );
        assert!(err, "{key:?}: {sc}");
        assert!(sc.to_string().contains("visible"), "{sc}");
    }
}

#[test]
fn the_same_id_asked_twice_comes_back_once() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-blank-0021",
    );
    let lower = id.to_lowercase();
    let spaced = format!(" {id} ");
    let r = a.ok("get", json!({"ids": [id, id, lower, spaced]}));
    assert_eq!(r["items"].as_array().unwrap().len(), 1, "{r}");
}

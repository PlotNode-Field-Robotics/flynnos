//! One card of a dashboard at a time (FT-801): paths, titles, and nothing
//! changed on a refusal. A synthetic dashboard only.

use flynnos_ha::lovelace::{Change, Target, apply, parse};
use serde_json::{Map, Value, json};

fn board() -> Value {
    json!({"title": "Synthetic home", "views": [
        {"title": "Home", "path": "home", "cards": [
            {"type": "entities", "title": "Lights", "entities": ["light.synthetic_porch"]},
            {"type": "vertical-stack", "cards": [
                {"type": "heading", "heading": "Media"},
                {"type": "media-control", "entity": "media_player.synthetic_tv"}]}]},
        {"title": "Rooms", "path": "rooms", "type": "sections", "sections": [
            {"type": "grid", "cards": [{"type": "tile", "entity": "sensor.synthetic_temp"}]}]}]})
}

fn args(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn card(title: &str) -> Value {
    json!({"type": "markdown", "title": title, "content": "synthetic"})
}

#[test]
fn a_card_is_added_where_asked() {
    let mut b = board();
    let ch = parse(&args(json!({"add": card("Notes"), "at": "views[home]"}))).unwrap();
    let d = apply(&mut b, &ch).unwrap();
    assert_eq!((d.what, d.path.as_str()), ("added", "views[0].cards[2]"));
    assert_eq!((d.count_before, d.count_after), (2, 3));
    assert_eq!(d.after.unwrap()["title"], "Notes");
    assert_eq!(b["views"][0]["cards"][2]["title"], "Notes");

    // before a card, and into a section of a sections view
    let d = apply(
        &mut b,
        &parse(&args(
            json!({"add": card("First"), "at": "views[0].cards[0]"}),
        ))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(d.path, "views[0].cards[0]");
    assert_eq!(b["views"][0]["cards"][1]["title"], "Lights");
    let d = apply(
        &mut b,
        &parse(&args(
            json!({"add": card("Temp"), "at": "views[1].sections[0]"}),
        ))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(d.path, "views[1].sections[0].cards[1]");
    // a sections view takes cards only in a section
    let before = b.clone();
    let e = apply(
        &mut b,
        &parse(&args(json!({"add": card("X"), "at": "views[rooms]"}))).unwrap(),
    )
    .unwrap_err();
    assert!(e.contains("sections[0]"), "{e}");
    assert_eq!(b, before, "nothing changed");
}

#[test]
fn a_card_is_replaced_or_removed_by_path_or_title() {
    let mut b = board();
    let d = apply(
        &mut b,
        &parse(&args(json!({"replace": card("Lamps"), "title": "Lights"}))).unwrap(),
    )
    .unwrap();
    assert_eq!((d.what, d.path.as_str()), ("replaced", "views[0].cards[0]"));
    assert_eq!(d.before.unwrap()["title"], "Lights");
    assert_eq!(b["views"][0]["cards"][0]["title"], "Lamps");
    // a heading inside a stack is found by its heading
    let d = apply(
        &mut b,
        &parse(&args(json!({"remove": true, "title": "Media"}))).unwrap(),
    )
    .unwrap();
    assert_eq!(
        (d.what, d.path.as_str()),
        ("removed", "views[0].cards[1].cards[0]")
    );
    assert_eq!((d.count_before, d.count_after), (2, 1));
    let d = apply(
        &mut b,
        &parse(&args(
            json!({"remove": true, "at": "views[1].sections[0].cards[0]"}),
        ))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(d.before.unwrap()["entity"], "sensor.synthetic_temp");
    // the whole old card comes back, to put it back with add
    assert_eq!(
        d.old.unwrap(),
        json!({"type": "tile", "entity": "sensor.synthetic_temp"})
    );
    assert_eq!(b["views"][1]["sections"][0]["cards"], json!([]));
}

#[test]
fn a_wrong_place_changes_nothing_and_says_why() {
    let mut b = board();
    let before = b.clone();
    for (a, says) in [
        (
            json!({"remove": true, "at": "views[0].cards[9]"}),
            "has 2 cards",
        ),
        (
            json!({"remove": true, "at": "views[5].cards[0]"}),
            "no views[5]",
        ),
        (
            json!({"remove": true, "at": "views[nowhere].cards[0]"}),
            "no view",
        ),
        (json!({"remove": true, "at": "views[0]"}), "is not a card"),
        (
            json!({"remove": true, "title": "Nothing"}),
            "no card has the title",
        ),
        (
            json!({"add": card("X"), "at": "views[0].cards[3]"}),
            "cards[0] to cards[2]",
        ),
        (json!({"add": card("X"), "at": "cards[0]"}), "not a place"),
        (
            json!({"add": card("X"), "at": "views[0].cards[x]"}),
            "not a place",
        ),
    ] {
        let e = parse(&args(a.clone()))
            .and_then(|c| apply(&mut b, &c))
            .unwrap_err();
        assert!(e.contains(says), "{a}: {e}");
        assert_eq!(b, before, "{a}: nothing changed");
    }
    // two cards of one title: the paths of both, and no guess
    let mut two = board();
    two["views"][0]["cards"][1]["cards"][1]["title"] = json!("Lights");
    let e = apply(
        &mut two,
        &parse(&args(json!({"remove": true, "title": "Lights"}))).unwrap(),
    )
    .unwrap_err();
    assert!(
        e.contains("views[0].cards[0], views[0].cards[1].cards[1]"),
        "{e}"
    );
    // a strategy dashboard is not edited a card at a time
    let mut s = json!({"strategy": {"type": "original-states"}});
    assert!(
        apply(
            &mut s,
            &Change::Remove {
                target: Target::Path("views[0].cards[0]".into())
            }
        )
        .is_err()
    );
}

#[test]
fn the_args_say_one_change() {
    for (a, says) in [
        (json!({}), "one of add"),
        (
            json!({"add": card("X"), "remove": true, "at": "views[0]"}),
            "one of add",
        ),
        (
            json!({"add": {"title": "no type"}, "at": "views[0]"}),
            "with a type",
        ),
        (json!({"add": card("X")}), "add needs at"),
        (json!({"remove": true}), "at (a path"),
        (
            json!({"remove": true, "at": "views[0].cards[0]", "title": "Lights"}),
            "one of them",
        ),
    ] {
        let e = parse(&args(a.clone())).unwrap_err();
        assert!(e.contains(says), "{a}: {e}");
    }
}

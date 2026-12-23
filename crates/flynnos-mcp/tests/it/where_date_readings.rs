//! FT-1586: a plan's `where` compares a date field as stored text and find
//! compares instants. A change on which the two disagree is refused. Also
//! FT-1776, a blank value. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

use crate::common::{RecordingDoor, agent};

/// 2026-12-05.
const T0: i64 = 1_796_472_000_000;

fn core() -> Core<MemStore> {
    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).unwrap(),
        TronConfig::default(),
        Arc::new(ManualClock::new(T0)),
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

/// Three tasks: a plain date; a time whose text is on the 25th but whose
/// instant is on the 24th at home; a time on the 12th.
fn three(d: &RecordingDoor<'_>) -> [String; 3] {
    [
        ("plain", "2026-12-10", "k-dr-plain"),
        ("ahead", "2026-12-25T01:00:00+14:00", "k-dr-ahead"),
        ("morning", "2026-12-12T09:00:00-07:00", "k-dr-morning"),
    ]
    .map(|(subject, due, key)| d.make_item("task", json!({"subject": subject, "due": due}), key))
}

fn tag(filter: Value) -> Value {
    json!({"ops":[{"op":"tag","where":{"filter": filter},"tags":["x-dr"]}]})
}

fn refused(d: &RecordingDoor<'_>, args: Value, at: &str) -> String {
    let (sc, err) = d.call("plan", args.clone());
    assert!(err, "{args} was planned: {sc}");
    let text = sc.to_string();
    assert!(text.contains(at), "{sc}");
    text
}

#[test]
fn a_where_is_refused_when_its_date_readings_pick_different_items() {
    let core = core();
    let d = RecordingDoor::new(&core, agent("a"));
    let [plain, ahead, morning] = three(&d);
    let at = "/ops/0/where/filter/due";

    // only find picks the one that is ahead
    let e = refused(&d, tag(json!({"due":{"lt":"2026-12-25"}})), at);
    assert!(e.contains(&format!("it also picks {ahead}")), "{e}");
    assert!(e.contains("targets"), "{e}");
    // only the text reading picks it
    let e = refused(&d, tag(json!({"due":{"gte":"2026-12-25"}})), at);
    assert!(e.contains(&ahead), "{e}");
    // a whole day is a time on that day to find, not to the text
    let e = refused(&d, tag(json!({"due":"2026-12-12"})), at);
    assert!(e.contains(&morning), "{e}");
    // closing by ids is read the same way
    refused(
        &d,
        json!({"ops":[{"op":"close","where":{"ids":[plain, ahead],
            "filter":{"due":{"lt":"2026-12-25"}}}}]}),
        at,
    );
    // nothing was written
    let r = d.ok("find", json!({"queries":[{"filter":{"tags":"x-dr"}}]}));
    assert_eq!(r["results"][0]["counts"]["total"], 0, "{r}");
}

#[test]
fn a_template_where_is_refused_when_its_date_readings_differ() {
    let core = core();
    let d = RecordingDoor::new(&core, agent("a"));
    three(&d);
    for (key, bound) in [("due", "2026-12-25"), ("created", "2100-01-01")] {
        let mut filter = serde_json::Map::new();
        filter.insert(key.into(), json!({"lt": "{value}"}));
        refused(
            &d,
            json!({"ops":[{"op":"for_each","values":[bound],
                "template":{"op":"tag","where":{"filter": filter},"tags":["x-dr"]}}]}),
            &format!("/ops/0/template/where/filter/{key}"),
        );
    }
}

#[test]
fn a_where_whose_date_readings_agree_still_selects() {
    let core = core();
    let d = RecordingDoor::new(&core, agent("a"));
    three(&d);
    for (filter, n) in [
        (json!({"due":{"lt":"2026-12-15"}}), 2),
        (json!({"due":{"exists":true}}), 3),
        (json!({"due":"2026-12-10"}), 1),
        // the item they differ on is left out by another key
        (json!({"due":{"lt":"2026-12-25"},"subject":"plain"}), 1),
        // created and updated are read as instants by both
        (json!({"created":{"lt":"2100-01-01"}}), 3),
    ] {
        let p = d.ok("plan", tag(filter.clone()));
        assert_eq!(p["counts"]["tag"], n, "{filter}: {p}");
    }
    // a read is not refused
    let r = d.ok(
        "find",
        json!({"queries":[{"filter":{"due":{"lt":"2026-12-25"}}}]}),
    );
    assert_eq!(r["results"][0]["counts"]["total"], 3, "{r}");
}

#[test]
fn a_blank_value_is_refused_by_where() {
    let core = core();
    let d = RecordingDoor::new(&core, agent("a"));
    d.make_item("task", json!({"subject": "two words"}), "k-dr-blank");
    for op in ["contains", "gt", "gte", "ne"] {
        for blank in [" ", " \t "] {
            let mut cond = serde_json::Map::new();
            cond.insert(op.into(), json!(blank));
            refused(
                &d,
                tag(json!({"subject": cond})),
                &format!("/ops/0/where/filter/subject/{op}"),
            );
        }
    }
    // a value with a blank in it is a value
    let p = d.ok("plan", tag(json!({"subject":{"contains":"o w"}})));
    assert_eq!(p["counts"]["tag"], 1, "{p}");
}

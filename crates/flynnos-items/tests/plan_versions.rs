//! Regression tests for the planner and the store: the version a write
//! returns is the one a read shows, also with a link between a status patch
//! and its close (FT-1591); a pair linked, unlinked and linked again ends
//! linked, the version hint after a close is right, and ids in link filters
//! read as typed (FT-1594). Every value is made up.

use disc_store_file::MemStore;
use flynnos_items::model::Meta;
use flynnos_items::rec::{WriteRec, after_delta};
use flynnos_items::store::{Committed, CounterRng};
use flynnos_items::{
    Actor, ItemStore, ItemWriter, ManualClock, Registry, Schema, Stamp, TestSchema,
};
use serde_json::{Value, json};
use std::sync::Arc;

fn schema() -> Arc<Registry> {
    let mut r = Registry::new();
    r.add(Arc::new(TestSchema::default())).unwrap();
    Arc::new(r)
}

fn open() -> ItemWriter<MemStore> {
    let s = ItemStore::open_for_tests(
        MemStore::new(),
        schema(),
        Arc::new(ManualClock::new(1_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
    .1;
    for t in ["alpha", "bravo", "charlie"] {
        run(
            &s,
            json!([{"op":"create","kind":"task","fields":{"title": t}}]),
        );
    }
    s
}

fn actor() -> Actor {
    Actor {
        agent: "a".into(),
        session: "a-s1".into(),
    }
}

fn run(s: &ItemWriter<MemStore>, ops: Value) -> Committed {
    let p = s
        .plan(&actor(), None, &ops)
        .unwrap_or_else(|e| panic!("{ops} refused: {:?}", e.problems));
    s.commit(&actor(), &Stamp::AI_GUESS, None, &p, json!({}))
        .expect("commit")
}

fn id(n: &str) -> u64 {
    flynnos_items::plan::parse_id(&*schema(), n).unwrap()
}

fn version(s: &ItemWriter<MemStore>, n: &str) -> u32 {
    s.read(|v, _| v.items[&id(n)].version)
}

fn links(s: &ItemWriter<MemStore>, n: &str) -> Vec<(String, u64)> {
    s.read(|v, _| {
        v.items[&id(n)]
            .links
            .iter()
            .map(|l| (l.ty.clone(), l.to))
            .collect()
    })
}

fn done() -> Value {
    json!({"op":"update","id":"FT-1","expected_version":"v:1","set":{"status":"done"}})
}

#[test]
fn the_version_returned_is_the_version_read() {
    // the middle op, and the version the plan leaves FT-1 at
    let cases = [
        (None, 2),
        // FT-1's own link record parts the patch from the close
        (
            Some(json!({"op":"link","from":"FT-1","type":"blocks","to":"FT-2"})),
            3,
        ),
        // a link record of another item does not
        (
            Some(json!({"op":"link","from":"FT-2","type":"blocks","to":"FT-1"})),
            2,
        ),
    ];
    for (mid, want) in cases {
        let s = open();
        let mut ops = vec![done()];
        ops.extend(mid.clone());
        ops.push(json!({"op":"close","id":"FT-1"}));
        let c = run(&s, Value::Array(ops));
        assert_eq!(c.touched[&id("FT-1")], want, "{mid:?}");
        assert_eq!(version(&s, "FT-1"), want, "{mid:?}");
        // the returned version guards the next write
        run(
            &s,
            json!([{"op":"reopen","id":"FT-1","expected_version": format!("v:{want}")}]),
        );
    }
}

#[test]
fn the_overlay_after_a_link_counts_the_close_as_the_store_does() {
    let s = open();
    let table = schema().link_table();
    let recs = [
        WriteRec::Patch {
            id: id("FT-1"),
            set: json!({"status":"done"}).as_object().cloned().unwrap(),
            unset: vec![],
        },
        WriteRec::Link {
            lk: None,
            from: id("FT-1"),
            ty: "blocks".into(),
            to: id("FT-2"),
            extra: Default::default(),
        },
        WriteRec::Close {
            id: id("FT-1"),
            resolution: None,
        },
    ];
    let meta = Meta {
        rc: 99,
        t: 1_000_000,
        agent: "a".into(),
        session: "a-s1".into(),
        wv: 1,
    };
    let d = s.read(|v, _| after_delta(v, &table, &recs, &meta).unwrap());
    assert_eq!(d.items[&id("FT-1")].version, 3);
}

#[test]
fn the_version_hint_after_a_close_is_the_stored_one() {
    let s = open();
    // one close is one version, so the reopen may name v:2
    let c = run(
        &s,
        json!([
            {"op":"close","id":"FT-1","expected_version":"v:1"},
            {"op":"reopen","id":"FT-1","expected_version":"v:2"},
        ]),
    );
    assert_eq!(c.touched[&id("FT-1")], version(&s, "FT-1"));
    // with a link of FT-2 between patch and close, the close is its own
    let c = run(
        &s,
        json!([
            {"op":"update","id":"FT-2","expected_version":"v:1","set":{"status":"done"}},
            {"op":"link","from":"FT-2","type":"blocks","to":"FT-3"},
            {"op":"close","id":"FT-2","expected_version":"v:2"},
            {"op":"reopen","id":"FT-2","expected_version":"v:3"},
        ]),
    );
    assert_eq!(c.touched[&id("FT-2")], version(&s, "FT-2"));
}

#[test]
fn linking_again_after_an_unlink_ends_linked() {
    let link = json!({"op":"link","from":"FT-1","type":"blocks","to":"FT-2"});
    let unlink = json!({"op":"unlink","id":"FT-1","type":"blocks","to":"FT-2"});
    let cases: [(bool, Vec<&Value>, bool); 5] = [
        (false, vec![&link, &unlink, &link], true),
        (false, vec![&link, &unlink, &link, &unlink], false),
        (true, vec![&unlink, &link], true),
        (true, vec![&unlink, &link, &unlink], false),
        (true, vec![&unlink, &link, &unlink, &link], true),
    ];
    for (before, ops, after) in cases {
        let s = open();
        if before {
            run(&s, json!([link]));
        }
        let p = s.plan(&actor(), None, &json!(ops)).unwrap();
        assert!(p.warnings.is_empty(), "{ops:?}: {:?}", p.warnings);
        s.commit(&actor(), &Stamp::AI_GUESS, None, &p, json!({}))
            .expect("commit");
        let want = if after {
            vec![("blocks".to_owned(), id("FT-2"))]
        } else {
            vec![]
        };
        assert_eq!(links(&s, "FT-1"), want, "{before} {ops:?}");
    }
}

#[test]
fn an_unlink_stands_when_the_same_plan_linked_it_again_first() {
    // FT-1 blocks FT-2 is stored; unlinked, linked, unlinked: the reverse
    // link makes no loop
    let s = open();
    run(
        &s,
        json!([{"op":"link","from":"FT-1","type":"blocks","to":"FT-2"}]),
    );
    run(
        &s,
        json!([
            {"op":"unlink","id":"FT-1","type":"blocks","to":"FT-2"},
            {"op":"link","from":"FT-1","type":"blocks","to":"FT-2"},
            {"op":"unlink","id":"FT-1","type":"blocks","to":"FT-2"},
            {"op":"link","from":"FT-2","type":"blocks","to":"FT-1"},
        ]),
    );
    assert!(links(&s, "FT-1").is_empty());
    assert_eq!(links(&s, "FT-2").len(), 1);
}

#[test]
fn ids_in_link_filters_read_as_typed() {
    for (given, want) in [
        (json!({"link":" ft-5 "}), json!({"link":"FT-5"})),
        (json!({"linked_from":"T-5"}), json!({"linked_from":"FT-5"})),
        (
            json!({"link":{"type":"blocks","to":"ft-5"}}),
            json!({"link":{"type":"blocks","to":"FT-5"}}),
        ),
        (
            json!({"link":"gh:owner/repo#5"}),
            json!({"link":"gh:owner/repo#5"}),
        ),
    ] {
        let mut f = given.as_object().cloned().unwrap();
        flynnos_items::query::normalize_filter(&*schema(), &mut f);
        assert_eq!(Value::Object(f), want, "{given}");
    }
}

#[test]
fn each_create_of_a_batch_is_compared_with_the_open_items() {
    let s = open();
    run(
        &s,
        json!([{"op":"create","kind":"task","fields":{"title":"alpha"}}]),
    );
    let p = s
        .plan(
            &actor(),
            None,
            &json!([
                {"op":"create","kind":"task","fields":{"title":"Alpha"}},
                {"op":"create","kind":"task","fields":{"title":"bravo"}},
            ]),
        )
        .unwrap();
    let said: Vec<&str> = p
        .warnings
        .iter()
        .filter(|w| w.code == "likely_duplicate")
        .map(|w| w.message.as_str())
        .collect();
    // of two equal matches the lower id is named
    assert_eq!(
        said,
        [
            "looks like FT-1 (similarity 1.00); check before creating",
            "looks like FT-2 (similarity 1.00); check before creating",
        ]
    );
}

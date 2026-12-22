//! WP-2 acceptance: the typed link graph. A link is its own record `LK-n`;
//! the backlink side is derived; loops are refused across a whole batch;
//! cardinality and namespaces are enforced; old item links migrate.

use disc::{Ctx, Draft, LABEL_AI_GUESS};
use disc_sha256::Sha256Digest;
use disc_store_file::{FileStore, MemStore, Recovery, SyncPolicy};
use flynnos_items::model::View;
use flynnos_items::schema::{FieldSpec, FieldType, KindSpec, LinkType};
use flynnos_items::store::CounterRng;
use flynnos_items::{
    Actor, ItemStore, ItemWriter, ManualClock, Refused, Registry, Schema, Stamp, TestSchema,
};
use serde_json::{Value, json};
use std::sync::Arc;

fn actor(n: &str) -> Actor {
    Actor {
        agent: n.into(),
        session: format!("{n}-s1"),
    }
}

/// One plugin: some kinds under one prefix each, a required `title`.
struct Mini {
    name: &'static str,
    kinds: Vec<KindSpec>,
}

impl Mini {
    fn plugin(name: &'static str, kinds: &[(&str, &str)]) -> Arc<dyn Schema> {
        Arc::new(Mini {
            name,
            kinds: kinds
                .iter()
                .map(|(k, p)| KindSpec {
                    name: (*k).into(),
                    prefix: (*p).into(),
                    parent_kinds: vec![],
                    fields: vec![FieldSpec::new(
                        "title",
                        FieldType::Text { max: 100 },
                        true,
                        "",
                    )],
                })
                .collect(),
        })
    }
}

impl Schema for Mini {
    fn name(&self) -> &str {
        self.name
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.kinds
    }
    fn link_types(&self) -> &[LinkType] {
        &[]
    }
    fn summary_fields(&self) -> &[&str] {
        &["title"]
    }
}

fn registry() -> Arc<Registry> {
    let mut r = Registry::new();
    r.add(Mini::plugin("tickets", &[("ticket", "FT"), ("bug", "FT")]))
        .unwrap();
    r.add(Mini::plugin("assets", &[("asset", "AS")])).unwrap();
    r.add(Mini::plugin("projects", &[("project", "PJ")]))
        .unwrap();
    Arc::new(r)
}

fn mem() -> ItemWriter<MemStore> {
    ItemStore::open_for_tests(
        MemStore::new(),
        registry(),
        Arc::new(ManualClock::new(1_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
    .1
}

fn run<S: disc::Store>(s: &ItemWriter<S>, ops: Value) -> flynnos_items::store::Committed
where
    S::Error: std::fmt::Debug,
{
    let a = actor("a");
    let p = s
        .plan(&a, None, &ops)
        .unwrap_or_else(|e| panic!("plan refused: {:?}", e.problems));
    s.commit(&a, &Stamp::AI_GUESS, None, &p, json!({}))
        .expect("commit")
}

fn refused<S: disc::Store>(s: &ItemWriter<S>, ops: Value) -> Refused
where
    S::Error: std::fmt::Debug,
{
    s.plan(&actor("a"), None, &ops)
        .expect_err("the plan should be refused")
}

fn id(s: &str) -> u64 {
    flynnos_items::plan::parse_id(&*registry(), s).unwrap()
}

fn version<S: disc::Store>(s: &ItemWriter<S>, i: &str) -> u32
where
    S::Error: std::fmt::Debug,
{
    s.read(|v, _| v.items[&id(i)].version)
}

/// FT-1..FT-4 tickets, AS-1 asset, PJ-1 and PJ-2 projects.
fn world<S: disc::Store>(s: &ItemWriter<S>)
where
    S::Error: std::fmt::Debug,
{
    run(
        s,
        json!([
            {"op":"create","kind":"ticket","fields":{"title":"one"}},
            {"op":"create","kind":"ticket","fields":{"title":"two"}},
            {"op":"create","kind":"bug","fields":{"title":"three"}},
            {"op":"create","kind":"ticket","fields":{"title":"four"}},
            {"op":"create","kind":"asset","fields":{"title":"generator"}},
            {"op":"create","kind":"project","fields":{"title":"p one"}},
            {"op":"create","kind":"project","fields":{"title":"p two"}},
        ]),
    );
}

fn at_and_code(r: &Refused) -> Vec<(String, &'static str)> {
    r.problems
        .iter()
        .map(|p| (p.path.clone(), p.code))
        .collect()
}

#[test]
fn a_blocks_loop_made_across_two_ops_is_refused_cycle_at_both_locations() {
    let s = mem();
    world(&s);
    let r = refused(
        &s,
        json!([
            {"op":"link","from":"FT-1","type":"blocks","to":"FT-2"},
            {"op":"link","from":"FT-2","type":"blocks","to":"FT-1"},
        ]),
    );
    assert_eq!(
        at_and_code(&r),
        [("/ops/0".into(), "cycle"), ("/ops/1".into(), "cycle")]
    );
    // nothing was written
    s.read(|v, _| assert!(v.links.is_empty()));
    // a loop through an existing edge and two new ones: all three adds are on it
    run(
        &s,
        json!([{"op":"link","from":"FT-2","type":"blocks","to":"FT-3"}]),
    );
    let r = refused(
        &s,
        json!([
            {"op":"link","from":"FT-3","type":"blocks","to":"FT-4"},
            {"op":"link","from":"FT-4","type":"blocks","to":"FT-1"},
            {"op":"link","from":"FT-1","type":"blocks","to":"FT-2"},
        ]),
    );
    assert_eq!(
        at_and_code(&r),
        [
            ("/ops/0".into(), "cycle"),
            ("/ops/1".into(), "cycle"),
            ("/ops/2".into(), "cycle")
        ]
    );
    // dropping the one link that closes the loop, in the same plan, is fine
    run(
        &s,
        json!([
            {"op":"link","from":"FT-3","type":"blocks","to":"FT-4"},
            {"op":"link","from":"FT-4","type":"blocks","to":"FT-1"},
            {"op":"unlink","link":"LK-1"},
            {"op":"link","from":"FT-1","type":"blocks","to":"FT-2"},
        ]),
    );
    // relates is not acyclic
    run(
        &s,
        json!([
            {"op":"link","from":"FT-1","type":"relates","to":"FT-2"},
            {"op":"link","from":"FT-2","type":"relates","to":"FT-1"},
        ]),
    );
}

#[test]
fn a_loop_through_a_create_and_a_stale_plan_are_refused_too() {
    let s = mem();
    world(&s);
    // a new item that blocks FT-1 and is blocked by it
    let r = refused(
        &s,
        json!([
            {"op":"create","kind":"ticket","as":"$n","fields":{"title":"n"},"links":[{"type":"blocks","to":"FT-1"}]},
            {"op":"link","from":"FT-1","type":"blocks","to":"$n"},
        ]),
    );
    assert!(r.problems.iter().all(|p| p.code == "cycle"), "{r:?}");
    // two writers: A plans FT-1 blocks FT-2; B commits FT-2 blocks FT-1 first
    let a = actor("a");
    let plan_a = s
        .plan(
            &a,
            None,
            &json!([{"op":"link","from":"FT-1","type":"blocks","to":"FT-2"}]),
        )
        .unwrap();
    run(
        &s,
        json!([{"op":"link","from":"FT-2","type":"blocks","to":"FT-1"}]),
    );
    let f = s
        .commit(&a, &Stamp::AI_GUESS, None, &plan_a, Value::Null)
        .unwrap_err();
    assert!(f.problems.iter().any(|p| p.code == "cycle"), "{f:?}");
    s.read(|v, _| assert_eq!(v.links.live().count(), 1));
}

#[test]
fn a_backlink_appears_with_no_second_write_and_survives_rebuild_from_empty() {
    let dir = std::env::temp_dir().join(format!("flynnos-wp2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ledger.disc");
    let _ = std::fs::remove_file(&path);
    let open = || {
        let fs = FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap();
        ItemStore::open_for_tests(
            fs,
            registry(),
            Arc::new(ManualClock::new(5)),
            Arc::new(CounterRng::default()),
        )
        .unwrap()
        .1
    };
    let s = open();
    world(&s);
    let (v1, v2) = (version(&s, "FT-1"), version(&s, "FT-2"));
    let c = run(
        &s,
        json!([{"op":"link","from":"FT-1","type":"blocks","to":"FT-2","note":"needs the API first"}]),
    );
    // one link record, the journal record and the seal: the backlink is not a write
    assert_eq!(c.count, 3);
    assert_eq!(c.links.len(), 1);
    assert!(c.touched.is_empty(), "a link changes no item's version");
    assert_eq!((version(&s, "FT-1"), version(&s, "FT-2")), (v1, v2));
    s.read(|v, _| {
        let back = v.backlinks(id("FT-2"));
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].display(), "LK-1");
        assert_eq!(back[0].from.to_string(), "FT-1");
        assert_eq!(back[0].note.as_deref(), Some("needs the API first"));
        assert_eq!(back[0].by, "a");
        assert_eq!(v.open_blockers(id("FT-2")), [id("FT-1")]);
        // the source side reads the same record
        assert_eq!(v.links_out(id("FT-1"))[0].no, 1);
    });
    let before: View = s.read(|v, _| v.clone());
    drop(s);
    // rebuild from empty: the same read model, backlinks and all
    let s = open();
    let after: View = s.read(|v, _| v.clone());
    assert_eq!(before, after);
    assert_eq!(after.backlinks(id("FT-2")).len(), 1);
    // numbers keep going after a replay
    let c = run(
        &s,
        json!([{"op":"link","from":"FT-3","type":"relates","to":"FT-2"}]),
    );
    assert_eq!(flynnos_items::ids::display(c.links[0]), "LK-2");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn voiding_an_item_lists_its_links_as_dangling_until_unlinked() {
    let s = mem();
    world(&s);
    run(
        &s,
        json!([
            {"op":"link","from":"FT-1","type":"relates","to":"FT-2"},
            {"op":"link","from":"FT-3","type":"blocks","to":"FT-1"},
            {"op":"link","from":"FT-3","type":"relates","to":"FT-4"},
        ]),
    );
    s.read(|v, _| assert!(v.dangling().is_empty()));
    let a = actor("a");
    let p = s
        .plan(
            &a,
            None,
            &json!([{"op":"void","id":"FT-1","expected_version":"v:1"}]),
        )
        .unwrap();
    // the plan says what will dangle
    let row = p.preview.iter().find(|r| r["op"] == "void").unwrap();
    assert_eq!(row["dangling"].as_array().unwrap().len(), 2);
    s.commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap();
    s.read(|v, _| {
        let d = v.dangling();
        assert_eq!(d.iter().map(|d| d.no).collect::<Vec<_>>(), [1, 2]);
        assert!(d.iter().all(|d| d.end.to_string() == "FT-1"));
        // nothing was erased
        assert_eq!(v.links.live().count(), 3);
    });
    // unlinking one by its record clears it, voided end or not
    run(&s, json!([{"op":"unlink","link":"LK-1"}]));
    s.read(|v, _| {
        assert_eq!(v.dangling().iter().map(|d| d.no).collect::<Vec<_>>(), [2]);
        assert_eq!(v.links.records().count(), 3, "the record stays");
        assert!(!v.links.get(1).unwrap().live());
    });
}

#[test]
fn link_type_parent_is_refused_with_the_move_fix() {
    let s = mem();
    world(&s);
    let r = refused(
        &s,
        json!([{"op":"link","from":"FT-1","type":"parent","to":"FT-2"}]),
    );
    assert_eq!(r.problems.len(), 1);
    assert_eq!(r.problems[0].path, "/ops/0/type");
    assert!(
        r.problems[0]
            .fix
            .as_deref()
            .unwrap()
            .contains("\"op\":\"move\""),
        "{:?}",
        r.problems[0].fix
    );
    // the same through create.links
    let r = refused(
        &s,
        json!([{"op":"create","kind":"ticket","fields":{"title":"x"},"links":[{"type":"parent","to":"FT-1"}]}]),
    );
    assert_eq!(r.problems[0].path, "/ops/0/links/0/type");
}

#[test]
fn a_namespace_nobody_registered_is_not_supported_and_outside_ends_are_unverified() {
    let s = mem();
    world(&s);
    let r = refused(
        &s,
        json!([{"op":"link","from":"FT-1","type":"relates","to":"LI-3"}]),
    );
    assert_eq!(at_and_code(&r), [("/ops/0/to".into(), "not_supported")]);
    let r = refused(
        &s,
        json!([{"op":"link","from":"FT-1","type":"attachment","to":format!("blob:sha256:{}","0".repeat(64))}]),
    );
    assert_eq!(at_and_code(&r), [("/ops/0/to".into(), "not_supported")]);
    // url: and gh: need no plugin; they are stored as given and marked unverified
    let c = run(
        &s,
        json!([
            {"op":"link","from":"FT-1","type":"references","to":"url:https://example.com/spec","anchor":{"page":212}},
            {"op":"link","from":"FT-1","type":"references","to":"gh:owner/repo#12","note":"the issue"},
        ]),
    );
    assert_eq!(c.links.len(), 2);
    s.read(|v, _| {
        let out = v.links_out(id("FT-1"));
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|r| r.unverified));
        assert_eq!(out[0].anchor, Some(json!({"page":212})));
        assert_eq!(out[1].to.to_string(), "gh:owner/repo#12");
        // an outside end is not an item: no item backlink
        assert!(v.inbound.is_empty());
    });
    // ends are checked: in_project goes to a project, not a ticket; an anchor
    // belongs on references
    let r = refused(
        &s,
        json!([
            {"op":"link","from":"FT-1","type":"in_project","to":"FT-2"},
            {"op":"link","from":"FT-1","type":"relates","to":"FT-2","anchor":{"page":1}},
            {"op":"link","from":"FT-1","type":"frobs","to":"FT-2"},
            {"op":"link","from":"FT-1","type":"instance_of","to":"FT-2"},
        ]),
    );
    assert_eq!(
        at_and_code(&r),
        [
            ("/ops/0/to".into(), "invalid_argument"),
            ("/ops/1/anchor".into(), "invalid_argument"),
            ("/ops/2/type".into(), "invalid_argument"),
            ("/ops/3/type".into(), "not_permitted"),
        ]
    );
}

#[test]
fn cardinality_is_judged_on_the_net_effect_of_the_batch() {
    let s = mem();
    world(&s);
    run(
        &s,
        json!([{"op":"link","from":"FT-1","type":"in_project","to":"PJ-1"}]),
    );
    // a second project for the same ticket is refused, at the op that goes over
    let r = refused(
        &s,
        json!([{"op":"link","from":"FT-1","type":"in_project","to":"PJ-2"}]),
    );
    assert_eq!(at_and_code(&r), [("/ops/0".into(), "illegal_state")]);
    // moving it in one plan (unlink then link) is fine
    run(
        &s,
        json!([
            {"op":"unlink","link":"LK-1"},
            {"op":"link","from":"FT-1","type":"in_project","to":"PJ-2"},
        ]),
    );
    // two in one plan: the second is over
    let r = refused(
        &s,
        json!([
            {"op":"link","from":"FT-2","type":"in_project","to":"PJ-1"},
            {"op":"link","from":"FT-2","type":"in_project","to":"PJ-2"},
        ]),
    );
    assert_eq!(at_and_code(&r), [("/ops/1".into(), "illegal_state")]);
    // a create with two project links
    let r = refused(
        &s,
        json!([{"op":"create","kind":"ticket","fields":{"title":"x"},"links":[{"type":"in_project","to":"PJ-1"},{"type":"in_project","to":"PJ-2"}]}]),
    );
    assert_eq!(
        at_and_code(&r),
        [("/ops/0/links/1".into(), "illegal_state")]
    );
}

#[test]
fn relates_is_stored_once_from_lower_to_higher_and_numbers_are_never_reused() {
    let s = mem();
    world(&s);
    run(
        &s,
        json!([{"op":"link","from":"FT-3","type":"relates","to":"FT-2"}]),
    );
    s.read(|v, _| {
        let r = v.links.get(1).unwrap();
        assert_eq!(
            (r.from.to_string(), r.to.to_string()),
            ("FT-2".into(), "FT-3".into())
        );
    });
    // the same link again, from either end, is a no-change
    for (f, t) in [("FT-2", "FT-3"), ("FT-3", "FT-2")] {
        let p = s
            .plan(
                &actor("a"),
                None,
                &json!([{"op":"link","from":f,"type":"relates","to":t}]),
            )
            .unwrap();
        assert!(p.effects.is_empty());
        assert!(p.warnings.iter().any(|w| w.code == "no_change"));
    }
    // the old unlink form (source, version, type, far item) still works and
    // finds the record whichever way round it was stored
    let v3 = version(&s, "FT-3");
    run(
        &s,
        json!([{"op":"unlink","id":"FT-3","expected_version":format!("v:{v3}"),"type":"relates","to":"FT-2"}]),
    );
    s.read(|v, _| assert_eq!(v.links.live().count(), 0));
    // a number is never reused
    let c = run(
        &s,
        json!([{"op":"link","from":"FT-3","type":"relates","to":"FT-2"}]),
    );
    assert_eq!(flynnos_items::ids::display(c.links[0]), "LK-2");
    // unlinking a record that is gone is a conflict; one that never was is
    // not found
    let r = refused(&s, json!([{"op":"unlink","link":"LK-1"}]));
    assert_eq!(at_and_code(&r), [("/ops/0/link".into(), "conflict")]);
    let r = refused(&s, json!([{"op":"unlink","link":"LK-99"}]));
    assert_eq!(at_and_code(&r), [("/ops/0/link".into(), "not_found")]);
}

#[test]
fn create_links_become_records_and_history_keeps_them() {
    let s = mem();
    world(&s);
    let c = run(
        &s,
        json!([
            {"op":"create","kind":"ticket","as":"$n","fields":{"title":"n"},"links":[{"type":"in_project","to":"PJ-1"},{"type":"sparked","to":"FT-1"}]},
            {"op":"link","from":"$n","type":"blocks","to":"FT-4"},
        ]),
    );
    assert_eq!(c.links.len(), 3);
    let n = id("FT-5");
    s.read(|v, _| {
        let out: Vec<String> = v
            .links_out(n)
            .iter()
            .map(|r| format!("{} {}", r.ty, r.to))
            .collect();
        assert_eq!(out.len(), 3);
        assert!(out.contains(&"in_project PJ-1".to_owned()));
        assert_eq!(v.backlinks(id("PJ-1")).len(), 1);
        // the item's own history shows the links, at the version it was at
        let h = &v.items[&n].history;
        assert_eq!(h.len(), 4);
        assert!(
            h[1..]
                .iter()
                .all(|e| e.ev.name() == "link" && e.version == 1)
        );
        assert_eq!(v.items[&n].version, 1);
    });
}

#[test]
fn old_item_links_migrate_through_the_trail_upcaster() {
    // A ledger as the store wrote it before links had their own stream:
    // an inline link on a created record, link events on the source item's
    // stream naming the far end by number, and an unlink.
    let mut store = MemStore::new();
    let mut state = disc::load(&store, &Sha256Digest).unwrap();
    let meta = json!({"rc":1,"t":7,"agent":"old","session":"s"});
    let mk = |kind: u16, sv: u16, stream: u64, sver: u32, mut body: Value| {
        body["m"] = meta.clone();
        Draft {
            kind,
            sv,
            stream,
            sver,
            label: LABEL_AI_GUESS,
            credential: false,
            basis: None,
            payload: serde_json::to_vec(&body).unwrap(),
        }
    };
    let created = |title: &str, links: Value| json!({"e":"created","kind":"task","prefix":"FT","fields":{"title":title,"description":"d"},"parent":null,"links":links});
    let drafts = vec![
        mk(16, 2, 1, 1, created("a", json!([]))),
        mk(16, 2, 2, 1, created("b", json!([{"ty":"relates","to":1}]))),
        mk(16, 2, 3, 1, created("c", json!([]))),
        // FT-1 blocks FT-3, then FT-1 blocks FT-2, then the first is removed
        mk(
            19,
            1,
            1,
            2,
            json!({"e":"link_added","link":{"ty":"blocks","to":3}}),
        ),
        mk(
            19,
            1,
            1,
            3,
            json!({"e":"link_added","link":{"ty":"blocks","to":2}}),
        ),
        mk(
            20,
            1,
            1,
            4,
            json!({"e":"link_removed","link":{"ty":"blocks","to":3}}),
        ),
    ];
    let ctx = Ctx {
        t_src: 0,
        tsrc: 1,
        ceiling: LABEL_AI_GUESS,
        rules: [0; 32],
        steps: drafts.len() as u8,
        signer: 0,
    };
    disc::append_in_place(&mut state, &drafts, &ctx, &Sha256Digest).unwrap();
    disc::persist_new(&mut store, &state).unwrap();
    let s = ItemStore::open_for_tests(
        store,
        Arc::new(TestSchema::default()),
        Arc::new(ManualClock::new(9)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
    .1;
    s.read(|v, _| {
        // every old link is a record, numbered in ledger order
        let all: Vec<(u64, String, String, String, bool)> = v
            .links
            .records()
            .map(|r| {
                (
                    r.no,
                    r.from.to_string(),
                    r.ty.clone(),
                    r.to.to_string(),
                    r.live(),
                )
            })
            .collect();
        assert_eq!(
            all,
            [
                (1, "FT-2".into(), "relates".into(), "FT-1".into(), true),
                (2, "FT-1".into(), "blocks".into(), "FT-3".into(), false),
                (3, "FT-1".into(), "blocks".into(), "FT-2".into(), true),
            ]
        );
        // the derived views agree
        assert_eq!(v.backlinks(1).len(), 1);
        assert_eq!(v.backlinks(2)[0].no, 3);
        assert!(v.backlinks(3).is_empty());
        assert_eq!(v.items[&1].links.len(), 1);
        assert!(v.bad.is_empty());
        // old link events still count as the source item's versions
        assert_eq!(v.items[&1].version, 4);
    });
    // new links keep numbering after the old ones, on their own stream
    let a = actor("a");
    let p = s
        .plan(
            &a,
            None,
            &json!([{"op":"link","from":"FT-3","type":"relates","to":"FT-2"}]),
        )
        .unwrap();
    let c = s
        .commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap();
    assert_eq!(flynnos_items::ids::display(c.links[0]), "LK-4");
    s.read(|v, _| assert_eq!(v.items[&3].version, 1));
    // the upcaster names the far end by its id text and leaves the rest alone
    let up = flynnos_items::model::upcast_link_added_v1(
        br#"{"e":"link_added","m":{"x":1},"link":{"ty":"blocks","to":12}}"#,
    )
    .unwrap();
    let v: Value = serde_json::from_slice(&up).unwrap();
    assert_eq!(v["link"]["to"], "FT-12");
    assert_eq!(v["link"]["ty"], "blocks");
    assert_eq!(v["m"]["x"], 1);
    assert!(flynnos_items::model::upcast_link_removed_v1(b"not json").is_err());
}

#[test]
fn the_rules_table_and_namespaces_come_from_the_registry() {
    let r = registry();
    let t = r.link_table();
    assert_eq!(t.get("blocks").unwrap().phrase(true), "blocked by");
    assert!(t.get("parent").is_some());
    let ns = r.namespaces();
    assert_eq!(
        ns.prefixes().collect::<Vec<_>>(),
        ["AS", "FT", "PJ"],
        "one namespace per registered prefix"
    );
    assert_eq!(ns.plugin_of("PJ"), Some("projects"));
}

#[test]
fn an_old_ledger_that_repeats_a_link_replays_with_the_index_and_the_item_agreeing() {
    let mut store = MemStore::new();
    let mut state = disc::load(&store, &Sha256Digest).unwrap();
    let meta = json!({"rc":1,"t":7,"agent":"old","session":"s"});
    let mk = |kind: u16, sv: u16, stream: u64, sver: u32, mut body: Value| {
        body["m"] = meta.clone();
        Draft {
            kind,
            sv,
            stream,
            sver,
            label: LABEL_AI_GUESS,
            credential: false,
            basis: None,
            payload: serde_json::to_vec(&body).unwrap(),
        }
    };
    let created = |links: Value| json!({"e":"created","kind":"task","prefix":"FT","fields":{"title":"t","description":"d"},"parent":null,"links":links});
    let add = json!({"e":"link_added","link":{"ty":"blocks","to":2}});
    let drafts = vec![
        mk(16, 2, 1, 1, created(json!([]))),
        // FT-2 repeats an inline link, and FT-3 links twice by event
        mk(
            16,
            2,
            2,
            1,
            created(json!([{"ty":"relates","to":1},{"ty":"relates","to":1}])),
        ),
        mk(16, 2, 3, 1, created(json!([]))),
        mk(19, 1, 1, 2, add.clone()),
        mk(19, 1, 1, 3, add),
        mk(
            20,
            1,
            1,
            4,
            json!({"e":"link_removed","link":{"ty":"blocks","to":2}}),
        ),
    ];
    let ctx = Ctx {
        t_src: 0,
        tsrc: 1,
        ceiling: LABEL_AI_GUESS,
        rules: [0; 32],
        steps: drafts.len() as u8,
        signer: 0,
    };
    disc::append_in_place(&mut state, &drafts, &ctx, &Sha256Digest).unwrap();
    disc::persist_new(&mut store, &state).unwrap();
    let s = ItemStore::open_for_tests(
        store,
        Arc::new(TestSchema::default()),
        Arc::new(ManualClock::new(9)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
    .1;
    s.read(|v, _| {
        // the blocks link was added twice and removed once: it is gone, in the
        // index and on the item, and nothing is left in the inbound set
        assert_eq!(v.links.live().filter(|r| r.ty == "blocks").count(), 0);
        assert!(v.items[&1].links.is_empty());
        assert!(v.backlinks(2).is_empty());
        assert!(v.inbound.get(&2).is_none_or(|s| s.is_empty()));
        // the repeated inline relates link is one record and one entry
        assert_eq!(v.links.live().filter(|r| r.ty == "relates").count(), 1);
        assert_eq!(v.items[&2].links.len(), 1);
        for it in v.items.values() {
            let from = flynnos_items::model::ref_of_id(it.id).unwrap();
            assert_eq!(it.links.len(), v.links.out_of(&from).len());
        }
    });
}

#[test]
fn the_old_unlink_form_needs_no_version_and_stored_ends_are_hardened() {
    let s = mem();
    world(&s);
    run(
        &s,
        json!([{"op":"link","from":"FT-1","type":"blocks","to":"FT-2"}]),
    );
    run(
        &s,
        json!([{"op":"unlink","id":"FT-1","type":"blocks","to":"FT-2"}]),
    );
    s.read(|v, _| assert_eq!(v.links.live().count(), 0));
    for bad in [
        json!({"op":"link","from":"FT-1","type":"references","to":"url:javascript:alert(1)"}),
        json!({"op":"link","from":"FT-1","type":"references","to":"gh:a/../b#1"}),
        json!({"op":"link","from":"FT-1","type":"references","to":"url:https://x.y","anchor":{"quote":"q".repeat(501)}}),
    ] {
        let r = refused(&s, json!([bad]));
        assert_eq!(r.problems[0].code, "invalid_argument", "{r:?}");
    }
    let r = refused(
        &s,
        json!([{"op":"link","from":"FT-1","type":"attachment","to":format!("blob:sha256:{}","0".repeat(64)),"meta":{"filename":"../x"}}]),
    );
    assert!(!r.problems.is_empty());
}

/// Tickets and projects with two extra link types for the under-lock check:
/// `pair` (symmetric, at most one going out of its lower end) and `one_url`
/// (at most one going out, to an item or a URL).
struct Limits {
    kinds: Vec<KindSpec>,
}

impl Limits {
    fn schema() -> Arc<dyn Schema> {
        let k = |name: &str, prefix: &str| KindSpec {
            name: name.into(),
            prefix: prefix.into(),
            parent_kinds: vec![],
            fields: vec![FieldSpec::new(
                "title",
                FieldType::Text { max: 100 },
                true,
                "",
            )],
        };
        Arc::new(Limits {
            kinds: vec![k("ticket", "FT"), k("project", "PJ")],
        })
    }
}

impl Schema for Limits {
    fn name(&self) -> &str {
        "limits"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.kinds
    }
    fn link_types(&self) -> &[LinkType] {
        &[]
    }
    fn summary_fields(&self) -> &[&str] {
        &["title"]
    }
    fn link_table(&self) -> flynnos_links::LinkTable {
        let mut t = flynnos_links::LinkTable::standard();
        let mut pair = t.get("relates").unwrap().clone();
        pair.name = "pair".into();
        pair.max_out = Some(1);
        let mut one_url = t.get("references").unwrap().clone();
        one_url.name = "one_url".into();
        one_url.max_out = Some(1);
        t.add(pair).unwrap();
        t.add(one_url).unwrap();
        t
    }
}

#[test]
fn the_check_under_the_lock_keeps_symmetric_ends_in_order_and_counts_urls() {
    use flynnos_items::rec::{WriteRec, check_live};
    use flynnos_links::LinkExtra;
    let schema = Limits::schema();
    let s = ItemStore::open_for_tests(
        MemStore::new(),
        schema.clone(),
        Arc::new(ManualClock::new(1_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
    .1;
    run(
        &s,
        json!([
            {"op":"create","kind":"ticket","fields":{"title":"one"}},
            {"op":"create","kind":"ticket","fields":{"title":"two"}},
            {"op":"create","kind":"ticket","fields":{"title":"three"}},
        ]),
    );
    run(
        &s,
        json!([
            {"op":"link","from":"FT-2","type":"pair","to":"FT-1"},
            {"op":"link","from":"FT-1","type":"one_url","to":"url:https://example.com/a"},
        ]),
    );
    let (ft1, ft2, ft3) = (id("FT-1"), id("FT-2"), id("FT-3"));
    s.read(|v, _| {
        // the pair is stored once, lower end first
        let p: Vec<String> = v
            .links
            .live()
            .filter(|l| l.ty == "pair")
            .map(|l| format!("{} {}", l.from, l.to))
            .collect();
        assert_eq!(p, ["FT-1 FT-2"]);
        // removing it from the other end and pairing FT-1 with FT-3: the
        // removal names the stored link, so FT-1 stays at one
        let swap = [
            WriteRec::Unlink {
                id: ft2,
                ty: "pair".into(),
                to: ft1,
                lk: None,
            },
            WriteRec::Link {
                from: ft1,
                ty: "pair".into(),
                to: ft3,
                extra: LinkExtra::default(),
                lk: None,
            },
        ];
        let c = check_live(&*schema, v, &swap);
        assert!(c.limits.is_empty(), "{c:?}");
        // without the removal FT-1 would have two
        let c = check_live(&*schema, v, &swap[1..]);
        assert_eq!(c.limits.len(), 1, "{c:?}");
        // a second URL counts toward the limit like an item end
        let url = WriteRec::Link {
            from: ft1,
            ty: "one_url".into(),
            to: 0,
            extra: LinkExtra {
                to_ext: Some("url:https://example.com/b".into()),
                ..Default::default()
            },
            lk: None,
        };
        let c = check_live(&*schema, v, std::slice::from_ref(&url));
        assert_eq!(c.limits.len(), 1, "{c:?}");
        assert_eq!(c.limits[0].item, ft1);
        assert_eq!(c.limits[0].code, "illegal_state");
    });
}

#[test]
fn a_ticket_already_in_two_projects_can_be_edited_and_linked_through_plan_and_lock() {
    use flynnos_items::ids::make_id;
    use flynnos_items::rec::{WriteRec, check_live};
    // A ledger from before the one-project rule: FT-1 in PJ-1 and PJ-2.
    let mut store = MemStore::new();
    let mut state = disc::load(&store, &Sha256Digest).unwrap();
    let meta = json!({"rc":1,"t":7,"agent":"old","session":"s"});
    let mk = |kind: u16, sv: u16, stream: u64, sver: u32, mut body: Value| {
        body["m"] = meta.clone();
        Draft {
            kind,
            sv,
            stream,
            sver,
            label: LABEL_AI_GUESS,
            credential: false,
            basis: None,
            payload: serde_json::to_vec(&body).unwrap(),
        }
    };
    let ft = |n| make_id("FT", n).unwrap();
    let pj = |n| make_id("PJ", n).unwrap();
    let created = |kind: &str, prefix: &str| json!({"e":"created","kind":kind,"prefix":prefix,"fields":{"title":"t"},"parent":null,"links":[]});
    let in_pj = |n| json!({"e":"link_added","link":{"ty":"in_project","to":pj(n)}});
    let mut drafts = vec![mk(16, 2, ft(1), 1, created("ticket", "FT"))];
    for n in 1..=4 {
        drafts.push(mk(16, 2, pj(n), 1, created("project", "PJ")));
    }
    drafts.push(mk(19, 1, ft(1), 2, in_pj(1)));
    drafts.push(mk(19, 1, ft(1), 3, in_pj(2)));
    let ctx = Ctx {
        t_src: 0,
        tsrc: 1,
        ceiling: LABEL_AI_GUESS,
        rules: [0; 32],
        steps: drafts.len() as u8,
        signer: 0,
    };
    disc::append_in_place(&mut state, &drafts, &ctx, &Sha256Digest).unwrap();
    disc::persist_new(&mut store, &state).unwrap();
    let s = ItemStore::open_for_tests(
        store,
        registry(),
        Arc::new(ManualClock::new(9)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
    .1;
    let projects = |s: &flynnos_items::ItemWriter<MemStore>| {
        s.read(|v, _| {
            v.links
                .live()
                .filter(|l| l.ty == "in_project")
                .map(|l| l.to.to_string())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(projects(&s), ["PJ-1", "PJ-2"]);
    // the planner: an unrelated edit, then a third project, are not new
    // violations (FT-1 was over the limit before)
    let v = version(&s, "FT-1");
    run(
        &s,
        json!([{"op":"update","id":"FT-1","expected_version":format!("v:{v}"),"set":{"title":"edited"}}]),
    );
    run(
        &s,
        json!([{"op":"link","from":"FT-1","type":"in_project","to":"PJ-3"}]),
    );
    assert_eq!(projects(&s), ["PJ-1", "PJ-2", "PJ-3"]);
    // under the lock: the commit's own check agrees, and the write lands
    let recs = [WriteRec::Link {
        from: ft(1),
        ty: "in_project".into(),
        to: pj(4),
        extra: Default::default(),
        lk: None,
    }];
    let schema = registry();
    s.commit_checked(
        &actor("a"),
        &flynnos_items::Stamp::AI_GUESS,
        10,
        &recs,
        |v| {
            let c = check_live(&*schema, v, &recs);
            if c.limits.is_empty() && c.cycle.is_none() {
                Ok(())
            } else {
                Err(c)
            }
        },
        |_, _| json!({}),
    )
    .unwrap();
    assert_eq!(projects(&s), ["PJ-1", "PJ-2", "PJ-3", "PJ-4"]);
    // a ticket within the limit is still refused when it goes over, by the
    // planner and by the check under the lock
    run(
        &s,
        json!([
            {"op":"create","kind":"ticket","fields":{"title":"new"}},
        ]),
    );
    run(
        &s,
        json!([{"op":"link","from":"FT-2","type":"in_project","to":"PJ-1"}]),
    );
    let r = refused(
        &s,
        json!([{"op":"link","from":"FT-2","type":"in_project","to":"PJ-2"}]),
    );
    assert_eq!(at_and_code(&r), [("/ops/0".to_owned(), "illegal_state")]);
    let over = [WriteRec::Link {
        from: ft(2),
        ty: "in_project".into(),
        to: pj(2),
        extra: Default::default(),
        lk: None,
    }];
    s.read(|v, _| {
        let c = check_live(&*schema, v, &over);
        assert_eq!(c.limits.len(), 1, "{c:?}");
    });
}

#[test]
fn ft610_an_unlink_checks_the_version_it_is_sent() {
    let s = mem();
    world(&s);
    run(
        &s,
        json!([{"op":"link","from":"FT-2","type":"relates","to":"FT-3"}]),
    );
    let v = version(&s, "FT-2");
    // a version the item never had is refused, not silently ignored (a
    // caller mistake, not a conflict: FT-622)
    let r = refused(
        &s,
        json!([{"op":"unlink","id":"FT-2","expected_version":format!("v:{}", v + 6),"type":"relates","to":"FT-3"}]),
    );
    assert_eq!(r.problems[0].code, "invalid_argument", "{:?}", r.problems);
    assert!(r.conflicts.is_empty(), "{:?}", r.conflicts);
    s.read(|v, _| assert_eq!(v.links.live().count(), 1));
    // the right one, or none, still unlinks
    run(
        &s,
        json!([{"op":"unlink","id":"FT-2","expected_version":format!("v:{v}"),"type":"relates","to":"FT-3"}]),
    );
    s.read(|v, _| assert_eq!(v.links.live().count(), 0));
}

/// Tickets that nest: FT-1 with FT-2 under it, and FT-3 on its own.
fn nested() -> ItemWriter<MemStore> {
    let mut kinds = TestSchema::default().kinds()[..1].to_vec();
    kinds[0].parent_kinds = vec!["epic".into()];
    let s = ItemStore::open_for_tests(
        MemStore::new(),
        Arc::new(Mini {
            name: "nested",
            kinds,
        }),
        Arc::new(ManualClock::new(1_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
    .1;
    run(
        &s,
        json!([
            {"op":"create","kind":"epic","as":"$a","fields":{"title":"one"}},
            {"op":"create","kind":"epic","parent":"$a","fields":{"title":"two"}},
            {"op":"create","kind":"epic","fields":{"title":"three"}},
        ]),
    );
    s
}

#[test]
fn a_move_under_a_new_item_that_sits_below_it_is_refused_cycle() {
    let s = nested();
    // the new item right under FT-1, then under FT-1's child
    for under in ["FT-1", "FT-2"] {
        let r = refused(
            &s,
            json!([
                {"op":"create","kind":"epic","as":"$e","parent":under,"fields":{"title":"x"}},
                {"op":"move","id":"FT-1","expected_version":"v:1","parent":"$e"},
            ]),
        );
        assert_eq!(at_and_code(&r), [("/ops/1/parent".into(), "cycle")]);
        assert_eq!(
            r.problems[0].message,
            "moving FT-1 under $e would make it its own ancestor"
        );
    }
    // the loop closes one move later, through the move under the new item
    let r = refused(
        &s,
        json!([
            {"op":"create","kind":"epic","as":"$e","parent":"FT-3","fields":{"title":"x"}},
            {"op":"move","id":"FT-1","expected_version":"v:1","parent":"$e"},
            {"op":"move","id":"FT-3","expected_version":"v:1","parent":"FT-2"},
        ]),
    );
    assert_eq!(at_and_code(&r), [("/ops/2/parent".into(), "cycle")]);
    // without a loop the same shape still goes through
    run(
        &s,
        json!([
            {"op":"create","kind":"epic","as":"$e","parent":"FT-3","fields":{"title":"x"}},
            {"op":"move","id":"FT-1","expected_version":"v:1","parent":"$e"},
        ]),
    );
    s.read(|v, _| assert_eq!(v.items[&1].parent, Some(4)));
}

/// A ledger as written before FT-1583: FT-2 sits under FT-1, and FT-1 was
/// moved under FT-2.
fn looped_ledger() -> MemStore {
    let mut store = MemStore::new();
    let mut state = disc::load(&store, &disc_sha256::Sha256Digest).unwrap();
    let mk = |kind: u16, sv: u16, stream: u64, sver: u32, mut body: Value| {
        body["m"] = json!({"rc":1,"t":7,"agent":"old","session":"s"});
        disc::Draft {
            kind,
            sv,
            stream,
            sver,
            label: disc::LABEL_AI_GUESS,
            credential: false,
            basis: None,
            payload: serde_json::to_vec(&body).unwrap(),
        }
    };
    let created = |kind: &str, parent: Value| json!({"e":"created","kind":kind,"prefix":"FT","fields":{"title":"t"},"parent":parent,"links":[]});
    let drafts = [
        mk(16, 2, 1, 1, created("epic", json!(null))),
        mk(16, 2, 2, 1, created("task", json!(1))),
        mk(18, 1, 1, 2, json!({"e":"moved","from":null,"to":2})),
    ];
    let ctx = disc::Ctx {
        t_src: 0,
        tsrc: 1,
        ceiling: disc::LABEL_AI_GUESS,
        rules: [0; 32],
        steps: drafts.len() as u8,
        signer: 0,
    };
    disc::append_in_place(&mut state, &drafts, &ctx, &disc_sha256::Sha256Digest).unwrap();
    disc::persist_new(&mut store, &state).unwrap();
    store
}

/// Runs `f` on its own thread, so a walk that never ends fails the test
/// instead of hanging the run.
fn ends(f: impl FnOnce() + Send + 'static) {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        f();
        let _ = tx.send(());
    });
    rx.recv_timeout(std::time::Duration::from_secs(30))
        .expect("the walk did not end, or an assertion above failed");
}

#[test]
fn a_ledger_that_holds_a_parent_loop_can_be_read_and_repaired() {
    ends(|| {
        let s = ItemStore::open_for_tests(
            looped_ledger(),
            Arc::new(TestSchema::default()),
            Arc::new(ManualClock::new(9)),
            Arc::new(CounterRng::default()),
        )
        .unwrap()
        .1;
        s.read(|v, _| {
            assert_eq!(v.items[&1].parent, Some(2));
            assert_eq!(v.items[&2].parent, Some(1));
            assert_eq!(v.descendants(1), [2]);
            assert_eq!(v.descendants(2), [1]);
        });
        // the move that repairs it counts the descendants, and ends
        let ops = json!([{"op":"move","id":"FT-1","expected_version":"v:2","parent":null}]);
        let p = s.plan(&actor("a"), None, &ops).unwrap();
        assert_eq!(p.preview[0]["carries_descendants"], json!(1));
        run(&s, ops);
        s.read(|v, _| {
            assert_eq!(v.items[&1].parent, None);
            assert!(v.descendants(2).is_empty());
        });
    });
}

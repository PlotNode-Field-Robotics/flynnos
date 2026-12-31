//! WP-1 acceptance: the plugin registry, per-prefix numbering, kind change,
//! bulk targets and the merge-safe conflict rule.

use disc::{Ctx, Draft, LABEL_AI_GUESS};
use disc_sha256::Sha256Digest;
use disc_store_file::{FileStore, MemStore, Recovery, SyncPolicy};
use flynnos_items::schema::{FieldSpec, FieldType, KindSpec, LinkType};
use flynnos_items::store::CounterRng;
use flynnos_items::{
    Actor, ItemStore, ItemWriter, ManualClock, Registry, Schema, Stamp, TestSchema,
};
use serde_json::{Value, json};
use std::sync::Arc;

fn actor(n: &str) -> Actor {
    Actor {
        agent: n.into(),
        session: format!("{n}-s1"),
    }
}

fn text(name: &str, max: usize, required: bool) -> FieldSpec {
    FieldSpec::new(name, FieldType::Text { max }, required, "")
}

fn status(vals: &[&str]) -> FieldSpec {
    FieldSpec::new(
        "status",
        FieldType::Enum(vals.iter().map(|s| (*s).to_owned()).collect()),
        false,
        "",
    )
}

fn tags() -> FieldSpec {
    FieldSpec::new(
        "tags",
        FieldType::TextList {
            max_items: 5,
            max_len: 20,
        },
        false,
        "",
    )
}

/// A ticket-like plugin: three kinds that share the `FT` counter.
struct Tix(Vec<KindSpec>, Vec<LinkType>);

impl Tix {
    fn new() -> Self {
        let task = KindSpec {
            name: "task".into(),
            prefix: "FT".into(),
            parent_kinds: vec!["epic".into()],
            fields: vec![
                text("subject", 100, true),
                status(&["todo", "doing", "done"]),
                tags(),
                FieldSpec::new("estimate", FieldType::Int { min: 0, max: 100 }, false, ""),
                text("body", 500, false),
                FieldSpec::new("due", FieldType::When, false, ""),
                FieldSpec::new(
                    "see",
                    FieldType::Ref {
                        namespaces: vec!["FT".into(), "D".into(), "F".into()],
                    },
                    false,
                    "",
                ),
            ],
        };
        let bug = KindSpec {
            name: "bug".into(),
            prefix: "FT".into(),
            parent_kinds: vec!["epic".into()],
            fields: vec![
                text("subject", 100, true),
                status(&["new", "fixing", "fixed"]),
                tags(),
                FieldSpec::new(
                    "severity",
                    FieldType::Enum(vec!["low".into(), "high".into()]),
                    false,
                    "",
                ),
            ],
        };
        let epic = KindSpec {
            name: "epic".into(),
            prefix: "FT".into(),
            parent_kinds: vec![],
            fields: vec![
                text("subject", 100, true),
                status(&["todo", "doing", "done"]),
                tags(),
            ],
        };
        let decision = KindSpec {
            name: "decision".into(),
            prefix: "FT".into(),
            parent_kinds: vec![],
            fields: vec![
                text("subject", 100, true),
                text("outcome", 100, true),
                tags(),
            ],
        };
        Tix(
            vec![task, bug, epic, decision],
            vec![
                LinkType {
                    name: "blocks".into(),
                    acyclic: true,
                    description: "".into(),
                },
                LinkType {
                    name: "relates".into(),
                    acyclic: false,
                    description: "".into(),
                },
            ],
        )
    }
}

impl Schema for Tix {
    fn name(&self) -> &str {
        "tix/1"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.0
    }
    fn link_types(&self) -> &[LinkType] {
        &self.1
    }
    fn summary_fields(&self) -> &[&str] {
        &["subject", "status"]
    }
    fn text_key(&self, _k: &KindSpec, f: &flynnos_items::schema::FieldMap) -> Option<String> {
        f.get("subject").and_then(Value::as_str).map(str::to_owned)
    }
}

/// An assets plugin: prefix `AS`.
struct Assets(Vec<KindSpec>);
impl Assets {
    fn new() -> Self {
        Assets(vec![
            KindSpec {
                name: "device".into(),
                prefix: "AS".into(),
                parent_kinds: vec![],
                fields: vec![text("name", 100, true)],
            },
            KindSpec {
                name: "asset".into(),
                prefix: "AS".into(),
                parent_kinds: vec![],
                fields: vec![
                    text("name", 100, true),
                    FieldSpec::new(
                        "serial",
                        FieldType::Sensitive(Box::new(FieldType::Text { max: 40 })),
                        false,
                        "",
                    ),
                ],
            },
        ])
    }
}
impl Schema for Assets {
    fn name(&self) -> &str {
        "assets/1"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.0
    }
    fn link_types(&self) -> &[LinkType] {
        &[]
    }
    fn summary_fields(&self) -> &[&str] {
        &["name"]
    }
}

fn registry() -> Arc<Registry> {
    let mut r = Registry::new();
    r.add(Arc::new(Tix::new())).unwrap();
    r.add(Arc::new(Assets::new())).unwrap();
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

fn run(s: &ItemWriter<MemStore>, who: &str, ops: Value) -> flynnos_items::store::Committed {
    let a = actor(who);
    let p = s
        .plan(&a, None, &ops)
        .unwrap_or_else(|e| panic!("plan refused: {:?}", e.problems));
    s.commit(&a, &Stamp::AI_GUESS, None, &p, json!({}))
        .expect("commit")
}

fn version(s: &ItemWriter<MemStore>, id: &str) -> u32 {
    let n = flynnos_items::plan::parse_id(&*registry(), id).unwrap();
    s.read(|v, _| v.items[&n].version)
}

fn fields(s: &ItemWriter<MemStore>, id: &str) -> serde_json::Map<String, Value> {
    let n = flynnos_items::plan::parse_id(&*registry(), id).unwrap();
    s.read(|v, _| v.items[&n].fields.clone())
}

fn kind(s: &ItemWriter<MemStore>, id: &str) -> String {
    let n = flynnos_items::plan::parse_id(&*registry(), id).unwrap();
    s.read(|v, _| v.items[&n].kind.clone())
}

#[test]
fn regression_1913_an_empty_store_starts_its_numbers_at_one() {
    // start-up folds one entry at a time; with no entry to fold, the numbers
    // must still be the read model's own first ones, never 0
    let s = mem();
    let first = s.read(|v, _| {
        [
            v.next_claim,
            v.next_comment,
            v.next_jn,
            v.next_da,
            v.next_blob,
        ]
    });
    assert_eq!(first, [1; 5]);
}

#[test]
fn two_kinds_share_ft_numbering_with_no_gaps_and_other_prefixes_count_alone() {
    let s = mem();
    run(
        &s,
        "a",
        json!([
            {"op":"create","kind":"task","fields":{"subject":"one"}},
            {"op":"create","kind":"asset","fields":{"name":"Generator"}},
            {"op":"create","kind":"bug","fields":{"subject":"two"}},
            {"op":"create","kind":"epic","fields":{"subject":"three"}},
        ]),
    );
    run(
        &s,
        "a",
        json!([
            {"op":"create","kind":"asset","fields":{"name":"Truck"}},
            {"op":"create","kind":"bug","fields":{"subject":"four"}},
        ]),
    );
    let mut got = ids_of(&s);
    got.sort();
    assert_eq!(got, ["AS-1", "AS-2", "FT-1", "FT-2", "FT-3", "FT-4"]);
    // the kind of each is what was asked for
    assert_eq!(kind(&s, "FT-2"), "bug");
    assert_eq!(kind(&s, "FT-4"), "bug");
    assert_eq!(kind(&s, "AS-2"), "asset");
}

#[test]
fn numbers_are_never_reused_even_after_void_and_a_replay() {
    let dir = std::env::temp_dir().join(format!("flynnos-wp1-{}", std::process::id()));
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
    let a = actor("a");
    let s = open();
    let go = |s: &ItemWriter<FileStore>, ops: Value| {
        let p = s
            .plan(&a, None, &ops)
            .unwrap_or_else(|e| panic!("{:?}", e.problems));
        s.commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
            .unwrap()
    };
    go(
        &s,
        json!([
            {"op":"create","kind":"task","fields":{"subject":"a"}},
            {"op":"create","kind":"task","fields":{"subject":"b"}},
            {"op":"create","kind":"task","fields":{"subject":"c"}},
        ]),
    );
    // void the last one: its number must not come back
    go(
        &s,
        json!([{"op":"void","id":"FT-3","expected_version":"v:1"}]),
    );
    drop(s);
    let s = open();
    // FT-3 survives replay (voided, still known) and the next number is 4
    let three = flynnos_items::plan::parse_id(&*registry(), "FT-3").unwrap();
    assert!(s.read(|v, _| v.items[&three].voided));
    let c = go(
        &s,
        json!([{"op":"create","kind":"bug","fields":{"subject":"d"}}]),
    );
    assert_eq!(flynnos_items::ids::display(c.created[0].0), "FT-4");
    // and a live FT-2 still answers to its id after replay
    let p = s
        .plan(
            &a,
            None,
            &json!([{"op":"update","id":"FT-2","expected_version":"v:1","set":{"status":"doing"}}]),
        )
        .unwrap();
    s.commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn void_hides_the_item_and_refuses_later_ops_on_it() {
    let s = mem();
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"x"}}]),
    );
    run(
        &s,
        "a",
        json!([{"op":"void","id":"FT-1","expected_version":"v:1"}]),
    );
    let e = s
        .plan(
            &actor("a"),
            None,
            &json!([{"op":"update","id":"FT-1","expected_version":"v:2","set":{"status":"done"}}]),
        )
        .unwrap_err();
    assert_eq!(e.problems[0].code, "not_found");
    // two ops on one item in one plan: void then update is refused in the plan
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"y"}}]),
    );
    let e = s
        .plan(
            &actor("a"),
            None,
            &json!([
                {"op":"void","id":"FT-2","expected_version":"v:1"},
                {"op":"tag","id":"FT-2","tags":["x"]}
            ]),
        )
        .unwrap_err();
    assert!(
        e.problems
            .iter()
            .any(|p| p.code == "not_found" && p.path.starts_with("/ops/1"))
    );
}

#[test]
fn a_where_close_over_three_items_conflicts_if_one_changed_between_plan_and_apply() {
    let s = mem();
    run(
        &s,
        "a",
        json!([
            {"op":"create","kind":"task","fields":{"subject":"t1","status":"todo"}},
            {"op":"create","kind":"task","fields":{"subject":"t2","status":"todo"}},
            {"op":"create","kind":"task","fields":{"subject":"t3","status":"todo"}},
            {"op":"create","kind":"task","fields":{"subject":"t4","status":"doing"}},
        ]),
    );
    let a = actor("a");
    let plan = s
        .plan(
            &a,
            None,
            &json!([{"op":"close","where":{"filter":{"status":"todo"}}}]),
        )
        .unwrap();
    // it resolved to the three concrete items and says so
    assert_eq!(plan.effects.len(), 3);
    assert_eq!(plan.preview[0]["op"], "bulk");
    assert_eq!(plan.preview[0]["count"], 3);
    assert_eq!(plan.preview[0]["targets"]["FT-2"], "v:1");
    // another writer changes one of the three
    run(
        &s,
        "b",
        json!([{"op":"update","id":"FT-2","expected_version":"v:1","set":{"body":"hi"}}]),
    );
    let e = s
        .commit(&a, &Stamp::AI_GUESS, None, &plan, Value::Null)
        .unwrap_err();
    assert_eq!(e.code, "conflict");
    // nothing was closed
    assert!(s.read(|v, _| v.items.values().all(|i| i.closed.is_none())));
    // a fresh plan sees the new version and goes through
    let plan = s
        .plan(
            &a,
            None,
            &json!([{"op":"close","where":{"filter":{"status":"todo"}}}]),
        )
        .unwrap();
    s.commit(&a, &Stamp::AI_GUESS, None, &plan, Value::Null)
        .unwrap();
    assert_eq!(
        s.read(|v, _| v.items.values().filter(|i| i.closed.is_some()).count()),
        3
    );
}

#[test]
fn targets_carry_their_own_versions_and_a_stale_one_names_its_place() {
    let s = mem();
    run(
        &s,
        "a",
        json!([
            {"op":"create","kind":"task","fields":{"subject":"t1"}},
            {"op":"create","kind":"task","fields":{"subject":"t2"}},
        ]),
    );
    run(
        &s,
        "b",
        json!([{"op":"update","id":"FT-2","expected_version":"v:1","set":{"status":"doing"}}]),
    );
    // a close wants the status: B's change overlaps (a body edit would not)
    let e = s
        .plan(
            &actor("a"),
            None,
            &json!([{"op":"close","targets":{"FT-1":"v:1","FT-2":"v:1"}}]),
        )
        .unwrap_err();
    assert_eq!(e.conflicts.len(), 1);
    assert_eq!(e.problems[0].path, "/ops/0/targets/FT-2/expected_version");
    run(
        &s,
        "a",
        json!([{"op":"close","targets":{"FT-1":"v:1","FT-2":"v:2"}}]),
    );
    assert!(s.read(|v, _| v.items.values().all(|i| i.closed.is_some())));
}

#[test]
fn where_rules_all_count_cap_and_alone_parsing() {
    let s = mem();
    let a = actor("a");
    // an empty where is match-all and needs all:true
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"t1"}}]),
    );
    let e = s
        .plan(&a, None, &json!([{"op":"close","where":{}}]))
        .unwrap_err();
    assert_eq!(e.problems[0].code, "invalid_argument");
    assert!(e.problems[0].fix.as_deref().unwrap().contains("all"));
    s.plan(&a, None, &json!([{"op":"close","where":{},"all":true}]))
        .unwrap();
    // no match is refused
    let e = s
        .plan(
            &a,
            None,
            &json!([{"op":"close","where":{"filter":{"status":"done"}}}]),
        )
        .unwrap_err();
    assert_eq!(e.problems[0].code, "not_found");
    // exactly one of id / targets / where, and no expected_version beside targets
    assert!(
        s.plan(
            &a,
            None,
            &json!([{"op":"close","id":"FT-1","expected_version":"v:1","where":{}}])
        )
        .is_err()
    );
    assert!(
        s.plan(
            &a,
            None,
            &json!([{"op":"close","targets":{"FT-1":"v:1"},"expected_version":"v:1"}])
        )
        .is_err()
    );
    // more than 200 matches is too_many
    for _ in 0..5 {
        let ops: Vec<Value> = (0..50)
            .map(|_| json!({"op":"create","kind":"task","fields":{"subject":"bulk"}}))
            .collect();
        run(&s, "a", Value::Array(ops));
    }
    let e = s
        .plan(
            &a,
            None,
            &json!([{"op":"tag","where":{"kinds":["task"]},"tags":["x"]}]),
        )
        .unwrap_err();
    assert_eq!(e.problems[0].code, "too_many");
    assert_eq!(e.problems[0].path, "/ops/0/where");
    // FT-972: the answer carries the split as ready where clauses
    let split = e.problems[0].extra.as_ref().unwrap()["split"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(split.len(), 2, "{split:?}");
    assert_eq!(split[0]["ids"].as_array().unwrap().len(), 200);
    assert_eq!(split[0]["kinds"], json!(["task"]));
    // each one plans as it is
    s.plan(
        &a,
        None,
        &json!([{"op":"tag","where":split[1].clone(),"tags":["x"]}]),
    )
    .unwrap();
    // a where that selects 200 or fewer is fine
    s.plan(
        &a,
        None,
        &json!([{"op":"tag","where":{"filter":{"subject":"bulk"}},"tags":["x"]}]),
    )
    .map(|_| ())
    .unwrap_err();
}

#[test]
fn a_tag_by_b_does_not_conflict_a_status_update_but_a_status_change_does() {
    let s = mem();
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"x","status":"todo"}}]),
    );
    // agent A read v:1 and holds it
    // agent B tags it (no version needed): v:2
    run(&s, "b", json!([{"op":"tag","id":"FT-1","tags":["home"]}]));
    assert_eq!(version(&s, "FT-1"), 2);
    // A's status update on the stale v:1 goes through
    let a = actor("a");
    let plan = s
        .plan(
            &a,
            None,
            &json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"status":"doing"}}]),
        )
        .expect("tag since v:1 must not conflict");
    // and another tag between plan and apply still does not disturb the apply
    run(&s, "b", json!([{"op":"tag","id":"FT-1","tags":["urgent"]}]));
    s.commit(&a, &Stamp::AI_GUESS, None, &plan, Value::Null)
        .expect("apply after a later tag");
    let f = fields(&s, "FT-1");
    assert_eq!(f["status"], "doing");
    assert_eq!(f["tags"], json!(["home", "urgent"]));
    // now B changes the status: A's next write on the version it read conflicts
    run(
        &s,
        "b",
        json!([{"op":"update","id":"FT-1","expected_version":"v:4","set":{"status":"done"}}]),
    );
    let e = s
        .plan(
            &a,
            None,
            &json!([{"op":"update","id":"FT-1","expected_version":"v:4","set":{"status":"todo"}}]),
        )
        .unwrap_err();
    assert_eq!(e.problems[0].code, "conflict");
    assert!(
        e.conflicts[0]
            .changed
            .contains(&"/fields/status".to_string())
    );
}

#[test]
fn merge_safe_changes_still_conflict_when_they_touch_what_the_op_wants() {
    let s = mem();
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"x"}}]),
    );
    run(&s, "b", json!([{"op":"tag","id":"FT-1","tags":["home"]}]));
    // A sets the whole tags list on the stale version: overlaps B's tag
    let e = s
        .plan(
            &actor("a"),
            None,
            &json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"tags":["other"]}}]),
        )
        .unwrap_err();
    assert_eq!(e.problems[0].code, "conflict");
    // FT-401: have and expected are numbers beside the message
    let x = e.problems[0].to_json();
    assert_eq!(x["expected"], json!(1), "{x}");
    assert!(x["have"].as_u64().unwrap() > 1, "{x}");
    // an unrelated change after a merge-safe one is not tolerated: v:2 is stale once a status moved
    run(
        &s,
        "b",
        json!([{"op":"update","id":"FT-1","expected_version":"v:2","set":{"status":"doing"}}]),
    );
    let e = s
        .plan(
            &actor("a"),
            None,
            &json!([{"op":"close","id":"FT-1","expected_version":"v:1"}]),
        )
        .unwrap_err();
    assert_eq!(e.problems[0].code, "conflict");
}

#[test]
fn links_take_no_version_and_do_not_conflict_a_close() {
    let s = mem();
    run(
        &s,
        "a",
        json!([
            {"op":"create","kind":"task","fields":{"subject":"x"}},
            {"op":"create","kind":"task","fields":{"subject":"y"}},
        ]),
    );
    // B links FT-1 to FT-2 with no version
    run(
        &s,
        "b",
        json!([{"op":"link","from":"FT-1","type":"relates","to":"FT-2"}]),
    );
    // A closes FT-1 from the version it read; the link touched only /links
    run(
        &s,
        "a",
        json!([{"op":"close","id":"FT-1","expected_version":"v:1"}]),
    );
    // a link to an item does not read that item's version either
    run(
        &s,
        "b",
        json!([{"op":"update","id":"FT-2","expected_version":"v:1","set":{"body":"z"}}]),
    );
}

#[test]
fn tag_and_untag_are_idempotent_checked_and_part_of_one_batch() {
    let s = mem();
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"x","tags":["one"]}}]),
    );
    let a = actor("a");
    let p = s
        .plan(&a, None, &json!([{"op":"tag","id":"FT-1","tags":["one"]}]))
        .unwrap();
    assert!(p.effects.is_empty());
    assert!(p.warnings.iter().any(|w| w.code == "no_change"));
    // FT-625: an untag of a tag the item lacks says so
    let p = s
        .plan(
            &a,
            None,
            &json!([{"op":"untag","id":"FT-1","tags":["zzz"]}]),
        )
        .unwrap();
    assert!(
        p.warnings
            .iter()
            .any(|w| w.message.contains("does not carry"))
    );
    run(
        &s,
        "a",
        json!([{"op":"tag","id":"FT-1","tags":["two","three"]},{"op":"untag","id":"FT-1","tags":["one"]}]),
    );
    assert_eq!(fields(&s, "FT-1")["tags"], json!(["two", "three"]));
    // the field type is enforced on the result: at most 5 tags, 20 characters each
    let e = s
        .plan(
            &a,
            None,
            &json!([{"op":"tag","id":"FT-1","tags":["a","b","c","d"]}]),
        )
        .unwrap_err();
    assert_eq!(e.problems[0].code, "invalid_argument");
    let e = s
        .plan(
            &a,
            None,
            &json!([{"op":"tag","id":"FT-1","tags":["this tag is far too long to fit"]}]),
        )
        .unwrap_err();
    assert_eq!(e.problems[0].code, "invalid_argument");
    // a kind with no tags field refuses
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"asset","fields":{"name":"g"}}]),
    );
    let e = s
        .plan(&a, None, &json!([{"op":"tag","id":"AS-1","tags":["x"]}]))
        .unwrap_err();
    assert!(e.problems[0].message.contains("no tags field"));
    // removing the last tag drops the field
    run(
        &s,
        "a",
        json!([{"op":"untag","id":"FT-1","tags":["two","three"]}]),
    );
    assert!(!fields(&s, "FT-1").contains_key("tags"));
}

#[test]
fn a_kind_change_moves_unknown_fields_to_extra_and_the_preview_says_so() {
    let s = mem();
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"x","status":"doing","estimate":5,"body":"long text","tags":["t"]}}]),
    );
    let a = actor("a");
    let p = s
        .plan(&a, None, &json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"kind":"bug","severity":"high"}}]))
        .unwrap();
    let row = &p.preview[0];
    assert_eq!(row["kind"], json!({"from":"task","to":"bug"}));
    assert_eq!(
        row["moved_to_extra"],
        json!({"estimate":5,"body":"long text"})
    );
    // task `doing` is not a bug status: the new kind's first one
    assert_eq!(row["status"], json!({"from":"doing","to":"new"}));
    s.commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap();
    assert_eq!(kind(&s, "FT-1"), "bug");
    let f = fields(&s, "FT-1");
    assert_eq!(
        f["extra"],
        json!({"estimate":5,"body":"long text","status":"doing"})
    );
    assert_eq!(f["status"], "new");
    assert_eq!(f["severity"], "high");
    assert_eq!(f["subject"], "x");
    assert_eq!(f["tags"], json!(["t"]));
    assert!(!f.contains_key("estimate") && !f.contains_key("body"));
    // history records it as one change that names the kind
    let changed = s.read(|v, _| {
        v.items
            .values()
            .next()
            .unwrap()
            .history
            .last()
            .unwrap()
            .ev
            .changed()
    });
    assert!(changed.contains(&"/kind".to_string()));
    // going back restores what the old kind knew
    let p = s
        .plan(
            &a,
            None,
            &json!([{"op":"update","id":"FT-1","expected_version":"v:2","set":{"kind":"task"}}]),
        )
        .unwrap();
    assert_eq!(
        p.preview[0]["restored_from_extra"],
        json!(["body", "estimate"])
    );
    s.commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap();
    let f = fields(&s, "FT-1");
    assert_eq!(
        (f["estimate"].clone(), f["body"].clone()),
        (json!(5), json!("long text"))
    );
    // the bug-only field made the same trip the other way
    assert_eq!(f["extra"], json!({"severity":"high","status":"new"}));
    assert_eq!(f["status"], "doing");
    assert_eq!(kind(&s, "FT-1"), "task");
}

#[test]
fn a_kind_change_is_refused_across_prefixes_and_unknown_kinds_and_bad_parents() {
    let s = mem();
    run(
        &s,
        "a",
        json!([
            {"op":"create","kind":"epic","as":"$e","fields":{"subject":"e"}},
            {"op":"create","kind":"task","parent":"$e","fields":{"subject":"t"}},
            {"op":"create","kind":"asset","fields":{"name":"a"}},
        ]),
    );
    let a = actor("a");
    let try_set = |id: &str, ver: &str, k: &str| {
        s.plan(
            &a,
            None,
            &json!([{"op":"update","id":id,"expected_version":ver,"set":{"kind":k}}]),
        )
        .unwrap_err()
    };
    assert!(
        try_set("FT-2", "v:1", "asset").problems[0]
            .message
            .contains("one id prefix")
    );
    assert!(
        try_set("FT-2", "v:1", "nope").problems[0]
            .fix
            .as_deref()
            .unwrap()
            .contains("kinds:")
    );
    // an epic cannot become a task while it has a task child (tasks sit under epics)
    assert!(
        try_set("FT-1", "v:1", "task").problems[0]
            .message
            .contains("child")
    );
    // a task under an epic cannot become an epic (epics have no parent)
    assert!(
        try_set("FT-2", "v:1", "epic").problems[0]
            .message
            .contains("sits under")
    );
    let _ = a;
}

#[test]
fn a_kind_change_to_a_kind_with_a_required_field_says_how_to_fix_it() {
    let s = mem();
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"x"}}]),
    );
    let a = actor("a");
    let e = s
        .plan(&a, None, &json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"kind":"decision"}}]))
        .unwrap_err();
    assert_eq!(e.problems[0].path, "/ops/0/set/outcome");
    assert!(
        e.problems[0]
            .fix
            .as_deref()
            .unwrap()
            .contains("same update")
    );
    // set it in the same update and the change goes through
    run(
        &s,
        "a",
        json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"kind":"decision","outcome":"ship"}}]),
    );
    assert_eq!(kind(&s, "FT-1"), "decision");
    assert_eq!(fields(&s, "FT-1")["outcome"], "ship");
}

#[test]
fn registry_refuses_what_would_corrupt_numbering() {
    let mut r = Registry::new();
    r.add(Arc::new(Tix::new())).unwrap();
    // same kind name twice
    assert!(
        r.add(Arc::new(Tix::new()))
            .unwrap_err()
            .contains("already registered")
    );
    // a prefix another plugin owns
    struct Thief(Vec<KindSpec>);
    impl Schema for Thief {
        fn name(&self) -> &str {
            "thief/1"
        }
        fn kinds(&self) -> &[KindSpec] {
            &self.0
        }
        fn link_types(&self) -> &[LinkType] {
            &[]
        }
        fn summary_fields(&self) -> &[&str] {
            &[]
        }
    }
    let k = |name: &str, prefix: &str| KindSpec {
        name: name.into(),
        prefix: prefix.into(),
        parent_kinds: vec![],
        fields: vec![],
    };
    assert!(
        r.add(Arc::new(Thief(vec![k("x", "FT")])))
            .unwrap_err()
            .contains("belongs to plugin")
    );
    // an unusable prefix
    assert!(
        r.add(Arc::new(Thief(vec![k("y", "ft")])))
            .unwrap_err()
            .contains("capital letters")
    );
    assert!(
        r.add(Arc::new(Thief(vec![k("y", "TOOLONG")])))
            .unwrap_err()
            .contains("capital letters")
    );
    // a link type of the same name with another meaning
    struct L(Vec<LinkType>);
    impl Schema for L {
        fn name(&self) -> &str {
            "l/1"
        }
        fn kinds(&self) -> &[KindSpec] {
            &[]
        }
        fn link_types(&self) -> &[LinkType] {
            &self.0
        }
        fn summary_fields(&self) -> &[&str] {
            &[]
        }
    }
    let bad = L(vec![LinkType {
        name: "blocks".into(),
        acyclic: false,
        description: "other".into(),
    }]);
    assert!(
        r.add(Arc::new(bad))
            .unwrap_err()
            .contains("different meaning")
    );
    // a failed add changed nothing
    assert_eq!(r.kinds().len(), 4);
    // the store refuses a schema with a bad prefix
    struct Bad(Vec<KindSpec>);
    impl Schema for Bad {
        fn name(&self) -> &str {
            "bad/1"
        }
        fn kinds(&self) -> &[KindSpec] {
            &self.0
        }
        fn link_types(&self) -> &[LinkType] {
            &[]
        }
        fn summary_fields(&self) -> &[&str] {
            &[]
        }
    }
    let e = ItemStore::open_for_tests(
        MemStore::new(),
        Arc::new(Bad(vec![k("z", "lower")])),
        Arc::new(ManualClock::new(1)),
        Arc::new(CounterRng::default()),
    );
    assert!(e.is_err());
}

#[test]
fn registry_is_one_schema_for_the_planner_and_routes_hooks_to_the_owner() {
    let r = registry();
    assert!(r.kind("task").is_some() && r.kind("asset").is_some());
    assert!(r.prefix_known("AS") && r.prefix_known("FT") && !r.prefix_known("PL"));
    assert!(r.describe().contains("asset (ids AS-N"));
    assert!(r.link_type("blocks").is_some());
    // duplicates are found by the owner plugin's text key
    let s = mem();
    let a = actor("a");
    let p = s
        .plan(
            &a,
            None,
            &json!([
                {"op":"create","kind":"task","fields":{"subject":"fix the login bug"}},
                {"op":"create","kind":"task","fields":{"subject":"Fix login bug"}}
            ]),
        )
        .unwrap();
    assert!(p.warnings.iter().any(|w| w.code == "likely_duplicate"));
}

#[test]
fn a_far_future_date_gets_a_warning_and_a_near_one_does_not() {
    let s = mem();
    let a = actor("a");
    let p = s
        .plan(
            &a,
            None,
            &json!([
                {"op":"create","kind":"task","fields":{"subject":"sort the shed","due":"9999-12-31"}},
                {"op":"create","kind":"task","fields":{"subject":"tidy the garage","due":"2027-01-15"}}
            ]),
        )
        .unwrap();
    let far: Vec<_> = p
        .warnings
        .iter()
        .filter(|w| w.code == "far_future_date")
        .collect();
    assert_eq!(far.len(), 1, "{:?}", p.warnings);
    assert!(far[0].path.ends_with("/fields/due"));
}

#[test]
fn old_e_and_t_ledgers_replay_as_ft_items_and_old_ids_still_parse() {
    // Write a ledger the way the store did before per-prefix numbering:
    // `created` records at payload version 1, no prefix, stream = bare counter.
    let mut store = MemStore::new();
    let mut state = disc::load(&store, &Sha256Digest).unwrap();
    let meta = json!({"rc":1,"t":0,"agent":"old","session":"s"});
    let mk = |stream: u64, sver: u32, mut body: Value| {
        body["m"] = meta.clone();
        Draft {
            kind: if body["e"] == "created" { 16 } else { 17 },
            sv: 1,
            stream,
            sver,
            label: LABEL_AI_GUESS,
            credential: false,
            basis: None,
            payload: serde_json::to_vec(&body).unwrap(),
        }
    };
    let drafts = vec![
        mk(
            1,
            1,
            json!({"e":"created","kind":"epic","fields":{"title":"Old epic"},"parent":null,"links":[]}),
        ),
        mk(
            2,
            1,
            json!({"e":"created","kind":"task","fields":{"title":"Old task","description":"d"},"parent":1,"links":[]}),
        ),
        mk(
            2,
            2,
            json!({"e":"patched","set":{"status":"doing"},"unset":[],"before":{}}),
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
    assert_eq!(ids_of(&s), ["FT-1", "FT-2"]);
    // old E-1 / T-2 still name the items on input
    let a = actor("a");
    let p = s
        .plan(
            &a,
            None,
            &json!([{"op":"update","id":"T-2","expected_version":"v:2","set":{"status":"done"}}]),
        )
        .unwrap();
    s.commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap();
    // the next item is FT-3: nothing renumbered, nothing reused
    let p = s
        .plan(
            &a,
            None,
            &json!([{"op":"create","kind":"task","fields":{"title":"New","description":"d"}}]),
        )
        .unwrap();
    let c = s
        .commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap();
    assert_eq!(flynnos_items::ids::display(c.created[0].0), "FT-3");
    // the upcaster adds the prefix and leaves everything else alone
    let up =
        flynnos_items::model::upcast_created_v1(br#"{"e":"created","kind":"task","fields":{}}"#)
            .unwrap();
    let v: Value = serde_json::from_slice(&up).unwrap();
    assert_eq!(v["prefix"], "FT");
    assert_eq!(v["kind"], "task");
    assert!(flynnos_items::model::upcast_created_v1(b"not json").is_err());
}

fn ids_of<S: disc::Store>(s: &ItemWriter<S>) -> Vec<String>
where
    S::Error: std::fmt::Debug,
{
    s.read(|v, _| {
        v.items
            .keys()
            .map(|i| flynnos_items::ids::display(*i))
            .collect()
    })
}

#[test]
fn sensitive_fields_are_masked_for_mirrors_and_checked_like_their_inner_type() {
    let r = registry();
    let k = r.kind("asset").unwrap();
    let f = json!({"name":"Generator","serial":"X-123"});
    let f = f.as_object().unwrap();
    let masked = flynnos_items::schema::mask_fields(k, f, false);
    assert_eq!(masked["serial"], flynnos_items::schema::MASK);
    assert_eq!(masked["name"], "Generator");
    assert_eq!(
        flynnos_items::schema::mask_fields(k, f, true)["serial"],
        "X-123"
    );
    // the inner type still rules: 41 characters is too long
    let s = mem();
    let e = s
        .plan(
            &actor("a"),
            None,
            &json!([{"op":"create","kind":"asset","fields":{"name":"g","serial":"x".repeat(41)}}]),
        )
        .unwrap_err();
    assert_eq!(e.problems[0].code, "invalid_argument");
}

fn tagged(s: &ItemWriter<MemStore>, n: usize, tags: &[&str]) {
    let ops: Vec<Value> = (0..n)
        .map(|i| json!({"op":"create","kind":"task","fields":{"subject":format!("t{i}"),"tags":tags}}))
        .collect();
    run(s, "a", Value::Array(ops));
}

fn stale_close(s: &ItemWriter<MemStore>) -> flynnos_items::Planned {
    s.plan(
        &actor("a"),
        None,
        &json!([{"op":"close","where":{"kinds":["task"],"filter":{"tags":{"contains":"stale"}}}}]),
    )
    .unwrap()
}

#[test]
fn a_stale_where_does_not_close_an_item_that_stopped_matching() {
    let s = mem();
    tagged(&s, 2, &["stale"]);
    let a = actor("a");
    let plan = stale_close(&s);
    assert_eq!(plan.effects.len(), 2);
    // B untags FT-2 (a merge-safe change: the item's version moves, nothing it wants)
    run(
        &s,
        "b",
        json!([{"op":"untag","id":"FT-2","tags":["stale"]}]),
    );
    let e = s
        .commit(&a, &Stamp::AI_GUESS, None, &plan, Value::Null)
        .unwrap_err();
    assert_eq!(e.code, "conflict");
    assert!(
        e.problems
            .iter()
            .any(|p| p.path == "/ops/0/where" && p.message.contains("FT-2 no longer matches"))
    );
    assert!(s.read(|v, _| v.items.values().all(|i| i.closed.is_none())));
    // planned again from the live state it closes only FT-1
    let plan = stale_close(&s);
    s.commit(&a, &Stamp::AI_GUESS, None, &plan, Value::Null)
        .unwrap();
    assert_eq!(
        s.read(|v, _| v.items.values().filter(|i| i.closed.is_some()).count()),
        1
    );
}

#[test]
fn a_stale_where_does_not_miss_an_item_that_started_matching() {
    let s = mem();
    tagged(&s, 1, &["stale"]);
    tagged(&s, 1, &[]);
    let plan = stale_close(&s);
    run(&s, "b", json!([{"op":"tag","id":"FT-2","tags":["stale"]}]));
    let e = s
        .commit(&actor("a"), &Stamp::AI_GUESS, None, &plan, Value::Null)
        .unwrap_err();
    assert_eq!(e.code, "conflict");
    assert!(
        e.problems
            .iter()
            .any(|p| p.message.contains("FT-2 now matches"))
    );
    assert!(s.read(|v, _| v.items.values().all(|i| i.closed.is_none())));
}

#[test]
fn where_ops_get_no_merge_safe_tolerance() {
    let s = mem();
    tagged(&s, 2, &["stale"]);
    let plan = stale_close(&s);
    // an unrelated tag: the same items still match, but their versions moved
    run(&s, "b", json!([{"op":"tag","id":"FT-1","tags":["other"]}]));
    let e = s
        .commit(&actor("a"), &Stamp::AI_GUESS, None, &plan, Value::Null)
        .unwrap_err();
    assert_eq!(e.code, "conflict");
    // while a single id with the same stale version is tolerated
    s.plan(
        &actor("a"),
        None,
        &json!([{"op":"close","id":"FT-1","expected_version":"v:1"}]),
    )
    .unwrap();
    // and planning a where from a stale read is impossible: it reads live versions
    assert!(
        s.plan(
            &actor("a"),
            None,
            &json!([{"op":"close","where":{"kinds":["task"]},"expected_version":"v:1"}])
        )
        .is_err()
    );
}

#[test]
fn a_where_on_other_items_state_is_rechecked_too() {
    // has_children: another writer's create under an epic changes nothing on the epic
    let s = mem();
    run(
        &s,
        "a",
        json!([
            {"op":"create","kind":"epic","fields":{"subject":"e1"}},
            {"op":"create","kind":"epic","fields":{"subject":"e2"}},
        ]),
    );
    let w = json!([{"op":"close","where":{"kinds":["epic"],"filter":{"has_children":false}}}]);
    let plan = s.plan(&actor("a"), None, &w).unwrap();
    assert_eq!(plan.effects.len(), 2);
    run(
        &s,
        "b",
        json!([{"op":"create","kind":"task","parent":"FT-2","fields":{"subject":"kid"}}]),
    );
    assert_eq!(
        version(&s, "FT-2"),
        1,
        "the parent's own version did not move"
    );
    assert_eq!(
        s.commit(&actor("a"), &Stamp::AI_GUESS, None, &plan, Value::Null)
            .unwrap_err()
            .code,
        "conflict"
    );

    // blocked: a link on another item's stream
    let s = mem();
    tagged(&s, 3, &[]);
    let w = json!([{"op":"close","where":{"kinds":["task"],"filter":{"blocked":false}}}]);
    let plan = s.plan(&actor("a"), None, &w).unwrap();
    assert_eq!(plan.effects.len(), 3);
    run(
        &s,
        "b",
        json!([{"op":"link","from":"FT-3","type":"blocks","to":"FT-2"}]),
    );
    assert_eq!(version(&s, "FT-2"), 1);
    assert_eq!(
        s.commit(&actor("a"), &Stamp::AI_GUESS, None, &plan, Value::Null)
            .unwrap_err()
            .code,
        "conflict"
    );

    // claimed: a lease changes no version either
    let s = mem();
    tagged(&s, 2, &[]);
    let w =
        json!([{"op":"tag","where":{"kinds":["task"],"filter":{"claimed":false}},"tags":["x"]}]);
    let plan = s.plan(&actor("a"), None, &w).unwrap();
    s.claim(
        &actor("b"),
        &Stamp::AI_GUESS,
        &[2],
        60_000,
        None,
        Value::Null,
    )
    .unwrap();
    let e = s
        .commit(&actor("a"), &Stamp::AI_GUESS, None, &plan, Value::Null)
        .unwrap_err();
    assert_eq!(e.code, "conflict");
}

#[test]
fn sensitive_values_are_masked_in_previews_and_never_filterable() {
    let s = mem();
    let a = actor("a");
    let p = s
        .plan(
            &a,
            None,
            &json!([{"op":"create","kind":"asset","fields":{"name":"gen","serial":"SECRET-1"}}]),
        )
        .unwrap();
    assert_eq!(
        p.preview[0]["fields"]["serial"],
        flynnos_items::schema::MASK
    );
    assert!(
        !serde_json::to_string(&p.preview)
            .unwrap()
            .contains("SECRET")
    );
    s.commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap();
    let p = s
        .plan(&a, None, &json!([{"op":"update","id":"AS-1","expected_version":"v:1","set":{"serial":"SECRET-2"}}]))
        .unwrap();
    let text = serde_json::to_string(&p.preview).unwrap();
    assert!(!text.contains("SECRET") && text.contains(flynnos_items::schema::MASK));
    // a where may not filter on it, nor find it by text
    let e = s
        .plan(
            &a,
            None,
            &json!([{"op":"tag","where":{"filter":{"serial":"SECRET-1"}},"tags":["x"]}]),
        )
        .unwrap_err();
    assert_eq!(e.problems[0].code, "not_permitted");
    let e = s
        .plan(&a, None, &json!([{"op":"close","where":{"text":"SECRET"}}]))
        .unwrap_err();
    assert_eq!(e.problems[0].code, "not_found");
}

#[test]
fn a_kind_change_never_moves_a_sensitive_value_into_plain_extra() {
    let s = mem();
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"asset","fields":{"name":"gen","serial":"SECRET-1"}}]),
    );
    let a = actor("a");
    let e = s
        .plan(
            &a,
            None,
            &json!([{"op":"update","id":"AS-1","expected_version":"v:1","set":{"kind":"device"}}]),
        )
        .unwrap_err();
    assert_eq!(e.problems[0].code, "invalid_argument");
    assert!(e.problems[0].message.contains("serial is sensitive"));
    assert!(
        e.problems[0]
            .fix
            .as_deref()
            .unwrap()
            .contains("unset serial")
    );
    // erase it first (its old value is masked in the preview), then the change goes through
    let p = s
        .plan(
            &a,
            None,
            &json!([{"op":"update","id":"AS-1","expected_version":"v:1","unset":["serial"]}]),
        )
        .unwrap();
    assert!(
        !serde_json::to_string(&p.preview)
            .unwrap()
            .contains("SECRET")
    );
    s.commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap();
    run(
        &s,
        "a",
        json!([{"op":"update","id":"AS-1","expected_version":"v:2","set":{"kind":"device"}}]),
    );
    assert_eq!(kind(&s, "AS-1"), "device");
}

#[test]
fn a_kind_change_keeps_the_old_status_in_extra_and_restores_it_on_the_way_back() {
    let s = mem();
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"bug","fields":{"subject":"x","status":"fixing"}}]),
    );
    run(
        &s,
        "a",
        json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"kind":"task"}}]),
    );
    let f = fields(&s, "FT-1");
    assert_eq!(f["status"], "todo");
    assert_eq!(f["extra"]["status"], "fixing");
    let a = actor("a");
    let p = s
        .plan(
            &a,
            None,
            &json!([{"op":"update","id":"FT-1","expected_version":"v:2","set":{"kind":"bug"}}]),
        )
        .unwrap();
    assert_eq!(p.preview[0]["status"], json!({"from":"todo","to":"fixing"}));
    s.commit(&a, &Stamp::AI_GUESS, None, &p, Value::Null)
        .unwrap();
    let f = fields(&s, "FT-1");
    assert_eq!(f["status"], "fixing");
    // what it held in between is kept the same way, so the trip is symmetric
    assert_eq!(f["extra"]["status"], "todo");
    // a status valid in both kinds is left alone and nothing is stashed
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"y","status":"done"}}]),
    );
    run(
        &s,
        "a",
        json!([{"op":"update","id":"FT-2","expected_version":"v:1","set":{"kind":"epic"}}]),
    );
    assert_eq!(fields(&s, "FT-2")["status"], "done");
    assert!(!fields(&s, "FT-2").contains_key("extra"));
}

#[test]
fn commit_checked_refuses_an_id_of_the_wrong_prefix_for_its_kind() {
    use flynnos_items::rec::WriteRec;
    let s = mem();
    let id = flynnos_items::ids::make_id("AS", 1).unwrap();
    let rec = WriteRec::Create {
        id,
        kind: "task".into(),
        fields: serde_json::Map::new(),
        parent: None,
        links: vec![],
    };
    let r = s.commit_checked(
        &actor("a"),
        &Stamp::AI_GUESS,
        1,
        &[rec],
        |_| Ok::<(), ()>(()),
        |_, _| json!({}),
    );
    match r {
        Err(flynnos_items::store::CommitErr::Failed(f)) => {
            assert!(f.message.contains("not an id of kind task"))
        }
        other => panic!("expected a refusal, got {:?}", other.map(|c| c.no)),
    }
    assert!(s.read(|v, _| v.items.is_empty()));
}

/// FT-381c: a Ref field takes the padded display form of a padded prefix
/// (`D-006`) and stores it canonical (`D-6`), on create and on update.
#[test]
fn a_ref_field_takes_the_padded_form_and_stores_it_canonical() {
    let s = mem();
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"x","see":"D-006"}}]),
    );
    assert_eq!(fields(&s, "FT-1")["see"], "D-6");
    run(
        &s,
        "a",
        json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"see":"F-058"}}]),
    );
    assert_eq!(fields(&s, "FT-1")["see"], "F-58");
    // an unpadded form and an unpadded prefix are unchanged; zeros are
    // still refused where display does not pad
    run(
        &s,
        "a",
        json!([{"op":"update","id":"FT-1","expected_version":"v:2","set":{"see":"FT-12"}}]),
    );
    assert_eq!(fields(&s, "FT-1")["see"], "FT-12");
    let bad = s.plan(
        &actor("a"),
        None,
        &json!([{"op":"update","id":"FT-1","expected_version":"v:3","set":{"see":"FT-012"}}]),
    );
    assert!(bad.is_err());
}

/// FT-382: a create's preview row carries the id it would get, marked
/// advisory, and the plan keeps the list for apply to re-check.
#[test]
fn a_plan_says_which_ids_it_would_assign() {
    let s = mem();
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"first"}}]),
    );
    let p = s
        .plan(
            &actor("a"),
            None,
            &json!([
                {"op":"create","kind":"task","fields":{"subject":"two"}},
                {"op":"create","kind":"asset","fields":{"name":"Pump"}},
                {"op":"create","kind":"bug","fields":{"subject":"three"}},
            ]),
        )
        .unwrap();
    let rows: Vec<(&str, bool)> = p
        .preview
        .iter()
        .filter(|r| r["op"] == "create")
        .map(|r| (r["would_assign"].as_str().unwrap(), r["advisory"] == true))
        .collect();
    assert_eq!(rows, [("FT-2", true), ("AS-1", true), ("FT-3", true)]);
    assert_eq!(p.would_assign.len(), 3);
    // another writer takes FT-2 first: the plan's advice moved
    run(
        &s,
        "b",
        json!([{"op":"create","kind":"task","fields":{"subject":"other"}}]),
    );
    let c = s
        .commit(&actor("a"), &Stamp::AI_GUESS, None, &p, json!({}))
        .unwrap();
    let got: Vec<u64> = c.created.iter().map(|(i, _)| *i).collect();
    assert_ne!(got, p.would_assign);
}

/// The planner's size limit is one problem at `/ops` with machine-readable
/// `limit` and `got`, and a fix text that names both limits.
#[test]
fn the_size_limit_problem_carries_limit_and_got() {
    let s = mem();
    let ops: Vec<Value> = (0..51)
        .map(|i| json!({"op":"create","kind":"task","fields":{"subject":format!("t{i}")}}))
        .collect();
    let e = s.plan(&actor("a"), None, &Value::Array(ops)).unwrap_err();
    let p = e.problems.iter().find(|p| p.path == "/ops").unwrap();
    let j = p.to_json();
    assert_eq!(j["limit"], json!({"creates": 50, "links": 100}));
    assert_eq!(j["got"], json!({"creates": 51, "links": 0}));
    let fix = j["fix"].as_str().unwrap();
    assert!(
        fix.contains("50 creates") && fix.contains("100 links"),
        "{fix}"
    );
}

/// A problem's machine-readable extras never replace its core keys.
#[test]
fn problem_extras_cannot_overwrite_core_keys() {
    let p = flynnos_items::schema::Problem::new("/ops", "invalid_argument", "msg")
        .fix("the fix")
        .extra(json!({"path": "x", "code": "x", "message": "x", "fix": "x", "limit": 1}));
    let j = p.to_json();
    assert_eq!(j["path"], json!("/ops"));
    assert_eq!(j["code"], json!("invalid_argument"));
    assert_eq!(j["message"], json!("msg"));
    assert_eq!(j["fix"], json!("the fix"));
    assert_eq!(j["limit"], json!(1));
}

#[test]
fn a_later_op_on_an_item_this_plan_already_wrote_may_omit_its_version() {
    // FT-395: the first op's version guards the item
    let s = mem();
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"x"}}]),
    );
    let a = actor("a");
    let p = s
        .plan(
            &a,
            None,
            &json!([
                {"op":"update","id":"FT-1","expected_version":"v:1","set":{"status":"doing"}},
                {"op":"close","id":"FT-1","resolution":"done"}
            ]),
        )
        .unwrap_or_else(|e| panic!("plan refused: {:?}", e.problems));
    s.commit(&a, &Stamp::AI_GUESS, None, &p, json!({})).unwrap();
    // the status patch and the close are one write: one version (FT-1063)
    assert_eq!(version(&s, "FT-1"), 2);

    // the first op still needs its version
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"y"}}]),
    );
    let e = s
        .plan(
            &a,
            None,
            &json!([{"op":"close","id":"FT-2","resolution":"done"}]),
        )
        .unwrap_err();
    assert!(e.problems.iter().any(|p| p.code == "version_required"));

    // a version given later must be the version after the earlier ops (or the
    // one the item was read at, as before)
    let bad = s
        .plan(
            &a,
            None,
            &json!([
                {"op":"update","id":"FT-2","expected_version":"v:1","set":{"status":"doing"}},
                {"op":"close","id":"FT-2","expected_version":"v:99","resolution":"done"}
            ]),
        )
        .unwrap_err();
    let p = bad
        .problems
        .iter()
        .find(|p| p.path == "/ops/1/expected_version")
        .expect("a problem at the second op");
    assert!(p.message.contains("v:2"), "{}", p.message);
    s.plan(
        &a,
        None,
        &json!([
            {"op":"update","id":"FT-2","expected_version":"v:1","set":{"status":"doing"}},
            {"op":"close","id":"FT-2","expected_version":"v:2","resolution":"done"}
        ]),
    )
    .unwrap_or_else(|e| panic!("plan refused: {:?}", e.problems));
}

#[test]
fn an_op_that_inherits_a_stale_read_still_conflicts_on_fields_changed_since() {
    // FT-395 guard: the first op on FT-1 is planned again from a stale read
    // (another writer changed only `subject`); a later op that leaves out its
    // version, or repeats the read one, must not overwrite that `subject`.
    let s = mem();
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"x"}}]),
    );
    run(
        &s,
        "b",
        json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"subject":"from b"}}]),
    );
    let a = actor("a");
    for second in [
        json!({"op":"update","id":"FT-1","set":{"subject":"from a"}}),
        json!({"op":"update","id":"FT-1","expected_version":"v:1","set":{"subject":"from a"}}),
    ] {
        let e = s
            .plan(
                &a,
                None,
                &json!([
                    {"op":"update","id":"FT-1","expected_version":"v:1","set":{"status":"doing"}},
                    second
                ]),
            )
            .unwrap_err();
        assert!(
            e.problems
                .iter()
                .any(|p| p.code == "conflict" && p.path == "/ops/1/expected_version"),
            "{:?}",
            e.problems
        );
    }
    // a later op on fields nobody else touched still goes through
    let p = s
        .plan(
            &a,
            None,
            &json!([
                {"op":"update","id":"FT-1","expected_version":"v:1","set":{"status":"doing"}},
                {"op":"update","id":"FT-1","set":{"body":"more"}}
            ]),
        )
        .unwrap_or_else(|e| panic!("plan refused: {:?}", e.problems));
    s.commit(&a, &Stamp::AI_GUESS, None, &p, json!({})).unwrap();
    assert_eq!(fields(&s, "FT-1")["subject"], json!("from b"));

    // the same race at apply time: planned fresh, changed before the commit
    let v = format!("v:{}", version(&s, "FT-1"));
    let p = s
        .plan(
            &a,
            None,
            &json!([
                {"op":"update","id":"FT-1","expected_version":v,"set":{"status":"todo"}},
                {"op":"update","id":"FT-1","set":{"subject":"from a"}}
            ]),
        )
        .unwrap_or_else(|e| panic!("plan refused: {:?}", e.problems));
    run(
        &s,
        "b",
        json!([{"op":"update","id":"FT-1","expected_version":v,"set":{"subject":"b again"}}]),
    );
    assert!(s.commit(&a, &Stamp::AI_GUESS, None, &p, json!({})).is_err());
    assert_eq!(fields(&s, "FT-1")["subject"], json!("b again"));
}

/// FT-564: a closed item takes an append_body note and stays closed; any
/// other change still asks for a reopen.
#[test]
fn a_closed_item_takes_an_append_body_note_and_stays_closed() {
    let s = mem();
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"x","body":"first"}}]),
    );
    run(
        &s,
        "a",
        json!([{"op":"close","id":"FT-1","expected_version":"v:1"}]),
    );
    let v = format!("v:{}", version(&s, "FT-1"));
    run(
        &s,
        "a",
        json!([{"op":"update","id":"FT-1","expected_version":v,"append_body":"later finding"}]),
    );
    assert_eq!(fields(&s, "FT-1")["body"], json!("first\nlater finding"));
    assert!(s.read(|v, _| v.items.values().all(|i| i.closed.is_some())));
    let v = format!("v:{}", version(&s, "FT-1"));
    let e = s
        .plan(
            &actor("a"),
            None,
            &json!([{"op":"update","id":"FT-1","expected_version":v,"set":{"subject":"y"},"append_body":"z"}]),
        )
        .unwrap_err();
    assert_eq!(e.problems[0].code, "illegal_state", "{:?}", e.problems);
}

#[test]
fn update_append_body_adds_text_and_set_body_that_drops_most_warns() {
    let s = mem();
    let long = "line one of a long synthetic body. ".repeat(4);
    run(
        &s,
        "a",
        json!([{"op":"create","kind":"task","fields":{"subject":"x","body":long}}]),
    );
    let a = actor("a");
    // append_body keeps the old text and adds the new after a newline, no warning
    let p = s
        .plan(
            &a,
            None,
            &json!([{"op":"update","id":"FT-1","expected_version":"v:1","append_body":"extra"}]),
        )
        .unwrap_or_else(|e| panic!("plan refused: {:?}", e.problems));
    assert!(!p.warnings.iter().any(|w| w.code == "body_shrinks"));
    s.commit(&a, &Stamp::AI_GUESS, None, &p, json!({})).unwrap();
    assert_eq!(fields(&s, "FT-1")["body"], json!(format!("{long}\nextra")));
    // set.body much shorter than the old body warns, and still plans
    let v = format!("v:{}", version(&s, "FT-1"));
    let p = s
        .plan(
            &a,
            None,
            &json!([{"op":"update","id":"FT-1","expected_version":v,"set":{"body":"tiny"}}]),
        )
        .unwrap();
    assert!(p.warnings.iter().any(|w| w.code == "body_shrinks"));
    // a modest edit does not warn
    let keep = "line one of a long synthetic body. ".repeat(3);
    let p = s
        .plan(
            &a,
            None,
            &json!([{"op":"update","id":"FT-1","expected_version":v,"set":{"body":keep}}]),
        )
        .unwrap();
    assert!(!p.warnings.iter().any(|w| w.code == "body_shrinks"));
    // append_body together with set.body is refused
    let e = s
        .plan(
            &a,
            None,
            &json!([{"op":"update","id":"FT-1","expected_version":v,"set":{"body":"a"},"append_body":"b"}]),
        )
        .unwrap_err();
    assert_eq!(e.problems[0].code, "invalid_argument");
}

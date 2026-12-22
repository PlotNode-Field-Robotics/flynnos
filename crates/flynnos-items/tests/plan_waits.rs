//! Regression tests for the planner: a question that is dropped or voided
//! ends the waits its `ask` set (FT-1589), a kind change ends a wait it moves
//! a ticket off (FT-1590) and an update takes the short forms create takes
//! (FT-1593). Every value is made up.

use disc_store_file::MemStore;
use flynnos_items::model::ItemState;
use flynnos_items::schema::{FieldSpec, FieldType, KindSpec, LinkType, Questions};
use flynnos_items::store::CounterRng;
use flynnos_items::{Actor, ItemStore, ItemWriter, ManualClock, Registry, Schema, Stamp};
use serde_json::{Value, json};
use std::sync::Arc;

fn kind(name: &str, statuses: &[&str]) -> KindSpec {
    let text = |n: &str| FieldSpec::new(n, FieldType::Text { max: 100 }, false, "");
    KindSpec {
        name: name.into(),
        prefix: "FT".into(),
        parent_kinds: vec![],
        fields: vec![
            text("subject"),
            FieldSpec::new(
                "status",
                FieldType::Enum(statuses.iter().map(|s| (*s).to_owned()).collect()),
                false,
                "",
            ),
            text("waiting_on"),
            text("answer"),
            FieldSpec::new("repo", FieldType::Slug, false, ""),
            FieldSpec::new(
                "acceptance",
                FieldType::Checklist { max_items: 5 },
                false,
                "",
            ),
        ],
    }
}

struct Tix(Vec<KindSpec>, Vec<LinkType>);

impl Schema for Tix {
    fn name(&self) -> &str {
        "tickets"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.0
    }
    fn link_types(&self) -> &[LinkType] {
        &self.1
    }
    fn summary_fields(&self) -> &[&str] {
        &["subject"]
    }
    fn questions(&self) -> Option<Questions> {
        Some(Questions {
            kind: "question".into(),
            asked: "asked".into(),
            answered: "answered".into(),
        })
    }
}

fn open() -> ItemWriter<MemStore> {
    let mut r = Registry::new();
    r.add(Arc::new(Tix(
        vec![
            kind("task", &["todo", "doing", "waiting", "done"]),
            // a kind that cannot wait
            kind("errand", &["todo", "doing", "done"]),
            kind("question", &["asked", "answered"]),
        ],
        vec![LinkType {
            name: "blocks".into(),
            acyclic: true,
            description: String::new(),
        }],
    )))
    .unwrap();
    ItemStore::open_for_tests(
        MemStore::new(),
        Arc::new(r),
        Arc::new(ManualClock::new(1_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
    .1
}

/// Plan and commit; returns the preview.
fn run(s: &ItemWriter<MemStore>, ops: Value) -> String {
    let a = Actor {
        agent: "a".into(),
        session: "a-s1".into(),
    };
    let p = s
        .plan(&a, None, &ops)
        .unwrap_or_else(|e| panic!("plan refused: {:?}", e.problems));
    let preview = format!("{:?}", p.preview);
    s.commit(&a, &Stamp::AI_GUESS, None, &p, json!({}))
        .expect("commit");
    preview
}

/// FT-n's state. Each test makes its items in order, from FT-1.
fn item(s: &ItemWriter<MemStore>, n: u64) -> ItemState {
    let r = s.read(|v, _| {
        v.items
            .values()
            .find(|i| flynnos_items::ids::display(i.id) == format!("FT-{n}"))
            .cloned()
    });
    r.expect("the item exists")
}

/// FT-n's version, in the form `expected_version` takes.
fn ver(s: &ItemWriter<MemStore>, n: u64) -> String {
    format!("v:{}", item(s, n).version)
}

fn field(it: &ItemState, name: &str) -> Option<String> {
    it.fields.get(name)?.as_str().map(str::to_owned)
}

/// FT-1 a task being done, FT-2 a question asked about it.
fn asked(s: &ItemWriter<MemStore>) {
    run(
        s,
        json!([{"op":"create","kind":"task","fields":{"subject":"made-up task","status":"doing"}}]),
    );
    run(
        s,
        json!([{"op":"ask","on":"FT-1","fields":{"subject":"which colour?"}}]),
    );
    assert_eq!(field(&item(s, 1), "status").as_deref(), Some("waiting"));
    assert_eq!(field(&item(s, 1), "waiting_on").as_deref(), Some("owner"));
}

#[test]
fn ft1589_dropping_a_question_ends_the_wait_it_set() {
    let s = open();
    asked(&s);
    let v = ver(&s, 2);
    let preview = run(
        &s,
        json!([{"op":"close","id":"FT-2","expected_version":v,"resolution":"wont_do"}]),
    );
    assert!(preview.contains("knock_ons"), "{preview}");
    assert_eq!(field(&item(&s, 1), "status").as_deref(), Some("doing"));
    assert_eq!(field(&item(&s, 1), "waiting_on"), None);
}

#[test]
fn ft1589_voiding_the_last_open_question_ends_the_wait() {
    let s = open();
    asked(&s);
    run(
        &s,
        json!([{"op":"ask","on":"FT-1","fields":{"subject":"which size?"}}]),
    );
    // one question is still open: the task keeps waiting
    let v = ver(&s, 2);
    run(&s, json!([{"op":"void","id":"FT-2","expected_version":v}]));
    assert_eq!(field(&item(&s, 1), "waiting_on").as_deref(), Some("owner"));
    let v = ver(&s, 3);
    run(&s, json!([{"op":"void","id":"FT-3","expected_version":v}]));
    assert_eq!(field(&item(&s, 1), "status").as_deref(), Some("doing"));
    assert_eq!(field(&item(&s, 1), "waiting_on"), None);
}

#[test]
fn ft1590_a_kind_change_off_a_waiting_status_drops_waiting_on() {
    let s = open();
    run(
        &s,
        json!([{"op":"create","kind":"task","fields":{"subject":"made-up task","status":"waiting","waiting_on":"owner"}}]),
    );
    let v = ver(&s, 1);
    let preview = run(
        &s,
        json!([{"op":"update","id":"FT-1","expected_version":v,"set":{"kind":"errand"}}]),
    );
    assert!(preview.contains("waiting_on"), "{preview}");
    let it = item(&s, 1);
    assert_eq!(it.kind, "errand");
    assert_eq!(field(&it, "status").as_deref(), Some("todo"));
    assert_eq!(field(&it, "waiting_on"), None);
}

#[test]
fn ft1593_update_takes_checklist_strings_and_owner_name_repos() {
    let s = open();
    let want = json!([{"text":"page loads","done":false}]);
    let set = json!({"acceptance":["page loads"],"repo":"example-org/demo-site"});
    run(
        &s,
        json!([{"op":"create","kind":"task","fields":{"subject":"made-up build"}}]),
    );
    let v = ver(&s, 1);
    run(
        &s,
        json!([{"op":"update","id":"FT-1","expected_version":v,"set":set}]),
    );
    // the same on an item made earlier in the plan
    run(
        &s,
        json!([{"op":"create","kind":"task","as":"$t","fields":{"subject":"another"}},
               {"op":"update","id":"$t","set":set}]),
    );
    for n in [1, 2] {
        let it = item(&s, n);
        assert_eq!(field(&it, "repo").as_deref(), Some("demo-site"));
        assert_eq!(it.fields.get("acceptance"), Some(&want));
    }
}

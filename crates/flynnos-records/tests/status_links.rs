//! FT-2023: a status update is linked to what its text names, and an edit
//! keeps those links in step without touching one made by hand. Every value
//! is synthetic.

use disc_store_file::MemStore;
use flynnos_items::ManualClock;
use flynnos_items::ids::display;
use flynnos_items::plan::{MAX_TEXT_LINKS, missing_text_links, parse_id};
use flynnos_items::store::CounterRng;
use flynnos_tron::{Done, Plugins, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn plugins() -> Plugins {
    let mut b = Plugins::builder();
    b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
        .unwrap();
    b.add(flynnos_assets::plugin(flynnos_assets::computed::utc()))
        .unwrap();
    b.add(flynnos_tickets::blobs_plugin()).unwrap();
    b.add(flynnos_codex::plugin()).unwrap();
    b.add(flynnos_projects::plugin()).unwrap();
    b.add(flynnos_records::plugin()).unwrap();
    b.build()
}

fn boot() -> Tron<MemStore> {
    Tron::boot(
        MemStore::new(),
        plugins(),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_558_400_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
}

struct Ledger {
    t: Tron<MemStore>,
    keys: u32,
}

impl Ledger {
    fn new() -> Self {
        Ledger { t: boot(), keys: 0 }
    }

    /// Plan and apply; the new ids, and the plan's warning codes.
    fn run(&mut self, ops: Value) -> (Vec<String>, Vec<&'static str>) {
        self.keys += 1;
        let who = Principal::mcp("claude", "s1");
        let p = self
            .t
            .plan(&who, &ops, None)
            .unwrap_or_else(|r| panic!("{:?}", r.problems));
        let warnings = p.planned.warnings.iter().map(|w| w.code).collect();
        let key = format!("k-status-links-{:04}", self.keys);
        let Ok(Done::Applied(a)) = self.t.apply(&who, p.n, &key) else {
            panic!("not applied");
        };
        let ids = a.committed.created.iter().map(|c| display(c.0)).collect();
        (ids, warnings)
    }

    fn id(&self, id: &str) -> u64 {
        parse_id(&**self.t.reader().schema(), id).unwrap()
    }

    /// The live links out of `id`, as `type to`, sorted.
    fn links(&self, id: &str) -> Vec<String> {
        let n = self.id(id);
        self.t.reader().read(|v, _| {
            let mut out: Vec<String> = v
                .links_out(n)
                .iter()
                .map(|l| format!("{} {}", l.ty, l.to))
                .collect();
            out.sort();
            out
        })
    }

    fn edit(&mut self, id: &str, body: &str) {
        let n = self.id(id);
        let v = format!("v:{}", self.t.reader().read(|v, _| v.items[&n].version));
        self.run(json!([{"op":"update","id":id,"expected_version":v,"set":{"body":body}}]));
    }
}

fn status(body: &str) -> Value {
    json!({"op":"create","kind":"status_update","fields":{"title":"Status","body":body}})
}

fn tasks(n: usize) -> Value {
    Value::Array(
        (0..n)
            .map(|i| json!({"op":"create","kind":"task","fields":{"subject":format!("synthetic job {i}")}}))
            .collect(),
    )
}

#[test]
fn a_status_update_links_what_it_names_and_exists() {
    let mut b = Ledger::new();
    b.run(tasks(3));
    b.run(json!([status("first")]));
    let (ids, _) = b.run(json!([status(
        "Follows SU-1. Closed FT-1, not FT-999. `FT-2` and https://x.test/FT-3 are not read."
    )]));
    assert_eq!(ids, ["SU-2"]);
    assert_eq!(b.links("SU-2"), ["follows SU-1", "references FT-1"]);
}

#[test]
fn an_edit_moves_only_the_links_the_text_made() {
    let mut b = Ledger::new();
    b.run(tasks(4));
    b.run(json!([status("FT-1 and FT-2")]));
    // two made by hand
    b.run(json!([
        {"op":"link","from":"SU-1","type":"references","to":"FT-3"},
        {"op":"link","from":"SU-1","type":"references","to":"FT-4"}
    ]));
    b.edit("SU-1", "FT-2 and FT-3");
    assert_eq!(
        b.links("SU-1"),
        ["references FT-2", "references FT-3", "references FT-4"]
    );
    // FT-2 is no longer named and goes; the hand-made ones stay
    b.edit("SU-1", "FT-1");
    assert_eq!(
        b.links("SU-1"),
        ["references FT-1", "references FT-3", "references FT-4"]
    );
}

#[test]
fn links_past_the_cap_are_left_out_with_a_warning() {
    let mut b = Ledger::new();
    b.run(tasks(MAX_TEXT_LINKS + 2));
    let body: Vec<String> = (1..=MAX_TEXT_LINKS + 2)
        .map(|i| format!("FT-{i}"))
        .collect();
    let (_, warnings) = b.run(json!([status(&body.join(" "))]));
    assert!(warnings.contains(&"links_capped"), "{warnings:?}");
    let links = b.links("SU-1");
    assert_eq!(links.len(), MAX_TEXT_LINKS);
    assert!(!links.contains(&format!("references FT-{}", MAX_TEXT_LINKS + 1)));
}

/// What the backfill sends: a marked link op, taken only for what the text
/// names.
#[test]
fn a_marked_link_needs_the_text_to_name_it() {
    let mut b = Ledger::new();
    b.run(tasks(2));
    b.run(json!([status("FT-1")]));
    let schema = b.t.reader().schema().clone();
    let missing = |b: &Ledger| {
        b.t.reader()
            .read(|v, _| missing_text_links(&*schema, v).len())
    };
    assert_eq!(missing(&b), 0);
    // as an update saved before there were text links
    let n = b.id("SU-1");
    let v = format!("v:{}", b.t.reader().read(|v, _| v.items[&n].version));
    b.run(json!([
        {"op":"unlink","id":"SU-1","type":"references","to":"FT-1","expected_version":v}
    ]));
    assert_eq!(missing(&b), 1);
    let who = Principal::mcp("claude", "s1");
    let marked = |to: &str| json!([{"op":"link","from":"SU-1","type":"references","to":to,"meta":{"made_from":"text"}}]);
    assert!(b.t.plan(&who, &marked("FT-2"), None).is_err());
    b.run(marked("FT-1"));
    assert_eq!(missing(&b), 0);
    b.edit("SU-1", "nothing named");
    assert!(b.links("SU-1").is_empty());
}

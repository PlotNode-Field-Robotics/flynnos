//! FT-2023: a status update is linked to what its text names, and an edit
//! keeps those links in step without touching one made by hand. Every value
//! is synthetic.

use disc_store_file::MemStore;
use flynnos_items::ManualClock;
use flynnos_items::ids::display;
use flynnos_items::plan::{MAX_TEXT_LINKS, capped_text_links, missing_text_links, parse_id};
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
    /// the last write's receipt number
    rc: u64,
}

impl Ledger {
    fn new() -> Self {
        Ledger {
            t: boot(),
            keys: 0,
            rc: 0,
        }
    }

    /// Plan and apply; the new ids, and the plan's warning codes.
    fn run(&mut self, ops: Value) -> (Vec<String>, Vec<&'static str>) {
        self.run_as(&Principal::mcp("claude", "s1"), ops)
    }

    fn run_as(&mut self, who: &Principal, ops: Value) -> (Vec<String>, Vec<&'static str>) {
        self.keys += 1;
        let p = self
            .t
            .plan(who, &ops, None)
            .unwrap_or_else(|r| panic!("{:?}", r.problems));
        let warnings = p.planned.warnings.iter().map(|w| w.code).collect();
        let key = format!("k-status-links-{:04}", self.keys);
        let Ok(Done::Applied(a)) = self.t.apply(who, p.n, &key) else {
            panic!("not applied");
        };
        self.rc = a.committed.no;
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

    fn ver(&self, id: &str) -> String {
        let n = self.id(id);
        format!("v:{}", self.t.reader().read(|v, _| v.items[&n].version))
    }

    fn undo(&mut self, rc: u64) {
        self.run(json!([{"op":"undo","receipt":format!("rc-{rc}")}]));
    }

    fn void(&mut self, id: &str) {
        let v = self.ver(id);
        self.run(json!([{"op":"void","id":id,"expected_version":v}]));
    }

    fn void_unlinking(&mut self, id: &str) {
        let v = self.ver(id);
        self.run(json!([{"op":"void","id":id,"expected_version":v,"unlink":true}]));
    }

    /// The live link from `from` to `to`, as `LK-n`.
    fn lk(&self, from: &str, to: &str) -> String {
        let (n, to) = (self.id(from), to.to_owned());
        self.t.reader().read(|v, _| {
            let l = v.links_out(n).into_iter().find(|l| l.to.to_string() == to);
            l.expect("a link").display()
        })
    }

    fn dangling(&self) -> usize {
        self.t.reader().read(|v, _| v.dangling().len())
    }

    fn missing(&self) -> Vec<(u64, &'static str, u64)> {
        let schema = self.t.reader().schema().clone();
        self.t.reader().read(|v, _| missing_text_links(&*schema, v))
    }

    fn edit(&mut self, id: &str, body: &str) {
        let v = self.ver(id);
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
    let schema = b.t.reader().schema().clone();
    let capped = b.t.reader().read(|v, _| capped_text_links(&*schema, v));
    assert_eq!(capped, [(b.id("SU-1"), MAX_TEXT_LINKS + 2)]);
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
    // named before it exists: no link, as for an update saved before there
    // were text links
    b.run(json!([status("FT-3")]));
    assert!(b.missing().is_empty());
    b.run(tasks(1));
    assert_eq!(b.missing().len(), 1);
    let who = Principal::mcp("claude", "s1");
    let marked = |to: &str| json!([{"op":"link","from":"SU-1","type":"references","to":to,"meta":{"made_from":"text"}}]);
    assert!(b.t.plan(&who, &marked("FT-2"), None).is_err());
    b.run(marked("FT-3"));
    assert!(b.missing().is_empty());
    b.edit("SU-1", "nothing named");
    assert!(b.links("SU-1").is_empty());
}

/// M1 of the FT-2023 review: the undo's own link op names the text as the
/// undo has just put it back.
#[test]
fn an_edit_that_dropped_a_mention_can_be_undone() {
    let mut b = Ledger::new();
    b.run(tasks(1));
    b.run(json!([status("seed")]));
    b.run(json!([status("Follows SU-1. FT-1")]));
    let both = ["follows SU-1", "references FT-1"];
    assert_eq!(b.links("SU-2"), both);
    b.edit("SU-2", "nothing");
    assert!(b.links("SU-2").is_empty());
    b.undo(b.rc);
    assert_eq!(b.links("SU-2"), both);
}

#[test]
fn an_edit_that_added_or_swapped_a_mention_can_be_undone() {
    let mut b = Ledger::new();
    b.run(tasks(2));
    b.run(json!([status("FT-1")]));
    for body in ["FT-1 FT-2", "FT-2"] {
        b.edit("SU-1", body);
        b.undo(b.rc);
        assert_eq!(b.links("SU-1"), ["references FT-1"], "{body}");
    }
}

#[test]
fn a_void_of_either_end_leaves_no_dangling_text_link() {
    let mut b = Ledger::new();
    b.run(tasks(3));
    b.run(json!([status("FT-1 FT-2")]));
    b.void("FT-1");
    assert_eq!(b.dangling(), 0);
    // an edit while it is hidden keeps the link to what it still names
    b.edit("SU-1", "FT-1, FT-2 and FT-3");
    let all = ["references FT-1", "references FT-2", "references FT-3"];
    assert_eq!(b.links("SU-1"), all);
    b.void("SU-1");
    assert_eq!(b.dangling(), 0);
    b.undo(b.rc);
    assert_eq!(b.links("SU-1"), all);
}

#[test]
fn somebody_elses_mention_does_not_block_the_undo_of_a_create() {
    let mut b = Ledger::new();
    b.run(tasks(1));
    let made = b.rc;
    b.run_as(&Principal::mcp("helper", "s9"), json!([status("FT-1")]));
    b.undo(made);
    let n = b.id("FT-1");
    assert!(b.t.reader().read(|v, _| v.items[&n].voided));
    assert_eq!(b.dangling(), 0);
}

#[test]
fn a_text_link_somebody_removed_stays_removed() {
    let mut b = Ledger::new();
    b.run(tasks(3));
    b.run(json!([status("FT-1 FT-2")]));
    let lk = b.lk("SU-1", "FT-1");
    b.run(json!([{"op":"unlink","link":lk}]));
    assert!(b.missing().is_empty(), "a backfill would bring it back");
    b.edit("SU-1", "FT-1 FT-2 FT-3");
    assert_eq!(b.links("SU-1"), ["references FT-2", "references FT-3"]);
    assert!(b.missing().is_empty());
    // taken out of the text and written again: asked for anew
    b.edit("SU-1", "FT-2");
    b.edit("SU-1", "FT-1 FT-2");
    assert_eq!(b.links("SU-1"), ["references FT-1", "references FT-2"]);
}

/// An edit that dropped a mention of an item voided before or after it.
#[test]
fn an_edit_that_dropped_a_mention_of_a_voided_item_can_be_undone() {
    for void_first in [true, false] {
        let mut b = Ledger::new();
        b.run(tasks(2));
        b.run(json!([status("FT-1 FT-2")]));
        if void_first {
            b.void("FT-1");
        }
        b.edit("SU-1", "FT-2");
        let edit = b.rc;
        if !void_first {
            b.void("FT-1");
        }
        b.undo(edit);
        assert_eq!(
            b.links("SU-1"),
            ["references FT-1", "references FT-2"],
            "void first: {void_first}"
        );
        assert!(b.missing().is_empty());
    }
}

#[test]
fn a_void_that_unlinked_can_be_undone() {
    let mut b = Ledger::new();
    b.run(tasks(2));
    b.run(json!([status("FT-1")]));
    b.run(json!([{"op":"link","from":"FT-2","type":"blocks","to":"FT-1"}]));
    for end in ["FT-1", "SU-1"] {
        b.void_unlinking(end);
        assert!(b.links("SU-1").is_empty(), "{end}");
        b.undo(b.rc);
        assert_eq!(b.links("SU-1"), ["references FT-1"], "{end}");
        assert_eq!(b.links("FT-2"), ["blocks FT-1"], "{end}");
    }
}

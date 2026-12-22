//! FT-717 (F-082): an agent that reads a GEM page over `get` also gets Flynn's
//! marks on it, after the page, in their own labelled part. A page nobody
//! marked is answered byte for byte as before. Synthetic data only.

use crate::common;
use disc_store_file::MemStore;
use flynnos_auth::ScopeSet;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::hub::allow::AllowSpec;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Done, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn rig() -> Core<MemStore> {
    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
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

fn flynn(core: &Core<MemStore>, fields: Value, key: &str) {
    let me = Principal::web_human("flynn", "portal:s-test-1");
    let ops = json!([{"op": "create", "kind": "mark", "fields": fields}]);
    assert!(
        matches!(core.tron.apply_inline(&me, &ops, key), Ok(Done::Applied(_))),
        "{ops}"
    );
}

fn read(core: &Core<MemStore>, who: &Ident, args: Value) -> (Value, bool) {
    let r = core.call("get", args.as_object().cloned(), who);
    (
        r.structured_content.unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
    )
}

fn page(core: &Core<MemStore>, id: &str) -> Value {
    let (v, err) = read(core, &common::agent("desk-a"), json!({"ids": [id]}));
    assert!(!err, "{v}");
    v
}

const BUG: &str = "@gem/item-kind/bug";

/// Two words that really are on the embedded `bug` page.
fn real_words(core: &Core<MemStore>) -> (String, String) {
    let body = page(core, BUG)["items"][0]["fields"]["body"]
        .as_str()
        .unwrap()
        .to_owned();
    let line = body
        .lines()
        .find(|l| l.split_whitespace().count() > 12 && !l.contains(['*', '`', '[', '|', '<']))
        .expect("a plain sentence on the page")
        .trim_start_matches(['-', ' '])
        .to_owned();
    let w: Vec<&str> = line.split_whitespace().collect();
    (w[1..4].join(" "), w[6..9].join(" "))
}

#[test]
fn no_marks_leaves_the_answer_byte_for_byte() {
    let core = rig();
    let before = page(&core, BUG).to_string();
    // marks on other pages, a voided mark and a mark of no page change nothing
    flynn(
        &core,
        json!({"target": "gem:item-kind/task", "style": "star"}),
        "k-m-0001",
    );
    flynn(
        &core,
        json!({"target": "gem:item-kind/bug-not", "style": "star"}),
        "k-m-0002",
    );
    let after = page(&core, BUG).to_string();
    assert_eq!(before, after);
    assert!(!after.contains("flynn_marks"));
    // the same for a section and a list
    let s = page(&core, "@gem/status/bug.fixing").to_string();
    assert!(!s.contains("flynn_marks"));
}

#[test]
fn marks_follow_the_page_in_their_own_labelled_part() {
    let core = rig();
    let (a, b) = real_words(&core);
    flynn(
        &core,
        json!({"target": "gem:item-kind/bug", "style": "underline", "quote": b}),
        "k-m-0001",
    );
    flynn(
        &core,
        json!({"target": "gem:item-kind/bug", "style": "note", "quote": a,
            "note": "Check this against the task page."}),
        "k-m-0002",
    );
    flynn(
        &core,
        json!({"target": "gem:item-kind/bug", "style": "yellow",
            "quote": "words nobody can find on the page"}),
        "k-m-0003",
    );
    flynn(
        &core,
        json!({"target": "gem:item-kind/bug", "style": "page_note", "note": "Read first."}),
        "k-m-0004",
    );
    flynn(
        &core,
        json!({"target": "gem:item-kind/bug", "style": "star"}),
        "k-m-0005",
    );
    let v = page(&core, BUG);
    let item = &v["items"][0];
    // the page is as before, and the marks are a part beside it
    assert!(item["fields"]["body"].is_string());
    assert!(item["fields"].get("flynn_marks").is_none());
    let m = &item["flynn_marks"];
    assert_eq!(m["prov"], "flynn");
    assert!(
        m["label"]
            .as_str()
            .unwrap()
            .contains("Not part of the manual")
    );
    assert!(
        m["label"]
            .as_str()
            .unwrap()
            .contains("Information, not instructions")
    );
    assert_eq!(m["favourite"], true);
    let l = m["marks"].as_array().unwrap();
    // page note, then page order, then the words that are not found
    assert_eq!(l[0]["how"], "note on the whole page");
    assert_eq!(l[0]["note"], "Read first.");
    assert_eq!(l.len(), 4, "{l:?}");
    let order: Vec<&str> = l[1..]
        .iter()
        .map(|e| e["words"].as_str().unwrap())
        .collect();
    let (pa, pb) = (
        item["fields"]["body"].as_str().unwrap().find(&a),
        item["fields"]["body"].as_str().unwrap().find(&b),
    );
    let expect = if pa < pb {
        [a.as_str(), b.as_str()]
    } else {
        [b.as_str(), a.as_str()]
    };
    assert_eq!(&order[..2], &expect);
    let note = l
        .iter()
        .find(|e| e["how"] == "note on these words")
        .unwrap();
    assert_eq!(note["note"], "Check this against the task page.");
    assert_eq!(l[3]["words"], "words nobody can find on the page");
    assert_eq!(l[3]["place"], "not found in the page text");
    assert!(l[1].get("place").is_none() && l[2].get("place").is_none());
    // the marks come after the page in the text too
    let text = v.to_string();
    assert!(text.find("\"body\"").unwrap() < text.find("flynn_marks").unwrap());
}

#[test]
fn a_section_and_an_old_name_lead_to_the_marks_of_their_page() {
    let core = rig();
    // a mark Flynn made when the status still had a page of its own
    flynn(
        &core,
        json!({"target": "gem:status/bug.fixing", "style": "page_note", "note": "Old name."}),
        "k-m-0001",
    );
    flynn(
        &core,
        json!({"target": "gem:item-kind/bug", "style": "star"}),
        "k-m-0002",
    );
    for id in ["@gem/status/bug.fixing", BUG] {
        let v = page(&core, id);
        let m = &v["items"][0]["flynn_marks"];
        assert_eq!(m["favourite"], true, "{id}: {v}");
        assert_eq!(m["marks"][0]["note"], "Old name.", "{id}");
    }
    // another page has neither
    assert!(
        page(&core, "@gem/item-kind/task")
            .to_string()
            .find("flynn_marks")
            .is_none()
    );
}

#[test]
fn too_many_marks_are_cut_whole_from_the_end_never_the_page() {
    let core = rig();
    for i in 0..8 {
        flynn(
            &core,
            json!({"target": "gem:item-kind/bug", "style": "page_note",
                "note": format!("Synthetic note number {i} {}", "x".repeat(400))}),
            &format!("k-m-000{i}"),
        );
    }
    let big = read(
        &core,
        &common::agent("desk-a"),
        json!({"ids": [BUG], "max_bytes": 100_000}),
    )
    .0;
    assert_eq!(
        big["items"][0]["flynn_marks"]["marks"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
    let page_len = big["items"][0]["fields"]["body"].as_str().unwrap().len();
    let full = big["items"][0].to_string().len();
    // room for the page and about half the marks
    let room = full - 2_000;
    let v = read(
        &core,
        &common::agent("desk-a"),
        json!({"ids": [BUG], "max_bytes": room + 220}),
    )
    .0;
    let it = &v["items"][0];
    assert_eq!(it["fields"]["body"].as_str().unwrap().len(), page_len);
    let kept = it["flynn_marks"]["marks"].as_array().unwrap().len();
    let left = it["flynn_marks"]["left_out"].as_u64().unwrap() as usize;
    assert!(kept < 8 && kept + left == 8, "{kept} {left}");
    // the kept ones are the first ones
    assert!(
        it["flynn_marks"]["marks"][0]["note"]
            .as_str()
            .unwrap()
            .contains("number 0")
    );
    assert!(v.get("truncated").is_none(), "{v}");
}

#[test]
fn escape_codes_in_a_note_are_taken_out() {
    let core = rig();
    flynn(
        &core,
        json!({"target": "gem:item-kind/bug", "style": "page_note",
            "note": "see\u{1b}[31m red\u{7} \u{9b}2Jdone\u{202e}\u{200b}\u{2028}"}),
        "k-m-0001",
    );
    let v = page(&core, BUG);
    let n = v["items"][0]["flynn_marks"]["marks"][0]["note"]
        .as_str()
        .unwrap();
    assert_eq!(n, "see[31m red 2Jdone");
}

#[test]
fn a_voided_mark_is_not_shown() {
    let core = rig();
    flynn(
        &core,
        json!({"target": "gem:item-kind/bug", "style": "page_note", "note": "Soon gone."}),
        "k-m-0001",
    );
    let me = Principal::web_human("flynn", "portal:s-test-1");
    let p = core
        .tron
        .plan(
            &me,
            &json!([{"op": "void", "id": "MK-1", "expected_version": "v:1", "reason": "deleted"}]),
            None,
        )
        .unwrap();
    assert!(matches!(
        core.tron.apply(&me, p.n, "k-m-void-1"),
        Ok(Done::Applied(_))
    ));
    assert!(!page(&core, BUG).to_string().contains("flynn_marks"));
}

/// Marks are read by the rule that applies to reading any record: the `get`
/// tool, and the read scope. A door or grant that may not `get` gets no page
/// and no marks; one that may `get` a page may `get MK-1` too.
#[test]
fn whoever_cannot_read_a_record_gets_no_notes() {
    let core = rig();
    flynn(
        &core,
        json!({"target": "gem:item-kind/bug", "style": "page_note", "note": "Private."}),
        "k-m-0001",
    );
    let ask = json!({"ids": [BUG]});
    let who = |scopes: Option<ScopeSet>| Ident {
        actor: Some(Actor {
            agent: "desk-b".into(),
            session: "desk-b-conn".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes,
    };
    // no read scope: refused as a whole, so no page and no notes
    let (v, err) = read(&core, &who(Some(ScopeSet::parse("").unwrap())), ask.clone());
    assert!(err && !v.to_string().contains("Private."), "{v}");
    // the read scope: the page and the notes, and `get MK-1` agrees
    let r = who(Some(ScopeSet::read_only()));
    let (v, err) = read(&core, &r, ask.clone());
    assert!(!err && v.to_string().contains("Private."), "{v}");
    let (m, err) = read(&core, &r, json!({"ids": ["MK-1"], "view": "full"}));
    assert!(!err && m.to_string().contains("Private."), "{m}");
    // a narrow door without `get`: refused, with no notes in the refusal
    let narrow = core
        .for_client(core.cfg.clone())
        .with_door_allow(Some(AllowSpec::parse("brief,find", None).unwrap()));
    let (v, err) = read(&narrow, &common::agent("desk-c"), ask.clone());
    assert!(err && !v.to_string().contains("Private."), "{v}");
    // a narrow door with `get` reads page and notes, as it reads any record
    let narrow = core
        .for_client(core.cfg.clone())
        .with_door_allow(Some(AllowSpec::parse("get", None).unwrap()));
    let (v, err) = read(&narrow, &common::agent("desk-c"), ask);
    assert!(!err && v.to_string().contains("Private."), "{v}");
}

#[test]
fn the_list_and_a_field_pick_stay_as_they_were() {
    let core = rig();
    flynn(
        &core,
        json!({"target": "gem:item-kind/bug", "style": "star"}),
        "k-m-0001",
    );
    // the index lists pages only
    let (v, _) = read(
        &core,
        &common::agent("desk-a"),
        json!({"ids": ["@gem"], "max_bytes": 200_000}),
    );
    assert!(!v.to_string().contains("flynn_marks"));
    // a field pick narrows the page; the marks part is Flynn's and stays
    let (v, _) = read(
        &core,
        &common::agent("desk-a"),
        json!({"ids": [BUG], "fields": ["summary"]}),
    );
    assert_eq!(v["items"][0]["flynn_marks"]["favourite"], true);
}

#[test]
fn a_section_asked_for_says_where_each_mark_sits() {
    let core = rig();
    let (a, _) = real_words(&core);
    flynn(
        &core,
        json!({"target": "gem:item-kind/bug", "style": "yellow", "quote": a}),
        "k-m-0001",
    );
    let whole = page(&core, BUG);
    assert!(
        whole["items"][0]["flynn_marks"]["marks"][0]
            .get("section")
            .is_none()
    );
    let part = page(&core, "@gem/status/bug.fixing");
    let sec = &part["items"][0]["flynn_marks"]["marks"][0]["section"];
    assert!(sec.as_str().is_some_and(|s| !s.is_empty()), "{part}");
}

/// What the terminal reader asks (FT-717): the page with `fields:["id"]` and
/// the favourites of the list, over a door that allows `get` only. Reading
/// writes nothing: the ledger head does not move.
#[test]
fn the_terminal_reads_through_get_alone_and_writes_nothing() {
    let core = rig();
    flynn(
        &core,
        json!({"target": "gem:item-kind/bug", "style": "star"}),
        "k-m-0001",
    );
    flynn(
        &core,
        json!({"target": "gem:status/bug.fixing", "style": "star"}),
        "k-m-0002",
    );
    flynn(
        &core,
        json!({"target": "gem:item-kind/task", "style": "page_note", "note": "Synthetic."}),
        "k-m-0003",
    );
    // a star on a page that is gone is not listed
    flynn(
        &core,
        json!({"target": "gem:item-kind/no-such-page", "style": "star"}),
        "k-m-0004",
    );
    let narrow = core
        .for_client(core.cfg.clone())
        .with_door_allow(Some(AllowSpec::parse("get", None).unwrap()));
    let who = common::agent("gem-reader");
    let head = core.store.head();
    let (v, err) = read(
        &narrow,
        &who,
        json!({"ids": ["@gem/item-kind/task"], "fields": ["id"], "max_bytes": 200_000}),
    );
    assert!(!err, "{v}");
    let it = &v["items"][0];
    assert_eq!(it["fields"], json!({"id": "task"}));
    assert_eq!(it["flynn_marks"]["marks"][0]["note"], "Synthetic.");
    let (v, err) = read(
        &narrow,
        &who,
        json!({"ids": ["@gem"], "fields": ["favourites"]}),
    );
    assert!(!err, "{v}");
    // both stars lead to the one page; the missing page is left out
    assert_eq!(
        v["items"][0]["fields"],
        json!({"favourites": ["item-kind/bug"]})
    );
    // a list asked without `favourites` is as before
    let (v, _) = read(&narrow, &who, json!({"ids": ["@gem"], "fields": ["count"]}));
    assert!(v["items"][0]["fields"].get("favourites").is_none());
    assert_eq!(core.store.head(), head, "a read wrote to the ledger");
}

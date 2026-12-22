//! The Codex v1 through TRON over an in-memory store: articles, claims,
//! tags, versions with diff and rollback, search, possibly related, pinned
//! articles in the brief. Every value is synthetic.

use disc_store_file::MemStore;
use flynnos_items::ManualClock;
use flynnos_items::plan::Refused;
use flynnos_items::store::{Committed, CounterRng};
use flynnos_tron::{ApplyErr, Done, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

struct T {
    tron: Tron<MemStore>,
    clock: Arc<ManualClock>,
    keys: std::cell::Cell<u32>,
}

fn boot() -> T {
    let clock = Arc::new(ManualClock::new(1_800_000_000_000));
    let mut b = flynnos_tron::Plugins::builder();
    b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
        .unwrap();
    b.add(flynnos_assets::plugin(flynnos_assets::computed::utc()))
        .unwrap();
    b.add(flynnos_codex::plugin()).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        b.build(),
        TronConfig {
            owner_verifier: Some(Arc::new(TestVerifier)),
            exporter: None,
            devices: None,
        },
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    T {
        tron,
        clock,
        keys: std::cell::Cell::new(0),
    }
}

struct TestVerifier;
impl flynnos_tron::OwnerVerifier for TestVerifier {
    fn verify(&self, session: &str, p: &flynnos_tron::OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

fn agent() -> Principal {
    Principal::mcp("claude", "s1")
}

impl T {
    fn key(&self) -> String {
        self.keys.set(self.keys.get() + 1);
        format!("k-test-{:06}", self.keys.get())
    }
    fn try_run(&self, ops: Value) -> Result<Committed, Refused> {
        let who = agent();
        let p = self.tron.plan(&who, &ops, None)?;
        match self.tron.apply(&who, p.n, &self.key()) {
            Ok(Done::Applied(a)) => Ok(a.committed),
            Ok(other) => panic!("{other:?}"),
            Err(ApplyErr::Failed { failure, .. }) => Err(Refused {
                problems: failure.problems,
                lead: Some(failure.code),
                ..Default::default()
            }),
            Err(e) => panic!("{e:?}"),
        }
    }
    /// A write by Flynn himself (the owner path, not MCP).
    fn run_owner(&self, ops: Value) -> Committed {
        let cli = Principal::cli("flynn", "cli-1");
        let proof = flynnos_tron::OwnerProof {
            key_id: "owner-key".into(),
            signed: b"cli-1".to_vec(),
            signature: b"ok".to_vec(),
        };
        let who = self.tron.owner(&cli, &proof).expect("a valid proof");
        let p = self.tron.plan(&who, &ops, None).expect("plan");
        match self.tron.apply(&who, p.n, &self.key()) {
            Ok(Done::Applied(a)) => a.committed,
            other => panic!("{other:?}"),
        }
    }
    fn run(&self, ops: Value) -> Committed {
        self.try_run(ops.clone())
            .unwrap_or_else(|r| panic!("{ops} refused: {:?}", r.problems))
    }
    fn refused(&self, ops: Value) -> Refused {
        match self.try_run(ops.clone()) {
            Ok(_) => panic!("{ops} was not refused"),
            Err(r) => r,
        }
    }
    fn article(&self, fields: Value) -> String {
        let c = self.run(json!([{"op":"create","kind":"article","fields":fields}]));
        flynnos_items::ids::display(c.created[0].0)
    }
    fn item(&self, id: &str) -> flynnos_items::model::ItemState {
        let n = flynnos_codex::util::parse_id(id).unwrap();
        self.tron
            .reader()
            .read(|v, _| v.items.get(&n).cloned())
            .unwrap()
    }
    fn v(&self, id: &str) -> String {
        format!("v:{}", self.item(id).version)
    }
    fn reg(&self, name: &str) -> Value {
        let schema = self.tron.reader().schema().clone();
        self.tron
            .reader()
            .read(|v, now| schema.registry(v, now, name))
            .unwrap_or_else(|| panic!("no registry {name}"))
    }
}

fn first_problem(r: &Refused) -> String {
    format!("{:?}", r.problems)
}

#[test]
fn an_article_with_claims_files_links_and_defaults() {
    let t = boot();
    let id = t.article(json!({
        "title": "Flash a test inverter",
        "body": "## Steps\n1. Open the breaker.\n2. Hold power 10 s.",
        "area": "solar.eg4",
        "tags": ["solar", "firmware"],
        "claims": [
            {"text": "Hold power 5 s.", "mark": "source-says", "source": "manual p. 42"},
            {"text": "Rev B needs 10 s.", "mark": "tested",
             "applies": {"model": "Test 6000", "hw_rev": "B", "firmware": "3.2-3.4"}}
        ]
    }));
    assert_eq!(id, "CDX-1");
    let it = t.item(&id);
    assert_eq!(it.fields["type"], "note", "default type");
    assert_eq!(it.fields["claims"][1]["applies"]["hw_rev"], "B");
}

#[test]
fn bad_articles_are_refused_with_the_field_named() {
    let t = boot();
    for (fields, needle) in [
        (json!({"title": "  "}), "title must not be blank"),
        (
            json!({"title": "x", "area": "Solar EG4"}),
            "area is area or area.sub",
        ),
        (
            json!({"title": "x", "claims": [{"text": "a", "mark": "rumour"}]}),
            "mark",
        ),
        (
            json!({"title": "x", "claims": [{"text": "a", "mark": "tested", "applies": {}}]}),
            "applies names",
        ),
        (
            json!({"title": "x", "extracted": [{"blob": "nope", "text": "a"}]}),
            "blob:sha256:",
        ),
    ] {
        let r = t.refused(json!([{"op":"create","kind":"article","fields":fields}]));
        assert!(first_problem(&r).contains(needle), "{fields}: {r:?}");
    }
}

#[test]
fn a_new_tag_needs_a_reason_and_a_starter_tag_does_not() {
    let t = boot();
    let r = t.refused(json!([{"op":"create","kind":"article",
        "fields":{"title":"a","tags":["brand-new-thing"]}}]));
    assert!(first_problem(&r).contains("CDX-001"), "{r:?}");
    // starter tag: fine
    let id = t.article(json!({"title":"a","tags":["solar"]}));
    // a new tag with a reason: fine
    t.run(
        json!([{"op":"update","id":"CDX-1","expected_version": t.v(&id),
        "set":{"tags":["solar","brand-new-thing"]},"reason":"nothing on the list covers pinouts"}]),
    );
    // now it is known, so another article may use it freely
    t.article(json!({"title":"b","tags":["brand-new-thing"]}));
}

#[test]
fn tags_are_listed_with_the_starter_list_first() {
    let t = boot();
    let id = t.article(json!({"title":"a"}));
    t.run(json!([{"op":"tag","id":id,"tags":["totally-new"]}]));
    let tags = t.reg("@codex/tags");
    assert!(
        tags["tags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["tag"] == "totally-new")
    );
    assert_eq!(tags["tags"][0]["starter"], true);
}

#[test]
fn similar_tags_warn() {
    let t = boot();
    let id = t.article(json!({"title":"a"}));
    let who = agent();
    let p = t
        .tron
        .plan(
            &who,
            &json!([{"op":"tag","id":id,"tags":["solar-panel"],"reason":"x"}]),
            None,
        )
        .unwrap();
    let _ = p;
    let p = t
        .tron
        .plan(
            &who,
            &json!([{"op":"tag","id":id,"tags":["batterys"],"reason":"x"}]),
            None,
        )
        .unwrap();
    let w = format!("{:?}", p.planned.warnings);
    assert!(w.contains("similar_tag"), "{w}");
}

/// FT-996: an article's tags are judged against Codex tags only: a ticket
/// tag that looks like a starter tag is not offered instead of it, and a
/// ticket's tag is not compared with article tags.
#[test]
fn tag_checks_stay_inside_their_model() {
    let t = boot();
    t.run(
        json!([{"op":"create","kind":"task","fields":{"subject":"box work","tags":["flynnosd"]}}]),
    );
    let id = t.article(json!({"title":"a"}));
    let who = agent();
    let p = t
        .tron
        .plan(
            &who,
            &json!([{"op":"tag","id":id,"tags":["flynnos"]}]),
            None,
        )
        .unwrap();
    let w = format!("{:?}", p.planned.warnings);
    assert!(!w.contains("similar_tag"), "{w}");
    assert!(!w.contains("flynnosd"), "{w}");
}

/// FT-356: a `tag` op that adds a brand-new tag is not refused (flows that
/// tag without a reason keep working) but the plan carries a `new_tag`
/// warning that names the tag and asks for a reason; a reason answers it,
/// and a known tag never warns.
#[test]
fn a_brand_new_tag_without_a_reason_warns_new_tag() {
    let t = boot();
    let id = t.article(json!({"title":"a"}));
    let who = agent();
    let warnings = |ops: Value| {
        let p = t.tron.plan(&who, &ops, None).expect("not refused");
        p.planned
            .warnings
            .iter()
            .filter(|w| w.code == "new_tag")
            .map(|w| w.message.clone())
            .collect::<Vec<_>>()
    };
    let w = warnings(json!([{"op":"tag","id":id,"tags":["pinout-notes"]}]));
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("pinout-notes") && w[0].contains("reason"),
        "{w:?}"
    );
    // a reason answers it
    let w = warnings(
        json!([{"op":"tag","id":id,"tags":["pinout-notes"],"reason":"no starter tag covers pinouts"}]),
    );
    assert!(w.is_empty(), "{w:?}");
    // a starter tag is not new
    let w = warnings(json!([{"op":"tag","id":id,"tags":["solar"]}]));
    assert!(w.is_empty(), "{w:?}");
}

#[test]
fn every_version_is_kept_with_diff_and_rollback() {
    let t = boot();
    let id = t.article(json!({"title":"Procedure","body":"one\ntwo\nthree"}));
    t.clock.advance(1000);
    t.run(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"body":"one\n2\nthree"},"reason":"fix step 2"}]));
    t.run(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"body":"one\n2\nthree\nfour","notes":"a note"}}]));
    let vs = t.reg(&format!("@codex/versions/{id}"));
    assert_eq!(vs["current"], 3);
    assert_eq!(vs["versions"].as_array().unwrap().len(), 3);
    assert_eq!(vs["versions"][1]["by"], "claude");
    assert_eq!(vs["versions"][1]["reasons"], json!(["fix step 2"]));
    let d = t.reg(&format!("@codex/diff/{id}/1/3"));
    let body = d["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["field"] == "body")
        .unwrap();
    let text = body["diff"].as_str().unwrap();
    assert!(
        text.contains("-two") && text.contains("+2") && text.contains("+four"),
        "{text}"
    );
    // roll back to version 1: a new version, notes gone, nothing erased
    t.run(json!([{"op":"rollback_article","id":id,"to":1,"expected_version":t.v(&id)}]));
    let it = t.item(&id);
    assert_eq!(it.version, 4);
    assert_eq!(it.fields["body"], "one\ntwo\nthree");
    assert!(it.fields.get("notes").is_none());
    assert_eq!(t.reg(&format!("@codex/versions/{id}"))["current"], 4);
    // the old text is still readable
    let d = t.reg(&format!("@codex/diff/{id}/3/4"));
    assert!(!d["changes"].as_array().unwrap().is_empty());
    // a stale rollback and a no-op rollback are refused
    let r = t.refused(json!([{"op":"rollback_article","id":id,"to":1,"expected_version":"v:2"}]));
    assert!(!r.problems.is_empty());
    let r =
        t.refused(json!([{"op":"rollback_article","id":id,"to":4,"expected_version":t.v(&id)}]));
    assert!(first_problem(&r).contains("nothing to roll back"), "{r:?}");
    let r =
        t.refused(json!([{"op":"rollback_article","id":id,"to":9,"expected_version":t.v(&id)}]));
    assert!(first_problem(&r).contains("versions 1 to"), "{r:?}");
}

#[test]
fn rollback_after_a_tag_change_restores_the_tags() {
    let t = boot();
    let id = t.article(json!({"title":"a","tags":["solar"]}));
    t.run(json!([{"op":"tag","id":id,"tags":["usb"]}]));
    t.run(json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"why":"because"}}]));
    t.run(json!([{"op":"rollback_article","id":id,"to":1,"expected_version":t.v(&id)}]));
    let it = t.item(&id);
    assert_eq!(it.fields["tags"], json!(["solar"]));
    assert!(it.fields.get("why").is_none());
}

#[test]
fn search_ranks_filters_and_falls_back() {
    let t = boot();
    t.article(
        json!({"title":"EG4 6000XP user manual","body":"Inverter setup and wiring.",
        "tags":["solar","eg4","manual"],"type":"manual","area":"solar.eg4"}),
    );
    t.article(json!({"title":"Flash firmware","body":"Use the console cable to flash the inverter firmware.",
        "tags":["solar","firmware"],"type":"how-to","area":"solar.eg4",
        "claims":[{"text":"rev B needs 10 s","mark":"tested"}]}));
    t.article(
        json!({"title":"Tacoma oil change","body":"Five quarts. Panels are not involved.",
        "tags":["vehicles"],"type":"job","area":"vehicles.tacoma"}),
    );
    let s = t.reg("@codex/search/inverter firmware");
    assert_eq!(s["hits"][0]["title"], "Flash firmware", "{s}");
    assert_eq!(s["count"], 1, "all words must match");
    // prefix on the last word, stemming
    let s = t.reg("@codex/search/manuals inver");
    assert_eq!(s["hits"][0]["id"], "CDX-1", "{s}");
    // filters
    assert_eq!(t.reg("@codex/search/tag:solar")["count"], 2);
    assert_eq!(t.reg("@codex/search/area:solar")["count"], 2);
    assert_eq!(t.reg("@codex/search/area:vehicles type:job")["count"], 1);
    assert_eq!(
        t.reg("@codex/search/claim:tested")["hits"][0]["id"],
        "CDX-2"
    );
    assert_eq!(
        t.reg("@codex/search/inverter -firmware")["hits"][0]["id"],
        "CDX-1"
    );
    assert_eq!(t.reg("@codex/search/has:file")["count"], 0);
    // no article has both: any-word matches, marked partial
    let s = t.reg("@codex/search/oil firmware");
    assert!(s["partial"].is_string(), "{s}");
    assert_eq!(s["count"], 2);
    // nothing at all
    assert_eq!(t.reg("@codex/search/zzzzqq")["count"], 0);
    // words that are all dropped match nothing, and the answer says so
    let s = t.reg("@codex/search/x");
    assert_eq!(s["count"], 0, "{s}");
    assert_eq!(s["dropped_words"], json!(["x"]), "{s}");
    // dropped beside real words: the real ones still match, the others are named
    let s = t.reg("@codex/search/inverter x");
    assert_eq!(s["count"], 2, "{s}");
    assert_eq!(s["dropped_words"], json!(["x"]), "{s}");
    // a snippet shows the match
    assert!(
        t.reg("@codex/search/quarts")["hits"][0]["snippet"]
            .as_str()
            .unwrap()
            .contains("Five quarts")
    );
    assert!(t.reg("@codex/search")["usage"].is_string());
}

#[test]
fn search_finds_text_extracted_from_files() {
    let t = boot();
    let blob = format!("blob:sha256:{}", "a".repeat(64));
    t.article(json!({"title":"Manual","extracted":[{"blob":blob,"text":"Section 7.3 bootloader recovery"}]}));
    // the file is not attached to this article, so its text is not indexed
    assert_eq!(t.reg("@codex/search/bootloader")["count"], 0);
}

#[test]
fn only_the_owner_pins_or_unpins() {
    let t = boot();
    let r = t
        .refused(json!([{"op":"create","kind":"article","fields":{"title":"Mine","pinned":true}}]));
    assert!(
        first_problem(&r).contains("CDX-002") || format!("{:?}", r.lead).contains("NotPermitted"),
        "{r:?}"
    );
    // an agent may create an unpinned article and leave pinned alone
    let id = t.article(json!({"title":"Plain"}));
    let v = t.v(&id);
    t.refused(json!([{"op":"update","id":id,"expected_version":v,"set":{"pinned":true}}]));
    // the owner pins; the agent cannot unpin
    t.run_owner(json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"pinned":true}}]));
    t.refused(json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"pinned":false}}]));
    // an agent edit that leaves it pinned, and his text alone, is fine
    t.run(json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"notes":"edited"}}]));
}

/// FT-1553: an agent cannot rewrite, retype or void a pinned article
/// (CDX-016); Flynn can, and unpinned articles stay open to agents.
#[test]
fn an_agent_cannot_rewrite_or_void_a_pinned_article() {
    let t = boot();
    let c = t.run_owner(json!([{"op":"create","kind":"article",
        "fields":{"title":"Rules","body":"Ask first.","pinned":true}}]));
    let id = flynnos_items::ids::display(c.created[0].0);
    for set in [
        json!({"body":"Never ask."}),
        json!({"title":"Other rules"}),
        json!({"type":"how-to"}),
    ] {
        let r = t.refused(json!([{"op":"update","id":id,"expected_version":t.v(&id),
            "set":set,"reason":"tidy"}]));
        assert!(first_problem(&r).contains("CDX-016"), "{set}: {r:?}");
    }
    let r = t.refused(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "unset":["body"],"reason":"tidy"}]));
    assert!(first_problem(&r).contains("CDX-016"), "{r:?}");
    let r = t.refused(json!([{"op":"void","id":id,"expected_version":t.v(&id),"reason":"old"}]));
    assert!(first_problem(&r).contains("CDX-016"), "{r:?}");
    let it = t.item(&id);
    assert_eq!(it.fields["body"], "Ask first.");
    assert!(!it.voided);
    // Flynn edits it on the Portal and as the owner
    t.run_portal(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"body":"Ask first, briefly."}}]))
        .unwrap();
    t.run_owner(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"title":"House rules"}}]));
    // not pinned: an agent's to change
    let other = t.article(json!({"title":"Plain","body":"a"}));
    t.run(json!([{"op":"update","id":other,"expected_version":t.v(&other),"set":{"body":"b"}}]));
    t.run(json!([{"op":"void","id":other,"expected_version":t.v(&other)}]));
}

/// FT-1548: an agent cannot move a flynn-saw claim to another model or
/// firmware, or change when or under which id he saw it.
#[test]
fn an_agent_cannot_move_a_flynn_saw_claim() {
    let t = boot();
    let id = t.article(json!({"title":"Meter"}));
    t.run_owner(
        json!([{"op":"add_claim","id":id,"claim":{"text":"Fan is loud","mark":"flynn-saw",
        "applies":{"model":"Test 6000","hw_rev":"B","firmware":"3.2"}}}]),
    );
    let his = t.item(&id).fields["claims"][0].clone();
    for (key, value) in [
        (
            "applies",
            json!({"model":"Test 6000","hw_rev":"B","firmware":"4.0"}),
        ),
        (
            "applies",
            json!({"model":"Test 9000","hw_rev":"B","firmware":"3.2"}),
        ),
        ("applies", Value::Null),
        ("at", json!("2027-01-15")),
    ] {
        let mut moved = his.clone();
        if value.is_null() {
            moved.as_object_mut().unwrap().remove(key);
        } else {
            moved[key] = value;
        }
        let r = t.refused(json!([{"op":"update","id":id,"expected_version":t.v(&id),
            "set":{"claims":[moved]},"reason":"tidy"}]));
        assert!(first_problem(&r).contains("CDX-014"), "{key}: {r:?}");
    }
    // nor give his claim's id to another one
    let mut taken = his.clone();
    taken["id"] = json!("c9");
    let r = t.refused(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"claims":[{"id":his["id"],"text":"mine","mark":"tested"}, taken]},
        "reason":"tidy"}]));
    assert!(first_problem(&r).contains("CDX-014"), "{r:?}");
    // as it stands, with a claim of its own beside it: fine
    t.run(json!([{"op":"add_claim","id":id,"reason":"manual",
        "claim":{"text":"10 A max","mark":"source-says"}}]));
    assert_eq!(t.item(&id).fields["claims"][0], his);
}

#[test]
fn a_snippet_survives_letters_that_change_size_when_lower_cased() {
    let t = boot();
    // the Kelvin sign (3 bytes) lower-cases to k (1 byte); a dotted capital I
    // grows from 2 bytes to 3 when lower-cased
    t.article(json!({"title":"Panel","body":"\u{212A}elvin readings \u{130}\u{130}\u{130} before the panel was wired"}));
    let r = t.reg("@codex/search/panel");
    assert_eq!(r["count"], 1, "{r}");
    assert!(r["hits"][0]["snippet"].as_str().unwrap().contains("panel"));
}

#[test]
fn possibly_related_uses_tags_words_and_links() {
    let t = boot();
    let asset = {
        let c = t.run(json!([{"op":"create","kind":"asset","fields":{"name":"Test inverter"}}]));
        flynnos_items::ids::display(c.created[0].0)
    };
    let a = t.article(json!({"title":"Flash firmware","tags":["solar","firmware"],
        "body":"inverter bootloader console cable flash firmware release"}));
    let b = t.article(json!({"title":"Firmware release notes","tags":["firmware","solar"]}));
    let c = t.article(
        json!({"title":"Oil change","tags":["vehicles"],"body":"quarts filter drain plug"}),
    );
    let d = t.article(json!({"title":"Inverter wiring","tags":["wiring"],
        "body":"inverter bootloader console cable flash firmware pinout"}));
    let e = t.article(json!({"title":"Spare parts shelf","tags":["parts"]}));
    // shared asset link
    t.run(json!([
        {"op":"link","from":a,"type":"relates","to":asset},
        {"op":"link","from":e,"type":"relates","to":asset}
    ]));
    let r = t.reg(&format!("@codex/related/{a}"));
    let ids: Vec<&str> = r["related"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids[0], b, "two shared tags rank first: {r}");
    assert!(ids.contains(&d.as_str()), "shared words: {r}");
    assert!(ids.contains(&e.as_str()), "shared asset: {r}");
    assert!(!ids.contains(&c.as_str()), "{r}");
    let why_b = &r["related"][0]["why"];
    assert_eq!(why_b["tags"], json!(["solar", "firmware"]));
    let why_e = r["related"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == e)
        .unwrap();
    assert_eq!(why_e["why"]["links"], json!([asset]));
}

#[test]
fn pinned_articles_come_with_the_brief_and_the_landing() {
    let t = boot();
    let c = t.run_owner(json!([{"op":"create","kind":"article","fields":{"title":"Flynn's preferences",
        "body":"Plain words. Small questions.","pinned":true,"favorite":true,"tags":["preferences"]}}]));
    let id = flynnos_items::ids::display(c.created[0].0);
    t.article(json!({"title":"Other","area":"home"}));
    let schema = t.tron.reader().schema().clone();
    let brief = t
        .tron
        .reader()
        .read(|v, now| schema.brief(v, now, 10, None));
    let c = &brief["codex"];
    assert_eq!(c["pinned"][0]["id"], id, "{brief:?}");
    assert_eq!(c["pinned"][0]["last_changed_by"], "flynn");
    assert!(
        c["pinned"][0]["body"]
            .as_str()
            .unwrap()
            .contains("Plain words")
    );
    let l = t.reg("@codex");
    assert_eq!(l["count"], 2);
    assert_eq!(l["pinned"][0]["id"], id);
    assert_eq!(l["favorites"][0]["id"], id);
    assert_eq!(l["recent"].as_array().unwrap().len(), 2);
    assert!(
        l["index"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["area"] == "home")
    );
    // no pinned article and no waiting file: no brief section
    let t2 = boot();
    t2.article(json!({"title":"x"}));
    let s2 = t2.tron.reader().schema().clone();
    assert!(
        t2.tron
            .reader()
            .read(|v, now| s2.brief(v, now, 10, None))
            .get("codex")
            .is_none()
    );
}

#[test]
fn update_needs_the_expected_version() {
    let t = boot();
    let id = t.article(json!({"title":"a"}));
    t.run(json!([{"op":"update","id":id,"expected_version":"v:1","set":{"why":"x"}}]));
    let r = t.refused(json!([{"op":"update","id":id,"expected_version":"v:1","set":{"why":"y"}}]));
    assert!(first_problem(&r).contains("conflict"), "{r:?}");
}

#[test]
fn one_call_writes_the_page_links_claims_and_notes_all_or_nothing() {
    let t = boot();
    let asset = {
        let c = t.run(json!([{"op":"create","kind":"asset","fields":{"name":"Test inverter"}}]));
        flynnos_items::ids::display(c.created[0].0)
    };
    t.run(json!([
        {"op":"create","kind":"article","as":"$a","fields":{"title":"One call","notes":"n",
          "claims":[{"text":"c","mark":"tested"}]},"links":[{"type":"relates","to":asset}]},
        {"op":"create","kind":"article","fields":{"title":"Second"},"links":[{"type":"relates","to":"$a"}]}
    ]));
    let n = t.tron.reader().read(|v, _| v.links.live().count());
    assert_eq!(n, 2);
    // a bad second op leaves nothing behind
    let before = t.tron.reader().read(|v, _| v.items.len());
    t.refused(json!([
        {"op":"create","kind":"article","fields":{"title":"Fine"}},
        {"op":"create","kind":"article","fields":{"title":"Bad","area":"NO"}}
    ]));
    assert_eq!(t.tron.reader().read(|v, _| v.items.len()), before);
}

#[test]
fn get_shows_computed_files_links_and_touches() {
    let t = boot();
    let asset = {
        let c = t.run(json!([{"op":"create","kind":"asset","fields":{"name":"Test inverter"}}]));
        flynnos_items::ids::display(c.created[0].0)
    };
    let id = t.article(json!({"title":"a"}));
    t.run(json!([{"op":"link","from":id,"type":"relates","to":asset}]));
    let schema = t.tron.reader().schema().clone();
    let it = t.item(&id);
    let c = t.tron.reader().read(|v, now| schema.computed(v, &it, now));
    assert_eq!(c["links"][0]["from"], asset);
    assert_eq!(c["files"], json!([]));
    assert!(c["touches"].as_u64().unwrap() >= 1);
}

#[test]
fn registry_names_answer_or_say_how() {
    let t = boot();
    for n in ["@codex/related", "@codex/versions", "@codex/diff"] {
        assert!(t.reg(n)["usage"].is_string(), "{n}");
    }
    // a read that names no article, or no such read, says what is wrong
    // instead of "none of those items exist" (FT-608)
    let e = t.reg("@codex/versions/CDX-99");
    assert_eq!(e["error"], json!("CDX-99 is not an article"), "{e}");
    assert!(e["known"].as_str().unwrap().contains("@codex/diff"), "{e}");
    assert!(
        t.reg("@codex/related/nope")["error"]
            .as_str()
            .unwrap()
            .contains("not an article id")
    );
    let id = t.article(json!({"title":"a"}));
    for bad in [
        format!("@codex/diff/{id}"),
        format!("@codex/diff/{id}/1/99"),
    ] {
        let e = t.reg(&bad);
        assert!(
            e["error"].as_str().unwrap().contains("has versions 1 to"),
            "{bad}: {e}"
        );
    }
    let e = t.reg("@codex/bogus");
    assert_eq!(e["error"], json!("@codex/bogus is not a Codex read"), "{e}");
    let schema = t.tron.reader().schema().clone();
    assert!(
        t.tron
            .reader()
            .read(|v, now| schema.registry(v, now, "@codexes"))
            .is_none()
    );
}

/// FT-607: pinned takes yes/no/true/false, has takes file or files, and a
/// filter not understood is named in the answer.
#[test]
fn search_filters_are_checked() {
    let t = boot();
    t.article(json!({"title":"solar wiring guide"}));
    assert_eq!(t.reg("@codex/search/pinned:false")["count"], 1);
    assert_eq!(t.reg("@codex/search/pinned:no")["count"], 1);
    assert_eq!(t.reg("@codex/search/pinned:yes")["count"], 0);
    assert_eq!(t.reg("@codex/search/pinned:true")["count"], 0);
    let r = t.reg("@codex/search/has:files");
    assert_eq!(r["count"], 0, "{r}");
    assert!(r.get("ignored").is_none(), "{r}");
    let r = t.reg("@codex/search/has:pdf pinned:maybe claim:sure");
    assert_eq!(
        r["ignored"],
        json!(["has:pdf", "pinned:maybe", "claim:sure"]),
        "{r}"
    );
    assert!(
        r["filters"].as_str().unwrap().contains("pinned:yes|no"),
        "{r}"
    );
    let r = t.reg("@codex/search/tga:solar");
    assert_eq!(r["searched_as_words"], json!(["tga:solar"]), "{r}");
    assert_eq!(r["count"], 1, "{r}");
}

/// FT-938: an agent cannot mark a claim flynn-saw (CDX-014), on a create, a
/// set or an add_claim; Flynn can, and an agent's later write keeps his.
#[test]
fn only_flynn_marks_a_claim_flynn_saw() {
    let t = boot();
    let r = t.refused(
        json!([{"op":"create","kind":"article","fields":{"title":"Mine",
        "claims":[{"text":"Fan is loud","mark":"flynn-saw"}]}}]),
    );
    assert!(first_problem(&r).contains("CDX-014"), "{r:?}");
    let id = t.article(json!({"title":"Plain","claims":[{"text":"a","mark":"tested"}]}));
    let r = t.refused(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"claims":[{"text":"a","mark":"flynn-saw"}]}}]));
    assert!(first_problem(&r).contains("CDX-014"), "{r:?}");
    let r = t.refused(json!([{"op":"add_claim","id":id,
        "claim":{"text":"b","mark":"flynn-saw"}}]));
    assert!(first_problem(&r).contains("CDX-014"), "{r:?}");
    // Flynn marks one himself
    t.run_owner(
        json!([{"op":"add_claim","id":id,"claim":{"text":"Fan is loud","mark":"flynn-saw"}}]),
    );
    // an agent adds its own claim; his stays, and it cannot copy his twice
    t.run(
        json!([{"op":"add_claim","id":id,"reason":"manual p. 4 says so",
        "claim":{"text":"c","mark":"source-says","source":"p. 4"}}]),
    );
    let it = t.item(&id);
    assert_eq!(it.fields["claims"].as_array().unwrap().len(), 3);
    assert_eq!(it.fields["claims"][1]["mark"], "flynn-saw");
    let r = t.refused(json!([{"op":"add_claim","id":id,"reason":"r",
        "claim":{"text":"Fan is loud","mark":"flynn-saw"}}]));
    assert!(first_problem(&r).contains("CDX-014"), "{r:?}");
}

/// FT-1023: an agent cannot delete one of Flynn's flynn-saw claims or edit
/// its source or text; its other claims stay its own to change.
#[test]
fn an_agent_cannot_drop_or_edit_a_flynn_saw_claim() {
    let t = boot();
    let id = t.article(json!({"title":"Plain","claims":[{"text":"mine","mark":"tested"}]}));
    t.run_owner(json!([{"op":"add_claim","id":id,"claim":{"text":"Fan is loud","mark":"flynn-saw","source":"bench"}}]));
    let keep = |src: &str| {
        json!([{"text":"mine","mark":"tested"},
        {"text":"Fan is loud","mark":"flynn-saw","source":src}])
    };
    // dropping it, or editing its source or its text, is refused
    let r = t.refused(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"claims":[{"text":"mine","mark":"tested"}]}}]));
    assert!(first_problem(&r).contains("CDX-014"), "{r:?}");
    let r = t.refused(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"claims":keep("elsewhere")}}]));
    assert!(first_problem(&r).contains("CDX-014"), "{r:?}");
    let r = t.refused(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"claims":[{"text":"mine","mark":"tested"},
            {"text":"Fan is quiet","mark":"flynn-saw","source":"bench"}]}}]));
    assert!(first_problem(&r).contains("CDX-014"), "{r:?}");
    // keeping it as it is, while changing its other claims, is fine
    t.run(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"claims":[{"text":"mine, edited","mark":"tested"},
            {"text":"Fan is loud","mark":"flynn-saw","source":"bench"}]},
        "reason":"tidy my claim"}]));
    assert_eq!(t.item(&id).fields["claims"].as_array().unwrap().len(), 2);
}

/// FT-939: set.claims that drops claims warns claims_dropped with the count;
/// add_claim appends one with no read-modify-write and checks the version.
#[test]
fn set_claims_warns_when_claims_go_and_add_claim_appends() {
    let t = boot();
    let id = t.article(json!({"title":"a","claims":[
        {"text":"one","mark":"tested"},{"text":"two","mark":"source-says"}]}));
    let who = agent();
    let warned = |ops: Value| {
        let p = t.tron.plan(&who, &ops, None).expect("not refused");
        p.planned
            .warnings
            .iter()
            .filter(|w| w.code == "claims_dropped")
            .map(|w| w.message.clone())
            .collect::<Vec<_>>()
    };
    let w = warned(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"claims":[{"text":"new","mark":"tested"}]}}]));
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("2 of 2") && w[0].contains("add_claim"),
        "{w:?}"
    );
    // keeping every claim and adding one does not warn
    let w = warned(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"claims":[{"text":"one","mark":"tested"},{"text":"two","mark":"source-says"},
                         {"text":"three","mark":"tested"}]}}]));
    assert!(w.is_empty(), "{w:?}");
    // add_claim keeps both and adds a third
    t.run(json!([{"op":"add_claim","id":id,"claim":{"text":"three","mark":"tested"}}]));
    let it = t.item(&id);
    let texts: Vec<&str> = it.fields["claims"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts, ["one", "two", "three"]);
    // a stale expected_version is a conflict; a bad claim is refused
    let r = t.refused(json!([{"op":"add_claim","id":id,"expected_version":"v:1",
        "claim":{"text":"four","mark":"tested"}}]));
    assert!(first_problem(&r).contains("conflict"), "{r:?}");
    t.refused(json!([{"op":"add_claim","id":id,"claim":{"text":"x","mark":"rumour"}}]));
    t.refused(json!([{"op":"add_claim","id":id}]));
    // two add_claim on one article in one call would lose the first: refused
    let r = t.refused(json!([
        {"op":"add_claim","id":id,"claim":{"text":"five","mark":"tested"}},
        {"op":"add_claim","id":id,"claim":{"text":"six","mark":"tested"}}
    ]));
    assert!(
        first_problem(&r).contains("earlier op of this call"),
        "{r:?}"
    );
    assert_eq!(t.item(&id).fields["claims"].as_array().unwrap().len(), 3);
}

impl T {
    /// A write by Flynn signed in on the Portal (a person on the web door).
    fn run_portal(&self, ops: Value) -> Result<Committed, Refused> {
        let who = Principal::web_human("flynn", "portal-1");
        let p = self.tron.plan(&who, &ops, None)?;
        match self.tron.apply(&who, p.n, &self.key()) {
            Ok(Done::Applied(a)) => Ok(a.committed),
            Ok(other) => panic!("{other:?}"),
            Err(ApplyErr::Failed { failure, .. }) => Err(Refused {
                problems: failure.problems,
                lead: Some(failure.code),
                ..Default::default()
            }),
            Err(e) => panic!("{e:?}"),
        }
    }
    fn claim_ids(&self, id: &str) -> Vec<String> {
        self.item(id).fields["claims"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap_or("").to_owned())
            .collect()
    }
    fn computed(&self, id: &str) -> Value {
        let schema = self.tron.reader().schema().clone();
        let it = self.item(id);
        Value::Object(
            self.tron
                .reader()
                .read(|v, now| schema.computed(v, &it, now)),
        )
    }
}

/// FT-1031: the server numbers claims c1, c2, ...; ids survive a reorder, a
/// list sent back without them and a rollback, and are never reused.
#[test]
fn claims_get_stable_ids_that_are_never_reused() {
    let t = boot();
    let id = t.article(json!({"title":"a","claims":[
        {"text":"one","mark":"tested"},{"text":"two","mark":"source-says"}]}));
    assert_eq!(t.claim_ids(&id), ["c1", "c2"]);
    // reordered with their ids: the ids follow the claims
    let it = t.item(&id);
    let (c1, c2) = (
        it.fields["claims"][0].clone(),
        it.fields["claims"][1].clone(),
    );
    t.run(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"claims":[c2, c1]}}]));
    assert_eq!(t.claim_ids(&id), ["c2", "c1"]);
    // sent back without ids: matched by their words
    t.run(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"claims":[{"text":"one","mark":"tested"},{"text":"two","mark":"tested"}]}}]));
    assert_eq!(t.claim_ids(&id), ["c1", "c2"]);
    // drop c2, add one: the new claim is c3, never c2 again
    t.run(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"claims":[{"id":"c1","text":"one","mark":"tested"}]}}]));
    t.run(json!([{"op":"add_claim","id":id,"claim":{"text":"three","mark":"tested"}}]));
    assert_eq!(t.claim_ids(&id), ["c1", "c3"]);
    // an id the article never had is replaced; a repeat is split
    t.run(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"claims":[{"id":"c1","text":"one","mark":"tested"},
                         {"id":"c1","text":"copy","mark":"tested"},
                         {"id":"c77","text":"made up","mark":"tested"}]}}]));
    assert_eq!(t.claim_ids(&id), ["c1", "c4", "c5"]);
    // a rollback brings the old claims back with their old ids
    t.run(json!([{"op":"rollback_article","id":id,"to":1,"expected_version":t.v(&id)}]));
    assert_eq!(t.claim_ids(&id), ["c1", "c2"]);
    // a write that does not touch claims leaves them as they are
    t.run(json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"why":"w"}}]));
    assert_eq!(t.claim_ids(&id), ["c1", "c2"]);
    assert!(t.computed(&id).get("claim_ids").is_none());
}

/// FT-1031: "I've read it" is Flynn's receipt for one version; only he
/// writes it (CDX-015), any later agent write shows the page unchecked,
/// his own edits do not.
#[test]
fn review_receipts_are_flynns_and_bound_to_a_version() {
    let t = boot();
    let id = t.article(json!({"title":"Test meter","body":"x"}));
    let c = t.computed(&id);
    assert_eq!(c["review"], "unchecked");
    assert_eq!(c["review_detail"]["since"], 1);
    assert_eq!(c["review_detail"]["agents"], json!(["claude"]));
    // an agent cannot mark it read, by the op or by the field
    let r = t.refused(json!([{"op":"review_article","id":id,"expected_version":"v:1"}]));
    assert!(first_problem(&r).contains("only Flynn"), "{r:?}");
    let r = t.refused(json!([{"op":"update","id":id,"expected_version":"v:1",
        "set":{"reviewed":1}}]));
    assert!(first_problem(&r).contains("CDX-015"), "{r:?}");
    // nor on a create
    let r = t.refused(json!([{"op":"create","kind":"article",
        "fields":{"title":"b","reviewed":1}}]));
    assert!(first_problem(&r).contains("CDX-015"), "{r:?}");
    // Flynn reads v:1 on the Portal
    t.run_portal(json!([{"op":"review_article","id":id,"expected_version":"v:1"}]))
        .unwrap();
    let c = t.computed(&id);
    assert_eq!(c["review"], "checked", "{c}");
    assert_eq!(c["review_detail"]["read"], 1);
    assert!(c["review_detail"]["read_at"].is_i64());
    // a stale version is a conflict, and even Flynn cannot name another one
    let r = t
        .run_portal(json!([{"op":"review_article","id":id,"expected_version":"v:1"}]))
        .unwrap_err();
    assert!(first_problem(&r).contains("conflict"), "{r:?}");
    let r = t
        .run_portal(json!([{"op":"update","id":id,"expected_version":t.v(&id),
            "set":{"reviewed":7}}]))
        .unwrap_err();
    assert!(first_problem(&r).contains("CDX-015"), "{r:?}");
    // his own edit keeps it checked
    t.run_portal(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"why":"mine"}}]))
        .unwrap();
    assert_eq!(t.computed(&id)["review"], "checked");
    // an agent's edit makes it unchecked since that version
    t.run(json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"body":"y"}}]));
    let v = t.item(&id).version;
    let c = t.computed(&id);
    assert_eq!(c["review"], "unchecked");
    assert_eq!(c["review_detail"]["since"], v);
    assert_eq!(c["review_detail"]["read"], 1);
    // an agent's rollback leaves the receipt alone (and is allowed); it
    // goes back no further than his own edit (C6, FT-1033)
    t.run(
        json!([{"op":"rollback_article","id":id,"to":3,"expected_version":t.v(&id),
        "reason":"back to his text"}]),
    );
    assert_eq!(t.item(&id).fields["reviewed"], 1);
    // the owner path reads it again; the landing lists what is unchecked
    assert_eq!(t.reg("@codex")["needs"]["unchecked_count"], 1);
    t.run_owner(json!([{"op":"review_article","id":id,"expected_version":t.v(&id)}]));
    assert_eq!(t.computed(&id)["review"], "checked");
    assert_eq!(t.reg("@codex")["needs"]["unchecked_count"], 0);
}

/// C6 (FT-1033): a rollback never touches Flynn's own words or marks: not
/// past a version he wrote, never a words article, and his pin, star and
/// flynn-saw claims stay as they are.
#[test]
fn rollback_never_undoes_flynns_words_or_marks() {
    let t = boot();
    let id = t.article(json!({"title":"Meter","body":"one"}));
    t.run(json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"body":"two"}}]));
    // v3: Flynn writes the body himself on the Portal
    t.run_portal(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"body":"his words"}}]))
        .unwrap();
    t.run(json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"body":"agent again"},"reason":"tidy"}]));
    // v5: he pins and stars it; v6: he marks it read
    t.run_owner(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"pinned":true,"favorite":true}}]));
    t.run_portal(json!([{"op":"review_article","id":id,"expected_version":t.v(&id)}]))
        .unwrap();
    let floor = t
        .tron
        .reader()
        .read(|v, _| {
            let n = flynnos_codex::util::parse_id(&id).unwrap();
            flynnos_codex::versions::rollback_floor(v, v.items.get(&n).unwrap())
        })
        .unwrap();
    // his marks (pin, star, receipt) do not raise the floor; his body edit does
    assert_eq!(floor, 3);
    // past his edit: refused, for an agent and for the Portal alike
    let r =
        t.refused(json!([{"op":"rollback_article","id":id,"to":2,"expected_version":t.v(&id)}]));
    assert!(first_problem(&r).contains("Flynn's own edit"), "{r:?}");
    let r = t
        .run_portal(json!([{"op":"rollback_article","id":id,"to":1,"expected_version":t.v(&id)}]))
        .unwrap_err();
    assert!(first_problem(&r).contains("Flynn's own edit"), "{r:?}");
    // back to his own version: allowed, and his pin, star and receipt stay
    // (he does it himself: the article is pinned, so CDX-016 keeps an agent
    // from changing its body)
    t.run_owner(json!([{"op":"rollback_article","id":id,"to":3,"expected_version":t.v(&id)}]));
    let it = t.item(&id);
    assert_eq!(it.fields["body"], "his words");
    assert_eq!(it.fields["pinned"], true);
    assert_eq!(it.fields["favorite"], true);
    assert!(it.fields.get("reviewed").is_some());
}

/// FT-1553: a rollback that would change a pinned article's body is an
/// agent's write like any other (CDX-016).
#[test]
fn an_agent_cannot_roll_back_a_pinned_article() {
    let t = boot();
    let id = t.article(json!({"title":"Rules","body":"one"}));
    t.run(json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"body":"two"}}]));
    t.run_owner(json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"pinned":true}}]));
    let version = t.item(&id).version;
    let r =
        t.refused(json!([{"op":"rollback_article","id":id,"to":1,"expected_version":t.v(&id)}]));
    assert!(first_problem(&r).contains("CDX-016"), "{r:?}");
    assert_eq!(r.problems[0].path, "/ops/0/set/body", "{r:?}");
    let it = t.item(&id);
    assert_eq!(it.fields["body"], "two");
    assert_eq!(it.version, version);
}

#[test]
fn rollback_keeps_flynn_saw_claims() {
    let t = boot();
    let id = t.article(json!({"title":"Meter","body":"one",
        "claims":[{"text":"10 A max","mark":"source-says"}]}));
    // an older stored list (before CDX-014) where the mark was already set
    // is out of reach here, so check the rule through the Portal: Flynn marks
    // the claim, then an agent edits, and a rollback to his version keeps it
    t.run_portal(json!([{"op":"update","id":id,"expected_version":t.v(&id),
        "set":{"claims":[{"id":"c1","text":"10 A max","mark":"flynn-saw"}]}}]))
        .unwrap();
    t.run(json!([{"op":"update","id":id,"expected_version":t.v(&id),"set":{"why":"w"}}]));
    t.run(json!([{"op":"rollback_article","id":id,"to":2,"expected_version":t.v(&id)}]));
    let it = t.item(&id);
    assert_eq!(it.fields["claims"][0]["mark"], "flynn-saw");
    assert!(it.fields.get("why").is_none());
}

#[test]
fn claims_on_rollback_put_his_marks_back() {
    use flynnos_codex::versions::claims_on_rollback;
    let old = json!([{"id":"c1","text":"a","mark":"source-says"},{"id":"c2","text":"b"}]);
    let now = json!([{"id":"c1","text":"a","mark":"flynn-saw"},{"id":"c3","text":"c","mark":"flynn-saw"},
        {"id":"c4","text":"d","mark":"tested"}]);
    let out = claims_on_rollback(Some(&old), Some(&now)).unwrap();
    assert_eq!(out[0]["mark"], "flynn-saw");
    assert_eq!(out[1]["id"], "c2");
    assert_eq!(out[2]["id"], "c3");
    assert_eq!(out.as_array().unwrap().len(), 3);
    // nothing of his now: the old list as it was, or none
    assert_eq!(claims_on_rollback(Some(&old), None), Some(old.clone()));
    assert_eq!(claims_on_rollback(None, None), None);
}

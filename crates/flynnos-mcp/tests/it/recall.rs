//! FT-854: the `recall` regression set. Synthetic data only (RL-49): a
//! device called TABLE, its Codex page with an SD-card procedure, a ticket
//! that copies its script, noisy status updates and lowercase "table" prose.

use crate::common;
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Done, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

const CODE: &str = "```sh\n# write the card; it asks for the owner's password\n./write-card.sh --target TABLE --verify\n```";

struct Rig {
    core: Core<MemStore>,
    clock: Arc<ManualClock>,
    n: std::cell::Cell<u32>,
}

fn rig() -> Rig {
    let zone = HomeZone::default();
    let clock = Arc::new(ManualClock::new(1_796_472_000_000));
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    );
    Rig {
        core,
        clock,
        n: std::cell::Cell::new(0),
    }
}

impl Rig {
    fn call(&self, name: &str, args: Value) -> (Value, bool) {
        let r = self
            .core
            .call(name, args.as_object().cloned(), &common::agent("desk-a"));
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            r.is_error.unwrap_or(false),
        )
    }

    fn ok(&self, name: &str, args: Value) -> Value {
        let (v, err) = self.call(name, args);
        assert!(!err, "{name} failed: {v}");
        v
    }

    /// Plan, then apply, one op.
    fn write(&self, op: Value) -> Value {
        self.n.set(self.n.get() + 1);
        self.clock.advance(60_000);
        let p = self.ok("plan", json!({"ops": [op]}));
        self.ok(
            "apply",
            json!({"plan_id": p["plan_id"],
                "idempotency_key": format!("k-recall-{:04}", self.n.get())}),
        )
    }

    /// One create; its id.
    fn create(&self, kind: &str, fields: Value) -> String {
        let r = self.write(
            json!({"op": "create", "kind": kind, "fields": fields, "reason": "synthetic tag"}),
        );
        common::first_created(&r)
    }

    fn link(&self, from: &str, to: &str) {
        self.write(json!({"op": "link", "from": from, "type": "relates", "to": to}));
    }

    fn recall(&self, args: Value) -> Value {
        self.ok("recall", args)
    }
}

/// The synthetic world: TABLE, its page, a copying ticket, noise.
fn world() -> (Rig, String, String) {
    let r = rig();
    let dv = r.create(
        "device",
        json!({"name": "TABLE", "job": "the synthetic workbench", "system": "Synthetic Linux",
            "addresses": ["table.example"]}),
    );
    let body = format!(
        "# TABLE\n\nThe synthetic workbench, device {dv}. Often switched off.\n\n\
         ## What it is\n- A small board computer.\n- Starts from a 32 GB microSD card.\n\n\
         ## Fresh SD card\nWrite a fresh card on the laptop with the adapter, then check it.\n\n{CODE}\n\n\
         After writing, put the card in TABLE and switch it on.\n\n\
         ## What did not work\n- Using the board itself as a card reader.\n"
    );
    let cdx = r.create(
        "article",
        json!({"title": "TABLE: device page", "type": "reference", "body": body,
            "tags": ["devices"]}),
    );
    r.link(&cdx, &dv);
    // a ticket that copies the card script: a strong competitor
    r.create(
        "task",
        json!({"subject": "Card writer for the second box (copy of the TABLE script)",
            "body": "Copy write-table-sd.sh with a size check for this SD card and the same checks (SD protocol, verify after writing)."}),
    );
    // lowercase table in prose: not the device
    r.create(
        "task",
        json!({"subject": "Fix the readings table layout",
            "body": "The table of readings wraps badly; make the table scroll."}),
    );
    // noisy status updates naming TABLE
    for (t, b) in [
        (
            "Bench day",
            "**Done**\n- TABLE was off all day.\n- The readings table was tidied.\n\n**Next**\n- Look at TABLE again tomorrow.",
        ),
        (
            "Quiet morning",
            "**Done**\n- TABLE answered after a restart.\n- Nothing else changed.",
        ),
        (
            "Card trouble",
            "**Done**\n- The SD card adapter for the laptop is missing; TABLE waits.",
        ),
    ] {
        r.create("status_update", json!({"title": t, "body": b}));
    }
    (r, dv, cdx)
}

#[test]
fn the_codex_page_is_the_top_hit_for_table_sd_card() {
    let (r, dv, cdx) = world();
    for q in ["TABLE SD card", "the TABLE SD card thing"] {
        let out = r.recall(json!({"query": q}));
        let hits = out["hits"].as_array().unwrap();
        assert_eq!(hits[0]["ref"], json!(cdx), "{q}: {out:#}");
        assert_eq!(hits[0]["kind"], "article");
        assert_eq!(hits[0]["anchor"], "fresh-sd-card", "{out:#}");
        assert_eq!(hits[0]["state"], "current");
        assert_eq!(hits[0]["outside_data"], false);
        assert!(hits[0]["reason"].as_str().unwrap().contains(&dv), "{out:#}");
        assert_eq!(
            out["next"],
            json!({"tool": "get", "arguments": {"ids": [cdx], "view": "full"}})
        );
        let res = &out["resolved"][0];
        assert_eq!(
            (&res["name"], &res["id"], &res["method"]),
            (&json!("TABLE"), &json!(dv), &json!("name"))
        );
        assert_eq!(out["coverage"]["index_current"], true);
        assert_eq!(out["coverage"]["index_seq"], out["coverage"]["ledger_head"]);
    }
    // procedure puts Codex first too
    let out = r.recall(json!({"query": "TABLE SD card", "intent": "procedure"}));
    assert_eq!(out["intent"], "procedure");
    assert_eq!(out["hits"][0]["ref"], json!(cdx));
}

#[test]
fn a_code_block_is_never_cut() {
    let (r, _, cdx) = world();
    let out = r.recall(json!({"query": "TABLE write card verify"}));
    let hit = &out["hits"][0];
    assert_eq!(hit["ref"], json!(cdx), "{out:#}");
    let ex = hit["excerpt"].as_str().unwrap();
    assert!(ex.contains(CODE), "the fence must come whole: {ex}");
    assert_eq!(ex.matches("```").count() % 2, 0, "{ex}");
}

#[test]
fn lowercase_table_is_not_the_device() {
    let (r, dv, _) = world();
    // the name only: what links to or names TABLE, never the layout ticket
    let out = r.recall(json!({"query": "TABLE", "limit": 20, "budget_tokens": 20000}));
    let titles: Vec<&str> = out["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["title"].as_str().unwrap())
        .collect();
    assert!(
        !titles.contains(&"Fix the readings table layout"),
        "{titles:?}"
    );
    assert!(titles.contains(&"TABLE: device page"), "{titles:?}");
    // a lowercase question does not resolve; it is shown as a guess only
    let out = r.recall(json!({"query": "table layout"}));
    let res = &out["resolved"][0];
    assert_eq!(
        (&res["name"], &res["method"], &res["used"]),
        (&json!("table"), &json!("guess"), &json!(false)),
        "{out:#}"
    );
    assert!(res.get("id").is_none());
    assert_eq!(res["candidates"], json!([dv]));
    assert_eq!(out["hits"][0]["title"], "Fix the readings table layout");
    assert!(
        !out["hits"][0]["reason"].as_str().unwrap().contains(&dv),
        "{out:#}"
    );
}

#[test]
fn coverage_counts_status_updates_honestly() {
    let (r, _, _) = world();
    let out = r.recall(json!({"query": "laptop adapter script"}));
    let su = out["coverage"]["status_updates_matched"].as_u64().unwrap();
    assert_eq!(su, 1, "only Card trouble names the laptop adapter: {out:#}");
    let out = r.recall(json!({"query": "flamingo"}));
    assert_eq!(out["coverage"]["status_updates_matched"], 0);
    assert_eq!(out["hits"], json!([]));
    assert!(out.get("next").is_none());
    let out = r.recall(json!({"query": "verify", "kinds": ["codex", "ticket"]}));
    assert_eq!(out["coverage"]["status_updates_matched"], 0);
    assert_eq!(out["coverage"]["kinds"], json!(["codex", "ticket"]));
    // status updates are history, and rank under the page that names TABLE
    let out = r.recall(json!({"query": "TABLE", "kinds": ["status_update"]}));
    assert_eq!(out["coverage"]["status_updates_matched"], 3);
    assert!(
        out["hits"]
            .as_array()
            .unwrap()
            .iter()
            .all(|h| h["state"] == "historical" && h["kind"] == "status_update")
    );
}

#[test]
fn the_index_follows_new_writes() {
    let (r, _, _) = world();
    let out = r.recall(json!({"query": "heatsink"}));
    assert_eq!(out["hits"], json!([]));
    let id = r.create(
        "article",
        json!({"title": "Cooling notes", "body": "## Heatsink\nUse the small heatsink."}),
    );
    let out = r.recall(json!({"query": "heatsink"}));
    assert_eq!(out["hits"][0]["ref"], json!(id), "{out:#}");
    assert_eq!(out["coverage"]["index_current"], true);
    // a comment is its own passage, anchored by its number
    r.ok(
        "comment",
        json!({"id": id, "body": "The fan is quieter than the heatsink alone.", "idempotency_key": "k-recall-c001"}),
    );
    let out = r.recall(json!({"query": "fan quieter", "kinds": ["comment"]}));
    assert_eq!(out["hits"][0]["kind"], "comment", "{out:#}");
    assert!(out["hits"][0]["anchor"].as_str().unwrap().starts_with('c'));
}

#[test]
fn budget_limit_cursor_and_later_intents() {
    let (r, _, _) = world();
    let out = r.recall(json!({"query": "TABLE", "limit": 2}));
    assert_eq!(out["hits"].as_array().unwrap().len(), 2);
    assert_eq!(out["coverage"]["truncated"], true);
    let cur = out["coverage"]["next_cursor"].as_str().unwrap().to_owned();
    assert_eq!(cur, "rc:2");
    let next = r.recall(json!({"query": "TABLE", "limit": 2, "cursor": cur}));
    assert_ne!(next["hits"][0]["ref"], out["hits"][0]["ref"]);
    // a tiny budget: the first hit whole, the rest as ids only
    let out = r.recall(json!({"query": "TABLE", "budget_tokens": 200}));
    let shown = out["hits"].as_array().unwrap().len();
    let more = out["more"].as_array().unwrap();
    assert!(shown >= 1 && !more.is_empty(), "{out:#}");
    assert!(
        more.iter()
            .all(|m| m["ref"].is_string() && m.get("excerpt").is_none())
    );
    assert_eq!(out["coverage"]["truncated"], true);
    // intents not built yet answer as general, and say so
    let out = r.recall(json!({"query": "TABLE", "intent": "precedent"}));
    assert_eq!(out["intent"], "general");
    assert!(out["note"].as_str().unwrap().contains("not built yet"));
    // bad input names the argument
    let (e, err) = r.call("recall", json!({"query": "x", "since": "last week"}));
    assert!(err);
    assert_eq!(e["error"]["argument"], "/since");
    let (e, err) = r.call("recall", json!({"query": "x", "kinds": ["device"]}));
    assert!(err);
    assert_eq!(e["error"]["argument"], "/kinds/0");
    // FT-1078: a capital or a stray space names the kind it meant
    for bad in ["Task", "task ", " Ticket"] {
        let (e, err) = r.call("recall", json!({"query": "x", "kinds": [bad]}));
        assert!(err, "{bad}");
        assert_eq!(e["error"]["argument"], "/kinds/0", "{e}");
        let m = e["error"]["message"].as_str().unwrap();
        assert!(m.contains("did you mean"), "{bad}: {m}");
        assert!(
            m.contains(&format!("{:?}", bad.trim().to_lowercase())),
            "{m}"
        );
    }
}

#[test]
fn unconfirmed_assets_and_hidden_links_stay_out() {
    let (r, dv, cdx) = world();
    // an asset an agent suggested is unconfirmed: not a name recall knows
    r.create("asset", json!({"name": "LATHE", "type": "tool"}));
    let out = r.recall(json!({"query": "LATHE"}));
    assert!(
        out["resolved"]
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x.get("id").is_none()),
        "{out:#}"
    );
    // a voided ticket and a person linked to the page are never shown
    let gone = r.create("task", json!({"subject": "Synthetic scratch task"}));
    r.link(&gone, &cdx);
    let v = r.ok("get", json!({"ids": [gone.clone()]}))["items"][0]["v"].clone();
    r.write(json!({"op": "void", "id": gone, "expected_version": v, "reason": "synthetic check"}));
    let pe = r.create("person", json!({"full_name": "Synthetic Person"}));
    r.link(&pe, &cdx);
    let out = r.recall(json!({"query": "TABLE SD card"}));
    assert_eq!(out["hits"][0]["ref"], json!(cdx), "{out:#}");
    let rel = out["hits"][0]["related"].as_array().unwrap();
    assert!(rel.contains(&json!(dv)), "{out:#}");
    assert!(
        !rel.contains(&json!(gone)) && !rel.contains(&json!(pe)),
        "{out:#}"
    );
}

/// FT-867 (Notes N8): recall indexes notes. A word that is only in one
/// note finds that note first, labelled with its author; an archived note
/// is still found and marked; `kinds: ["note"]` searches notes only.
#[test]
fn a_word_only_in_one_note_finds_that_note_first_with_its_author() {
    let (r, _, _) = world();
    let nt = r.create(
        "note",
        json!({"body": "Shed plan\n- [ ] buy the quillback hinges\n- [ ] paint", "for": "flynn"}),
    );
    let ft = r.create("task", json!({"subject": "Synthetic shed door"}));
    let out = r.ok("recall", json!({"query": "quillback hinges"}));
    let hit = &out["hits"][0];
    assert_eq!(hit["ref"], json!(nt), "{out}");
    assert_eq!(hit["kind"], "note", "{out}");
    assert_eq!(hit["author"], "desk-a", "{out}");
    assert_eq!(hit["title"], "Shed plan", "{out}");
    assert!(
        out["coverage"]["kinds"]
            .as_array()
            .unwrap()
            .contains(&json!("note")),
        "{out}"
    );
    // a ticket hit carries no author
    let out = r.ok("recall", json!({"query": "synthetic shed door"}));
    let t = out["hits"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["ref"] == json!(ft))
        .cloned()
        .unwrap_or_default();
    assert!(t.get("author").is_none(), "{out}");
    // only notes
    let out = r.ok("recall", json!({"query": "quillback", "kinds": ["note"]}));
    assert!(
        out["hits"]
            .as_array()
            .unwrap()
            .iter()
            .all(|h| h["kind"] == "note"),
        "{out}"
    );
    // archived: still found, marked
    let v = r.ok("get", json!({"ids": [nt]}))["items"][0]["v"].clone();
    r.write(json!({"op": "update", "id": nt, "expected_version": v, "set": {"archived": true}}));
    let out = r.ok("recall", json!({"query": "quillback hinges"}));
    assert_eq!(out["hits"][0]["ref"], json!(nt), "{out}");
    assert_eq!(out["hits"][0]["state"], "archived", "{out}");
}

#[test]
fn typos_starts_of_words_ids_and_titles() {
    let r = rig();
    let task = |subject: &str, body: &str| {
        r.create(
            "task",
            json!({"subject": subject, "body": body, "category": "unsorted",
                "tags": ["synthetic", "test"], "priority": "low"}),
        )
    };
    let tentacle = task("synthetic Tentacle reports", "It sends a heartbeat.");
    let sok = task("synthetic SOK battery", "Charges overnight.");
    let other = task("synthetic platform", "IsoKron, IsoKron and IsoKron again.");
    let first = |q: &str| {
        let out = r.recall(json!({"query": q}));
        out["hits"][0]["ref"].as_str().unwrap_or("").to_owned()
    };
    assert_eq!(first("tentacel"), tentacle, "a typo");
    assert_eq!(first("Tentac"), tentacle, "the start of a word");
    assert_eq!(first("synthetic heartbeat"), tentacle, "two words");
    let spaced = sok.to_lowercase().replace('-', " ");
    assert_eq!(first(&spaced), sok, "an id with a space");
    assert_eq!(first(&sok.to_lowercase()), sok, "an id in lower case");
    let out = r.recall(json!({"query": "SOK"}));
    assert_eq!(out["hits"][0]["ref"], sok.as_str(), "{out}");
    assert!(
        out["hits"]
            .as_array()
            .is_some_and(|h| h.iter().all(|h| h["ref"] != other.as_str())),
        "a word inside another word does not match: {out}"
    );
}

/// FT-2023: a day in order, read-only: the decision record, his words from a
/// comment, the update, and the tickets closed and opened.
#[test]
fn a_timeline_is_a_day_in_order() {
    let r = rig();
    let day = HomeZone::default().date(1_796_472_000_000);
    let ticket = r.create(
        "task",
        json!({"subject": "Synthetic lamp", "tags": ["x", "y"]}),
    );
    r.write(json!({"op": "comment", "id": ticket,
        "body": format!("Flynn {day} 09:00: \"make it blue\"")}));
    r.create(
        "status_update",
        json!({"title": "Lamp day", "body": "synthetic"}),
    );
    r.create(
        "decision",
        json!({"title": "Lamps are blue", "status": "decided", "decided_at": day,
            "words": "blue please", "words_label": "relayed"}),
    );
    r.write(json!({"op": "close", "id": ticket, "expected_version": "v:1"}));
    let types = |v: &Value| -> Vec<String> {
        v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["type"].as_str().unwrap().to_owned())
            .collect()
    };
    let asked = json!({"query": "day", "intent": "timeline", "since": day, "until": day});
    let out = r.recall(asked);
    assert_eq!(
        types(&out),
        ["decision", "said", "update", "closed", "opened"],
        "{out}"
    );
    assert_eq!(out["entries"][1]["source"], "from a comment");
    assert_eq!(out["entries"][1]["text"], "\"make it blue\"");
    // every word of another query must be in an entry
    let out = r.recall(json!({"query": "lamp day", "intent": "timeline", "until": day}));
    assert_eq!(types(&out), ["update"], "{out}");
    // the rest of a cut answer is behind the cursor
    let out = r.recall(json!({"query": "day", "intent": "timeline", "until": day, "limit": 2}));
    assert_eq!(out["next_cursor"], "rc:2");
}

/// FT-2023: one part across updates, and an update with no such heading is
/// said to have none.
#[test]
fn a_timeline_gives_one_part_of_each_update() {
    let r = rig();
    let day = HomeZone::default().date(1_796_472_000_000);
    r.create(
        "status_update",
        json!({"title": "one", "body": "**Blocked**\n- the lamp\n**Next**\n- paint"}),
    );
    r.create(
        "status_update",
        json!({"title": "two", "body": "nothing to head"}),
    );
    let out = r.recall(json!({"query": "part:blocked", "intent": "timeline", "until": day}));
    assert_eq!(
        out["part"],
        json!({"name": "blocked", "updates": 2, "had": 1})
    );
    assert_eq!(out["entries"][0]["text"], "- the lamp");
    assert_eq!(out["entries"][1]["had"], false, "{out}");
    let (_, err) = r.call(
        "recall",
        json!({"query": "part:blockd", "intent": "timeline"}),
    );
    assert!(err);
}

/// FT-2023: the day view hides what the rest of recall hides: a comment on a
/// person (RL-53) or on a mark gives no entry, whatever its shape. A batched
/// comment op refuses such a record; the one-comment door does not, so such
/// comments can exist.
#[test]
fn regression_2023_a_timeline_shows_no_comment_of_a_person_or_mark() {
    let r = rig();
    let day = HomeZone::default().date(1_796_472_000_000);
    let quote = format!("Flynn {day} 09:00: \"synthetic words\"");
    let pe = r.create("person", json!({"full_name": "Synthetic Person"}));
    r.ok(
        "comment",
        json!({"id": pe, "body": quote, "idempotency_key": "k-recall-person"}),
    );
    let merged = r.core.call(
        "comment",
        json!({"id": pe, "body": "merged in a synthetic change",
            "idempotency_key": "k-recall-merged"})
        .as_object()
        .cloned(),
        &common::agent("periscope"),
    );
    assert!(!merged.is_error.unwrap_or(false), "{merged:?}");
    // a mark is Flynn's to write, and so is a comment on it
    let flynn = Principal::web_human("flynn", "portal:s-test-1");
    let ops = json!([{"op": "create", "kind": "mark", "fields": {
        "target": "gem:item-kind/bug", "style": "yellow", "quote": "synthetic"}}]);
    let made = r.core.tron.apply_inline(&flynn, &ops, "k-recall-mark-1");
    assert!(matches!(made, Ok(Done::Applied(_))), "{ops}");
    let mark = r.core.tron.reader().read(|v, _| {
        v.items
            .values()
            .find(|i| i.kind == "mark")
            .map(|i| i.id)
            .unwrap()
    });
    let said = r.core.tron.comment(&flynn, mark, &quote, "k-recall-mark-2");
    assert!(matches!(said, Ok(Done::Applied(_))));
    let out = r.recall(json!({"query": "day", "intent": "timeline", "until": day}));
    assert_eq!(out["counts"], json!({}), "{out}");
    assert_eq!(out["entries"], json!([]), "{out}");
}

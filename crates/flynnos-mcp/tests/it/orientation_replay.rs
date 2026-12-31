//! Ledger lane 2J (FT-1913): the proof. The ten orientation failures of design
//! section 4.1 and the worked examples 4.6 and 4.7, replayed end to end
//! through the tools a session really calls. Spawn, restart, takeover and
//! return included.
//!
//! Every word is invented: the pushes are in `tests/fixtures/orientation/`,
//! one file for each failure.
//!
//! Every pack read here is held to the pack budget ([`World::pack`]).
//!
//! The lanes each part leans on are marked `needs lane X` where they are used.

use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::brief::BriefCfg;
use flynnos_mcp::journal::{Journal, Kind, Note};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::gate::GateMode;
use flynnos_sextant::rules::{OwnerToken, Provenance, RuleRow, RuleSource, RuleStrength};
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Tron, TronConfig};

use disc_store_file::MemStore;
use serde_json::{Value, json};
use std::cell::Cell;
use std::sync::{Arc, Mutex};

const FIXTURES: [&str; 10] = [
    include_str!("../fixtures/orientation/01-summary-lost.json"),
    include_str!("../fixtures/orientation/02-restart.json"),
    include_str!("../fixtures/orientation/03-scope-cut.json"),
    include_str!("../fixtures/orientation/04-stale-fact.json"),
    include_str!("../fixtures/orientation/05-same-files.json"),
    include_str!("../fixtures/orientation/06-status-prose.json"),
    include_str!("../fixtures/orientation/07-answers-in-comments.json"),
    include_str!("../fixtures/orientation/08-noise.json"),
    include_str!("../fixtures/orientation/09-friction-notes.json"),
    include_str!("../fixtures/orientation/10-why-waiting.json"),
];

/// The pack's budget, by the estimate `brief` itself uses.
const PACK_TOKENS: f64 = 1500.0;
const CHARS_PER_TOKEN: f64 = 2.19;

const MODEL: &str = "claude-sonnet-5-6";
const SAFETY: [&str; 3] = [
    "Never touch the test pump.",
    "Never delete a toy record.",
    "Ask before spending a token.",
];
const MINUTE: i64 = 60_000;
/// Past the 15 minute lease of a claim, and past the silence that lets a new
/// session take an order over.
const LAPSE: i64 = 16 * MINUTE;

fn fixture(failure: usize) -> Value {
    let f: Value = serde_json::from_str(FIXTURES[failure - 1]).expect("a fixture");
    assert_eq!(f["failure"], failure, "{f}");
    f
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_else(|| panic!("no {key} in {v}"))
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key]
        .as_array()
        .unwrap_or_else(|| panic!("no list {key} in {v}"))
}

/// The strings of a list of strings.
fn strings(v: &Value) -> Vec<&str> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

struct Rules;

impl RuleSource for Rules {
    fn rules(&self, _view: &flynnos_items::View) -> Vec<RuleRow> {
        let owner = Provenance::Owner(OwnerToken::mint());
        let mk = |id: &str, s: RuleStrength, scope: &str, words: &str| {
            RuleRow::from_owner(&owner, id, s, scope, words, "F-1").expect("an owner rule builds")
        };
        let mut out: Vec<RuleRow> = SAFETY
            .iter()
            .enumerate()
            .map(|(i, words)| mk(&format!("RL-{}", i + 1), RuleStrength::Safety, "all", words))
            .collect();
        out.push(mk(
            "RL-20",
            RuleStrength::Must,
            "code",
            "Run the toy tests on the toy runner.",
        ));
        out.push(mk(
            "RL-21",
            RuleStrength::Should,
            "pm",
            "Report in plain words.",
        ));
        out
    }
}

#[derive(Default)]
struct Notes(Mutex<Vec<Note>>);

impl Journal for Notes {
    fn note(&self, line: Note) {
        self.0.lock().unwrap().push(line);
    }
}

/// One session: who calls, and its handle.
#[derive(Clone)]
struct Agent {
    who: Ident,
    sid: String,
}

/// One answer: the structured part, the first text block, the footer (the last
/// block), and whether it is an error.
struct Answer {
    sc: Value,
    body: String,
    footer: String,
    all: String,
    error: bool,
}

struct World {
    core: Core<MemStore>,
    tron: Arc<Tron<MemStore>>,
    ops: MemOpStore,
    clock: Arc<ManualClock>,
    notes: Arc<Notes>,
    keys: Cell<u32>,
}

fn core_over(
    tron: &Arc<Tron<MemStore>>,
    ops: &MemOpStore,
    clock: &Arc<ManualClock>,
    notes: &Arc<Notes>,
) -> Core<MemStore> {
    let sx = Sextant::open(
        Box::new(ops.clone()),
        clock.clone(),
        Arc::new(CounterRng::default()),
        SextantConfig::default(),
    )
    .expect("the sextant opens");
    let mut cfg = BriefCfg::default();
    cfg.gate = GateMode::Warn;
    cfg.rules = Arc::new(Rules);
    Core::new(
        tron.clone(),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
    .with_sextant(Arc::new(sx))
    .with_brief_cfg(cfg)
    .with_journal(notes.clone())
}

fn world() -> World {
    let clock = Arc::new(ManualClock::new(1_796_472_000_000));
    let tron = Arc::new(
        Tron::boot(
            MemStore::new(),
            flynnos_mcp::default_plugins(&HomeZone::default()).expect("the plugins load"),
            TronConfig::default(),
            clock.clone(),
            Arc::new(CounterRng::default()),
        )
        .expect("the kernel boots"),
    );
    let ops = MemOpStore::new(clock.clone());
    let notes = Arc::new(Notes::default());
    World {
        core: core_over(&tron, &ops, &clock, &notes),
        tron,
        ops,
        clock,
        notes,
        keys: Cell::new(0),
    }
}

fn ident(name: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: name.into(),
            session: format!("{name}-conn"),
        }),
        door: Door::Local,
        scopes: None,
    }
}

impl World {
    /// The service restarts: the ledger and the session store stay, what was
    /// only in memory is gone.
    fn restart(&mut self) {
        self.clock.advance(MINUTE);
        self.core = core_over(&self.tron, &self.ops, &self.clock, &self.notes);
    }

    fn key(&self) -> String {
        self.keys.set(self.keys.get() + 1);
        format!("k-replay-{:05}", self.keys.get())
    }

    fn raw(&self, who: &Ident, tool: &str, args: Value) -> Answer {
        let r = self.core.call(tool, args.as_object().cloned(), who);
        let sc = r.structured_content.clone().unwrap_or(Value::Null);
        let blocks: Vec<String> = r
            .content
            .iter()
            .filter_map(|c| c.as_text())
            .map(|t| t.text.clone())
            .collect();
        Answer {
            body: blocks.first().cloned().unwrap_or_default(),
            footer: blocks.last().cloned().unwrap_or_default(),
            all: format!("{sc}{}", blocks.join("\n")),
            error: r.is_error == Some(true),
            sc,
        }
    }

    /// A call of `a`, with its handle.
    fn call(&self, a: &Agent, tool: &str, mut args: Value) -> Answer {
        args["session"] = json!(a.sid);
        self.raw(&a.who, tool, args)
    }

    fn ok(&self, a: &Agent, tool: &str, args: Value) -> Answer {
        let r = self.call(a, tool, args);
        assert!(!r.error, "{tool}: {}", r.all);
        r
    }

    /// A new session with no order.
    fn session(&self, name: &str) -> Agent {
        let who = ident(name);
        let r = self.raw(&who, "brief", json!({}));
        assert!(!r.error, "{}", r.all);
        let sid = text(&r.sc, "session").to_owned();
        Agent { who, sid }
    }

    /// A `brief` that answers with a wake pack: within the budget, with every
    /// safety rule in full.
    fn pack(&self, who: &Ident, args: Value) -> Value {
        // needs lane 2G: the pack
        let r = self.raw(who, "brief", args);
        assert!(!r.error, "{}", r.all);
        let tokens = r.body.len() as f64 / CHARS_PER_TOKEN;
        assert!(tokens <= PACK_TOKENS, "{tokens} tokens: {}", r.body);
        assert!(r.sc.get("over_budget").is_none(), "{}", r.body);
        let rules = r.sc["rules"].to_string();
        for words in SAFETY {
            assert!(rules.contains(words), "a safety rule was cut: {}", r.body);
        }
        r.sc
    }

    /// The pack of a session that is bound already.
    fn wake(&self, a: &Agent) -> Value {
        self.pack(&a.who, json!({"session": a.sid}))
    }

    /// A new session that starts from a work order's prompt.
    fn spawn(&self, name: &str, order: &str) -> (Agent, Value) {
        let who = ident(name);
        let pack = self.pack(&who, json!({"work": order, "model": MODEL}));
        let sid = text(&pack, "session").to_owned();
        (Agent { who, sid }, pack)
    }

    fn write(&self, a: &Agent, ops: Value) -> Answer {
        let p = self.ok(a, "plan", json!({"ops": ops}));
        self.ok(
            a,
            "apply",
            json!({"plan_id": p.sc["plan_id"], "idempotency_key": self.key()}),
        )
    }

    fn apply(&self, a: &Agent, ops: Value) -> Answer {
        self.ok(
            a,
            "apply",
            json!({"ops": ops, "idempotency_key": self.key()}),
        )
    }

    fn item(&self, a: &Agent, id: &str) -> Value {
        self.ok(a, "get", json!({"ids": [id], "view": "full"})).sc["items"][0].clone()
    }

    fn version(&self, a: &Agent, id: &str) -> Value {
        self.item(a, id)["v"].clone()
    }

    fn fields(&self, a: &Agent, id: &str) -> Value {
        self.item(a, id)["fields"].clone()
    }

    fn registry(&self, a: &Agent, id: &str) -> Value {
        self.ok(a, "get", json!({"ids": [id]})).sc["items"][0]["fields"].clone()
    }

    /// `accept_handoff` with what was understood; the claim of the ticket
    /// that comes with it, as `{id, token}`.
    fn accept(&self, a: &Agent, order: &str) -> Value {
        // needs lane 1B: `understood` and the retake
        let v = self.version(a, order);
        let r = self.write(
            a,
            json!([{"op":"accept_handoff","id":order,"expected_version":v,
                "understood":"I do the lines of this order and nothing else"}]),
        );
        // needs lane 2I (and W0b to call it): the accept takes the claim
        let c = &r.sc["data"]["order_claims"][0];
        assert_eq!(c["claimed"], true, "{}", r.all);
        json!({"id": c["claim"], "token": c["token"]})
    }

    fn release(&self, a: &Agent, claim: &Value, disposition: &str, wake: Value) -> Answer {
        let mut args = json!({"claim": claim["id"], "token": claim["token"],
            "disposition": disposition, "idempotency_key": self.key()});
        if !wake.is_null() {
            args["wake"] = wake;
        }
        self.call(a, "release", args)
    }

    /// The plan of a `return_work`.
    fn plan_return(&self, a: &Agent, order: &str, result: &str, lines: Value) -> Answer {
        // needs lane 1B: `return_work`
        let v = self.version(a, order);
        self.call(
            a,
            "plan",
            json!({"ops":[{"op":"return_work","id":order,"expected_version":v,
                "result":result,"lines":lines}]}),
        )
    }

    fn give_back(&self, a: &Agent, order: &str, result: &str, lines: Value) {
        let p = self.plan_return(a, order, result, lines);
        assert!(!p.error, "{}", p.all);
        self.ok(
            a,
            "apply",
            json!({"plan_id": p.sc["plan_id"], "idempotency_key": self.key()}),
        );
    }

    /// The receipts' free-form keys.
    fn blobs(&self) -> Vec<Value> {
        self.core
            .store
            .read(|v, _| v.journal.values().map(|j| j.blob.clone()).collect())
    }
}

/// A push as a fixture describes it: the lead bound to its own order on the
/// epic, one ticket and one work order for each helper.
struct Push {
    lead: Agent,
    epic: String,
    lead_order: String,
    harness: String,
    tickets: Vec<String>,
    orders: Vec<String>,
    /// The answer to the write of each helper's order.
    issued: Vec<Value>,
}

fn push(w: &World, f: &Value) -> Push {
    push_orders(w, f, false)
}

/// [`push`]; with `bare` the helpers' orders name only their ticket, role,
/// model, objective and paths, and lane 1A fills what the record requires.
fn push_orders(w: &World, f: &Value, bare: bool) -> Push {
    let lead = w.session("lead");
    let helpers = f["helpers"].as_u64().expect("helpers") as usize;
    let tickets = list(f, "tickets");
    let pick = |i: usize| &tickets[i % tickets.len()];

    let mut ops = vec![json!({"op":"create","kind":"epic","as":"$e",
        "fields":{"subject":f["epic"]["subject"],"orders":f["epic"]["orders"]}})];
    for i in 0..helpers {
        let t = pick(i);
        let subject = if i < tickets.len() {
            text(t, "subject").to_owned()
        } else {
            format!("{} {}", text(t, "subject"), i + 1)
        };
        let lines: Vec<Value> = strings(&t["acceptance"])
            .into_iter()
            .map(|l| json!({"text": l, "done": false}))
            .collect();
        ops.push(
            json!({"op":"create","kind":"build","as":format!("$t{i}"),"parent":"$e",
            "fields":{"subject":subject,"acceptance":lines,"status":"doing"}}),
        );
    }
    let made = w.write(&lead, Value::Array(ops));
    let ids: Vec<String> = strings(&made.sc["data"]["created_ids"])
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(ids.len(), helpers + 1, "{}", made.all);
    let (epic, tickets_made) = (ids[0].clone(), ids[1..].to_vec());

    let made = w.apply(
        &lead,
        json!([{"op":"create","kind":"handoff","item":epic,"role":"pm",
            "objective":"Lead this push","receiver":"pm",
            "remaining":["Every order of the push is returned"]}]),
    );
    let lead_order = made.sc["data"]["created_ids"][0]
        .as_str()
        .unwrap_or_else(|| panic!("{}", made.all))
        .to_owned();
    let harness = format!("harness-lead-{}", f["failure"]);
    let pack = w.pack(
        &lead.who,
        json!({"session": lead.sid, "work": lead_order, "client_session": harness}),
    );
    assert_eq!(pack["session"], lead.sid.as_str(), "{pack}");

    let mut orders = Vec::new();
    let mut issued = Vec::new();
    for (i, ticket) in tickets_made.iter().enumerate() {
        let t = pick(i);
        // needs lane 1A: the order is filled from its ticket
        let mut op = json!({"op":"create","kind":"handoff","item":ticket,"role":"builder",
            "model":MODEL,"objective":t["subject"]});
        if !list(t, "paths").is_empty() {
            op["paths"] = t["paths"].clone();
        }
        if !bare {
            // the record requires both; the done-lines are the ticket's
            op["receiver"] = json!("builder");
            op["remaining"] = t["acceptance"].clone();
        }
        let r = w.apply(&lead, json!([op]));
        orders.push(
            r.sc["data"]["created_ids"][0]
                .as_str()
                .unwrap_or_else(|| panic!("{}", r.all))
                .to_owned(),
        );
        issued.push(r.sc["data"].clone());
    }
    Push {
        lead,
        epic,
        lead_order,
        harness,
        tickets: tickets_made,
        orders,
        issued,
    }
}

/// The row of the lead's desk for `order`.
fn desk_row<'a>(pack: &'a Value, order: &str) -> &'a str {
    // needs lane 2E: `desk`
    strings(&pack["desk"]["rows"])
        .into_iter()
        .find(|r| r.split(' ').next() == Some(order))
        .unwrap_or_else(|| panic!("no desk row for {order}: {pack}"))
}

/// The ten pushes, each woken as its lead and as a helper: every pack fits and
/// keeps the safety rules ([`World::pack`]), and names the work it is for.
#[test]
fn every_fixtures_wake_packs_fit_the_budget() {
    for n in 1..=FIXTURES.len() {
        let w = world();
        let f = fixture(n);
        let p = push(&w, &f);
        let pm = w.wake(&p.lead);
        assert_eq!(pm["card"]["work"], p.lead_order.as_str(), "{n}: {pm}");
        assert_eq!(pm["card"]["role"], "pm", "{n}: {pm}");
        let (helper, pack) = w.spawn("helper", &p.orders[0]);
        assert_eq!(pack["card"]["ticket"], p.tickets[0].as_str(), "{n}: {pack}");
        assert_ne!(helper.sid, p.lead.sid);
        for part in ["desk", "said", "waiting_on_flynn"] {
            assert!(
                pack.get(part).is_none(),
                "{n}: {part} is the lead's: {pack}"
            );
        }
    }
}

/// 4.1 failure 1: the context was summarised and the working agreement was
/// lost. The harness id alone gets it back: safety rules in full, the push's
/// orders, every helper and the owner's words.
#[test]
fn failure_01_a_summarised_lead_gets_its_working_agreement_back() {
    let w = world();
    let f = fixture(1);
    let p = push(&w, &f);
    w.apply(
        &p.lead,
        json!([{"op":"relay_answer","about":p.tickets[0],
            "qs":[{"n":1,"q":"Keep the brass lanterns?","rec":"yes"}],
            "answers":[{"n":1,"choice":"yes"}],
            "words":f["words"],"said_at":"2026-12-07T09:15"}]),
    );
    // no handle, no rules version: the summary kept neither
    let pack = w.pack(
        &p.lead.who,
        json!({"client_session": p.harness, "lost_context": true}),
    );
    assert_eq!(pack["session"], p.lead.sid.as_str(), "{pack}");
    assert_eq!(pack["card"]["work"], p.lead_order.as_str(), "{pack}");
    assert_eq!(pack["card"]["resumed"], true, "{pack}");
    // needs lane 2B: the orders down the epic chain
    let work = pack["work"].to_string();
    for order in strings(&f["epic"]["orders"]) {
        assert!(work.contains(order), "{order}: {pack}");
    }
    for order in &p.orders {
        desk_row(&pack, order);
    }
    // needs lane 2E: `said`
    assert!(
        pack["said"].to_string().contains(text(&f, "words")),
        "{pack}"
    );
}

/// 4.1 failure 2: a helper stopped by a restart resumed with stale
/// assumptions. The footer says so once; the pack says what it wrote, what it
/// still holds and that a plan it never applied is gone.
#[test]
fn failure_02_a_restart_is_said_once_and_the_resume_says_what_survived() {
    let mut w = world();
    let f = fixture(2);
    let p = push(&w, &f);
    let (helper, _) = w.spawn("helper", &p.orders[0]);
    let claim = w.accept(&helper, &p.orders[0]);
    w.ok(
        &helper,
        "comment",
        json!({"id": p.tickets[0], "body": f["note"], "idempotency_key": w.key()}),
    );
    let v = w.version(&helper, &p.tickets[0]);
    w.ok(
        &helper,
        "plan",
        json!({"claim":claim,"ops":[{"op":"update","id":p.tickets[0],"expected_version":v,
            "set":{"subject":f["unapplied"]}}]}),
    );

    w.restart();

    let look = json!({"queries":[{"kinds":["build"],"count_only":true}]});
    // needs lane 2F: `restarted HH:MM`
    let first = w.ok(&helper, "find", look.clone());
    assert!(first.footer.contains("restarted "), "{}", first.footer);
    assert!(first.footer.contains("call brief"), "{}", first.footer);
    let second = w.ok(&helper, "find", look);
    assert!(!second.footer.contains("restarted"), "{}", second.footer);

    let pack = w.wake(&helper);
    assert_eq!(pack["card"]["resumed"], true, "{pack}");
    // needs lane 2C: `yours`
    let yours = &pack["yours"];
    assert!(
        yours["writes"].to_string().contains(&p.tickets[0]),
        "{pack}"
    );
    assert_eq!(yours["claims"][0]["state"], "live", "{pack}");
    assert!(text(yours, "plans").contains("plan again"), "{pack}");
    assert_ne!(
        w.fields(&helper, &p.tickets[0])["subject"],
        f["unapplied"],
        "the plan was never applied"
    );
}

/// 4.1 failure 3: a feature was dropped on the builder's own say. A return
/// answers every done-line, an unmet one needs a reason, and the lead's desk
/// puts it to the owner.
#[test]
fn failure_03_an_unmet_line_cannot_be_dropped_silently() {
    let w = world();
    let f = fixture(3);
    let p = push(&w, &f);
    let (helper, _) = w.spawn("helper", &p.orders[0]);
    w.accept(&helper, &p.orders[0]);

    let skipped = w.plan_return(&helper, &p.orders[0], "done", json!([{"n":1,"met":true}]));
    assert!(skipped.error, "line 2 is not answered: {}", skipped.all);
    let silent = w.plan_return(
        &helper,
        &p.orders[0],
        "partial",
        json!([{"n":1,"met":true},{"n":2,"met":false}]),
    );
    assert!(silent.error, "unmet with no reason: {}", silent.all);
    assert!(silent.all.contains("why"), "{}", silent.all);

    w.give_back(
        &helper,
        &p.orders[0],
        "partial",
        json!([{"n":1,"met":true},{"n":2,"met":false,"why":f["why"]}]),
    );
    let pack = w.wake(&p.lead);
    let row = desk_row(&pack, &p.orders[0]);
    assert!(
        row.contains("returned partial, line 2 unmet: needs Flynn"),
        "{row}"
    );
}

/// 4.1 failure 4: the owner was told something that was no longer true. The
/// lead's pack lists what was withdrawn since its last look, and his newer
/// words.
#[test]
fn failure_04_a_withdrawn_statement_is_put_in_front_of_the_lead() {
    let w = world();
    let f = fixture(4);
    let p = push(&w, &f);
    let other = w.session("other");
    let made = w.write(
        &other,
        json!([{"op":"create","kind":"decision","fields":{"title":f["statement"]}}]),
    );
    let decision = made.sc["data"]["created_ids"][0]
        .as_str()
        .unwrap()
        .to_owned();
    // the lead reads it, so it is in its scope
    let v = w.version(&p.lead, &decision);
    w.wake(&p.lead);

    w.write(
        &other,
        json!([{"op":"update","id":decision,"expected_version":v,"set":{"status":"withdrawn"}}]),
    );
    w.apply(
        &other,
        json!([{"op":"relay_answer","about":p.tickets[0],
            "qs":[{"n":1,"q":"Which tins?","choices":["copper","steel"],"rec":"copper"}],
            "answers":[{"n":1,"choice":"steel"}],
            "words":f["words"],"said_at":"2026-12-07T10:05"}]),
    );

    let pack = w.pack(
        &p.lead.who,
        json!({"session": p.lead.sid,
            "reconcile": {"check": [format!("{decision}@v:1")]}}),
    );
    // needs lane 2D: `withdrawn`
    let row = pack["withdrawn"]["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| r["id"] == decision.as_str())
        .unwrap_or_else(|| panic!("the decision is not listed: {pack}"));
    assert_eq!(row["how"], "withdrawn", "{pack}");
    assert!(
        pack["said"].to_string().contains(text(&f, "words")),
        "{pack}"
    );
    assert!(
        pack["reconcile"]["stale"].to_string().contains(&decision),
        "{pack}"
    );
}

/// 4.1 failure 5: parallel builders edited the same files. The overlap is told
/// when the order is issued, in the helper's pack, and on a claim. It warns
/// and never refuses.
#[test]
fn failure_05_shared_files_are_named_before_anyone_edits() {
    let w = world();
    let f = fixture(5);
    let p = push(&w, &f);
    let (a, b) = (&p.orders[0], &p.orders[1]);
    // needs lane 1A: the answer to the order
    let overlap = &p.issued[1]["work_orders"][0]["overlap"];
    assert_eq!(overlap[0]["with"], a.as_str(), "{}", p.issued[1]);
    assert_eq!(
        overlap[0]["paths"],
        json!([["src/pantry/shelf.rs", "src/pantry/**"]]),
        "{}",
        p.issued[1]
    );
    let (helper, pack) = w.spawn("helper-b", b);
    let constraints = pack["work"]["constraints"].to_string();
    assert!(
        constraints.contains(a.as_str()) && constraints.contains("shares files"),
        "{pack}"
    );
    // needs lane 2H: `paths` on a claim
    let r = w.ok(
        &helper,
        "claim",
        json!({"ids":[p.tickets[1]],"paths":["src/pantry/shelf.rs"],
            "idempotency_key": w.key()}),
    );
    assert!(r.sc["data"]["token"].is_string(), "{}", r.all);
    assert!(
        r.sc["data"]["overlap"]
            .as_array()
            .is_some_and(|o| o.iter().any(|x| x["order"] == a.as_str())),
        "{}",
        r.all
    );
}

/// Whether section `key` of a drawn status has a row for `id`.
fn drawn_row(drawn: &Value, key: &str, id: &str) -> bool {
    drawn["sections"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["key"] == key)
        .flat_map(|s| s["rows"].as_array().into_iter().flatten())
        .any(|r| r["id"] == id)
}

/// 4.1 failure 6: a status update was prose agents could not query. It is a
/// range and a judgement, and the facts are drawn as rows with their ids.
#[test]
fn failure_06_a_status_is_drawn_from_the_ledger_and_can_be_queried() {
    let w = world();
    let f = fixture(6);
    let p = push(&w, &f);
    let (helper, _) = w.spawn("helper", &p.orders[0]);
    w.accept(&helper, &p.orders[0]);
    w.give_back(
        &helper,
        &p.orders[0],
        "partial",
        json!([{"n":1,"met":true},{"n":2,"met":false,"why":f["why"]}]),
    );
    let v = w.version(&p.lead, &p.tickets[1]);
    w.write(
        &p.lead,
        json!([{"op":"close","id":p.tickets[1],"expected_version":v}]),
    );

    // needs lane 4A: `get @status`
    let draft = w.registry(&p.lead, "@status");
    assert!(drawn_row(&draft, "scope_cuts", &p.tickets[0]), "{draft}");
    assert!(drawn_row(&draft, "done", &p.tickets[1]), "{draft}");
    // no body is typed: the range and the judgement only
    let made = w.apply(
        &p.lead,
        json!([{"op":"create","kind":"status_update","fields":{
            "title":"Harbour push, first day","health":"at_risk",
            "from_m":draft["write"]["from_m"],"to_m":draft["write"]["to_m"],
            "judgement":f["judgement"]}}]),
    );
    let su = made.sc["data"]["created_ids"][0].as_str().unwrap();
    let read = w.registry(&p.lead, &format!("@status/{su}/body"));
    assert_eq!(read["judgement"], f["judgement"], "{read}");
    assert!(
        drawn_row(&read["drawn"], "scope_cuts", &p.tickets[0]),
        "{read}"
    );
}

/// 4.1 failure 7: decisions were untyped ticket comments. The answer is kept
/// with its question and choice, can be listed, and reaches the lead alone.
#[test]
fn failure_07_an_answer_is_data_the_lead_is_given() {
    let w = world();
    let f = fixture(7);
    let p = push(&w, &f);
    w.apply(
        &p.lead,
        json!([{"op":"relay_answer","about":p.tickets[0],
            "qs":[{"n":1,"q":f["question"],"rec":"yes"}],
            "answers":[{"n":1,"choice":f["choice"]}],
            "words":f["words"],"said_at":"2026-12-07T11:30"}]),
    );
    let said = w.registry(&p.lead, "@said");
    let row = &said["said"][0];
    assert_eq!(row["item"], p.tickets[0].as_str(), "{said}");
    assert_eq!(row["qs"][0]["q"], f["question"], "{said}");
    assert_eq!(row["qs"][0]["choice"], f["choice"], "{said}");
    assert_eq!(row["label"], "relayed", "{said}");

    let pack = w.wake(&p.lead);
    let rows = pack["said"]["rows"].to_string();
    assert!(
        rows.contains("relayed") && rows.contains(text(&f, "words")),
        "{pack}"
    );
    let (_, helper) = w.spawn("helper", &p.orders[0]);
    assert!(helper.get("said").is_none(), "{helper}");
}

/// 4.1 failure 8: a small brief was mostly news that was not about the
/// session's work. Outside its scope is one count, none of its words, and no
/// stale warning.
#[test]
fn failure_08_what_is_outside_the_scope_is_one_count() {
    let w = world();
    let f = fixture(8);
    let p = push(&w, &f);
    let (helper, _) = w.spawn("helper", &p.orders[0]);
    w.accept(&helper, &p.orders[0]);
    w.wake(&helper);

    let other = w.session("bystander");
    let count = f["noise"].as_u64().unwrap();
    let ops: Vec<Value> = (0..count)
        .map(|i| {
            json!({"op":"create","kind":"build",
                "fields":{"subject":format!("{} {i}", text(&f, "noise_subject"))}})
        })
        .collect();
    w.write(&other, Value::Array(ops));
    for _ in 0..5 {
        let ops: Vec<Value> = (0..50)
            .map(|i| {
                json!({"op":"create","kind":"build",
                    "fields":{"subject":format!("{} more {i}", text(&f, "noise_subject"))}})
            })
            .collect();
        w.write(&other, Value::Array(ops));
    }

    // needs lane 2F: the gate counts changes inside the scope only
    let dry = w.ok(
        &helper,
        "plan",
        json!({"ops":[{"op":"create","kind":"build","fields":{"subject":"a probe"}}]}),
    );
    assert!(
        !dry.footer.contains("gate:") && !dry.footer.contains("drift:"),
        "{}",
        dry.footer
    );

    let pack = w.wake(&helper);
    // needs lane 2D: `since`
    assert!(
        pack["since"]["outside"]
            .as_u64()
            .is_some_and(|n| n >= count),
        "{pack}"
    );
    assert!(
        !pack.to_string().contains(text(&f, "noise_subject")),
        "{pack}"
    );
    assert!(pack.get("retractions").is_none(), "{pack}");
    assert!(
        pack["work"].to_string().contains(&p.tickets[0]),
        "the job is still there: {pack}"
    );
}

/// 4.1 failure 9: refusals were thrown away, so agents wrote friction notes by
/// hand. A refusal is journalled with its shape and none of its words.
/// (Needs lane 5D as well as W0b: the journal.)
#[test]
fn failure_09_a_refusal_is_journalled_without_its_words() {
    let w = world();
    let f = fixture(9);
    let p = push(&w, &f);
    let (helper, _) = w.spawn("helper", &p.orders[0]);
    w.accept(&helper, &p.orders[0]);
    w.notes.0.lock().unwrap().clear();

    let refused = w.plan_return(
        &helper,
        &p.orders[0],
        f["private"].as_str().unwrap(),
        json!([{"n":1,"met":true}]),
    );
    assert!(refused.error, "{}", refused.all);

    // needs lane 5D: `journal::after_call`
    let notes = w.notes.0.lock().unwrap().clone();
    let note = notes
        .iter()
        .find(|n| n.kind == Kind::Refused && n.tool == "plan")
        .unwrap_or_else(|| panic!("no refusal was noted: {notes:?}"));
    assert_eq!(note.s.as_deref(), Some(helper.sid.as_str()), "{note:?}");
    assert!(note.w.is_some() && note.code.is_some(), "{note:?}");
    assert!(
        !format!("{notes:?}").contains(text(&f, "private")),
        "{notes:?}"
    );
}

/// 4.1 failure 10: the owner had to ask why work was waiting. A stop names
/// what it waits for; the board and the lead's desk show it, and "nothing" is
/// red.
#[test]
fn failure_10_every_stop_says_what_it_waits_for() {
    let w = world();
    let f = fixture(10);
    let p = push(&w, &f);
    let mut helpers = Vec::new();
    for (i, order) in p.orders.iter().enumerate() {
        let (helper, _) = w.spawn(&format!("helper-{i}"), order);
        let claim = w.accept(&helper, order);
        helpers.push((helper, claim));
    }
    // needs lane 3A: the typed wait
    let (h, claim) = &helpers[0];
    let undated = w.release(
        h,
        claim,
        "waiting",
        json!({"on":"other","ref":"a spoke","then":"fit it"}),
    );
    assert!(undated.error, "other with no date: {}", undated.all);
    let r = w.release(
        h,
        claim,
        "waiting",
        json!({"on":"item","ref":p.tickets[1],"then":"true the wheel"}),
    );
    assert!(!r.error, "{}", r.all);
    let (h, claim) = &helpers[1];
    let r = w.release(
        h,
        claim,
        "waiting",
        json!({"on":"flynn","ref":f["ask"],"then":"paint the frame"}),
    );
    assert!(!r.error, "{}", r.all);
    // the third stops without saying why
    let (h, claim) = &helpers[2];
    let r = w.release(h, claim, "done", Value::Null);
    assert!(!r.error, "{}", r.all);
    w.clock.advance(40 * MINUTE);

    let pack = w.wake(&p.lead);
    let first = desk_row(&pack, &p.orders[0]);
    assert!(
        first.contains(&format!("wait item {}", p.tickets[1])),
        "{first}"
    );
    assert!(!first.contains("[red]"), "{first}");
    let third = desk_row(&pack, &p.orders[2]);
    assert!(third.contains("wait NONE [red]"), "{third}");
    // needs lane 2E: `waiting_on_flynn`
    assert_eq!(pack["waiting_on_flynn"]["count"], 1, "{pack}");

    // needs lane 3B: `get @now`, in the frozen board shape
    let board = w.registry(&p.lead, "@now");
    let row = |ticket: &str| {
        board["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["item"] == ticket)
            .unwrap_or_else(|| panic!("no board row for {ticket}: {board}"))
    };
    let waits = row(&p.tickets[0]);
    assert_eq!(waits["wait"]["on"], "item", "{board}");
    assert_eq!(waits["wait"]["ref"], p.tickets[1].as_str(), "{board}");
    assert_eq!(waits["red"], false, "{board}");
    let silent = row(&p.tickets[2]);
    assert!(silent["wait"].is_null(), "{board}");
    assert_eq!(silent["red"], true, "{board}");
    assert_eq!(board["waiting_on_you"]["count"], 1, "{board}");
}

/// Spawn (4.3): an order that names only its ticket, role and objective is
/// enough; the prompt is short, the pack carries the job, and the first write
/// says whose it is.
#[test]
fn spawn_a_short_prompt_is_enough_to_start_a_helper() {
    let w = world();
    let f = fixture(2);
    let p = push_orders(&w, &f, true);
    let order = &p.orders[0];
    // needs lane 1A: the fill, and `work_orders[].prompt`
    let prompt = text(&p.issued[0]["work_orders"][0], "prompt");
    assert!(prompt.len() < 400, "{prompt}");
    assert!(
        prompt.contains(order.as_str()) && prompt.contains("brief"),
        "{prompt}"
    );

    let (helper, pack) = w.spawn("helper", order);
    let work = &pack["work"];
    assert_eq!(work["ticket"]["id"], p.tickets[0].as_str(), "{pack}");
    let done = work["done_when"]["lines"].to_string();
    for (i, line) in strings(&f["tickets"][0]["acceptance"]).iter().enumerate() {
        assert!(done.contains(&format!("[{}] {line}", i + 1)), "{pack}");
    }
    assert!(
        work["orders"].to_string().contains("pick before noon"),
        "{pack}"
    );
    assert_eq!(pack["next"]["ops"][0]["op"], "accept_handoff", "{pack}");
    assert_eq!(pack["next"]["ops"][0]["id"], order.as_str(), "{pack}");

    w.accept(&helper, order);
    let fields = w.fields(&helper, order);
    assert_eq!(fields["state"], "accepted", "{fields}");
    assert_eq!(fields["accepted_by"], helper.sid.as_str(), "{fields}");
    assert!(fields["understood"].is_string(), "{fields}");

    // needs lane 1C: `w` and `card` on the receipts
    let mine: Vec<Value> = w
        .blobs()
        .into_iter()
        .filter(|b| b["card"]["s"] == helper.sid.as_str())
        .collect();
    assert_eq!(mine.len(), 1, "one card, on the first write: {mine:?}");
    assert_eq!(mine[0]["w"], order.as_str(), "{mine:?}");
    assert_eq!(mine[0]["card"]["w"], order.as_str(), "{mine:?}");
    assert_eq!(mine[0]["card"]["parent"], p.lead.sid.as_str(), "{mine:?}");
    assert_eq!(mine[0]["card"]["model"], MODEL, "{mine:?}");
    let sessions = w.registry(&p.lead, "@sessions");
    assert!(sessions.to_string().contains(order.as_str()), "{sessions}");
}

/// Takeover (4.3). There is no new refusal (owner decision): a stale holder of
/// a claimed ticket is stopped by the claim generation; on an unclaimed ticket
/// the old session is warned once and its write goes through.
#[test]
fn takeover_uses_the_claim_generation_and_then_only_warns() {
    let w = world();
    let f = fixture(2);
    let p = push(&w, &f);
    let (order, ticket) = (&p.orders[0], &p.tickets[0]);
    let (old, _) = w.spawn("helper-a", order);
    let old_claim = w.accept(&old, order);
    w.clock.advance(LAPSE);

    // the workspace died: a fresh session gets the pack and the old one's sheet
    let (new, pack) = w.spawn("helper-b", order);
    assert_eq!(pack["card"]["takeover"], true, "{pack}");
    assert_eq!(pack["card"]["from"], old.sid.as_str(), "{pack}");
    // needs lane 1C (`w`) and 2C (`yours.other_session`)
    assert_eq!(
        pack["yours"]["other_session"]["session"],
        old.sid.as_str(),
        "{pack}"
    );
    let new_claim = w.accept(&new, order);
    assert_ne!(new_claim["id"], old_claim["id"]);

    // claimed: the old claim's generation is behind
    let v = w.version(&old, ticket);
    let late = w.call(
        &old,
        "plan",
        json!({"ops":[{"op":"update","id":ticket,"expected_version":v,
            "set":{"priority":"low"}}],"claim":old_claim}),
    );
    assert!(late.error, "{}", late.all);
    assert_eq!(
        late.sc["error"]["problems"][0]["code"], "stale_generation",
        "{}",
        late.all
    );

    // unclaimed: told once, never refused
    w.clock.advance(LAPSE);
    // needs lane 2I, and W0b to show its warning
    let v = w.version(&old, ticket);
    let first = w.write(
        &old,
        json!([{"op":"update","id":ticket,"expected_version":v,"set":{"priority":"high"}}]),
    );
    assert!(first.all.contains("was taken over"), "{}", first.all);
    assert!(first.all.contains(&new.sid), "{}", first.all);
    let v = w.version(&old, ticket);
    let second = w.write(
        &old,
        json!([{"op":"update","id":ticket,"expected_version":v,"set":{"priority":"low"}}]),
    );
    assert!(!second.all.contains("was taken over"), "{}", second.all);
    assert_eq!(w.fields(&old, ticket)["priority"], "low");
}

/// Return (4.3): every line met, the order is returned as done and the lead's
/// desk says so.
#[test]
fn return_with_every_line_met_shows_done_on_the_desk() {
    let w = world();
    let f = fixture(2);
    let p = push(&w, &f);
    let order = &p.orders[0];
    let (helper, _) = w.spawn("helper", order);
    let claim = w.accept(&helper, order);
    w.give_back(
        &helper,
        order,
        "done",
        json!([{"n":1,"met":true},{"n":2,"met":true}]),
    );
    let r = w.release(&helper, &claim, "done", Value::Null);
    assert!(!r.error, "{}", r.all);

    let fields = w.fields(&p.lead, order);
    assert_eq!(fields["state"], "returned", "{fields}");
    assert_eq!(fields["result"], "done", "{fields}");
    // an agent can only say so
    for line in list(&fields, "returned") {
        assert_eq!(line["how"], "said", "{fields}");
    }
    let pack = w.wake(&p.lead);
    let row = desk_row(&pack, order);
    assert!(row.contains("returned done"), "{row}");
    assert!(!row.contains("unmet"), "{row}");
}

/// Worked example 4.6: the lead wakes mid-push, nine helpers out, after its
/// context was summarised. One call at 1,500 tokens gives it every helper's
/// state and the owner's words.
#[test]
fn worked_example_4_6_the_lead_wakes_mid_push_with_nine_helpers() {
    let w = world();
    let mut f = fixture(1);
    f["helpers"] = json!(9);
    let p = push(&w, &f);

    let (working, _) = w.spawn("helper-0", &p.orders[0]);
    w.accept(&working, &p.orders[0]);
    let (quiet, _) = w.spawn("helper-1", &p.orders[1]);
    let claim = w.accept(&quiet, &p.orders[1]);
    let r = w.release(&quiet, &claim, "done", Value::Null);
    assert!(!r.error, "{}", r.all);
    let (partial, _) = w.spawn("helper-2", &p.orders[2]);
    w.accept(&partial, &p.orders[2]);
    w.give_back(
        &partial,
        &p.orders[2],
        "partial",
        json!([{"n":1,"met":true},{"n":2,"met":false,"why":"no oil left"}]),
    );
    w.apply(
        &p.lead,
        json!([{"op":"relay_answer","about":p.epic,
            "qs":[{"n":1,"q":"Keep the brass lanterns?","rec":"yes"}],
            "answers":[{"n":1,"choice":"yes"}],
            "words":f["words"],"said_at":"2026-12-07T16:33"}]),
    );
    w.clock.advance(40 * MINUTE);

    let pack = w.pack(&p.lead.who, json!({"session": p.lead.sid, "budget": 1500}));
    assert_eq!(pack["card"]["work"], p.lead_order.as_str(), "{pack}");
    assert_eq!(list(&pack["desk"], "rows").len(), 9, "{pack}");
    assert!(
        desk_row(&pack, &p.orders[1]).contains("wait NONE [red]"),
        "{pack}"
    );
    assert!(
        desk_row(&pack, &p.orders[2]).contains("needs Flynn"),
        "{pack}"
    );
    assert!(
        desk_row(&pack, &p.orders[8]).contains("not accepted"),
        "{pack}"
    );
    assert!(
        pack["said"].to_string().contains(text(&f, "words")),
        "{pack}"
    );
    assert!(pack["as_of"]["m"].is_string(), "{pack}");
}

/// Worked example 4.7: a helper is spawned, works, is cut off by a restart,
/// resumes with what survived, and returns with one line unmet.
#[test]
fn worked_example_4_7_spawn_restart_resume_and_return() {
    let mut w = world();
    let f = fixture(2);
    let p = push(&w, &f);
    let order = p.orders[0].clone();
    let ticket = p.tickets[0].clone();

    let (helper, _) = w.spawn("helper", &order);
    let claim = w.accept(&helper, &order);
    let v = w.version(&helper, &ticket);
    let lost = w.ok(
        &helper,
        "plan",
        json!({"ops":[{"op":"update","id":ticket,"expected_version":v,
            "set":{"priority":"high"}}],"claim":claim}),
    );

    w.restart();

    let pack = w.wake(&helper);
    assert_eq!(pack["session"], helper.sid.as_str(), "{pack}");
    assert_eq!(pack["work"]["order"]["id"], order.as_str(), "{pack}");
    let claims = pack["yours"]["claims"].to_string();
    assert!(claims.contains(claim["id"].as_str().unwrap()), "{pack}");
    assert!(
        !pack["yours"]
            .to_string()
            .contains(text(&lost.sc, "plan_id"))
    );
    // it plans again and goes on, on the claim it still holds
    let v = w.version(&helper, &ticket);
    let again = w.ok(
        &helper,
        "plan",
        json!({"ops":[{"op":"update","id":ticket,"expected_version":v,
            "set":{"priority":"high"}}],"claim":claim}),
    );
    w.ok(
        &helper,
        "apply",
        json!({"plan_id": again.sc["plan_id"], "claim": claim, "idempotency_key": w.key()}),
    );

    w.give_back(
        &helper,
        &order,
        "partial",
        json!([{"n":1,"met":true},{"n":2,"met":false,"why":"the glue ran out"}]),
    );
    let pack = w.wake(&p.lead);
    assert!(desk_row(&pack, &order).contains("line 2 unmet"), "{pack}");
}

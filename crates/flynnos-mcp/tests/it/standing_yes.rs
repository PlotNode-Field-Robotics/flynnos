//! A standing yes (FT-1913): off by default, built only from answers the
//! owner confirmed, and covering one kind of action, never a question. The rules are real records
//! confirmed with owner proof. One test asks, relays and confirms through the
//! real ops; the others add answers to a copy of the view, to set their days
//! and labels. Every word here is invented.

use crate::common;
use disc_store_file::MemStore;
use flynnos_items::model::{Actor, Comment, Event, HistEntry, ItemState, JournalRec, Meta, View};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::standing_yes::{
    self as sy, CLOSE_DONE, Decision, Kind, Request, SWITCH_TEXT, Setting, decide, report,
    rule_text, standing_said,
};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::Door;
use flynnos_tron::{Done, OwnerProof, OwnerVerifier, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

const ON: Setting = Setting { on: true };
/// 2027-01-01, midday at home.
const NEW_YEAR: i64 = 1_798_830_000_000;
const DAY: i64 = 86_400_000;
const TICKET: u64 = 900_000;
const OWNER: &str = "owner_confirmed";

struct Verifier;
impl OwnerVerifier for Verifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

struct Rig {
    core: Core<MemStore>,
    clock: Arc<ManualClock>,
    keys: std::cell::Cell<u32>,
}

impl Rig {
    fn new() -> Rig {
        let zone = HomeZone::default();
        let clock = Arc::new(ManualClock::new(NEW_YEAR - 40 * DAY));
        let tron = Tron::boot(
            MemStore::new(),
            flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
            TronConfig {
                owner_verifier: Some(Arc::new(Verifier)),
                exporter: None,
                devices: None,
            },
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
            keys: std::cell::Cell::new(0),
        }
    }

    fn owner(&self) -> Principal {
        let cli = Principal::cli("owner", "cli:local-root:01");
        let proof = OwnerProof {
            key_id: "owner-key".into(),
            signed: b"cli:local-root:01".to_vec(),
            signature: b"ok".to_vec(),
        };
        self.core.tron.owner(&cli, &proof).unwrap()
    }

    fn call(&self, tool: &str, args: Value) -> Value {
        let who = Ident {
            actor: Some(Actor {
                agent: "desk-a".into(),
                session: "desk-a-conn".into(),
            }),
            door: Door::Local,
            scopes: None,
        };
        let r = self.core.call(tool, args.as_object().cloned(), &who);
        assert!(!r.is_error.unwrap_or(false), "{tool} failed: {r:?}");
        r.structured_content.clone().unwrap_or(Value::Null)
    }

    fn key(&self) -> String {
        self.keys.set(self.keys.get() + 1);
        format!("k-standing-{:04}", self.keys.get())
    }

    /// An agent proposes a rule.
    fn propose(&self, code: &str, text: &str, extra: Value) -> String {
        let mut fields = json!({"code":code,"group":"W","text":text,"strength":"should",
            "scope":"pm","decisions":["F-1"],"applies_to":["op:close"]});
        for (k, v) in extra.as_object().into_iter().flatten() {
            fields[k] = v.clone();
        }
        let plan = self.call(
            "plan",
            json!({"ops":[{"op":"create","kind":"rule","fields":fields}]}),
        );
        let r = self.call(
            "apply",
            json!({"plan_id":plan["plan_id"],"idempotency_key":self.key()}),
        );
        common::first_created(&r)
    }

    fn confirm(&self, id: &str) {
        self.as_owner(json!({"op":"confirm","id":id}));
    }

    fn as_owner(&self, op: Value) {
        let o = self.owner();
        let p = self
            .core
            .tron
            .plan(&o, &json!([op]), None)
            .unwrap_or_else(|r| panic!("{:?}", r.problems));
        assert!(matches!(
            self.core.tron.apply(&o, p.n, &self.key()),
            Ok(Done::Applied(_))
        ));
    }

    /// An agent's `apply` of one op; the comments it wrote.
    fn apply(&self, op: Value) -> Vec<String> {
        let r = self.call("apply", json!({"ops":[op],"idempotency_key":self.key()}));
        r["data"]["comments"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c.as_str().map(str::to_owned))
            .collect()
    }

    /// The owner's half of the switch.
    fn switch_on(&self) -> String {
        let id = self.propose("SY-ON", SWITCH_TEXT, json!({}));
        self.confirm(&id);
        id
    }

    /// An agent's edit of the rule.
    fn edit(&self, id: &str, set: Value) {
        let v = self.call("get", json!({"ids":[id]}))["items"][0]["v"].clone();
        let plan = self.call(
            "plan",
            json!({"ops":[{"op":"update","id":id,"expected_version":v,"set":set,
                "reason":"a synthetic edit"}]}),
        );
        self.call(
            "apply",
            json!({"plan_id":plan["plan_id"],"idempotency_key":self.key()}),
        );
    }

    fn view(&self) -> View {
        self.core.tron.reader().read(|v, _| v.clone())
    }
}

/// A history of answers written into a copy of the view.
struct Past {
    v: View,
    n: u64,
}

fn meta(rc: u64, t: i64) -> Meta {
    Meta {
        rc,
        t,
        agent: "desk-a".into(),
        session: "desk-a-conn".into(),
        wv: 0,
    }
}

impl Past {
    fn new(v: View, category: &str) -> Past {
        let mut p = Past { v, n: 1_000 };
        p.ticket(TICKET, category);
        p.receipt(500, 0, json!({"role":"agent","channel":"mcp"}));
        p
    }

    fn ticket(&mut self, id: u64, category: &str) {
        let m = meta(500, 0);
        let fields = json!({"subject":"alpha","category":category});
        let fields = fields.as_object().unwrap().clone();
        let item = ItemState {
            id,
            kind: "task".into(),
            fields: fields.clone(),
            parent: None,
            links: Vec::new(),
            closed: None,
            voided: false,
            version: 1,
            created: m.clone(),
            updated: m.clone(),
            history: vec![HistEntry {
                version: 1,
                seq: 1,
                meta: m,
                ev: Event::Created {
                    kind: "task".into(),
                    prefix: "FT".into(),
                    fields,
                    parent: None,
                    links: Vec::new(),
                },
            }],
        };
        self.v.items.insert(id, item);
    }

    fn receipt(&mut self, rc: u64, t: i64, blob: Value) {
        self.v.journal.insert(
            rc,
            JournalRec {
                no: rc,
                meta: meta(rc, t),
                blob: blob.into(),
                touched: BTreeMap::new(),
                first_seq: 1,
                count: 1,
            },
        );
    }

    /// One ask with its answer in one comment; returns the comment's number.
    fn answer(&mut self, t: i64, label: &str, q: Value, choice: &str) -> u64 {
        self.n += 1;
        let n = self.n;
        let mut ask = q;
        ask["n"] = json!(1);
        let blob = json!({"ask":[{"at":0,"qs":[ask]}],
            "said":[{"at":0,"label":label,"answers":[{"n":1,"choice":choice}]}]});
        self.receipt(n, t, blob);
        self.v.comments.entry(TICKET).or_default().push(Comment {
            no: n,
            seq: n,
            item: TICKET,
            body: "invented".into(),
            meta: meta(n, t),
        });
        n
    }

    fn relabel(&mut self, comment: u64, label: &str, role: &str) {
        self.n += 1;
        let blob = json!({"role":role,"channel":"web",
            "label_of":{"to":format!("cm-{comment}"),"label":label}});
        self.receipt(self.n, NEW_YEAR, blob);
    }

    /// `count` yeses with `label`, `gap` days apart, from 1 November 2026.
    fn yeses(&mut self, count: i64, label: &str, gap: i64) {
        for i in 0..count {
            self.answer(
                NEW_YEAR - (61 - i * gap) * DAY,
                label,
                question("close_as"),
                "yes",
            );
        }
    }
}

fn question(gate: &str) -> Value {
    json!({"q":"Close the small job?","choices":["yes","no"],"rec":"yes","gate":gate})
}

fn kind() -> Kind {
    Kind {
        category: "shed".into(),
        action: CLOSE_DONE.into(),
    }
}

fn name() -> String {
    flynnos_items::ids::display(TICKET)
}

fn close() -> Value {
    json!({"op":"close","id":name(),"expected_version":"v:1","resolution":"done"})
}

fn decide_of(v: &View, now: i64, rc: u64, request: Request<'_>) -> Decision {
    decide(ON, v, &HomeZone::default(), now, rc, 1, request)
}

fn action(v: &View, tool: &str, op: &Value) -> Decision {
    decide_of(v, NEW_YEAR, 100, Request::Action { tool, op })
}

/// What a plain close gets on write 100 (not a spot check).
fn plain(v: &View, now: i64) -> Decision {
    let op = close();
    let request = Request::Action {
        tool: "apply",
        op: &op,
    };
    decide_of(v, now, 100, request)
}

fn covered(d: &Decision) -> bool {
    matches!(d, Decision::Covered { .. })
}

fn proposals(v: &View) -> usize {
    let r = report(ON, v, &HomeZone::default(), NEW_YEAR).unwrap();
    r["propose"].as_array().unwrap().len()
}

const UNTIL: &str = "2027-03-30";

fn standing_text() -> String {
    rule_text(&kind(), "2027-01-01", UNTIL)
}

/// A rig with one confirmed standing yes and its ticket.
fn standing() -> (Rig, String, Past) {
    let rig = Rig::new();
    rig.switch_on();
    let id = rig.propose("SY-1", &standing_text(), json!({}));
    rig.confirm(&id);
    let past = Past::new(rig.view(), "shed");
    (rig, id, past)
}

#[test]
fn off_by_default_it_neither_covers_nor_reports() {
    let (_rig, _, mut past) = standing();
    past.yeses(9, OWNER, 3);
    let zone = HomeZone::default();
    let op = close();
    let request = Request::Action {
        tool: "apply",
        op: &op,
    };
    let off = Setting::default();
    assert!(!off.on);
    let d = decide(off, &past.v, &zone, NEW_YEAR, 100, 1, request);
    assert_eq!(d, Decision::Ask);
    assert!(report(off, &past.v, &zone, NEW_YEAR).is_none());
    assert!(covered(&plain(&past.v, NEW_YEAR)));
}

#[test]
fn only_a_rule_the_owner_confirmed_covers_and_an_agents_edit_ends_it() {
    let rig = Rig::new();
    rig.switch_on();
    let id = rig.propose("SY-1", &standing_text(), json!({}));
    let proposed = Past::new(rig.view(), "shed");
    assert_eq!(plain(&proposed.v, NEW_YEAR), Decision::Ask);
    rig.confirm(&id);
    assert!(covered(&plain(&Past::new(rig.view(), "shed").v, NEW_YEAR)));
    // a later end date in the text takes the rule back to proposed
    let longer = rule_text(&kind(), "2027-01-01", "2027-03-31");
    rig.edit(&id, json!({"text":longer,"state":"proposed"}));
    assert_eq!(
        plain(&Past::new(rig.view(), "shed").v, NEW_YEAR),
        Decision::Ask
    );
}

#[test]
fn review_on_can_end_it_sooner_and_never_later() {
    let rig = Rig::new();
    rig.switch_on();
    let id = rig.propose("SY-1", &standing_text(), json!({"review_on":"2027-02-01"}));
    rig.confirm(&id);
    let feb = NEW_YEAR + 31 * DAY;
    assert!(covered(&plain(&Past::new(rig.view(), "shed").v, feb)));
    assert_eq!(
        plain(&Past::new(rig.view(), "shed").v, feb + DAY),
        Decision::Ask
    );
    // the field is not hashed: an agent's edit leaves the rule live
    rig.edit(&id, json!({"review_on":"2027-12-01"}));
    assert_eq!(
        plain(&Past::new(rig.view(), "shed").v, feb + DAY),
        Decision::Ask
    );
}

#[test]
fn it_runs_from_its_first_day_to_its_last() {
    let (_rig, _, past) = standing();
    let last = NEW_YEAR + 88 * DAY;
    assert!(covered(&plain(&past.v, last)));
    assert_eq!(plain(&past.v, last + DAY), Decision::Ask);
    assert_eq!(plain(&past.v, NEW_YEAR - DAY), Decision::Ask);
}

#[test]
fn a_rule_of_another_wording_or_too_long_covers_nothing() {
    let rig = Rig::new();
    for (i, text) in [
        format!("{} And anything else.", standing_text()),
        rule_text(&kind(), "2027-01-01", "2027-04-02"),
        rule_text(&kind(), "2027-01-01", "2027-02-30"),
    ]
    .iter()
    .enumerate()
    {
        let id = rig.propose(&format!("SY-{i}"), text, json!({}));
        rig.confirm(&id);
    }
    assert!(sy::rules(&rig.view()).is_empty());
}

#[test]
fn eight_confirmed_yeses_are_proposed_and_seven_are_not() {
    let rig = Rig::new();
    rig.switch_on();
    let mut past = Past::new(rig.view(), "shed");
    past.yeses(7, OWNER, 3);
    assert_eq!(proposals(&past.v), 0);
    past.answer(NEW_YEAR - DAY, "owner", question("close_as"), "yes");
    let r = report(ON, &past.v, &HomeZone::default(), NEW_YEAR).unwrap();
    let p = &r["propose"][0];
    assert_eq!(p["yes"], 8, "{r}");
    assert_eq!(p["action"], CLOSE_DONE);
    assert_eq!(
        p["rule"]["text"],
        rule_text(&kind(), "2027-01-01", "2027-04-01")
    );
    assert_eq!(p["evidence"].as_array().unwrap().len(), 8);
    // the report made no rule
    assert!(sy::rules(&past.v).is_empty());
    assert_eq!(plain(&past.v, NEW_YEAR), Decision::Ask);
}

#[test]
fn eight_yeses_in_under_fourteen_days_wait() {
    let rig = Rig::new();
    rig.switch_on();
    let mut past = Past::new(rig.view(), "shed");
    past.yeses(8, OWNER, 1);
    assert_eq!(proposals(&past.v), 0);
}

#[test]
fn relayed_form_and_standing_answers_never_count() {
    let rig = Rig::new();
    rig.switch_on();
    for label in ["relayed", "relayed_form_yes", "standing"] {
        let mut past = Past::new(rig.view(), "shed");
        past.yeses(20, label, 2);
        assert_eq!(proposals(&past.v), 0, "{label}");
    }
}

#[test]
fn confirmed_in_one_tap_the_days_are_those_he_answered_on() {
    let rig = Rig::new();
    rig.switch_on();
    let mut past = Past::new(rig.view(), "shed");
    let mut answers = Vec::new();
    for i in 0..8 {
        let at = NEW_YEAR - (40 - i * 3) * DAY;
        let cm = past.answer(at, "relayed", question("close_as"), "yes");
        answers.push(cm);
    }
    for cm in &answers {
        past.relabel(*cm, OWNER, "agent");
    }
    assert_eq!(proposals(&past.v), 0, "only a person's tap counts");
    for cm in &answers {
        past.relabel(*cm, OWNER, "human");
    }
    assert_eq!(proposals(&past.v), 1);
}

#[test]
fn one_no_or_one_dispute_or_one_answer_against_the_advice_ends_the_proposal() {
    let rig = Rig::new();
    rig.switch_on();
    let mut against = question("close_as");
    against["rec"] = json!("no");
    for (label, q, choice) in [
        (OWNER, question("close_as"), "no"),
        ("relayed", question("close_as"), "no"),
        ("disputed", question("close_as"), "yes"),
        (OWNER, question("close_as"), "other"),
        (OWNER, against, "yes"),
    ] {
        let mut past = Past::new(rig.view(), "shed");
        past.yeses(8, OWNER, 3);
        assert_eq!(proposals(&past.v), 1);
        past.answer(NEW_YEAR - DAY, label, q, choice);
        assert_eq!(proposals(&past.v), 0, "{label} {choice}");
    }
}

#[test]
fn the_setting_alone_or_an_agent_cannot_switch_it_on() {
    let rig = Rig::new();
    let kind_rule = rig.propose("SY-1", &standing_text(), json!({}));
    rig.confirm(&kind_rule);
    let mut past = Past::new(rig.view(), "shed");
    past.yeses(9, OWNER, 3);
    let zone = HomeZone::default();
    // the setting is on and his standing yes is live, but no switch
    assert_eq!(plain(&past.v, NEW_YEAR), Decision::Ask);
    assert!(report(ON, &past.v, &zone, NEW_YEAR).is_none());
    // an agent's proposed switch is not one
    let switch = rig.propose("SY-ON", SWITCH_TEXT, json!({}));
    assert!(!sy::enabled(ON, &rig.view()));
    rig.confirm(&switch);
    assert!(sy::enabled(ON, &rig.view()));
    assert!(!sy::enabled(Setting::default(), &rig.view()));
    assert!(covered(&plain(&Past::new(rig.view(), "shed").v, NEW_YEAR)));
}

#[test]
fn a_power_question_is_asked_however_it_is_worded() {
    let (_rig, _, past) = standing();
    assert!(covered(&plain(&past.v, NEW_YEAR)));
    for q in [
        "Raise the charge limit to 90%?",
        "Set max SOC to 100?",
        "Lower the cutoff voltage a little?",
        "Let the EG4 charge from the generator?",
        "Switch the EcoFlow to silent mode?",
        "Bump the amps on the BMS?",
        "Turn AC output off tonight?",
        "Turn the DC side on?",
        "Run the night script?",
        "Enable the automation that sheds load?",
        "Flip switch.shed_outlet?",
        "Call number.set_value on the pack?",
        "Stop taking from PV after noon?",
        "Put the inverter in bypass?",
        "Start the Honda?",
        "Open the breaker for a minute?",
        "Unplug the SOK from the smart plug?",
        "Change the float setting?",
        "Equalize the packs?",
        "Update the reader's thresholds?",
        "Restart Home Assistant?",
        "Close as done?",
        "Cargar la batería al máximo?",
        "ok?",
        "",
    ] {
        let d = decide_of(&past.v, NEW_YEAR, 100, Request::Question(q));
        assert_eq!(d, Decision::Ask, "{q}");
    }
}

/// Everything but the one named action is asked.
#[test]
fn every_other_tool_op_and_target_is_asked() {
    let (rig, standing_rule, past) = standing();
    let t = name();
    let ha = json!({"do":"ws","name":"call_service","args":{"domain":"switch",
        "service":"turn_off","target":{"entity_id":"switch.eg4_output"}}});
    let shell = json!({"do":"run","command":"ecoflow set ac off"});
    for (tool, op) in [
        ("home_assistant", ha.clone()),
        (
            "home_assistant",
            json!({"do":"tool","name":"script.shed_load"}),
        ),
        (
            "home_assistant",
            json!({"do":"rest","name":"POST /api/config/automation/config/1"}),
        ),
        ("device", shell),
        (
            "device",
            json!({"do":"run","command":"cat ~/.ssh/id_ed25519"}),
        ),
        ("device", json!({"do":"run","command":"rm -rf /srv/data"})),
        ("device", json!({"do":"run","command":"gh pr merge 1"})),
        ("upload", json!({"op":"upload"})),
        // the covered op, by another tool
        ("plan", close()),
        ("home_assistant", close()),
    ] {
        assert_eq!(action(&past.v, tool, &op), Decision::Ask, "{tool} {op}");
    }
    for name in [
        "create",
        "update",
        "void",
        "undo",
        "confirm",
        "propose",
        "retire",
        "switch_live",
        "device",
        "add_category",
        "purchase",
        "capture",
        "attach",
        "for_each",
    ] {
        let mut op = close();
        op["op"] = json!(name);
        assert_eq!(action(&past.v, "apply", &op), Decision::Ask, "{name}");
    }
    for (key, value) in [
        ("resolution", json!("wont_do")),
        ("resolution", json!(null)),
        ("status", json!("done")),
        ("set", json!({"body":"x"})),
        ("targets", json!([t])),
        ("where", json!({"all":true})),
        // the standing yes and the switch are rules: never a target
        ("id", json!(standing_rule)),
        ("id", json!("FT-1")),
    ] {
        let mut op = close();
        op[key] = value;
        assert_eq!(action(&past.v, "apply", &op), Decision::Ask, "{op}");
    }
    let base = Past::new(rig.view(), "shed").v;
    let asked = |change: &dyn Fn(&mut View)| {
        let mut v = base.clone();
        change(&mut v);
        assert_eq!(plain(&v, NEW_YEAR), Decision::Ask);
    };
    for kind in [
        "rule",
        "decision",
        "device",
        "procedure",
        "purchase",
        "epic",
        "note",
    ] {
        asked(&|v| v.items.get_mut(&TICKET).unwrap().kind = kind.into());
    }
    asked(&|v| v.items.get_mut(&TICKET).unwrap().voided = true);
    asked(&|v| {
        let lines = json!([{"text":"a","done":false}]);
        let item = v.items.get_mut(&TICKET).unwrap();
        item.fields.insert("acceptance".into(), lines);
    });
    // a ticket he made
    asked(&|v| {
        v.journal.get_mut(&500).unwrap().blob = json!({"role":"human","channel":"web"}).into()
    });
}

#[test]
fn one_write_in_ten_goes_to_him_as_a_spot_check() {
    let (_rig, _, past) = standing();
    let op = close();
    let spots = (100..200)
        .filter(|rc| {
            let request = Request::Action {
                tool: "apply",
                op: &op,
            };
            let d = decide_of(&past.v, NEW_YEAR, *rc, request);
            matches!(d, Decision::SpotCheck { .. })
        })
        .count();
    assert_eq!(spots, 10);
    assert!(sy::spot_check(99, 1));
}

#[test]
fn an_overruled_spot_check_suspends_the_rule_and_shows_it() {
    for (label, choice) in [("relayed", "no"), (OWNER, "other"), ("disputed", "yes")] {
        let (_rig, _, mut past) = standing();
        let mut q = question("close_as");
        q["spot"] = json!("RL-1");
        past.answer(NEW_YEAR + DAY, label, q, choice);
        assert_eq!(plain(&past.v, NEW_YEAR + 2 * DAY), Decision::Ask, "{label}");
        let r = report(ON, &past.v, &HomeZone::default(), NEW_YEAR + 2 * DAY).unwrap();
        assert_eq!(r["standing"][0]["state"], "suspended", "{r}");
    }
}

#[test]
fn a_disputed_standing_answer_suspends_and_an_untouched_one_does_not() {
    let (_rig, _, mut past) = standing();
    let cm = past.answer(NEW_YEAR, "standing", question("close_as"), "yes");
    assert!(covered(&plain(&past.v, NEW_YEAR)));
    past.relabel(cm, "disputed", "human");
    assert_eq!(plain(&past.v, NEW_YEAR + DAY), Decision::Ask);
    assert_eq!(standing_said(&[(2, 1)])["label"], "standing");
}

#[test]
fn moving_the_ticket_later_does_not_move_its_answers() {
    let rig = Rig::new();
    rig.switch_on();
    let mut past = Past::new(rig.view(), "shed");
    past.yeses(8, OWNER, 3);
    let item = past.v.items.get_mut(&TICKET).unwrap();
    item.history.push(HistEntry {
        version: 2,
        seq: 2,
        meta: meta(50_000, NEW_YEAR),
        ev: Event::Patched {
            set: json!({"category":"garden"}).as_object().unwrap().clone(),
            unset: Vec::new(),
            before: serde_json::Map::new(),
        },
    });
    let r = report(ON, &past.v, &HomeZone::default(), NEW_YEAR).unwrap();
    assert_eq!(r["propose"][0]["category"], "shed", "{r}");
}

/// Asked, relayed and confirmed through the real ops: the report reads what
/// they write, and the rule it proposes covers once he confirms it.
#[test]
fn from_real_answers_to_a_covered_question() {
    let rig = Rig::new();
    let zone = HomeZone::default();
    rig.switch_on();
    rig.as_owner(json!({"op":"add_category","code":"shed","label":"Shed"}));
    let plan = rig.call(
        "plan",
        json!({"ops":[{"op":"create","kind":"task",
            "fields":{"subject":"alpha","status":"todo","category":"shed"}}]}),
    );
    let made = rig.call(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":rig.key()}),
    );
    let ticket = common::first_created(&made);
    let me = Principal::web_human("p", "portal-1");
    for i in 0..8 {
        let asked = rig.apply(json!({"op":"ask_round","about":[ticket],"weight":"small",
            "qs":[{"n":1,"q":"Close the small job?","rec":"yes","gate":"close_as"}]}));
        let answered = rig.apply(json!({"op":"relay_answer","to":asked[0],
            "answers":[{"n":1,"choice":"yes"}],"words":"yes","said_at":"2026-12-01T09:00"}));
        let before = report(ON, &rig.view(), &zone, NEW_YEAR).unwrap();
        assert_eq!(before["propose"], json!([]), "not yet confirmed: {i}");
        let tap = json!([{"op":"confirm_said","to":answered[0]}]);
        assert!(matches!(
            rig.core.tron.apply_inline(&me, &tap, &rig.key()),
            Ok(Done::Applied(_))
        ));
        rig.clock.advance(3 * DAY);
    }
    let r = report(ON, &rig.view(), &zone, NEW_YEAR).unwrap();
    let mut fields = r["propose"][0]["rule"].clone();
    assert_eq!(
        fields["text"],
        rule_text(&kind(), "2027-01-01", "2027-04-01"),
        "{r}"
    );
    fields["code"] = json!("SY-9");
    fields["decisions"] = json!(["F-1"]);
    let plan = rig.call(
        "plan",
        json!({"ops":[{"op":"create","kind":"rule","fields":fields}]}),
    );
    let made = rig.call(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":rig.key()}),
    );
    rig.confirm(&common::first_created(&made));
    let got = rig.call("get", json!({"ids":[ticket]}));
    let op = json!({"op":"close","id":ticket,"expected_version":got["items"][0]["v"],
        "resolution":"done"});
    let request = Request::Action {
        tool: "apply",
        op: &op,
    };
    let d = decide(ON, &rig.view(), &zone, NEW_YEAR, 100, 1, request);
    assert!(covered(&d), "{d:?}");
}

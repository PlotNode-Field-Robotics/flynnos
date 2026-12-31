//! Tests of ledger lane 5A: the advice engine and its parts `rules` and
//! `cites`. All text is invented. The rig here serves lanes 5B and 5C too.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::plan::parse_id;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::advice;
use flynnos_mcp::brief::BriefCfg;
use flynnos_mcp::journal::{Journal, Kind, Note};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Done, OwnerProof, OwnerVerifier, Plugins, Principal, Tron, TronConfig};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

struct Verifier;
impl OwnerVerifier for Verifier {
    fn verify(&self, _session: &str, p: &OwnerProof) -> bool {
        p.signature == b"ok"
    }
}

#[derive(Default)]
struct Kept(Mutex<Vec<Note>>);
impl Journal for Kept {
    fn note(&self, line: Note) {
        self.0.lock().unwrap().push(line);
    }
}

/// A core over the real tickets and records plugins, so rules are confirmed
/// and served as in service.
pub(crate) struct Rig {
    pub(crate) core: Core<MemStore>,
    pub(crate) tron: Arc<Tron<MemStore>>,
    journal: Arc<Kept>,
    keys: std::cell::Cell<u32>,
}

pub(crate) fn who(n: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: n.into(),
            session: format!("{n}-conn"),
        }),
        door: Door::Local,
        scopes: None,
    }
}

impl Rig {
    pub(crate) fn new() -> Rig {
        let clock = Arc::new(ManualClock::new(1_796_472_000_000));
        let zone = HomeZone::default();
        let z = zone.clone();
        let mut b = Plugins::builder();
        b.add(flynnos_tickets::plugin(Arc::new(move |ms| z.date(ms))))
            .unwrap();
        b.add(flynnos_assets::plugin(flynnos_assets::computed::utc()))
            .unwrap();
        b.add(flynnos_tickets::blobs_plugin()).unwrap();
        b.add(flynnos_codex::plugin()).unwrap();
        b.add(flynnos_projects::plugin()).unwrap();
        b.add(flynnos_records::plugin()).unwrap();
        let tron = Arc::new(
            Tron::boot(
                MemStore::new(),
                b.build(),
                TronConfig {
                    owner_verifier: Some(Arc::new(Verifier)),
                    exporter: None,
                    devices: None,
                },
                clock.clone(),
                Arc::new(CounterRng::default()),
            )
            .unwrap(),
        );
        let sx = Sextant::open(
            Box::new(MemOpStore::new(clock.clone())),
            clock.clone(),
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap();
        let mut cfg = BriefCfg::default();
        cfg.rules = Arc::new(flynnos_records::RecordRules);
        let journal = Arc::new(Kept::default());
        let core = Core::new(
            tron.clone(),
            Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: zone,
            },
        )
        .with_sextant(Arc::new(sx))
        .with_brief_cfg(cfg)
        .with_journal(journal.clone());
        Rig {
            core,
            tron,
            journal,
            keys: std::cell::Cell::new(0),
        }
    }

    pub(crate) fn owner(&self) -> Principal {
        let proof = OwnerProof {
            key_id: "owner-key".into(),
            signed: b"cli-1".to_vec(),
            signature: b"ok".to_vec(),
        };
        let cli = Principal::cli("owner-cli", "cli-1");
        self.tron.owner(&cli, &proof).unwrap()
    }

    /// One op, planned and applied by `who`; the ids it created.
    pub(crate) fn write(&self, who: &Principal, op: Value) -> Vec<String> {
        let p = self.tron.plan(who, &json!([op]), None).unwrap();
        self.keys.set(self.keys.get() + 1);
        let key = format!("k-advice-{:06}", self.keys.get());
        let Ok(Done::Applied(a)) = self.tron.apply(who, p.n, &key) else {
            panic!("not applied");
        };
        a.committed
            .created
            .iter()
            .map(|c| flynnos_items::ids::display(c.0))
            .collect()
    }

    pub(crate) fn agent_write(&self, op: Value) -> Vec<String> {
        self.write(&Principal::mcp("claude", "other-session"), op)
    }

    pub(crate) fn num(&self, id: &str) -> u64 {
        parse_id(&**self.tron.reader().schema(), id).unwrap()
    }

    pub(crate) fn version(&self, id: &str) -> String {
        let n = self.num(id);
        self.tron
            .reader()
            .read(|v, _| format!("v:{}", v.items[&n].version))
    }

    /// A live rule the owner confirmed.
    pub(crate) fn rule(&self, code: &str, applies_to: &[&str], text: &str) -> String {
        let mut fields = json!({"code":code,"group":"S","text":text,"strength":"should",
            "scope":"all","decisions":["F-069.3"]});
        if !applies_to.is_empty() {
            fields["applies_to"] = json!(applies_to);
        }
        let r = self
            .agent_write(json!({"op":"create","kind":"rule","fields":fields}))
            .remove(0);
        self.write(&self.owner(), json!({"op":"confirm","id":r}));
        r
    }

    pub(crate) fn task(&self, subject: &str) -> String {
        self.agent_write(json!({"op":"create","kind":"task","subject":subject,"status":"todo"}))
            .remove(0)
    }

    pub(crate) fn raw(&self, tool: &str, args: Value, w: &str) -> CallToolResult {
        self.core.call(tool, args.as_object().cloned(), &who(w))
    }

    pub(crate) fn ok(&self, tool: &str, args: Value, w: &str) -> Value {
        let r = self.raw(tool, args, w);
        let sc = r.structured_content.clone().unwrap_or(Value::Null);
        assert_ne!(r.is_error, Some(true), "{tool}: {sc}");
        sc
    }

    /// The session handle a first brief gives `w`.
    pub(crate) fn session(&self, w: &str) -> String {
        self.ok("brief", json!({}), w)["session"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// The advice block a plan of `ops` over `targets` would get.
    pub(crate) fn block(&self, sid: Option<&str>, ops: Value, targets: &[&str]) -> Option<Value> {
        let targets: Vec<u64> = targets.iter().map(|t| self.num(t)).collect();
        advice::block(&self.core, &who("claude"), sid, &ops, &targets)
    }

    pub(crate) fn notes(&self) -> Vec<Note> {
        self.journal.0.lock().unwrap().clone()
    }
}

fn create_op() -> Value {
    json!([{"op":"create","kind":"task","subject":"fit the toy latch","status":"todo"}])
}

#[test]
fn shadow_leaves_the_answer_byte_for_byte() {
    // the two ledgers differ only in where the rule applies
    let answer = |applies: &str| {
        let t = Rig::new();
        t.rule("RULE-S-91", &[applies], "Weigh the toy before boxing it.");
        let sid = t.session("claude");
        let r = t.raw("plan", json!({"ops":create_op(),"session":sid}), "claude");
        (serde_json::to_string(&r).unwrap(), t.notes())
    };
    let (with, noted) = answer("op:create");
    let (without, silent) = answer("op:unlink");
    assert_eq!(with, without);
    assert!(!with.contains("advice"), "{with}");
    assert_eq!(noted.len(), 1, "{noted:?}");
    assert!(silent.is_empty(), "{silent:?}");
}

#[test]
fn the_journal_line_holds_shape_only() {
    let t = Rig::new();
    let rule = t.rule(
        "RULE-S-91",
        &["op:comment"],
        "Weigh the toy before boxing it.",
    );
    let task = t.task("fit the toy latch");
    let sid = t.session("claude");
    let ops = json!([{"op":"comment","id":task,"body":"zebrawood, and FT-999"}]);
    t.ok("plan", json!({"ops":ops,"session":sid}), "claude");
    let notes = t.notes();
    assert_eq!(notes.len(), 1, "{notes:?}");
    let n = &notes[0];
    assert_eq!(n.kind, Kind::Advice);
    assert_eq!(n.tool, "plan");
    assert_eq!(n.s.as_deref(), Some(sid.as_str()));
    assert_eq!(n.code.as_deref(), Some("cites+rules"));
    for id in [&task, &rule, &"FT-999".to_owned()] {
        assert!(n.ids.contains(id), "{id} in {:?}", n.ids);
    }
    let line = format!("{n:?}");
    for word in ["zebrawood", "latch", "Weigh"] {
        assert!(!line.contains(word), "{line}");
    }
}

#[test]
fn rules_match_the_change_and_nothing_else() {
    let t = Rig::new();
    let close = t.rule(
        "RULE-S-91",
        &["op:close+kind:task"],
        "Check the latch.\nMore.",
    );
    t.rule("RULE-S-92", &["op:close+kind:bug"], "Only for bugs.");
    t.rule("RULE-S-93", &[], "Nothing says where this one applies.");
    let field = t.rule("RULE-S-94", &["field:status"], "Say what the status means.");
    let task = t.task("fit the toy latch");
    let ops = json!([{"op":"close","id":task,"expected_version":t.version(&task)}]);
    let block = t.block(None, ops, &[&task]).unwrap();
    assert_eq!(
        block,
        json!({"rules":[{"id":close,"line":"Check the latch."}]})
    );
    let block = t.block(None, create_op(), &[]).unwrap();
    assert_eq!(block["rules"][0]["id"], json!(field), "{block}");
    // a proposed rule is not served, so it advises nothing
    let t = Rig::new();
    t.agent_write(
        json!({"op":"create","kind":"rule","fields":{"code":"RULE-S-95","group":"S",
        "text":"Not confirmed.","strength":"should","scope":"all",
        "decisions":["F-069.3"],"applies_to":["op:create"]}}),
    );
    assert_eq!(t.block(None, create_op(), &[]), None);
}

#[test]
fn nothing_to_say_is_no_block_and_no_line() {
    let t = Rig::new();
    let sid = t.session("claude");
    assert_eq!(t.block(Some(&sid), create_op(), &[]), None);
    t.ok("plan", json!({"ops":create_op(),"session":sid}), "claude");
    assert!(t.notes().is_empty());
}

#[test]
fn cites_names_only_the_ids_that_do_not_stand_up() {
    let t = Rig::new();
    let target = t.task("fit the toy latch");
    let gone = t.task("an entry made twice");
    t.write(
        &t.owner(),
        json!({"op":"void","id":gone,"expected_version":t.version(&gone)}),
    );
    let other = t.task("paint the toy shelf");
    let sid = t.session("claude");
    let body = format!("see {target}, {gone}, {other} and FT-999; `FT-998` is code");
    let ops = json!([{"op":"comment","id":target,"body":body}]);
    let block = t.block(Some(&sid), ops.clone(), &[&target]).unwrap();
    assert_eq!(
        block["cites"],
        json!([{"id":gone,"state":"voided"},{"id":other,"state":"unseen"},
            {"id":"FT-999","state":"unknown"}]),
        "{block}"
    );
    // read it, then someone changes it: it is stale, not unseen
    t.ok("get", json!({"ids":[other],"session":sid}), "claude");
    let block = t.block(Some(&sid), ops.clone(), &[&target]).unwrap();
    assert!(
        !block.to_string().contains(&format!("\"{other}\"")),
        "{block}"
    );
    t.agent_write(
        json!({"op":"update","id":other,"expected_version":t.version(&other),
        "set":{"subject":"paint the toy shelf red"}}),
    );
    let block = t.block(Some(&sid), ops, &[&target]).unwrap();
    assert!(
        block["cites"]
            .as_array()
            .unwrap()
            .contains(&json!({"id":other,"state":"changed"})),
        "{block}"
    );
}

#[test]
fn the_block_stays_under_the_cap() {
    let t = Rig::new();
    for i in 0..8 {
        let text = "A made-up rule with a first line long enough to be cut off here.";
        t.rule(&format!("RULE-S-{}", 60 + i), &["op:create"], text);
    }
    let subject = "cites FT-991 FT-992 FT-993 FT-994 FT-995 FT-996";
    let ops = json!([{"op":"create","kind":"task","subject":subject,"status":"todo"}]);
    let block = t.block(None, ops, &[]).unwrap();
    let cost = flynnos_mcp::budget::estimate_tokens(&block.to_string());
    assert!(cost <= advice::CAP_TOKENS, "{cost}: {block}");
    assert!(!block["rules"].as_array().unwrap().is_empty(), "{block}");
}

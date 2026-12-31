//! Lane 2E: the lead's `desk`, `said` and `waiting_on_flynn` in the pack
//! `brief` gives a session bound to a `pm` work order. Every word is invented.
// needs lanes 2G (the pack), 3A and 3B (waits, the board) and 6A (ask_round,
// dispute_said).

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Done, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::cell::Cell;
use std::sync::Arc;

struct Rig {
    core: Core<MemStore>,
    tron: Arc<Tron<MemStore>>,
    writes: Cell<u32>,
}

/// A core with FT-1, the lead's order CP-1 on it (`role`), nothing else.
fn rig(role: &str) -> Rig {
    let clock = Arc::new(ManualClock::new(1_796_472_000_000));
    let zone = HomeZone::default();
    let tron = Arc::new(
        Tron::boot(
            MemStore::new(),
            flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
            TronConfig::default(),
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
    let core = Core::new(
        tron.clone(),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_sextant(Arc::new(sx));
    let r = Rig {
        core,
        tron,
        writes: Cell::new(0),
    };
    r.write(json!([
        {"op":"create","kind":"task","fields":{"subject":"paint the fence","status":"doing"}},
        {"op":"create","kind":"handoff","fields":{"objective":"run the job","item":"FT-1",
            "remaining":["all of it"],"receiver":"any","role":role}}
    ]));
    r
}

impl Rig {
    fn write(&self, ops: Value) {
        self.write_as(&Principal::mcp("setup", "s0"), ops);
    }

    /// An order as it stands later, or as another session issued it. An agent
    /// cannot create one so, so a person on the Portal seeds it.
    fn seed(&self, ops: Value) {
        self.write_as(&Principal::web_human("flynn", "portal:s-0"), ops);
    }

    fn write_as(&self, who: &Principal, ops: Value) {
        self.writes.set(self.writes.get() + 1);
        let p = self.tron.plan(who, &ops, None).expect("plan");
        let key = format!("k-desk-{:04}", self.writes.get());
        let Ok(Done::Applied(_)) = self.tron.apply(who, p.n, &key) else {
            panic!("not applied: {ops}");
        };
    }

    /// The newest item of `kind`, as its id.
    fn newest(&self, kind: &str) -> String {
        self.core.store.read(|v, _| {
            let it = v.items.values().filter(|i| i.kind == kind);
            let last = it.max_by_key(|i| i.created.rc).expect("an item");
            flynnos_items::ids::display(last.id)
        })
    }

    fn newest_comment(&self) -> u64 {
        self.core.store.read(|v, _| {
            let all = v.comments.values().flatten();
            all.map(|c| c.no).max().expect("a comment")
        })
    }

    fn brief(&self, args: Value) -> Value {
        let who = Ident {
            actor: Some(Actor {
                agent: "desk-a".into(),
                session: "desk-a-conn".into(),
            }),
            door: Door::Local,
            scopes: None,
        };
        let r = self.core.call("brief", args.as_object().cloned(), &who);
        let out = r.structured_content.clone().unwrap_or(Value::Null);
        assert_ne!(r.is_error, Some(true), "{out}");
        out
    }

    fn lead(&self) -> Value {
        self.brief(json!({"work":"CP-1","budget":8000}))
    }

    /// A ticket under FT-1 in `doing`, and a builder's order on it.
    fn order(&self, n: u32, extra: Value) -> String {
        self.write(json!([{"op":"create","kind":"task","fields":{
            "subject": format!("paint board {n}"), "status":"doing"}, "parent":"FT-1"}]));
        let mut f = json!({"objective": format!("paint board {n}"), "item": self.newest("task"),
            "remaining":["prime","paint"], "receiver":"any", "role":"builder",
            "model":"claude-sonnet-5-6"});
        for (k, v) in extra.as_object().unwrap() {
            f[k] = v.clone();
        }
        self.seed(json!([{"op":"create","kind":"handoff","fields":f}]));
        self.newest("handoff")
    }
}

fn lines(pack: &Value) -> Vec<String> {
    pack["desk"]["rows"]
        .as_array()
        .unwrap_or_else(|| panic!("no desk: {pack}"))
        .iter()
        .map(|r| r.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn only_the_lead_gets_the_three_parts() {
    for (role, has) in [("pm", true), ("builder", false)] {
        let r = rig(role);
        r.order(1, json!({}));
        r.write(json!([{"op":"ask_round","about":["FT-1"],"weight":"small",
            "qs":[{"n":1,"q":"Green or blue?","rec":"yes"}]}]));
        let pack = r.lead();
        for part in ["desk", "said", "waiting_on_flynn"] {
            assert_eq!(pack.get(part).is_some(), has, "{role} {part}: {pack}");
        }
    }
}

#[test]
fn an_order_the_lead_issued_is_on_the_desk_wherever_its_ticket_is() {
    let r = rig("pm");
    let session = r.lead()["session"].as_str().unwrap().to_owned();
    // the field `parent` is the issuing session; the op's own `parent` is the
    // item above in the tree, which takes only an item id
    let order = |parent: &str| {
        r.write(json!([{"op":"create","kind":"task",
            "fields":{"subject":"paint the shed","status":"doing"}}]));
        r.seed(json!([{"op":"create","kind":"handoff","fields":{
            "objective":"paint the shed","item":r.newest("task"),"remaining":["paint"],
            "receiver":"any","role":"builder","parent":parent}}]));
        r.newest("handoff")
    };
    let mine = order(&session);
    order("s-99-zzzz");
    let pack = r.brief(json!({"session":session,"budget":8000}));
    let l = lines(&pack);
    assert_eq!(l.len(), 1, "{pack}");
    assert!(l[0].starts_with(&format!("{mine} ")), "{pack}");
}

#[test]
fn twelve_helpers_fit_about_420_tokens() {
    let r = rig("pm");
    for n in 0..12 {
        r.order(n, json!({"state":"accepted","accepted_by":"s-99-gone"}));
    }
    let pack = r.lead();
    assert_eq!(lines(&pack).len(), 12, "{pack}");
    assert!(pack["desk"].get("more").is_none(), "{pack}");
    // four characters to a token
    let size = pack["desk"].to_string().len();
    assert!(size <= 420 * 4, "{size}");
}

#[test]
fn an_unmet_line_needs_flynn_and_the_boards_red_comes_first() {
    let r = rig("pm");
    let open = r.order(1, json!({}));
    let cut = r.order(
        2,
        json!({"state":"returned","result":"partial","returned":[
            {"n":1,"met":true},{"n":2,"met":false,"why":"no paint left"}]}),
    );
    let gone = r.order(3, json!({"state":"accepted","accepted_by":"s-99-gone"}));
    let pack = r.lead();
    let l = lines(&pack);
    assert_eq!(l.len(), 3, "{pack}");
    let of = |id: &str| {
        l.iter()
            .position(|x| x.starts_with(&format!("{id} ")))
            .unwrap()
    };
    assert!(l[of(&gone)].ends_with("idle, wait NONE [red]"), "{pack}");
    assert!(
        l[of(&cut)].contains("returned partial, line 2 unmet: needs Flynn"),
        "{pack}"
    );
    assert!(l[of(&open)].contains("not accepted"), "{pack}");
    assert_eq!(of(&open), 2, "{pack}");
}

#[test]
fn an_answer_keeps_its_label_until_he_taps() {
    let r = rig("pm");
    r.write(json!([{"op":"relay_answer","about":"FT-1",
        "qs":[{"n":1,"q":"Paint the gate?","rec":"yes"}],
        "answers":[{"n":1,"choice":"yes"}],
        "words":"yes paint it","said_at":"2026-03-09T17:29"}]));
    let cm = r.newest_comment();
    let first = r.lead();
    let row = first["said"]["rows"][0].as_str().unwrap();
    assert!(row.starts_with(&format!("cm-{cm} ")), "{row}");
    assert!(
        row.ends_with("03-09 17:29 relayed: 1=yes \"yes paint it\""),
        "{row}"
    );
    let again = json!({"session": first["session"], "budget":8000});
    assert!(r.brief(again.clone()).get("said").is_none());
    // the tap brings the old row back with its new label
    let tap = json!([{"op":"dispute_said","to":format!("cm-{cm}")}]);
    let owner = Principal::web_human("owner", "s1");
    assert!(matches!(
        r.tron.apply_inline(&owner, &tap, "k-desk-tap1"),
        Ok(Done::Applied(_))
    ));
    let pack = r.brief(again);
    let row = pack["said"]["rows"][0]
        .as_str()
        .unwrap_or_else(|| panic!("{pack}"));
    assert!(row.contains(" disputed: 1=yes"), "{row}");
}

#[test]
fn an_asked_round_waits_on_him_until_it_is_answered() {
    let r = rig("pm");
    r.write(json!([{"op":"ask_round","about":["FT-1"],"weight":"small",
        "qs":[{"n":1,"q":"Green or blue?","rec":"yes"},
              {"n":2,"q":"Two coats?","rec":"yes"}]}]));
    let cm = format!("cm-{}", r.newest_comment());
    let answer = |n: u32| {
        r.write(
            json!([{"op":"relay_answer","to":cm,"answers":[{"n":n,"choice":"yes"}],
            "words":"yes","said_at":"2026-03-09T17:29"}]),
        );
        r.lead()
    };
    let pack = r.lead();
    assert_eq!(pack["said"]["open_asks"], json!([cm]), "{pack}");
    assert_eq!(
        pack["waiting_on_flynn"],
        json!({"count":1,"frees":1,"rows":[{"item":cm,"title":"Green or blue?","frees":1}]}),
        "{pack}"
    );
    // half answered is still open, on the question that is left
    let pack = answer(1);
    assert_eq!(
        pack["waiting_on_flynn"]["rows"][0]["title"], "Two coats?",
        "{pack}"
    );
    let pack = answer(2);
    assert!(pack["said"].get("open_asks").is_none(), "{pack}");
    assert!(pack.get("waiting_on_flynn").is_none(), "{pack}");
}

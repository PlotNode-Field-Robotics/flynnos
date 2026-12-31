//! Tests of ledger lane 2A: what a session's work covers, and when two path
//! lists name a common file.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::scope::{Scope, paths_overlap, scope_of};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn hit(a: &str, b: &str) -> bool {
    !paths_overlap(&[a.to_owned()], &[b.to_owned()]).is_empty()
}

#[test]
fn a_dir_entry_covers_what_is_under_it_and_nothing_beside_it() {
    for (a, b) in [
        ("src/a.rs", "src/a.rs"),
        ("src/**", "src/a.rs"),
        ("src/deep/a.rs", "src/**"),
        ("src/**", "src/deep/**"),
        ("src/**", "src/**"),
        ("./src/a.rs", "src//a.rs"),
        ("./src/**", "src/a.rs"),
    ] {
        assert!(hit(a, b), "{a} and {b}");
        assert!(hit(b, a), "{b} and {a}");
    }
    for (a, b) in [
        ("src/**", "src2/a.rs"),
        ("src/a.rs", "src/b.rs"),
        ("src/a.rs", "src/a.rs.bak"),
        ("src/deep/**", "src/other/**"),
        // the folder's own name is a file beside it, not something under it
        ("src/**", "src"),
        ("src/A.rs", "src/a.rs"),
    ] {
        assert!(!hit(a, b), "{a} and {b}");
        assert!(!hit(b, a), "{b} and {a}");
    }
}

#[test]
fn overlap_gives_each_pair_as_written() {
    let s = |l: &[&str]| l.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
    let got = paths_overlap(
        &s(&["web/**", "src/a.rs", "docs/x.md"]),
        &s(&["src/**", "web/app.ts"]),
    );
    assert_eq!(
        got,
        [
            ("web/**".to_owned(), "web/app.ts".to_owned()),
            ("src/a.rs".to_owned(), "src/**".to_owned()),
        ]
    );
}

struct T {
    core: Core<MemStore>,
    sx: Arc<Sextant>,
}

fn t() -> T {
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
    let sx = Arc::new(
        Sextant::open(
            Box::new(MemOpStore::new(clock.clone())),
            clock,
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap(),
    );
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_sextant(sx.clone());
    T { core, sx }
}

impl T {
    fn ok(&self, name: &str, args: Value) -> Value {
        let who = Ident {
            actor: Some(Actor {
                agent: "desk-a".into(),
                session: "desk-a-conn".into(),
            }),
            door: Door::Local,
            scopes: None,
        };
        let r = self.core.call(name, args.as_object().cloned(), &who);
        let sc = r.structured_content.clone().unwrap_or(Value::Null);
        assert!(!r.is_error.unwrap_or(false), "{name} {args} failed: {sc}");
        sc
    }

    /// Creates one item; returns its id as written.
    fn make(&self, session: &str, kind: &str, fields: Value, key: &str) -> String {
        self.create(
            session,
            json!({"op":"create","kind":kind,"fields":fields}),
            key,
        )
    }

    fn create(&self, session: &str, op: Value, key: &str) -> String {
        let p = self.ok("plan", json!({"ops":[op],"session":session}));
        let r = self.ok(
            "apply",
            json!({"plan_id":p["plan_id"],"idempotency_key":key,"session":session}),
        );
        r["data"]["created_ids"][0].as_str().unwrap().to_owned()
    }

    fn scope(&self, session: &str) -> Scope {
        let s = self.sx.session(session).expect("the session");
        let shown = self.sx.shown(session);
        self.core.store.read(|v, now| scope_of(v, now, &s, &shown))
    }

    fn session(&self) -> String {
        self.ok("brief", json!({}))["session"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}

/// `FT-12` as the id the view uses.
fn id(s: &str) -> u64 {
    let (p, n) = s.split_once('-').expect("an id");
    flynnos_items::ids::make_id(p, n.parse().unwrap()).unwrap()
}

fn task(subject: &str) -> Value {
    json!({"subject":subject,"status":"todo"})
}

/// A ticket under a parent, one item linked each way, one unrelated, and a
/// work order on the ticket.
struct World {
    t: T,
    sid: String,
    /// A second session, briefed before there was anything to show it.
    helper: String,
    parent: String,
    ticket: String,
    out: String,
    back: String,
    other: String,
    order: String,
}

fn world() -> World {
    let t = t();
    let sid = t.session();
    let helper = t.session();
    let parent = t.make(&sid, "epic", task("synthetic push"), "k-2a-0001");
    // an item's parent is named on the op, not in its fields
    let ticket = t.create(
        &sid,
        json!({"op":"create","kind":"task","parent":parent,"fields":task("synthetic ticket")}),
        "k-2a-0002",
    );
    let out = t.make(&sid, "task", task("linked from the ticket"), "k-2a-0003");
    let back = t.make(&sid, "task", task("links to the ticket"), "k-2a-0004");
    let other = t.make(&sid, "task", task("unrelated"), "k-2a-0005");
    let p = t.ok(
        "plan",
        json!({"ops":[
            {"op":"link","from":ticket,"type":"relates","to":out},
            {"op":"link","from":back,"type":"blocks","to":ticket}
        ],"session":sid}),
    );
    t.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-2a-0006","session":sid}),
    );
    let order = t.make(
        &sid,
        "handoff",
        json!({"objective":"do the synthetic ticket","remaining":["one"],"receiver":"any",
            "item":ticket,"role":"builder","paths":["src/recall/**"],"devices":["bench"]}),
        "k-2a-0007",
    );
    World {
        t,
        sid,
        helper,
        parent,
        ticket,
        out,
        back,
        other,
        order,
    }
}

fn number(cp: &str) -> u64 {
    cp.strip_prefix("CP-").expect("a CP id").parse().unwrap()
}

#[test]
fn without_an_order_the_scope_is_only_what_the_session_holds() {
    let w = world();
    let fresh = w.helper.clone();
    w.t.ok("get", json!({"ids":[w.other],"session":fresh}));
    assert_eq!(w.t.scope(&fresh), Scope::default());
    w.t.ok(
        "claim",
        json!({"ids":[w.ticket],"idempotency_key":"k-2a-0010","session":fresh}),
    );
    let s = w.t.scope(&fresh);
    assert_eq!(s.items, [id(&w.ticket)].into());
    assert_eq!((s.work, s.ticket, s.role), (None, None, None));
    assert!(s.paths.is_empty() && s.devices.is_empty());
}

#[test]
fn an_order_brings_the_ticket_its_parents_and_its_links_and_grows_by_reading() {
    let w = world();
    let helper = w.helper.clone();
    assert!(w.t.sx.bind(&helper, Some(number(&w.order)), None, None));
    let s = w.t.scope(&helper);
    assert_eq!(s.work, Some(number(&w.order)));
    assert_eq!(s.ticket, Some(id(&w.ticket)));
    assert_eq!(s.role.as_deref(), Some("builder"));
    assert_eq!(s.paths, ["src/recall/**"]);
    assert_eq!(s.devices, ["bench"]);
    for want in [&w.ticket, &w.parent, &w.out, &w.back] {
        assert!(s.holds(id(want)), "{want} is missing: {s:?}");
    }
    assert!(!s.holds(id(&w.other)), "{s:?}");

    w.t.ok("get", json!({"ids":[w.other],"session":helper}));
    let grown = w.t.scope(&helper);
    assert!(grown.holds(id(&w.other)), "{grown:?}");
    assert_ne!(s.hash(), grown.hash());

    // and by holding: an item made after the order, claimed and linked to nothing
    let held = w.t.make(&w.sid, "task", task("held only"), "k-2a-0030");
    assert!(!w.t.scope(&helper).holds(id(&held)));
    w.t.ok(
        "claim",
        json!({"ids":[held],"idempotency_key":"k-2a-0031","session":helper}),
    );
    let with_claim = w.t.scope(&helper);
    assert!(with_claim.holds(id(&held)), "{with_claim:?}");
    assert_eq!(with_claim.ticket, Some(id(&w.ticket)));
}

#[test]
fn others_changes_count_inside_the_scope_only() {
    let w = world();
    let helper = w.helper.clone();
    assert!(w.t.sx.bind(&helper, Some(number(&w.order)), None, None));
    let marker = w.t.core.store.read(|v, _| v.last_seq);
    let count = |w: &World| {
        let s = w.t.scope(&helper);
        w.t.core
            .store
            .read(|v, _| s.changes_by_others(v, &helper, Some(marker)))
    };
    let comment = |on: &str, key: &str| {
        w.t.ok(
            "apply",
            json!({"ops":[{"op":"comment","id":on,"body":"synthetic"}],
                "idempotency_key":key,"session":w.sid}),
        );
    };
    comment(&w.other, "k-2a-0020");
    assert_eq!(count(&w), 0);
    comment(&w.parent, "k-2a-0021");
    assert_eq!(count(&w), 1);
}

#[test]
fn an_order_that_is_not_there_leaves_the_session_unbound() {
    let w = world();
    let helper = w.helper.clone();
    assert!(w.t.sx.bind(&helper, Some(9_999), None, None));
    assert_eq!(w.t.scope(&helper), Scope::default());
}

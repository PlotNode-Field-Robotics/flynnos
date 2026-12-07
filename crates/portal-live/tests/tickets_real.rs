//! The tickets backend and the full view against the REAL `flynnos-mcp`
//! binary over stdio, on a temporary ledger seeded through the server's own
//! writes. (`fake-arcade` is kept for link-failure cases only: it once
//! agreed with the bugs.)
//!
//! The binary is `target/<profile>/flynnos-mcp`; `cargo test --workspace`
//! builds it. Locally run `cargo build -p flynnos-mcp` first.

use flynnos_ui_core::tickets::{
    ClaimRef, Cmp, Op, PickKind, Query, StateFilter, Term, TicketsBackend, data::Value as Val,
};
use flynnos_ui_core::{Body, Event, KeyPress, KeySeq, Model, PanelId, ScreenVm};
use portal_live::client::McpClient;
use portal_live::config::CommandSpec;
use portal_live::tickets_backend::{LiveTicketsLens, McpTickets, READ_ONLY_BANNER};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

fn server() -> PathBuf {
    let exe = std::env::current_exe().expect("test exe");
    let bin = exe
        .parent()
        .and_then(|d| d.parent())
        .expect("target dir")
        .join(format!("flynnos-mcp{}", std::env::consts::EXE_SUFFIX));
    assert!(
        bin.exists(),
        "{} is missing: run `cargo build -p flynnos-mcp` (cargo test --workspace builds it)",
        bin.display()
    );
    bin
}

/// A temporary ledger file, removed with it.
struct Ledger(PathBuf);

impl Ledger {
    fn new() -> Ledger {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "portal-real-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Ledger(dir)
    }

    fn spec(&self, agent: &str, read_only: bool) -> CommandSpec {
        CommandSpec {
            program: server().to_string_lossy().into_owned(),
            args: [
                "--data",
                &self.0.join("disc.seg").to_string_lossy(),
                "--agent",
                agent,
                "--session",
                "t",
                "--read-only",
                if read_only { "true" } else { "false" },
                "--time-zone",
                "America/Phoenix",
            ]
            .map(String::from)
            .to_vec(),
        }
    }

    /// Runs `calls` as `agent` on its own server process, which ends with
    /// the call (the ledger is held by one process at a time).
    fn as_agent(&self, agent: &str, calls: &[(&str, Value)]) -> Vec<Value> {
        let mut c = McpClient::connect(&self.spec(agent, false), Duration::from_secs(20))
            .expect("the server starts");
        calls
            .iter()
            .map(|(t, a)| {
                c.call(t, a.clone(), Duration::from_secs(20))
                    .unwrap_or_else(|e| panic!("{t} {a}: {e}"))
            })
            .collect()
    }

    fn backend(&self, agent: &str) -> McpTickets {
        McpTickets::new(self.spec(agent, false))
    }

    /// PORTAL's key as it should be on ARCADE: `--human flynn`.
    fn human_spec(&self) -> CommandSpec {
        let mut s = self.spec("x", false);
        let at = s.args.iter().position(|a| a == "--agent").unwrap();
        s.args[at] = "--human".into();
        s.args[at + 1] = "flynn".into();
        s
    }
}

impl Drop for Ledger {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Five tickets written by agent `claude`: a task (FT-1) that a bug (FT-3)
/// blocks, a question (FT-2), an idea (FT-4) and a chore (FT-5).
fn seed(l: &Ledger) {
    let plan = l.as_agent(
        "claude",
        &[(
            "plan",
            json!({"ops": [
                {"op":"create","kind":"task","as":"$a","fields":{"subject":"wire the shed","status":"todo","priority":"high","due":"2026-12-20","tags":["solar"],"body":"run the conduit"}},
                {"op":"ask","fields":{"subject":"which breaker?","choices":["20A","30A"],"recommendation":"30A"}},
                {"op":"create","kind":"bug","as":"$b","fields":{"subject":"gauge reads zero","status":"confirmed","priority":"urgent"}},
                {"op":"link","from":"$b","type":"blocks","to":"$a"},
                {"op":"create","kind":"idea","fields":{"subject":"weather station","status":"new"}},
                {"op":"create","kind":"chore","fields":{"subject":"clean the filters","status":"todo"}}
            ]}),
        )],
    );
    let id = plan[0]["plan_id"].as_str().unwrap().to_string();
    l.as_agent(
        "claude",
        &[(
            "apply",
            json!({"plan_id": id, "idempotency_key": "k-seed-0001"}),
        )],
    );
}

fn titles(b: &mut McpTickets) -> Vec<String> {
    b.find(&Query::default())
        .expect("the server accepts the find")
        .rows
        .into_iter()
        .map(|r| format!("{} {}", r.id, r.subject))
        .collect()
}

#[test]
fn the_list_is_read_with_the_real_find_and_its_limits() {
    let l = Ledger::new();
    seed(&l);
    let mut b = l.backend("portal");
    // Query::default() asks for 500 rows and the row columns; the server's
    // schema allows 200 and 20 fields, so this fails if either is exceeded
    let p = b.find(&Query::default()).unwrap();
    assert_eq!(p.rows.len(), 5, "{:?}", p.rows);
    let task = p.rows.iter().find(|r| r.id == "FT-1").unwrap();
    assert_eq!(
        (task.kind.as_str(), task.priority.as_str(), task.v),
        ("task", "high", 1)
    );
    assert_eq!(task.due.as_deref(), Some("2026-12-20"));
    assert_eq!(task.tags, ["solar"]);
    assert!(!task.blocked_by.is_empty(), "the bug blocks it");
    assert!(task.unseen > 0);
    let q = p.rows.iter().find(|r| r.id == "FT-2").unwrap();
    assert_eq!(q.lane.id(), "needs_flynn");
    assert_eq!(q.choices, 2);
    assert_eq!(q.recommendation.as_deref(), Some("30A"));
    let idea = p.rows.iter().find(|r| r.id == "FT-4").unwrap();
    assert_eq!(idea.lane.id(), "ideas");
    // text, state, filter operators
    let found = b
        .find(&Query {
            text: "gauge".into(),
            ..Query::default()
        })
        .unwrap();
    assert_eq!(found.rows.len(), 1);
    let not_task = b
        .find(&Query {
            terms: vec![Term {
                field: "kind".into(),
                cmp: Cmp::Eq,
                value: "bug".into(),
            }],
            ..Query::default()
        })
        .unwrap();
    assert_eq!(not_task.rows.len(), 1);
    let ne = b
        .find(&Query {
            terms: vec![Term {
                field: "priority".into(),
                cmp: Cmp::Not,
                value: "urgent".into(),
            }],
            ..Query::default()
        })
        .unwrap();
    assert!(
        ne.rows.iter().all(|r| r.priority != "urgent"),
        "{:?}",
        ne.rows
    );
    let closed = b
        .find(&Query {
            state: StateFilter::Closed,
            ..Query::default()
        })
        .unwrap();
    assert!(closed.rows.is_empty());
    assert_eq!(b.pick(PickKind::Ticket, "weather").unwrap()[0].id, "FT-4");
    assert!(b.categories().is_ok());
    assert!(!b.today().is_empty());
}

#[test]
fn one_ticket_shows_its_claim_links_and_what_another_agent_changed() {
    let l = Ledger::new();
    seed(&l);
    // Flynn's view looks at FT-3 and marks it seen at its version
    let mut b = l.backend("portal");
    let t = b.get("FT-3").unwrap();
    assert_eq!((t.row.id.as_str(), t.row.v, t.seen), ("FT-3", 1, 0));
    assert!(
        t.links
            .iter()
            .any(|k| k.ty == "blocks" && k.other == "FT-1"),
        "{:?}",
        t.links
    );
    assert_eq!(
        b.mark_seen(Some(&[("FT-3".into(), 1)]), "k-seen-0001")
            .unwrap(),
        1
    );
    drop(b);
    // another agent changes it, with a reason
    let p = l.as_agent(
        "claude",
        &[(
            "plan",
            json!({"ops":[{"op":"update","id":"FT-3","expected_version":"v:1","set":{"priority":"high"},"reason":"less urgent now"}]}),
        )],
    );
    l.as_agent(
        "claude",
        &[(
            "apply",
            json!({"plan_id": p[0]["plan_id"], "idempotency_key": "k-upd-0001"}),
        )],
    );
    let mut b = l.backend("portal");
    let t = b.get("FT-3").unwrap();
    assert_eq!((t.row.v, t.seen), (2, 1));
    assert!(t.row.unseen > 0);
    assert_eq!(t.changes.len(), 1, "{:?}", t.changes);
    let c = &t.changes[0];
    assert_eq!(
        (c.agent.as_str(), c.op.as_str(), c.version),
        ("claude", "update", 2)
    );
    assert!(c.receipt.starts_with("rc-"));
    assert!(
        c.fields.iter().any(|f| f.field == "priority"),
        "{:?}",
        c.fields
    );
    assert!(
        c.reasons.iter().any(|r| r == "less urgent now"),
        "{:?}",
        c.reasons
    );
    assert!(!c.mine);
    assert!(c.at.is_some(), "the time is joined from history");
    assert!(t.history_len >= 2);
    // a claim: held by this agent here (claims live in one process's memory)
    let r = b
        .tool(
            "claim",
            json!({"ids":["FT-5"],"idempotency_key":"k-claim-0001"}),
        )
        .unwrap();
    assert!(
        r["data"]["claim"]
            .as_str()
            .is_some_and(|c| c.starts_with("cl-")),
        "{r}"
    );
    let t = b.get("FT-5").unwrap();
    let h = t.holder.expect("the claim is shown");
    assert_eq!(h.agent, "portal");
    assert!(h.claim.starts_with("cl-"), "{h:?}");
    let row = b
        .find(&Query::default())
        .unwrap()
        .rows
        .into_iter()
        .find(|r| r.id == "FT-5")
        .unwrap();
    assert!(row.holder.is_some(), "a list row says it is claimed");
    // release without the token is the owner's: refused over MCP
    let e = b
        .release(
            &[ClaimRef {
                claim: h.claim.clone(),
                token: None,
            }],
            "",
            "k-rel-0001",
        )
        .unwrap_err();
    assert_eq!(e.code, "not_permitted", "{e}");
}

#[test]
fn every_write_goes_through_the_real_server() {
    let l = Ledger::new();
    seed(&l);
    let mut b = l.backend("portal");
    // update: plan shows the change, apply writes, the version moves
    let plan = b
        .plan(&[Op::Update {
            id: "FT-1".into(),
            version: 1,
            set: vec![("priority".into(), Val::Text("urgent".into()))],
            unset: vec![],
            reason: Some("Flynn asked".into()),
        }])
        .unwrap();
    assert!(plan.preview[0].contains("priority"), "{:?}", plan.preview);
    let rc = b.apply(&plan.plan_id, "k-w-0001").unwrap();
    assert!(rc.id.starts_with("rc-"), "{rc:?}");
    let t = b.get("FT-1").unwrap();
    assert_eq!((t.row.priority.as_str(), t.row.v), ("urgent", 2));
    // a stale version is a conflict
    let e = b
        .plan(&[Op::Update {
            id: "FT-1".into(),
            version: 1,
            set: vec![("priority".into(), Val::Text("low".into()))],
            unset: vec![],
            reason: None,
        }])
        .unwrap_err();
    assert_eq!(e.code, "conflict", "{e}");
    // close (with its knock-ons) and reopen
    let p = b
        .plan(&[Op::Close {
            id: "FT-5".into(),
            version: 1,
            status: None,
            resolution: "done".into(),
            reason: None,
        }])
        .unwrap();
    b.apply(&p.plan_id, "k-w-0002").unwrap();
    assert!(!titles(&mut b).iter().any(|t| t.starts_with("FT-5")));
    // the version to pin is the one the server now shows
    let v = b.get("FT-5").unwrap().row.v;
    let p = b
        .plan(&[Op::Reopen {
            id: "FT-5".into(),
            version: v,
            reason: None,
        }])
        .unwrap();
    b.apply(&p.plan_id, "k-w-0003").unwrap();
    assert!(titles(&mut b).iter().any(|t| t.starts_with("FT-5")));
    // create
    let p = b
        .plan(&[Op::Create {
            kind: "task".into(),
            fields: vec![
                ("subject".into(), Val::Text("buy fuses".into())),
                ("status".into(), Val::Text("todo".into())),
            ],
        }])
        .unwrap();
    let rc = b.apply(&p.plan_id, "k-w-0004").unwrap();
    assert_eq!(rc.created.len(), 1, "{rc:?}");
    // quick capture, many ideas, one key
    let rc = b
        .capture(&["idea one".into(), "idea two".into()], "k-w-0005")
        .unwrap();
    assert_eq!(rc.created.len(), 2, "{rc:?}");
    // comment
    let rc = b
        .comment("FT-1", "cable is in the truck", "k-w-0006")
        .unwrap();
    assert!(rc.id.starts_with("rc-"));
    assert_eq!(
        b.get("FT-1").unwrap().comments.last().unwrap().body,
        "cable is in the truck"
    );
    // marking seen: one, then all
    assert_eq!(
        b.mark_seen(Some(&[("FT-1".into(), 2)]), "k-w-0007")
            .unwrap(),
        1
    );
    assert_eq!(b.get("FT-1").unwrap().seen, 2);
    assert!(b.mark_seen(None, "k-w-0008").unwrap() >= 1);
    // a retry with the same key writes nothing new
    let again = b.capture(&["idea one".into(), "idea two".into()], "k-w-0005");
    assert!(again.is_ok(), "{again:?}");
    assert_eq!(
        titles(&mut b)
            .iter()
            .filter(|t| t.ends_with("idea one"))
            .count(),
        1
    );
}

#[test]
fn a_read_only_key_reads_and_every_write_is_refused() {
    let l = Ledger::new();
    seed(&l);
    let mut b = McpTickets::new(l.spec("portal", true));
    let flag = b.read_only_flag();
    assert_eq!(titles(&mut b).len(), 5);
    assert!(b.get("FT-1").is_ok());
    assert!(!flag.load(Ordering::Acquire));
    let r = b.plan(&[Op::Update {
        id: "FT-1".into(),
        version: 1,
        set: vec![("priority".into(), Val::Text("low".into()))],
        unset: vec![],
        reason: None,
    }]);
    // planning writes nothing; apply (or the plan itself) is where it stops
    let e = match r {
        Err(e) => e,
        Ok(p) => b.apply(&p.plan_id, "k-ro-0001").unwrap_err(),
    };
    assert_eq!(e.code, "read_only", "{e}");
    assert!(flag.load(Ordering::Acquire));
    assert_eq!(
        b.comment("FT-1", "x", "k-ro-0002").unwrap_err().code,
        "read_only"
    );
    assert_eq!(
        b.capture(&["x".into()], "k-ro-0003").unwrap_err().code,
        "read_only"
    );
    assert_eq!(
        b.mark_seen(None, "k-ro-0004").unwrap(),
        0,
        "quiet once known"
    );
    assert_eq!(b.get("FT-1").unwrap().row.v, 1, "nothing changed");
}

// ---- the whole view on the real server ---------------------------------------

fn keys(m: &mut Model, seq: &str) {
    for k in KeySeq::parse(seq).unwrap().keys() {
        m.update(Event::Key(*k));
    }
}

fn typed(m: &mut Model, text: &str) {
    for c in text.chars() {
        m.update(Event::Key(KeyPress::ch(c)));
    }
}

fn view(l: &Ledger, read_only: bool) -> Model {
    let mut m = Model::new();
    m.install(Box::new(LiveTicketsLens::new(l.spec("portal", read_only))))
        .unwrap();
    m.update(Event::Resize {
        cols: 150,
        rows: 40,
    });
    m.update(Event::Key(KeyPress::parse("esc").unwrap()));
    keys(&mut m, "t");
    m
}

fn vm(m: &Model) -> flynnos_ui_core::tickets::vm::TicketsVm {
    let ScreenVm::Main(main) = m.view().screen else {
        panic!("not the main view");
    };
    match main
        .panels
        .into_iter()
        .find(|p| p.id == PanelId::TICKETS)
        .unwrap()
        .body
    {
        Body::Tickets(v) => *v,
        other => panic!("tickets panel shows {other:?}"),
    }
}

fn status(m: &Model) -> String {
    vm(m).status.map(|s| s.text).unwrap_or_default()
}

#[test]
fn the_view_lists_real_tickets_and_a_comment_writes_through() {
    let l = Ledger::new();
    seed(&l);
    let mut m = view(&l, false);
    assert_eq!(vm(&m).rows.len(), 5, "{:?}", status(&m));
    assert!(!status(&m).contains("READ-ONLY"));
    keys(&mut m, "c");
    typed(&mut m, "from PORTAL");
    keys(&mut m, "enter");
    let d = vm(&m).detail.expect("a ticket is open");
    assert!(d.sections.iter().any(|s| s.title.starts_with("COMMENTS")));
    drop(m);
    // it is on the server, by portal
    let mut b = l.backend("claude");
    let id = titles(&mut b)[0].split(' ').next().unwrap().to_string();
    let t = b.get(&id).unwrap();
    assert!(
        t.comments
            .iter()
            .any(|c| c.body == "from PORTAL" && c.by == "portal"),
        "{:?}",
        t.comments
    );
}

#[test]
fn a_refused_write_shows_the_read_only_banner() {
    let l = Ledger::new();
    seed(&l);
    let mut m = view(&l, true);
    assert_eq!(vm(&m).rows.len(), 5, "reads work");
    assert!(
        !status(&m).contains("READ-ONLY"),
        "no banner before a refusal"
    );
    keys(&mut m, "c");
    typed(&mut m, "this will be refused");
    keys(&mut m, "enter");
    assert_eq!(status(&m), READ_ONLY_BANNER);
    assert_eq!(vm(&m).rows.len(), 5);
}

#[test]
fn portal_writes_as_flynn_the_human_and_never_as_the_owner() {
    let l = Ledger::new();
    seed(&l);
    let mut b = McpTickets::new(l.human_spec());
    // ordinary writes work with no owner proof: update, capture, comment
    let p = b
        .plan(&[Op::Update {
            id: "FT-1".into(),
            version: 1,
            set: vec![("priority".into(), Val::Text("urgent".into()))],
            unset: vec![],
            reason: Some("from the Mac".into()),
        }])
        .unwrap();
    b.apply(&p.plan_id, "k-h-0001").unwrap();
    b.capture(&["idea from the mac".into()], "k-h-0002")
        .unwrap();
    b.comment("FT-1", "cable is in the truck", "k-h-0003")
        .unwrap();
    // shown as "Flynn (via Mac app)", on the ticket and on its last comment
    let t = b.get("FT-1").unwrap();
    assert_eq!(t.updated_by, "Flynn (via Mac app)");
    assert_eq!(t.comments.last().unwrap().by, "Flynn (via Mac app)");
    assert!(!b.is_owner());
    // the ledger says: agent flynn, role human (not agent, not owner)
    let h = l.as_agent("reader", &[("history", json!({"id": "FT-1"}))]);
    let all = h[0].to_string();
    assert!(
        all.contains(r#""agent":"flynn""#) && all.contains(r#""role":"human""#),
        "{all}"
    );
    assert!(!all.contains(r#""role":"owner""#), "{all}");
    // answering a question is the owner's: refused, as for any agent
    let e = b
        .plan(&[Op::Answer {
            id: "FT-2".into(),
            version: 1,
            answer: "30A".into(),
            reason: None,
        }])
        .map(|p| b.apply(&p.plan_id, "k-h-0004"))
        .map(|r| r.unwrap_err())
        .unwrap_or_else(|e| e);
    assert_eq!(e.code, "not_permitted", "{e}");
    let again = b.get("FT-2").unwrap();
    assert_ne!(again.row.status, "answered");
}

#[test]
fn an_agent_key_cannot_ask_to_be_flynn() {
    let l = Ledger::new();
    // the name is reserved: refused at start (the client sees a dropped link)
    let s = l.spec("flynn", false);
    let r = McpClient::connect(&s, Duration::from_secs(10));
    assert!(
        r.is_err()
            || r.unwrap()
                .call("brief", json!({}), Duration::from_secs(5))
                .is_err()
    );
}

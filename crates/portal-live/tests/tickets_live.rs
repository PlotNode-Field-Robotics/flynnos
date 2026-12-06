//! The tickets backend over MCP against `fake-arcade` (the real stdio
//! transport and the real tool shapes), and the full view on top of it.

use flynnos_ui_core::tickets::{
    BackendError, ClaimRef, Op, Query, StateFilter, TicketsBackend, data::Value as Val,
};
use flynnos_ui_core::view::OverlayVm;
use flynnos_ui_core::{Body, Event, KeyPress, KeySeq, Model, PanelId, ScreenVm};
use portal_live::config::CommandSpec;
use portal_live::tickets_backend::{LiveTicketsLens, McpTickets, READ_ONLY_BANNER};

const FAKE: &str = env!("CARGO_BIN_EXE_fake-arcade");

fn spec(read_only: bool) -> CommandSpec {
    CommandSpec {
        program: FAKE.into(),
        args: if read_only {
            vec!["--read-only".into()]
        } else {
            vec![]
        },
    }
}

fn backend() -> McpTickets {
    McpTickets::new(spec(false))
}

fn rows(b: &mut McpTickets) -> Vec<String> {
    b.find(&Query::default())
        .unwrap()
        .rows
        .into_iter()
        .map(|r| format!("{} {} {}", r.id, r.status, r.subject))
        .collect()
}

#[test]
fn the_list_and_one_ticket_are_read() {
    let mut b = backend();
    assert!(!b.is_owner(), "MCP carries no owner proof");
    let p = b.find(&Query::default()).unwrap();
    assert_eq!(p.rows.len(), 4);
    let r = &p.rows[0];
    assert_eq!((r.id.as_str(), r.v, r.kind.as_str()), ("FT-1", 1, "task"));
    assert_eq!(r.priority, "high");
    assert_eq!(r.due.as_deref(), Some("2026-12-08"));
    assert!(r.unseen > 0);
    let q = p.rows.iter().find(|r| r.id == "FT-2").unwrap();
    assert_eq!(q.lane.id(), "needs_flynn");
    assert_eq!(q.choices, 2);
    let t = b.get("FT-1").unwrap();
    assert_eq!(t.body, "run the conduit");
    assert_eq!(t.row.subject, "wire the shed");
    let none = b.find(&Query {
        state: StateFilter::Closed,
        ..Query::default()
    });
    assert_eq!(none.unwrap().rows.len(), 0);
    let found = b
        .find(&Query {
            text: "gauge".into(),
            ..Query::default()
        })
        .unwrap();
    assert_eq!(found.rows.len(), 1);
    assert_eq!(b.categories().unwrap(), ["home", "home.shed"]);
    assert_eq!(
        b.pick(flynnos_ui_core::tickets::PickKind::Ticket, "weather")
            .unwrap()[0]
            .id,
        "FT-4"
    );
    assert!(b.views().unwrap().iter().any(|v| v.id == "ready"));
}

#[test]
fn an_edit_plans_then_applies_and_bumps_the_version() {
    let mut b = backend();
    let plan = b
        .plan(&[Op::Update {
            id: "FT-1".into(),
            version: 1,
            set: vec![("priority".into(), Val::Text("urgent".into()))],
            unset: vec![],
            reason: Some("Flynn asked".into()),
        }])
        .unwrap();
    assert!(
        plan.preview[0].contains("priority: high → urgent"),
        "{:?}",
        plan.preview
    );
    let rc = b.apply(&plan.plan_id, "k-edit-0001").unwrap();
    assert!(rc.id.starts_with("rc-") && rc.undoable);
    assert_eq!(b.get("FT-1").unwrap().row.priority, "urgent");
    assert_eq!(b.get("FT-1").unwrap().row.v, 2);
}

#[test]
fn a_stale_edit_comes_back_as_a_conflict_with_the_overlap() {
    let mut b = backend();
    let e = b
        .plan(&[Op::Update {
            id: "FT-1".into(),
            version: 9,
            set: vec![("priority".into(), Val::Text("low".into()))],
            unset: vec![],
            reason: None,
        }])
        .unwrap_err();
    assert_eq!(e.code, "conflict");
    assert_eq!(e.overlap.len(), 1);
    assert_eq!(
        (e.overlap[0].field.as_str(), e.overlap[0].by.as_str()),
        ("priority", "claude")
    );
    assert_eq!(e.overlap[0].current, "urgent");
}

#[test]
fn close_reopen_create_and_capture_write() {
    let mut b = backend();
    let p = b
        .plan(&[Op::Close {
            id: "FT-3".into(),
            version: 1,
            status: None,
            resolution: "done".into(),
            reason: None,
        }])
        .unwrap();
    assert!(
        p.knock_ons.iter().any(|k| k.contains("FT-3 doing → done")),
        "{:?}",
        p.knock_ons
    );
    b.apply(&p.plan_id, "k-close-0001").unwrap();
    assert_eq!(rows(&mut b).len(), 3, "closed tickets leave the open list");
    let closed = b
        .find(&Query {
            state: StateFilter::Closed,
            ..Query::default()
        })
        .unwrap();
    assert_eq!(closed.rows[0].id, "FT-3");
    let p = b
        .plan(&[Op::Reopen {
            id: "FT-3".into(),
            version: 2,
            reason: None,
        }])
        .unwrap();
    b.apply(&p.plan_id, "k-reopen-0001").unwrap();
    assert_eq!(rows(&mut b).len(), 4);
    let p = b
        .plan(&[Op::Create {
            kind: "task".into(),
            fields: vec![
                ("subject".into(), Val::Text("buy fuses".into())),
                ("status".into(), Val::Text("todo".into())),
            ],
        }])
        .unwrap();
    let rc = b.apply(&p.plan_id, "k-new-0001").unwrap();
    assert_eq!(rc.created, ["FT-5"]);
    let rc = b
        .capture(&["idea one".into(), "idea two".into()], "k-cap-0001")
        .unwrap();
    assert_eq!(rc.created, ["FT-6", "FT-7"]);
    assert_eq!(rows(&mut b).len(), 7);
}

#[test]
fn comment_and_mark_seen_write_and_the_owner_release_is_refused() {
    let mut b = backend();
    let rc = b
        .comment("FT-1", "cable is in the truck", "k-cm-0001")
        .unwrap();
    assert!(rc.id.starts_with("rc-") && !rc.undoable);
    let t = b.get("FT-1").unwrap();
    assert_eq!(t.comments.len(), 1);
    assert_eq!(t.comments[0].body, "cable is in the truck");
    assert_eq!(b.get("FT-1").unwrap().seen, 0);
    let moved = b
        .mark_seen(Some(&[("FT-1".into(), 1)]), "k-seen-0001")
        .unwrap();
    assert_eq!(moved, 1);
    assert_eq!(b.get("FT-1").unwrap().seen, 1);
    assert_eq!(b.mark_seen(None, "k-seen-0002").unwrap(), 4);
    let e = b
        .release(
            &[ClaimRef {
                claim: "cl-1".into(),
                token: None,
            }],
            "stuck",
            "k-rel-0001",
        )
        .unwrap_err();
    assert_eq!(e.code, "not_permitted");
}

#[test]
fn a_read_only_key_refuses_every_write_and_reads_still_work() {
    let mut b = McpTickets::new(spec(true));
    let flag = b.read_only_flag();
    assert_eq!(rows(&mut b).len(), 4, "reads work");
    assert!(!flag.load(std::sync::atomic::Ordering::Acquire));
    let plan = b
        .plan(&[Op::Update {
            id: "FT-1".into(),
            version: 1,
            set: vec![("priority".into(), Val::Text("low".into()))],
            unset: vec![],
            reason: None,
        }])
        .unwrap();
    let e: BackendError = b.apply(&plan.plan_id, "k-ro-0001").unwrap_err();
    assert_eq!(e.code, "read_only");
    assert!(flag.load(std::sync::atomic::Ordering::Acquire));
    assert_eq!(
        b.comment("FT-1", "x", "k-ro-0002").unwrap_err().code,
        "read_only"
    );
    assert_eq!(
        b.capture(&["x".into()], "k-ro-0003").unwrap_err().code,
        "read_only"
    );
    // marking seen is quiet once the key is known to be read-only
    assert_eq!(b.mark_seen(None, "k-ro-0004").unwrap(), 0);
}

#[test]
fn a_dead_link_is_unavailable_not_a_hang() {
    let mut b = McpTickets::new(CommandSpec {
        program: "/nonexistent/ssh".into(),
        args: vec![],
    });
    let e = b.find(&Query::default()).unwrap_err();
    assert_eq!(e.code, "unavailable");
}

// ---- the whole view ----------------------------------------------------------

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

fn view(read_only: bool) -> Model {
    let mut m = Model::new();
    m.install(Box::new(LiveTicketsLens::new(spec(read_only))))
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
fn the_full_view_lists_live_tickets_and_a_comment_writes_through() {
    let mut m = view(false);
    let v = vm(&m);
    assert_eq!(v.rows.len(), 4, "the list came from the server");
    assert!(!status(&m).contains("READ-ONLY"));
    keys(&mut m, "c");
    typed(&mut m, "from PORTAL");
    keys(&mut m, "enter");
    let d = vm(&m).detail.expect("a ticket is open");
    assert!(
        d.sections.iter().any(|s| s.title.starts_with("COMMENTS")),
        "{:?}",
        d.sections.iter().map(|s| &s.title).collect::<Vec<_>>()
    );
}

#[test]
fn a_refused_write_shows_the_read_only_banner() {
    let mut m = view(true);
    assert_eq!(vm(&m).rows.len(), 4);
    assert!(
        !status(&m).contains("READ-ONLY"),
        "no banner before a refusal"
    );
    keys(&mut m, "c");
    typed(&mut m, "this will be refused");
    keys(&mut m, "enter");
    assert_eq!(status(&m), READ_ONLY_BANNER);
    // the list and the detail still work beside the banner
    assert_eq!(vm(&m).rows.len(), 4);
    let _ = matches!(m.view().overlay, Some(OverlayVm::Lens { .. }));
}

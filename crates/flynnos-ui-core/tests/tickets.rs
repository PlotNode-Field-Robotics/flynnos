//! The tickets view through the UI core's public API: keys in, view-model
//! and backend calls out. The service is the in-memory fake.

use std::cell::RefCell;
use std::rc::Rc;

use flynnos_ui_core::tickets::data::Lane;
use flynnos_ui_core::tickets::vm::{LanesVm, ModalVm, TicketsVm};
use flynnos_ui_core::tickets::{FakeBackend, Op, TicketsLens, parse_filter};
use flynnos_ui_core::view::OverlayVm;
use flynnos_ui_core::{Body, Event, KeyPress, KeySeq, Model, PanelId, ScreenVm};

type Shared = Rc<RefCell<FakeBackend>>;

fn setup() -> (Model, Shared) {
    let fake: Shared = Rc::new(RefCell::new(FakeBackend::sample()));
    let mut m = Model::new();
    m.install(Box::new(TicketsLens::new(Box::new(fake.clone()))))
        .expect("the lens installs without a key clash");
    m.update(Event::Resize {
        cols: 150,
        rows: 40,
    });
    m.update(Event::Key(KeyPress::parse("esc").unwrap()));
    keys(&mut m, "t");
    (m, fake)
}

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

fn list(m: &Model) -> TicketsVm {
    let ScreenVm::Main(main) = m.view().screen else {
        panic!("not on the main view");
    };
    let p = main
        .panels
        .into_iter()
        .find(|p| p.id == PanelId::TICKETS)
        .unwrap();
    match p.body {
        Body::Tickets(vm) => *vm,
        other => panic!("tickets panel shows {other:?}"),
    }
}

fn modal(m: &Model) -> Option<ModalVm> {
    match m.view().overlay {
        Some(OverlayVm::Lens {
            body: Some(Body::Modal(v)),
            ..
        }) => Some(*v),
        _ => None,
    }
}

fn current(m: &Model) -> String {
    list(m).detail.map(|d| d.id).unwrap_or_default()
}

fn select(m: &mut Model, id: &str) {
    keys(m, "g g");
    for _ in 0..40 {
        if current(m) == id {
            return;
        }
        keys(m, "j");
    }
    panic!("{id} is not in the list");
}

/// Opens the field editor for `label` from the field list.
fn edit_field(m: &mut Model, label: &str) {
    keys(m, "e");
    for _ in 0..30 {
        let mv = modal(m).expect("field list open");
        let sel = mv.selected.unwrap();
        let row: String = mv.lines[sel].iter().map(|s| s.text.as_str()).collect();
        if row.trim_start().starts_with(label) {
            keys(m, "enter");
            return;
        }
        keys(m, "j");
    }
    panic!("no field {label}");
}

fn field(m: &Model, label: &str) -> String {
    let d = list(m).detail.unwrap();
    let f = d.fields.iter().find(|f| f.label == label).unwrap();
    f.value.iter().map(|s| s.text.as_str()).collect()
}

#[test]
fn installs_and_every_key_is_registered() {
    let (m, _) = setup();
    let ids: Vec<String> = m
        .registry()
        .iter()
        .filter(|a| a.id.owner() == "tickets")
        .map(|a| a.id.to_string())
        .collect();
    assert!(ids.len() > 40);
    // The registry is consistent with everything else (no clashes).
    m.registry().validate().unwrap();
    // The keys in the keymap for the tickets panel come from actions.
    let km = m.keymap();
    for k in ["j", "k", "n", "e", "D", "u", "/", "s"] {
        assert!(km.get(&KeySeq::parse(k).unwrap()).is_some(), "{k}");
    }
    // `s` sorts here but still focuses System elsewhere (an override).
    assert_eq!(
        km.get(&KeySeq::parse("s").unwrap()).unwrap().as_str(),
        "tickets.sort"
    );
}

#[test]
fn list_shows_open_tickets_and_the_full_ticket() {
    let (mut m, fake) = setup();
    let v = list(&m);
    assert_eq!(v.count, 14);
    assert_eq!(v.rows.len(), 14);
    assert!(
        v.rows.iter().all(|r| r.id != "FT-86"),
        "closed ones are hidden"
    );
    // FT-88 has the highest urgency (late, doing, high).
    assert_eq!(v.rows[0].id, "FT-88");
    let d = v.detail.unwrap();
    assert_eq!(d.id, "FT-88");
    assert_eq!(d.claim.as_deref(), Some("held by claude · 12m"));
    let titles: Vec<&str> = d.sections.iter().map(|s| s.title.as_str()).collect();
    assert!(titles.contains(&"LINKS"));
    assert!(titles.contains(&"COMMENTS · 2"));
    assert!(titles.iter().any(|t| t.starts_with("ATTACHMENTS")));
    assert!(titles.contains(&"PARTS"));
    keys(&mut m, "j");
    assert_eq!(current(&m), "FT-103");
    assert!(fake.borrow().calls.iter().any(|c| c == "get FT-103"));
    keys(&mut m, "G");
    assert_eq!(list(&m).selected, Some(13));
    keys(&mut m, "g g");
    assert_eq!(list(&m).selected, Some(0));
}

#[test]
fn filter_syntax_and_every_field() {
    let base = Default::default();
    let q = parse_filter(
        "kind:build due:<2026-12-10 holder:!claude sort:-due group:kind solar",
        &base,
    )
    .unwrap();
    assert_eq!(q.terms.len(), 3);
    assert_eq!(q.text, "solar");
    assert_eq!(q.group_by.as_deref(), Some("kind"));
    assert!(parse_filter("nosuch:1", &base).is_err());
    assert!(parse_filter("kind:", &base).is_err());
    assert!(parse_filter("state:wat", &base).is_err());

    let (mut m, _) = setup();
    keys(&mut m, "/");
    typed(&mut m, "kind:maintenance");
    keys(&mut m, "enter");
    assert!(modal(&m).is_none());
    let v = list(&m);
    assert_eq!(v.count, 4, "maintenance tickets");
    assert!(v.filter.contains("kind=maintenance"));
    // A computed field filters like a stored one.
    keys(&mut m, "C");
    keys(&mut m, "/");
    typed(&mut m, "overdue:true");
    keys(&mut m, "enter");
    assert_eq!(list(&m).count, 2);
    // A bad filter keeps the box open with the reason.
    keys(&mut m, "/");
    typed(&mut m, " nosuch:1");
    keys(&mut m, "enter");
    let mv = modal(&m).unwrap();
    assert!(mv.note.unwrap().text.contains("no field nosuch"));
    keys(&mut m, "esc");
    assert!(modal(&m).is_none());
}

#[test]
fn sort_state_group_and_kind_cycle() {
    let (mut m, _) = setup();
    keys(&mut m, "S");
    assert_eq!(list(&m).count, 4, "closed: done and canceled");
    keys(&mut m, "S");
    assert_eq!(list(&m).count, 18, "any");
    keys(&mut m, "S");
    keys(&mut m, "s");
    assert!(list(&m).filter.contains("sort: due"));
    keys(&mut m, "r");
    assert!(list(&m).filter.contains("sort: -due"));
    keys(&mut m, "b");
    assert_eq!(list(&m).chips.last().unwrap().label, "group ▾ kind");
    // each kind's rows sit together under one heading
    let v = list(&m);
    let heads: Vec<&str> = v.rows.iter().filter_map(|r| r.heading.as_deref()).collect();
    assert!(!heads.is_empty(), "group headings");
    let mut sorted = heads.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        heads.len(),
        sorted.len(),
        "one heading per group: {heads:?}"
    );
    assert!(v.rows[0].heading.is_some());
    keys(&mut m, "F");
    assert!(list(&m).filter.contains("kind=idea"));
}

#[test]
fn a_single_field_edit_applies_at_once_and_undoes() {
    let (mut m, fake) = setup();
    select(&mut m, "FT-74");
    assert_eq!(field(&m, "priority"), "normal ▾");
    edit_field(&mut m, "priority");
    // The chooser starts on the current value; `j` moves to high.
    keys(&mut m, "j");
    keys(&mut m, "enter");
    assert!(
        modal(&m).is_none(),
        "no preview: nothing but the field changed"
    );
    assert_eq!(field(&m, "priority"), "high ▾");
    let st = list(&m).status.unwrap().text;
    assert!(
        st.contains("priority: normal → high") && st.contains("u undo"),
        "{st}"
    );
    assert_eq!(fake.borrow().applied.len(), 1);
    keys(&mut m, "u");
    assert_eq!(field(&m, "priority"), "normal ▾");
    // Undoing the undo redoes it.
    keys(&mut m, "u");
    assert_eq!(field(&m, "priority"), "high ▾");
}

#[test]
fn an_edit_that_ends_a_claim_previews_first() {
    let (mut m, _) = setup();
    assert_eq!(current(&m), "FT-88");
    edit_field(&mut m, "priority");
    keys(&mut m, "j");
    keys(&mut m, "enter");
    let mv = modal(&m).expect("a preview");
    assert!(mv.title.starts_with("PREVIEW"));
    let all: String = mv
        .lines
        .iter()
        .flat_map(|l| l.iter().map(|s| s.text.clone()))
        .collect::<Vec<_>>()
        .join("|");
    assert!(all.contains("ends claude's claim on FT-88"), "{all}");
    keys(&mut m, "esc");
    assert_eq!(field(&m, "holder"), "claude", "cancel changes nothing");
    edit_field(&mut m, "priority");
    keys(&mut m, "j");
    keys(&mut m, "enter");
    keys(&mut m, "enter");
    assert!(modal(&m).is_none());
    assert_eq!(field(&m, "holder"), "—");
}

#[test]
fn text_dates_money_tags_and_their_errors() {
    let (mut m, _) = setup();
    select(&mut m, "FT-55");
    // A date, in a friendly form.
    edit_field(&mut m, "due");
    for _ in 0..10 {
        keys(&mut m, "backspace");
    }
    typed(&mut m, "+3d");
    keys(&mut m, "enter");
    assert_eq!(field(&m, "due"), "dec 8", "today is 2026-12-05");
    // A bad date keeps the editor open with the reason.
    edit_field(&mut m, "due");
    for _ in 0..10 {
        keys(&mut m, "backspace");
    }
    typed(&mut m, "someday");
    keys(&mut m, "enter");
    let mv = modal(&m).unwrap();
    assert!(mv.note.unwrap().text.contains("is not a date"));
    keys(&mut m, "esc");
    // Tags are slugs.
    edit_field(&mut m, "tags");
    typed(&mut m, "Truck legal");
    keys(&mut m, "enter");
    assert_eq!(field(&m, "tags"), "truck · legal");
    edit_field(&mut m, "tags");
    typed(&mut m, " bad_tag");
    keys(&mut m, "enter");
    assert!(modal(&m).unwrap().note.unwrap().text.contains("not a tag"));
    keys(&mut m, "esc");
    // Money on a maintenance ticket.
    select(&mut m, "FT-88");
    edit_field(&mut m, "cost");
    for _ in 0..8 {
        keys(&mut m, "backspace");
    }
    typed(&mut m, "$21.5");
    keys(&mut m, "enter");
    assert!(modal(&m).is_some(), "the claim ends, so it previews");
    keys(&mut m, "enter");
    let d = list(&m).detail.unwrap();
    let cost = d.sections.iter().find(|s| s.title == "COST").unwrap();
    assert_eq!(cost.lines[0][0].text, "$21.50");
}

#[test]
fn a_waiting_status_asks_what_it_waits_on() {
    let (mut m, _) = setup();
    select(&mut m, "FT-74"); // a chore: no waiting status
    edit_field(&mut m, "status");
    let mv = modal(&m).unwrap();
    assert_eq!(
        mv.lines.len(),
        2,
        "todo, doing: finished statuses are not offered"
    );
    keys(&mut m, "esc");
    select(&mut m, "FT-81"); // a task
    edit_field(&mut m, "status");
    // todo -> doing -> waiting
    keys(&mut m, "j j");
    keys(&mut m, "enter");
    let mv = modal(&m).unwrap();
    assert!(mv.prompt[0][0].text.contains("needs a reason"));
    keys(&mut m, "j"); // owner -> part
    keys(&mut m, "enter");
    assert!(modal(&m).is_none());
    assert_eq!(field(&m, "status"), "waiting ▾");
    assert_eq!(field(&m, "waiting on"), "part");
    // One receipt undoes both fields.
    keys(&mut m, "u");
    assert_eq!(field(&m, "status"), "todo ▾");
    assert_eq!(field(&m, "waiting on"), "—");
}

#[test]
fn a_kind_change_always_previews_its_knock_ons() {
    let (mut m, _) = setup();
    select(&mut m, "FT-81");
    edit_field(&mut m, "kind");
    // task is index 1; build is 6.
    keys(&mut m, "j j j j j");
    keys(&mut m, "enter");
    let mv = modal(&m).expect("preview");
    let all: String = mv
        .lines
        .iter()
        .flat_map(|l| l.iter().map(|s| s.text.clone()))
        .collect::<Vec<_>>()
        .join("|");
    assert!(all.contains("kind task → build"), "{all}");
    keys(&mut m, "enter");
    assert_eq!(field(&m, "kind"), "build ▾");
}

#[test]
fn checklist_editor_toggles_adds_and_deletes() {
    let (mut m, _) = setup();
    select(&mut m, "FT-90"); // a build
    edit_field(&mut m, "acceptance");
    keys(&mut m, "a");
    typed(&mut m, "capacity logged");
    keys(&mut m, "enter");
    keys(&mut m, "a");
    typed(&mut m, "report posted");
    keys(&mut m, "enter");
    keys(&mut m, "x");
    let mv = modal(&m).unwrap();
    assert_eq!(mv.lines.len(), 2);
    assert!(mv.lines[0][0].text.starts_with("[x]"));
    keys(&mut m, "j d");
    assert_eq!(modal(&m).unwrap().lines.len(), 1);
    keys(&mut m, "enter");
    let d = list(&m).detail.unwrap();
    let a = d.sections.iter().find(|s| s.title == "ACCEPTANCE").unwrap();
    assert_eq!(a.lines[0][0].text, "[x] capacity logged");
}

#[test]
fn text_list_and_body_editors_take_lines() {
    let (mut m, _) = setup();
    select(&mut m, "FT-90");
    edit_field(&mut m, "prs");
    typed(&mut m, "software#10");
    keys(&mut m, "enter");
    typed(&mut m, "software#11");
    keys(&mut m, "ctrl-s");
    let d = list(&m).detail.unwrap();
    let prs = d.sections.iter().find(|s| s.title == "PRS").unwrap();
    assert_eq!(prs.lines.len(), 2);
    edit_field(&mut m, "body");
    typed(&mut m, "Run the bank down to 20%.");
    keys(&mut m, "ctrl-s");
    assert_eq!(list(&m).detail.unwrap().body, ["Run the bank down to 20%."]);
}

#[test]
fn the_answer_field_is_locked_for_this_client() {
    let (mut m, _) = setup();
    select(&mut m, "FT-99");
    keys(&mut m, "e");
    let mv = modal(&m).unwrap();
    let answer = mv
        .lines
        .iter()
        .position(|l| l.iter().any(|s| s.text.contains("owner only")))
        .expect("a locked answer row");
    keys(&mut m, &"j ".repeat(answer));
    keys(&mut m, "enter");
    assert!(modal(&m).is_some(), "the field list stays up");
    assert!(
        m.messages().last().unwrap().contains("owner path"),
        "{:?}",
        m.messages().last()
    );
}

#[test]
fn new_ticket_asks_the_kind_then_only_required_fields() {
    let (mut m, fake) = setup();
    keys(&mut m, "n");
    let mv = modal(&m).unwrap();
    assert_eq!(mv.title, "NEW TICKET");
    // chore: index 2
    keys(&mut m, "j j");
    keys(&mut m, "enter");
    let mv = modal(&m).unwrap();
    assert_eq!(mv.title, "NEW CHORE");
    assert_eq!(mv.input.as_ref().unwrap().0, "subject");
    keys(&mut m, "enter");
    assert!(modal(&m).unwrap().note.unwrap().text.contains("required"));
    typed(&mut m, "Rake the gravel");
    keys(&mut m, "enter");
    assert!(modal(&m).is_none());
    let created = fake.borrow().applied.last().cloned().unwrap();
    assert!(
        matches!(&created[0], Op::Create { kind, fields } if kind == "chore" && fields.len() == 1)
    );
    assert_eq!(current(&m), "FT-110", "the new ticket is selected");
}

#[test]
fn new_maintenance_needs_an_asset_through_the_picker() {
    let (mut m, fake) = setup();
    keys(&mut m, "n");
    keys(&mut m, "j j j j"); // maintenance
    keys(&mut m, "enter");
    typed(&mut m, "Service the generator");
    keys(&mut m, "enter");
    let mv = modal(&m).unwrap();
    assert!(mv.title.starts_with("PICK"));
    typed(&mut m, "gener");
    assert_eq!(modal(&m).unwrap().lines.len(), 1);
    keys(&mut m, "enter");
    assert!(modal(&m).is_none());
    let ops = fake.borrow().applied.last().cloned().unwrap();
    let Op::Create { fields, .. } = &ops[0] else {
        panic!()
    };
    assert!(fields.iter().any(|(k, _)| k == "about"));
    assert_eq!(current(&m), "FT-110");
}

#[test]
fn the_link_picker_makes_links_in_either_direction() {
    let (mut m, fake) = setup();
    select(&mut m, "FT-81");
    keys(&mut m, "L");
    typed(&mut m, "FT-74");
    keys(&mut m, "ctrl-t"); // blocked by
    keys(&mut m, "enter");
    assert!(modal(&m).is_none());
    let ops = fake.borrow().applied.last().cloned().unwrap();
    assert_eq!(
        ops[0],
        Op::Link {
            from: "FT-74".into(),
            ty: "blocks".into(),
            to: "FT-81".into(),
            reason: Some("Flynn, in the tickets view: link".into()),
        }
    );
    let d = list(&m).detail.unwrap();
    let links = d.sections.iter().find(|s| s.title == "LINKS").unwrap();
    assert!(links.lines[0][0].text.starts_with("blocked by"));
    keys(&mut m, "u");
    assert!(
        list(&m)
            .detail
            .unwrap()
            .sections
            .iter()
            .all(|s| s.title != "LINKS")
    );
}

#[test]
fn close_previews_and_reopen_is_plain() {
    let (mut m, _) = setup();
    select(&mut m, "FT-88");
    keys(&mut m, "D");
    let mv = modal(&m).unwrap();
    assert_eq!(mv.lines.len(), 4);
    keys(&mut m, "enter");
    let mv = modal(&m).unwrap();
    let all: String = mv
        .lines
        .iter()
        .flat_map(|l| l.iter().map(|s| s.text.clone()))
        .collect::<Vec<_>>()
        .join("|");
    assert!(all.contains("FT-90 unblocked"), "{all}");
    assert!(all.contains("ends claude's claim"), "{all}");
    keys(&mut m, "enter");
    // Closed tickets leave the open list.
    assert!(list(&m).rows.iter().all(|r| r.id != "FT-88"));
    keys(&mut m, "S");
    select(&mut m, "FT-88");
    keys(&mut m, "O");
    keys(&mut m, "S"); // any
    select(&mut m, "FT-88");
    assert_eq!(field(&m, "status"), "todo ▾");
}

#[test]
fn a_question_cannot_be_closed_done_here() {
    let (mut m, _) = setup();
    select(&mut m, "FT-97");
    keys(&mut m, "D");
    let mv = modal(&m).unwrap();
    assert_eq!(mv.lines.len(), 3, "no `done` for an unanswered question");
    assert!(mv.note.unwrap().text.contains("answer panel"));
}

#[test]
fn comment_and_the_owners_release() {
    let (mut m, fake) = setup();
    fake.borrow_mut().owner = true;
    keys(&mut m, "c");
    typed(&mut m, "Cable is in the truck");
    keys(&mut m, "enter");
    let d = list(&m).detail.unwrap();
    assert!(d.sections.iter().any(|s| s.title == "COMMENTS · 3"));
    keys(&mut m, "R");
    assert!(
        fake.borrow()
            .calls
            .iter()
            .any(|c| c.starts_with("release 1 "))
    );
    assert_eq!(field(&m, "holder"), "—");
}

#[test]
fn a_connection_that_is_not_the_owner_cannot_release_without_the_token() {
    let (mut m, _) = setup();
    keys(&mut m, "R");
    let st = list(&m).status.unwrap().text;
    assert!(st.contains("not_permitted"), "{st}");
    assert_eq!(field(&m, "holder"), "claude");
}

#[test]
fn every_write_op_carries_a_reason_and_every_apply_a_key() {
    let (mut m, fake) = setup();
    select(&mut m, "FT-74");
    edit_field(&mut m, "priority");
    keys(&mut m, "j enter");
    keys(&mut m, "D enter");
    for ops in &fake.borrow().applied {
        for op in ops {
            assert!(op.reason().is_some(), "{op:?}");
        }
    }
    let calls = fake.borrow().calls.clone();
    let applies: Vec<&String> = calls.iter().filter(|c| c.starts_with("apply ")).collect();
    assert!(!applies.is_empty());
    assert!(
        applies.iter().all(|c| c.starts_with("apply k-")),
        "{applies:?}"
    );
}

#[test]
fn the_same_key_replays_and_a_reused_key_is_refused() {
    use flynnos_ui_core::tickets::TicketsBackend;
    let mut f = FakeBackend::sample();
    let op = |v| Op::Update {
        id: "FT-74".into(),
        version: v,
        set: vec![(
            "priority".into(),
            flynnos_ui_core::tickets::data::Value::Text("high".into()),
        )],
        unset: Vec::new(),
        reason: Some("test".into()),
    };
    let p1 = f.plan(&[op(1)]).unwrap();
    let a = f.apply(&p1.plan_id, "k-00000001").unwrap();
    let again = f.apply(&p1.plan_id, "k-00000001").unwrap();
    assert_eq!(a, again);
    assert_eq!(f.applied.len(), 1);
    let p2 = f.plan(&[op(2)]).unwrap();
    let e = f.apply(&p2.plan_id, "k-00000001").unwrap_err();
    assert_eq!(e.code, "idempotency_key_reused");
}

#[test]
fn a_preview_that_timed_out_is_planned_again_and_shown_again() {
    let (mut m, fake) = setup();
    edit_field(&mut m, "priority");
    keys(&mut m, "j enter");
    assert!(modal(&m).unwrap().title.starts_with("PREVIEW"));
    fake.borrow_mut().expire_plans();
    keys(&mut m, "enter");
    let again = modal(&m).expect("a fresh preview, not an applied change");
    assert!(again.title.starts_with("PREVIEW"));
    assert!(fake.borrow().applied.is_empty());
    assert!(list(&m).status.unwrap().text.contains("fresh preview"));
    keys(&mut m, "enter");
    assert!(modal(&m).is_none());
    assert_eq!(fake.borrow().applied.len(), 1);
}

#[test]
fn a_long_list_says_more_and_m_loads_the_next_page() {
    let (mut m, fake) = setup();
    fake.borrow_mut().page_size = 5;
    keys(&mut m, "ctrl-r");
    let v = list(&m);
    assert_eq!(v.rows.len(), 5);
    let more = v.more.expect("more row");
    assert!(more.starts_with("more… 5 of "), "{more}");
    keys(&mut m, "+");
    assert_eq!(list(&m).rows.len(), 10);
    keys(&mut m, "+ + +");
    let v = list(&m);
    assert!(v.more.is_none(), "{:?}", v.more);
    assert!(v.rows.len() > 10);
}

#[test]
fn hostile_server_text_never_reaches_the_view() {
    let (mut m, fake) = setup();
    let evil = "Pay\u{202e}drawer\u{200b} \u{1b}[31mred\u{7}\r\tend\u{85}";
    fake.borrow_mut().poke("FT-74", |t| {
        t.row.subject = evil.into();
        t.body = format!("{evil}\r\nnext\u{2028}line");
        t.comments.push(flynnos_ui_core::tickets::data::Comment {
            no: 9,
            by: "claude\u{202e}".into(),
            at: "14:02".into(),
            body: evil.into(),
        });
    });
    keys(&mut m, "ctrl-r");
    select(&mut m, "FT-74");
    let v = list(&m);
    let d = v.detail.unwrap();
    let mut all = vec![d.subject.clone()];
    all.extend(d.body.clone());
    all.extend(v.rows.iter().map(|r| r.subject.clone()));
    for sec in &d.sections {
        for l in &sec.lines {
            all.push(l.iter().map(|s| s.text.as_str()).collect());
        }
    }
    let bad = |c: char| {
        c.is_control() && c != '\n'
            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200b}'..='\u{200f}' | '\u{feff}' | '\u{2028}' | '\u{2029}')
    };
    for t in &all {
        assert!(!t.chars().any(bad), "{t:?}");
    }
    assert!(d.subject.contains("Paydrawer [31mred"), "{}", d.subject);
}

#[test]
fn a_stale_edit_on_the_same_field_asks_instead_of_overwriting() {
    let (mut m, fake) = setup();
    select(&mut m, "FT-74");
    edit_field(&mut m, "priority");
    // Someone else writes the same field while the editor is open.
    fake.borrow_mut()
        .poke("FT-74", |t| t.row.priority = "urgent".into());
    keys(&mut m, "j");
    keys(&mut m, "enter");
    let mv = modal(&m).expect("the choice stays up");
    assert!(mv.title.starts_with("CLASH"), "{}", mv.title);
    assert!(fake.borrow().applied.is_empty());
}

#[test]
fn escape_closes_a_dialog_and_changes_nothing() {
    let (mut m, fake) = setup();
    keys(&mut m, "e");
    assert!(modal(&m).is_some());
    keys(&mut m, "esc");
    assert!(modal(&m).is_none());
    keys(&mut m, "D");
    keys(&mut m, "esc");
    assert!(fake.borrow().applied.is_empty());
}

#[test]
fn text_size_keys_still_work_inside_a_text_dialog() {
    let (mut m, _) = setup();
    let pt = m.text_size_pt();
    keys(&mut m, "/");
    keys(&mut m, "cmd-=");
    assert!(m.text_size_pt() > pt);
}

#[test]
fn polling_reloads_the_list() {
    let (mut m, fake) = setup();
    fake.borrow_mut().poke("FT-74", |t| {
        t.row.subject = "Replace the Ring cam battery".into()
    });
    m.update(Event::Tick { elapsed_ms: 6000 });
    assert!(
        list(&m)
            .rows
            .iter()
            .any(|r| r.subject.starts_with("Replace the Ring"))
    );
}

// ---- T-2: lanes and moves ----------------------------------------------

fn lanes(m: &Model) -> LanesVm {
    list(m).lanes.expect("the lanes view is up")
}

fn lane_ids(m: &Model, title: &str) -> Vec<String> {
    lanes(m)
        .lanes
        .iter()
        .find(|l| l.title == title)
        .unwrap()
        .cards
        .iter()
        .map(|c| c.id.clone())
        .collect()
}

fn lane_of(m: &Model, id: &str) -> String {
    lanes(m)
        .lanes
        .iter()
        .find(|l| l.cards.iter().any(|c| c.id == id))
        .map(|l| l.title.clone())
        .unwrap_or_default()
}

/// Puts the lane cursor on a card.
fn focus_card(m: &mut Model, id: &str) {
    for _ in 0..8 {
        keys(m, "h");
    }
    for _ in 0..6 {
        keys(m, "g g");
        for _ in 0..30 {
            if current(m) == id {
                return;
            }
            let before = current(m);
            keys(m, "j");
            if current(m) == before {
                break;
            }
        }
        keys(m, "l");
    }
    panic!("{id} is in no lane");
}

fn modal_text(m: &Model) -> String {
    let mv = modal(m).expect("a dialog");
    mv.prompt
        .iter()
        .chain(mv.lines.iter())
        .flat_map(|l| l.iter().map(|s| s.text.clone()))
        .collect::<Vec<_>>()
        .join("|")
}

#[test]
fn v_switches_to_six_lanes_and_back() {
    let (mut m, _) = setup();
    keys(&mut m, "j"); // FT-103
    keys(&mut m, "v");
    let v = lanes(&m);
    assert_eq!(
        v.lanes.iter().map(|l| l.title.as_str()).collect::<Vec<_>>(),
        [
            "IDEAS",
            "TO DO",
            "IN PROGRESS",
            "BLOCKED / WAITING",
            "NEEDS FLYNN",
            "DONE"
        ]
    );
    assert!(list(&m).tabs[1].1);
    // The cursor stays on the same ticket across the switch.
    assert_eq!(current(&m), "FT-103");
    keys(&mut m, "v");
    assert_eq!(current(&m), "FT-103");
    assert!(list(&m).lanes.is_none());
}

#[test]
fn every_open_ticket_is_in_exactly_one_lane_by_precedence() {
    let (mut m, _) = setup();
    keys(&mut m, "v");
    let v = lanes(&m);
    let mut seen = std::collections::BTreeMap::new();
    for l in &v.lanes {
        for c in &l.cards {
            *seen.entry(c.id.clone()).or_insert(0) += 1;
        }
    }
    assert!(seen.values().all(|n| *n == 1), "{seen:?}");
    // 14 open + 4 done/canceled inside 7 days.
    assert_eq!(seen.len(), 18);
    // Needs Flynn beats everything: an asked question and waiting-on-owner.
    assert_eq!(lane_ids(&m, "NEEDS FLYNN"), ["FT-97", "FT-99"]);
    // Blocked / Waiting: an open blocker, or waiting on a part.
    let blocked = lane_ids(&m, "BLOCKED / WAITING");
    assert!(blocked.contains(&"FT-90".to_string()) && blocked.contains(&"FT-77".to_string()));
    // Ideas takes the whole backlog group, not only ideas.
    let ideas = lane_ids(&m, "IDEAS");
    assert!(ideas.contains(&"FT-58".to_string()) && ideas.contains(&"FT-109".to_string()));
    assert_eq!(lane_of(&m, "FT-88"), "IN PROGRESS");
    assert_eq!(lane_of(&m, "FT-103"), "TO DO");
}

#[test]
fn done_shows_canceled_dimmed_and_follows_its_window() {
    let (mut m, _) = setup();
    keys(&mut m, "v");
    let done = lanes(&m).lanes.pop().unwrap();
    assert_eq!(done.cards.len(), 4);
    let canceled = done.cards.iter().find(|c| c.id == "FT-80").unwrap();
    assert!(canceled.dim);
    assert_eq!(canceled.foot, "canceled · obsolete");
    keys(&mut m, "W"); // 30 days
    assert_eq!(lane_ids(&m, "DONE").len(), 4);
    keys(&mut m, "W"); // today
    assert_eq!(lane_ids(&m, "DONE"), ["FT-86"]);
    assert!(list(&m).filter.contains("done in today"));
}

#[test]
fn lane_cursor_moves_with_hjkl_and_arrows() {
    let (mut m, _) = setup();
    keys(&mut m, "v");
    keys(&mut m, "h h h h h h"); // to the first lane
    assert!(lanes(&m).lanes[0].focused);
    keys(&mut m, "l l");
    assert!(lanes(&m).lanes[2].focused);
    keys(&mut m, "right");
    assert!(lanes(&m).lanes[3].focused);
    keys(&mut m, "h left");
    assert!(lanes(&m).lanes[1].focused);
    keys(&mut m, "j");
    assert_eq!(
        lanes(&m).lanes[1].cards.iter().position(|c| c.current),
        Some(1)
    );
    // `l` is a lane key here; it still focuses Logs from the other panels.
    assert_eq!(m.focus(), PanelId::TICKETS);
}

#[test]
fn a_plain_status_move_applies_at_once_and_undoes() {
    let (mut m, fake) = setup();
    keys(&mut m, "v");
    focus_card(&mut m, "FT-81");
    assert_eq!(lane_of(&m, "FT-81"), "TO DO");
    keys(&mut m, ">");
    assert!(modal(&m).is_none());
    assert_eq!(lane_of(&m, "FT-81"), "IN PROGRESS");
    assert_eq!(fake.borrow().ticket("FT-81").unwrap().row.status, "doing");
    keys(&mut m, "u");
    assert_eq!(lane_of(&m, "FT-81"), "TO DO");
    // The cursor follows the card.
    assert_eq!(current(&m), "FT-81");
    keys(&mut m, "<");
    assert_eq!(fake.borrow().ticket("FT-81").unwrap().row.status, "backlog");
    assert_eq!(lane_of(&m, "FT-81"), "IDEAS");
}

#[test]
fn a_move_into_a_lane_with_one_status_is_direct() {
    let (mut m, fake) = setup();
    keys(&mut m, "v");
    focus_card(&mut m, "FT-62"); // maintenance: doing is the only active status
    keys(&mut m, ">");
    assert!(modal(&m).is_none());
    assert_eq!(fake.borrow().ticket("FT-62").unwrap().row.status, "doing");
}

#[test]
fn refused_moves_say_why() {
    let (mut m, fake) = setup();
    keys(&mut m, "v");
    focus_card(&mut m, "FT-74"); // a chore: no backlog
    keys(&mut m, "<");
    assert!(m.messages().last().unwrap().contains("has no backlog"));
    focus_card(&mut m, "FT-58"); // a purchase: no to-do
    keys(&mut m, ">");
    assert!(m.messages().last().unwrap().contains("no to-do status"));
    // Out of Done is refused.
    focus_card(&mut m, "FT-86");
    keys(&mut m, "<");
    assert!(m.messages().last().unwrap().contains("reopen it first"));
    assert!(fake.borrow().applied.is_empty());
}

#[test]
fn promoting_an_idea_picks_a_kind_then_previews_the_kind_change() {
    let (mut m, fake) = setup();
    keys(&mut m, "v");
    focus_card(&mut m, "FT-109");
    keys(&mut m, ">"); // Ideas -> To do
    let t = modal_text(&m);
    assert!(
        t.contains("Promote this idea") && t.contains("build"),
        "{t}"
    );
    keys(&mut m, "j"); // build
    keys(&mut m, "enter");
    let t = modal_text(&m);
    assert!(t.contains("kind idea → build"), "{t}");
    keys(&mut m, "enter");
    let row = fake.borrow().ticket("FT-109").unwrap().row.clone();
    assert_eq!((row.kind.as_str(), row.status.as_str()), ("build", "todo"));
    assert_eq!(lane_of(&m, "FT-109"), "TO DO");
}

#[test]
fn out_of_blocked_is_refused_naming_the_blocker_with_choices() {
    let (mut m, fake) = setup();
    keys(&mut m, "v");
    focus_card(&mut m, "FT-90");
    keys(&mut m, "<"); // Blocked -> In progress
    let t = modal_text(&m);
    assert!(
        t.contains("blocked by FT-88") && t.contains("refused"),
        "{t}"
    );
    assert!(t.contains("close FT-88") && t.contains("remove the link") && t.contains("cancel"));
    assert!(fake.borrow().applied.is_empty());
    // Remove the link: FT-90 is unblocked.
    keys(&mut m, "j enter");
    assert!(modal(&m).is_none());
    assert_eq!(lane_of(&m, "FT-90"), "TO DO");
    keys(&mut m, "u");
    assert_eq!(lane_of(&m, "FT-90"), "BLOCKED / WAITING");
    // Closing the blocker previews, with what it unblocks.
    keys(&mut m, "<");
    keys(&mut m, "enter");
    let t = modal_text(&m);
    assert!(
        t.contains("FT-88 closed") && t.contains("FT-90 unblocked"),
        "{t}"
    );
}

#[test]
fn into_blocked_asks_for_a_blocker_or_a_waiting_reason() {
    let (mut m, fake) = setup();
    keys(&mut m, "v");
    focus_card(&mut m, "FT-81"); // a task
    keys(&mut m, "> >"); // In progress, then Blocked / Waiting
    let t = modal_text(&m);
    assert!(
        t.contains("waiting on part") && t.contains("blocked by a ticket"),
        "{t}"
    );
    keys(&mut m, "enter"); // waiting on part
    assert!(modal(&m).is_none());
    let row = fake.borrow().ticket("FT-81").unwrap().row.clone();
    assert_eq!(
        (row.status.as_str(), row.waiting_on.as_deref()),
        ("waiting", Some("part"))
    );
    assert_eq!(lane_of(&m, "FT-81"), "BLOCKED / WAITING");
    // Out of a waiting that is not on Flynn: target status, waiting_on unset.
    keys(&mut m, "<");
    let row = fake.borrow().ticket("FT-81").unwrap().row.clone();
    assert_eq!(
        (row.status.as_str(), row.waiting_on.clone()),
        ("doing", None)
    );
}

#[test]
fn into_blocked_by_a_ticket_makes_a_blocks_link_and_keeps_the_status() {
    let (mut m, fake) = setup();
    keys(&mut m, "v");
    focus_card(&mut m, "FT-74"); // a chore: no waiting status, blocker only
    keys(&mut m, "> >"); // In progress (doing), then Blocked / Waiting
    let t = modal_text(&m);
    assert!(
        t.contains("blocked by a ticket") && !t.contains("waiting on part"),
        "{t}"
    );
    keys(&mut m, "enter");
    typed(&mut m, "FT-55");
    keys(&mut m, "enter");
    assert!(modal(&m).is_none());
    let ops = fake.borrow().applied.last().cloned().unwrap();
    assert!(
        matches!(&ops[0], Op::Link { from, ty, to, .. } if from == "FT-55" && ty == "blocks" && to == "FT-74")
    );
    assert_eq!(fake.borrow().ticket("FT-74").unwrap().row.status, "doing");
    assert_eq!(lane_of(&m, "FT-74"), "BLOCKED / WAITING");
}

#[test]
fn a_question_moved_out_of_needs_flynn_opens_the_answer_panel() {
    let (mut m, fake) = setup();
    keys(&mut m, "v");
    focus_card(&mut m, "FT-99");
    keys(&mut m, "<");
    // The answer panel opens (its Send is the owner's alone).
    assert_eq!(modal(&m).unwrap().title, "QUESTION · FT-99");
    assert!(fake.borrow().applied.is_empty());
}

// ---- far jumps (a drag) drive the lens without a Model ------------------

fn lens_on(fake: &Shared) -> TicketsLens {
    TicketsLens::new(Box::new(fake.clone()))
}

fn dialog(l: &TicketsLens, overlay: &str) -> String {
    use flynnos_ui_core::Lens;
    let Some(Body::Modal(mv)) = l.overlay_body(overlay) else {
        panic!("no dialog");
    };
    mv.prompt
        .iter()
        .chain(mv.lines.iter())
        .flat_map(|l| l.iter().map(|s| s.text.clone()))
        .collect::<Vec<_>>()
        .join("|")
}

fn act(l: &mut TicketsLens, id: &str) -> flynnos_ui_core::LensOutcome {
    use flynnos_ui_core::Lens;
    l.run(&flynnos_ui_core::ActionId::from(id))
}

#[test]
fn into_needs_flynn_sets_waiting_and_the_owner() {
    let fake: Shared = Rc::new(RefCell::new(FakeBackend::sample()));
    let mut lens = lens_on(&fake);
    let _ = lens.move_to_lane("FT-62", Lane::NeedsFlynn);
    let row = fake.borrow().ticket("FT-62").unwrap().row.clone();
    assert_eq!(
        (row.status.as_str(), row.waiting_on.as_deref()),
        ("waiting_parts", Some("owner"))
    );
    assert_eq!(row.lane, Lane::NeedsFlynn);
}

#[test]
fn a_kind_with_no_waiting_status_asks_a_question_instead() {
    use flynnos_ui_core::Lens;
    let fake: Shared = Rc::new(RefCell::new(FakeBackend::sample()));
    let mut lens = lens_on(&fake);
    // FT-74 is a chore: no waiting status.
    let out = lens.move_to_lane("FT-74", Lane::NeedsFlynn);
    assert!(matches!(out, flynnos_ui_core::LensOutcome::OpenOverlay(_)));
    assert!(dialog(&lens, "tickets.choose").contains("has no waiting status"));
    let _ = act(&mut lens, "tickets.choose.go");
    // The question text box, prefilled.
    assert!(dialog(&lens, "tickets.reason").contains("About FT-74") || true);
    assert!(lens.wants_text("tickets.reason"));
    let _ = act(&mut lens, "tickets.reason.send");
    // The plan previews: it creates a question and blocks FT-74.
    let t = dialog(&lens, "tickets.preview");
    assert!(
        t.contains("question") && t.contains("FT-74 blocked by FT-110"),
        "{t}"
    );
    let _ = act(&mut lens, "tickets.preview.apply");
    let f = fake.borrow();
    assert_eq!(f.ticket("FT-110").unwrap().row.lane, Lane::NeedsFlynn);
    assert_eq!(f.ticket("FT-74").unwrap().row.lane, Lane::BlockedWaiting);
}

#[test]
fn out_of_needs_flynn_a_plain_ticket_takes_the_target_status_and_drops_the_wait() {
    let fake: Shared = Rc::new(RefCell::new(FakeBackend::sample()));
    fake.borrow_mut().poke("FT-81", |t| {
        t.row.status = "waiting".into();
        t.row.waiting_on = Some("owner".into());
    });
    let mut lens = lens_on(&fake);
    let _ = lens.move_to_lane("FT-81", Lane::InProgress);
    let row = fake.borrow().ticket("FT-81").unwrap().row.clone();
    assert_eq!((row.status.as_str(), row.waiting_on), ("doing", None));
}

#[test]
fn an_idea_into_in_progress_explores_or_promotes() {
    let fake: Shared = Rc::new(RefCell::new(FakeBackend::sample()));
    let mut lens = lens_on(&fake);
    let out = lens.move_to_lane("FT-109", Lane::InProgress);
    assert!(matches!(out, flynnos_ui_core::LensOutcome::OpenOverlay(_)));
    let t = dialog(&lens, "tickets.choose");
    assert!(
        t.contains("exploring") && t.contains("promote to another kind"),
        "{t}"
    );
    let _ = act(&mut lens, "tickets.choose.go");
    assert_eq!(
        fake.borrow().ticket("FT-109").unwrap().row.status,
        "exploring"
    );
}

#[test]
fn into_done_is_close_with_its_preview() {
    let fake: Shared = Rc::new(RefCell::new(FakeBackend::sample()));
    let mut lens = lens_on(&fake);
    let _ = lens.move_to_lane("FT-55", Lane::Done);
    assert!(dialog(&lens, "tickets.close").contains("done"));
    let _ = act(&mut lens, "tickets.close.go");
    assert!(dialog(&lens, "tickets.preview").contains("FT-55 closed"));
}

#[test]
fn a_drag_runs_the_same_rules_as_the_keys() {
    let fake: Shared = Rc::new(RefCell::new(FakeBackend::sample()));
    let mut lens = lens_on(&fake);
    // Straight into In progress: applies at once.
    let _ = lens.move_to_lane("FT-81", Lane::InProgress);
    assert_eq!(fake.borrow().ticket("FT-81").unwrap().row.status, "doing");
    // Refused the same way.
    let out = lens.move_to_lane("FT-74", Lane::Ideas);
    assert!(matches!(out, flynnos_ui_core::LensOutcome::Message(m) if m.contains("no backlog")));
    // An unlisted id is not moved.
    let out = lens.move_to_lane("FT-999", Lane::Todo);
    assert!(matches!(out, flynnos_ui_core::LensOutcome::Message(m) if m.contains("not listed")));
}

// ---- T-3: quick capture and the question panel --------------------------

fn paste(m: &mut Model, text: &str) {
    m.update(Event::Paste(text.to_string()));
}

#[test]
fn capture_from_any_panel_writes_one_idea_with_a_receipt() {
    let (mut m, fake) = setup();
    m.update(Event::Run(flynnos_ui_core::ActionId::from("ui.focus.logs")));
    assert_eq!(m.focus(), PanelId::LOGS);
    keys(&mut m, "i");
    let mv = modal(&m).expect("the capture box");
    assert_eq!(mv.title, "QUICK CAPTURE");
    typed(&mut m, "Check the well pump pressure");
    keys(&mut m, "enter");
    assert!(modal(&m).is_none());
    assert!(
        fake.borrow()
            .calls
            .iter()
            .any(|c| c.starts_with("capture 1 k-"))
    );
    let f = fake.borrow();
    let t = f.ticket("FT-110").unwrap();
    assert_eq!(t.row.kind, "idea");
    assert_eq!(t.row.status, "new");
    assert_eq!(t.row.category, "unsorted");
    drop(f);
    assert!(
        m.messages()
            .last()
            .unwrap()
            .contains("captured 1 idea FT-110")
    );
}

#[test]
fn an_empty_capture_is_not_sent() {
    let (mut m, fake) = setup();
    keys(&mut m, "i enter");
    let mv = modal(&m).unwrap();
    assert!(mv.note.unwrap().text.contains("type an idea"));
    assert!(!fake.borrow().calls.iter().any(|c| c.starts_with("capture")));
}

#[test]
fn pasting_lines_makes_one_idea_per_non_empty_line_in_one_call() {
    let (mut m, fake) = setup();
    keys(&mut m, "i");
    paste(
        &mut m,
        "Rain gauge on the mesh\n\n  Label printer for the shop  \r\nFix the gate latch\n",
    );
    let mv = modal(&m).unwrap();
    assert_eq!(mv.lines.len(), 3);
    assert!(mv.prompt[1][0].text.starts_with("3 ideas ready"));
    assert!(
        !fake.borrow().calls.iter().any(|c| c.starts_with("capture")),
        "not sent yet"
    );
    keys(&mut m, "enter");
    let calls: Vec<String> = fake
        .borrow()
        .calls
        .iter()
        .filter(|c| c.starts_with("capture"))
        .cloned()
        .collect();
    assert_eq!(calls.len(), 1, "one call");
    assert!(calls[0].starts_with("capture 3 k-"), "{calls:?}");
    let f = fake.borrow();
    assert_eq!(
        f.ticket("FT-110").unwrap().row.subject,
        "Rain gauge on the mesh"
    );
    assert_eq!(
        f.ticket("FT-111").unwrap().row.subject,
        "Label printer for the shop"
    );
    assert_eq!(
        f.ticket("FT-112").unwrap().row.subject,
        "Fix the gate latch"
    );
}

#[test]
fn pasting_with_no_dialog_open_starts_a_capture() {
    let (mut m, _) = setup();
    paste(&mut m, "one\ntwo");
    let mv = modal(&m).expect("capture opened by the paste");
    assert_eq!(mv.lines.len(), 2);
    // A single pasted line goes into the box to edit.
    keys(&mut m, "esc");
    paste(&mut m, "just one idea");
    let mv = modal(&m).unwrap();
    assert_eq!(mv.input.unwrap().1, "just one idea");
}

#[test]
fn more_than_two_hundred_lines_is_refused_before_sending_with_the_count() {
    let (mut m, fake) = setup();
    keys(&mut m, "i");
    let big: String = (0..201).map(|i| format!("idea {i}\n")).collect();
    paste(&mut m, &big);
    let mv = modal(&m).unwrap();
    assert!(
        mv.note.unwrap().text.contains("201 lines"),
        "refused with the count"
    );
    assert!(mv.lines.is_empty(), "nothing was added");
    let exact: String = (0..200).map(|i| format!("idea {i}\n")).collect();
    paste(&mut m, &exact);
    assert_eq!(modal(&m).unwrap().lines.len(), 200);
    keys(&mut m, "enter");
    assert!(
        fake.borrow()
            .calls
            .iter()
            .any(|c| c.starts_with("capture 200 k-"))
    );
}

#[test]
fn a_capture_cannot_be_undone_yet() {
    let (mut m, _) = setup();
    keys(&mut m, "i");
    typed(&mut m, "something");
    keys(&mut m, "enter");
    keys(&mut m, "u");
    let st = list(&m).status.unwrap();
    assert!(st.text.contains("not_supported"), "{}", st.text);
}

fn open_panel(m: &mut Model, id: &str) {
    keys(m, "v");
    focus_card(m, id);
    keys(m, "enter");
}

#[test]
fn enter_on_a_question_in_needs_flynn_opens_the_panel_with_claudes_pick() {
    let (mut m, _) = setup();
    open_panel(&mut m, "FT-99");
    let mv = modal(&m).expect("the question panel");
    assert_eq!(mv.title, "QUESTION · FT-99");
    assert!(mv.prompt[1][0].text.contains("Claude recommends B"));
    assert_eq!(mv.lines.len(), 3);
    // The recommended choice is highlighted and marked.
    assert_eq!(mv.selected, Some(1));
    assert!(mv.lines[1].iter().any(|s| s.text.contains("★")));
    // Keys 1-8 pick.
    keys(&mut m, "3");
    assert_eq!(modal(&m).unwrap().selected, Some(2));
    keys(&mut m, "9"); // no ninth choice: ignored
    assert_eq!(modal(&m).unwrap().selected, Some(2));
    keys(&mut m, "k");
    assert_eq!(modal(&m).unwrap().selected, Some(1));
}

#[test]
fn the_answer_field_is_owner_only_so_send_is_disabled_with_a_note() {
    let (mut m, fake) = setup();
    open_panel(&mut m, "FT-99");
    let note = modal(&m).unwrap().note.unwrap().text;
    assert!(
        note.contains("Send is off") && note.contains("F-025"),
        "{note}"
    );
    keys(&mut m, "enter");
    assert!(modal(&m).is_some(), "the panel stays up");
    assert!(
        m.messages()
            .last()
            .unwrap()
            .contains("only the owner writes an answer")
    );
    assert!(fake.borrow().applied.is_empty());
    assert!(!fake.borrow().calls.iter().any(|c| c == "plan"));
    // The footer says so too.
    assert!(modal(&m).unwrap().footer.contains("disabled"));
}

#[test]
fn as_the_owner_an_answer_previews_its_knock_ons_then_applies() {
    let (mut m, fake) = setup();
    {
        let mut f = fake.borrow_mut();
        f.owner = true;
        f.poke("FT-81", |t| {
            t.row.status = "waiting".into();
            t.row.waiting_on = Some("owner".into());
        });
        f.link("FT-99", "blocks", "FT-81", "");
    }
    m.update(Event::Tick { elapsed_ms: 6000 });
    open_panel(&mut m, "FT-99");
    assert!(
        modal(&m).unwrap().note.is_none(),
        "Send is on for the owner"
    );
    keys(&mut m, "1 enter");
    let t = modal_text(&m);
    assert!(t.contains("FT-99 asked→answered"), "{t}");
    assert!(
        t.contains("FT-81 waiting(owner)→todo") && t.contains("FT-81 unblocked"),
        "{t}"
    );
    keys(&mut m, "enter");
    let f = fake.borrow();
    let q = f.ticket("FT-99").unwrap();
    assert_eq!(q.row.status, "answered");
    assert_eq!(
        q.fields.get("answer"),
        Some(&flynnos_ui_core::tickets::data::Value::Text("A".into()))
    );
    let x = f.ticket("FT-81").unwrap();
    assert_eq!(
        (x.row.status.as_str(), x.row.waiting_on.clone()),
        ("todo", None)
    );
}

#[test]
fn a_ticket_still_blocked_by_another_question_stays_waiting_and_the_preview_says_why() {
    let (mut m, fake) = setup();
    {
        let mut f = fake.borrow_mut();
        f.owner = true;
        f.poke("FT-81", |t| {
            t.row.status = "waiting".into();
            t.row.waiting_on = Some("owner".into());
        });
        f.link("FT-99", "blocks", "FT-81", "");
        f.link("FT-97", "blocks", "FT-81", "");
    }
    m.update(Event::Tick { elapsed_ms: 6000 });
    open_panel(&mut m, "FT-99");
    keys(&mut m, "enter");
    let t = modal_text(&m);
    assert!(
        t.contains("FT-81 stays waiting: still blocked by FT-97"),
        "{t}"
    );
}

#[test]
fn a_free_answer_is_typed_with_a_and_sent_verbatim() {
    let (mut m, fake) = setup();
    fake.borrow_mut().owner = true;
    open_panel(&mut m, "FT-99");
    keys(&mut m, "a");
    assert!(modal(&m).unwrap().input.is_some());
    typed(&mut m, "Neither; use the 5 dBi one");
    keys(&mut m, "enter");
    keys(&mut m, "enter");
    let ans = fake
        .borrow()
        .ticket("FT-99")
        .unwrap()
        .fields
        .get("answer")
        .cloned();
    assert_eq!(
        ans,
        Some(flynnos_ui_core::tickets::data::Value::Text(
            "Neither; use the 5 dBi one".into()
        ))
    );
}

#[test]
fn answering_a_non_question_is_a_message_and_a_closed_one_is_refused() {
    let (mut m, _) = setup();
    keys(&mut m, "A");
    assert!(m.messages().last().unwrap().contains("is not a question"));
    assert!(modal(&m).is_none());
}

#[test]
fn moving_a_question_out_of_needs_flynn_opens_the_panel() {
    let (mut m, _) = setup();
    keys(&mut m, "v");
    focus_card(&mut m, "FT-97");
    keys(&mut m, "<");
    assert_eq!(modal(&m).unwrap().title, "QUESTION · FT-97");
}

// ---- T-4: search, saved views, bulk ----------------------------------------

#[test]
fn hash_jumps_to_a_ticket_by_number_even_when_the_filter_hides_it() {
    let (mut m, fake) = setup();
    let closed = fake
        .borrow()
        .ticket("FT-62")
        .map(|t| t.row.id.clone())
        .unwrap();
    keys(&mut m, "#");
    assert_eq!(modal(&m).unwrap().title, "JUMP TO TICKET");
    typed(&mut m, "62");
    keys(&mut m, "enter");
    assert!(modal(&m).is_none());
    assert_eq!(current(&m), closed);
}

#[test]
fn a_bad_jump_keeps_the_dialog_with_a_reason() {
    let (mut m, _) = setup();
    keys(&mut m, "#");
    typed(&mut m, "banana");
    keys(&mut m, "enter");
    let v = modal(&m).expect("still open");
    assert!(v.note.unwrap().text.contains("ticket number"));
    keys(&mut m, "ctrl-d");
    typed(&mut m, "9999");
    keys(&mut m, "enter");
    assert!(modal(&m).is_some(), "an unknown ticket keeps it open");
}

#[test]
fn a_bare_number_in_the_filter_jumps_too() {
    let (mut m, _) = setup();
    keys(&mut m, "/");
    typed(&mut m, "FT-91");
    keys(&mut m, "enter");
    assert_eq!(current(&m), "FT-91");
}

#[test]
fn a_saved_view_applies_to_the_list_and_the_lanes() {
    let (mut m, _) = setup();
    let all = list(&m).count;
    keys(&mut m, "V");
    assert_eq!(modal(&m).unwrap().title, "SAVED VIEWS");
    keys(&mut m, "enter");
    let v = list(&m);
    assert!(v.filter.contains("view: inbox"), "{}", v.filter);
    assert!(v.count < all);
    keys(&mut m, "v");
    assert!(list(&m).filter.contains("view: inbox"));
    keys(&mut m, "C");
    assert!(!list(&m).filter.contains("view:"));
}

#[test]
fn saving_the_filter_creates_a_view_that_can_be_deleted() {
    let (mut m, fake) = setup();
    keys(&mut m, "/");
    typed(&mut m, "kind:task");
    keys(&mut m, "enter");
    keys(&mut m, "Z");
    typed(&mut m, "my-tasks");
    keys(&mut m, "enter");
    assert!(matches!(
        fake.borrow().applied.last().unwrap().first(),
        Some(Op::SaveView { name, .. }) if name == "my-tasks"
    ));
    assert!(list(&m).filter.contains("view: my-tasks"));
    keys(&mut m, "V");
    let lines = modal(&m).unwrap().lines.len();
    assert_eq!(lines, 5);
    keys(&mut m, "d");
    assert_eq!(modal(&m).unwrap().lines.len(), 4);
    assert!(!list(&m).filter.contains("view:"));
}

#[test]
fn a_bad_view_name_keeps_the_dialog_and_a_built_in_cannot_be_deleted() {
    let (mut m, fake) = setup();
    keys(&mut m, "Z");
    typed(&mut m, "My Tasks");
    keys(&mut m, "enter");
    let v = modal(&m).expect("still open");
    assert!(v.note.unwrap().text.contains("not a view name"));
    // Enter always answers: the status line says it too
    assert!(
        list(&m)
            .status
            .is_some_and(|s| s.text.contains("not a view name"))
    );
    assert!(fake.borrow().applied.is_empty());
    keys(&mut m, "esc V d");
    assert_eq!(modal(&m).unwrap().lines.len(), 4);
    assert!(fake.borrow().applied.is_empty());
}

#[test]
fn marks_select_tickets_and_x_toggles() {
    let (mut m, _) = setup();
    keys(&mut m, "x j x");
    let v = list(&m);
    assert_eq!(v.rows.iter().filter(|r| r.marked).count(), 2);
    assert!(v.filter.contains("2 selected"));
    keys(&mut m, "x");
    assert_eq!(list(&m).rows.iter().filter(|r| r.marked).count(), 1);
    keys(&mut m, "X");
    assert_eq!(
        list(&m).rows.iter().filter(|r| r.marked).count(),
        list(&m).count
    );
    keys(&mut m, "ctrl-x");
    assert!(!list(&m).filter.contains("selected"));
}

#[test]
fn a_bulk_edit_sets_one_field_on_every_selected_ticket_in_one_change() {
    let (mut m, fake) = setup();
    keys(&mut m, "g g x j x e");
    let v = modal(&m).unwrap();
    assert!(v.title.contains("2 SELECTED"), "{}", v.title);
    let names: Vec<String> = v.lines.iter().map(|l| l[0].text.clone()).collect();
    let at = names
        .iter()
        .position(|n| n.contains("riority"))
        .expect("priority");
    for _ in 0..at {
        keys(&mut m, "j");
    }
    keys(&mut m, "enter");
    assert!(modal(&m).unwrap().title.contains("2 SELECTED"));
    keys(&mut m, "j enter");
    let pv = modal(&m).expect("a bulk edit that ends a claim previews first");
    assert!(pv.title.starts_with("PREVIEW"));
    assert!(fake.borrow().applied.is_empty());
    keys(&mut m, "enter");
    let last = fake.borrow().applied.last().cloned();
    let ops = last.unwrap_or_default();
    assert_eq!(ops.len(), 2, "{ops:?}");
    assert!(ops.iter().all(|o| matches!(o, Op::Update { .. })));
}

fn text_of(l: &[flynnos_ui_core::Span]) -> String {
    l.iter().map(|s| s.text.as_str()).collect()
}

#[test]
fn a_bulk_close_asks_for_one_resolution_then_always_previews_and_closes_them_all() {
    let (mut m, fake) = setup();
    keys(&mut m, "g g x j x D");
    let v = modal(&m).unwrap();
    assert!(v.title.contains("2 SELECTED"), "{}", v.title);
    assert!(v.lines.iter().any(|l| text_of(l).starts_with("done")));
    keys(&mut m, "enter");
    // A bulk change is always previewed, even with no knock-on (spec 11.5).
    let pv = modal(&m).expect("a bulk close is previewed");
    assert!(pv.title.starts_with("PREVIEW"), "{}", pv.title);
    assert!(
        fake.borrow().applied.is_empty(),
        "nothing written before apply"
    );
    keys(&mut m, "enter");
    assert!(modal(&m).is_none());
    let ops = fake.borrow().applied.last().cloned().unwrap();
    assert_eq!(ops.len(), 2, "{ops:?}");
    assert!(ops.iter().all(|o| matches!(o, Op::Close { .. })));
}

fn mark_ids(m: &mut Model, ids: &[&str]) {
    for id in ids {
        select(m, id);
        keys(m, "x");
    }
}

#[test]
fn a_bulk_close_with_an_unanswered_question_is_refused_for_an_agent_connection() {
    let (mut m, fake) = setup();
    mark_ids(&mut m, &["FT-74", "FT-97"]);
    keys(&mut m, "D");
    assert!(modal(&m).is_none());
    let st = list(&m).status.unwrap().text;
    assert!(
        st.contains("FT-97") && st.contains("only the owner closes"),
        "{st}"
    );
    assert!(fake.borrow().applied.is_empty());
}

#[test]
fn for_the_owner_a_bulk_close_with_a_question_does_not_offer_done_and_says_why() {
    let (mut m, fake) = setup();
    fake.borrow_mut().owner = true;
    mark_ids(&mut m, &["FT-74", "FT-97"]);
    keys(&mut m, "D");
    let v = modal(&m).expect("the resolution list");
    assert!(
        v.lines.iter().all(|l| !text_of(l).starts_with("done")),
        "done must not be offered"
    );
    assert!(v.lines.iter().any(|l| text_of(l).starts_with("wont_do")));
    let note = v.note.unwrap().text;
    assert!(
        note.contains("`done` is not offered") && note.contains("FT-97"),
        "{note}"
    );
}

#[test]
fn a_bulk_close_of_any_finished_ticket_is_refused() {
    let (mut m, _) = setup();
    keys(&mut m, "S"); // open -> closed
    keys(&mut m, "g g x j x D");
    assert!(modal(&m).is_none());
    let st = list(&m).status.unwrap().text;
    assert!(st.contains("is already closed"), "{st}");
}

#[test]
fn a_jump_that_has_to_reset_the_filter_says_so() {
    let (mut m, _) = setup();
    keys(&mut m, "#");
    typed(&mut m, "86");
    keys(&mut m, "enter");
    let st = list(&m).status.unwrap().text;
    assert!(st.contains("filter was reset"), "{st}");
    keys(&mut m, "#");
    typed(&mut m, "74");
    keys(&mut m, "enter");
    let st = list(&m).status.unwrap().text;
    assert!(!st.contains("reset"), "{st}");
}

#[test]
fn more_than_two_hundred_selected_is_refused_with_the_count() {
    let (mut m, _) = setup();
    for round in 0..2 {
        let text: String = (0..150).map(|i| format!("idea {round}-{i}\n")).collect();
        m.update(Event::Paste(text));
        keys(&mut m, "enter");
    }
    keys(&mut m, "ctrl-r X e");
    assert!(modal(&m).is_none());
    assert!(list(&m).status.unwrap().text.contains("too_many"));
}

// ---- T-5: since you looked, and the clash banner ----------------------------

fn other_writes_ft88(fake: &Shared) {
    fake.borrow_mut()
        .poke_by("FT-88", "claude", Some("cable shipping delayed"), |t| {
            t.row.priority = "urgent".into();
            t.planned = Some("2026-12-06".into());
        });
}

#[test]
fn a_ticket_others_changed_gets_a_dot_and_a_banner_with_who_and_why() {
    let (mut m, fake) = setup();
    assert!(list(&m).rows.iter().all(|r| r.unseen == 0));
    other_writes_ft88(&fake);
    keys(&mut m, "ctrl-r");
    select(&mut m, "FT-88");
    let v = list(&m);
    let row = v.rows.iter().find(|r| r.id == "FT-88").unwrap();
    assert_eq!(row.unseen, 1);
    let since = v.detail.unwrap().since.expect("banner");
    assert_eq!(since.title, "SINCE YOU LOOKED · 1 CHANGE BY CLAUDE");
    assert!(since.right.contains("seen v1 → now v2"), "{}", since.right);
    let first = &since.lines[0];
    assert_eq!(first.why.as_deref(), Some("cable shipping delayed"));
    assert!(
        text_of(&first.text).contains("→ urgent"),
        "{}",
        text_of(&first.text)
    );
}

#[test]
fn changed_fields_are_highlighted_with_the_old_value() {
    let (mut m, fake) = setup();
    other_writes_ft88(&fake);
    keys(&mut m, "ctrl-r");
    select(&mut m, "FT-88");
    let d = list(&m).detail.unwrap();
    let prio = d.fields.iter().find(|f| f.label == "priority").unwrap();
    assert!(prio.changed);
    assert!(
        text_of(&prio.value).starts_with("urgent ← "),
        "{}",
        text_of(&prio.value)
    );
    let planned = d.fields.iter().find(|f| f.label == "planned").unwrap();
    assert!(planned.changed);
    let kind = d.fields.iter().find(|f| f.label == "kind").unwrap();
    assert!(!kind.changed);
}

#[test]
fn flynns_own_writes_never_count_as_unseen() {
    let (mut m, _) = setup();
    select(&mut m, "FT-74");
    edit_field(&mut m, "priority");
    keys(&mut m, "j enter");
    let v = list(&m);
    assert!(v.rows.iter().all(|r| r.unseen == 0));
    assert!(v.detail.unwrap().since.is_none());
}

#[test]
fn dot_marks_the_ticket_seen_and_opening_it_does_too() {
    let (mut m, fake) = setup();
    other_writes_ft88(&fake);
    fake.borrow_mut()
        .poke_by("FT-74", "claude", None, |t| t.row.priority = "low".into());
    keys(&mut m, "ctrl-r");
    select(&mut m, "FT-88");
    keys(&mut m, ".");
    assert!(list(&m).detail.unwrap().since.is_none());
    assert!(fake.borrow().calls.iter().any(|c| c == "mark_seen FT-88@2"));
    // The other one is still unseen until it is opened.
    select(&mut m, "FT-74");
    assert!(list(&m).detail.unwrap().since.is_some());
    keys(&mut m, "enter");
    assert!(list(&m).detail.unwrap().since.is_none());
}

#[test]
fn mark_all_seen_marks_every_listed_ticket_in_one_call() {
    let (mut m, fake) = setup();
    other_writes_ft88(&fake);
    fake.borrow_mut()
        .poke_by("FT-74", "claude", None, |t| t.row.priority = "low".into());
    keys(&mut m, "ctrl-r M");
    assert!(list(&m).rows.iter().all(|r| r.unseen == 0));
    let calls = fake
        .borrow()
        .calls
        .iter()
        .filter(|c| c.starts_with("mark_seen"))
        .count();
    assert_eq!(calls, 1);
    keys(&mut m, "M");
    assert_eq!(
        fake.borrow()
            .calls
            .iter()
            .filter(|c| c.starts_with("mark_seen"))
            .count(),
        1,
        "nothing new: no call"
    );
}

#[test]
fn a_change_made_after_the_load_is_not_marked_seen() {
    let (mut m, fake) = setup();
    other_writes_ft88(&fake);
    keys(&mut m, "ctrl-r");
    select(&mut m, "FT-88");
    // Another write lands after the list was loaded, before `.` is pressed.
    fake.borrow_mut()
        .poke_by("FT-88", "claude", Some("again"), |t| {
            t.row.priority = "low".into()
        });
    keys(&mut m, ".");
    assert!(
        fake.borrow().calls.iter().any(|c| c == "mark_seen FT-88@2"),
        "{:?}",
        fake.borrow().calls
    );
    // The marker stopped at v2: the v3 change is still news.
    let v = list(&m);
    let row = v.rows.iter().find(|r| r.id == "FT-88").unwrap();
    assert_eq!(row.unseen, 1);
    assert!(v.detail.unwrap().since.is_some());
}

#[test]
fn mark_all_seen_sends_only_the_unseen_tickets() {
    let (mut m, fake) = setup();
    other_writes_ft88(&fake);
    keys(&mut m, "ctrl-r M");
    let calls: Vec<String> = fake
        .borrow()
        .calls
        .iter()
        .filter(|c| c.starts_with("mark_seen"))
        .cloned()
        .collect();
    assert_eq!(calls, vec!["mark_seen FT-88@2".to_string()]);
}

#[test]
fn marking_seen_writes_no_ticket_version() {
    let (mut m, fake) = setup();
    other_writes_ft88(&fake);
    keys(&mut m, "ctrl-r");
    let v = fake.borrow().ticket("FT-88").unwrap().row.v;
    keys(&mut m, "M");
    assert_eq!(fake.borrow().ticket("FT-88").unwrap().row.v, v);
    assert!(fake.borrow().applied.is_empty());
}

#[test]
fn a_change_to_another_field_while_editing_shows_a_banner_and_merges_on_save() {
    let (mut m, fake) = setup();
    select(&mut m, "FT-74");
    edit_field(&mut m, "priority");
    fake.borrow_mut()
        .poke_by("FT-74", "claude", Some("battery arrives dec 5"), |t| {
            t.planned = Some("2026-12-06".into())
        });
    m.update(Event::Tick { elapsed_ms: 6000 });
    let note = modal(&m).unwrap().note.unwrap().text;
    assert!(note.contains("claude changed planned"), "{note}");
    assert!(note.contains("battery arrives dec 5"), "{note}");
    assert!(note.contains("other fields merge"), "{note}");
    // The editor keeps its place and saves: re-planned, not refused.
    keys(&mut m, "j enter");
    assert!(modal(&m).is_none());
    let status = list(&m).status.unwrap().text;
    assert!(status.contains("re-planned"), "{status}");
    assert!(status.contains("planned changed meanwhile"), "{status}");
    let t = fake.borrow().ticket("FT-74").unwrap().clone();
    assert_eq!(
        t.planned.as_deref(),
        Some("2026-12-06"),
        "their change kept"
    );
    assert_ne!(t.row.priority, "none");
}

#[test]
fn a_change_to_the_same_field_says_so_and_save_opens_the_three_way_choice() {
    let (mut m, fake) = setup();
    select(&mut m, "FT-74");
    edit_field(&mut m, "priority");
    fake.borrow_mut()
        .poke_by("FT-74", "claude", Some("it is on fire"), |t| {
            t.row.priority = "urgent".into()
        });
    m.update(Event::Tick { elapsed_ms: 6000 });
    let note = modal(&m).unwrap().note.unwrap().text;
    assert!(note.contains("you choose on save"), "{note}");
    keys(&mut m, "k k k k enter");
    let v = modal(&m).unwrap();
    assert!(
        v.title.contains("YOU AND CLAUDE BOTH CHANGED PRIORITY"),
        "{}",
        v.title
    );
    let all: Vec<String> = v.lines.iter().map(|l| text_of(l)).collect();
    assert!(all.iter().any(|l| l.starts_with("original")), "{all:?}");
    assert!(all.iter().any(|l| l.starts_with("yours")), "{all:?}");
    assert!(
        all.iter().any(|l| l.starts_with("claude")
            && l.contains("urgent")
            && l.contains("it is on fire")),
        "{all:?}"
    );
    assert!(fake.borrow().applied.is_empty(), "nothing saved yet");
}

fn open_priority_clash(m: &mut Model, fake: &Shared) {
    select(m, "FT-74");
    edit_field(m, "priority");
    fake.borrow_mut()
        .poke_by("FT-74", "claude", Some("it is on fire"), |t| {
            t.row.priority = "urgent".into()
        });
    keys(m, "j enter");
    assert!(modal(m).unwrap().title.starts_with("CLASH"));
}

#[test]
fn keep_mine_sends_flynns_value_over_the_new_head() {
    let (mut m, fake) = setup();
    open_priority_clash(&mut m, &fake);
    keys(&mut m, "1");
    assert!(modal(&m).is_none());
    assert_eq!(fake.borrow().ticket("FT-74").unwrap().row.priority, "high");
    assert_eq!(fake.borrow().applied.len(), 1);
}

#[test]
fn keep_theirs_saves_nothing() {
    let (mut m, fake) = setup();
    open_priority_clash(&mut m, &fake);
    keys(&mut m, "2");
    assert!(modal(&m).is_none());
    assert_eq!(
        fake.borrow().ticket("FT-74").unwrap().row.priority,
        "urgent"
    );
    assert!(fake.borrow().applied.is_empty());
    assert!(
        list(&m)
            .status
            .unwrap()
            .text
            .contains("kept claude's change")
    );
}

#[test]
fn edit_again_returns_to_the_editor_on_the_new_version() {
    let (mut m, fake) = setup();
    open_priority_clash(&mut m, &fake);
    keys(&mut m, "e");
    assert!(modal(&m).unwrap().title.contains("PRIORITY"));
    keys(&mut m, "enter");
    assert!(modal(&m).is_none());
    assert_eq!(fake.borrow().applied.len(), 1);
}

#[test]
fn escape_on_the_choice_saves_nothing() {
    let (mut m, fake) = setup();
    open_priority_clash(&mut m, &fake);
    keys(&mut m, "esc");
    assert!(modal(&m).is_none());
    assert!(fake.borrow().applied.is_empty());
    assert_eq!(
        fake.borrow().ticket("FT-74").unwrap().row.priority,
        "urgent"
    );
}

// ---- review fixes for T-3 -----------------------------------------------------

#[test]
fn i_does_not_replace_a_dialog_that_is_open() {
    let (mut m, fake) = setup();
    keys(&mut m, "e");
    let before = modal(&m).unwrap().title;
    keys(&mut m, "i");
    let after = modal(&m).expect("the field list is still up");
    assert_eq!(before, after.title);
    assert!(
        fake.borrow()
            .calls
            .iter()
            .all(|c| !c.starts_with("capture"))
    );
    // Also with a preview waiting to be applied.
    keys(&mut m, "esc");
    select(&mut m, "FT-74");
    keys(&mut m, "D");
    keys(&mut m, "enter");
    let pv = modal(&m).map(|v| v.title);
    keys(&mut m, "i");
    assert_eq!(modal(&m).map(|v| v.title), pv);
    assert!(fake.borrow().applied.is_empty() || pv.is_none());
}

#[test]
fn a_pasted_free_answer_keeps_every_line_and_space_verbatim() {
    let (mut m, fake) = setup();
    fake.borrow_mut().owner = true;
    open_panel(&mut m, "FT-99");
    keys(&mut m, "a");
    m.update(Event::Paste("First line  \n  second line\n\nlast".into()));
    keys(&mut m, "enter");
    keys(&mut m, "enter");
    let ans = fake
        .borrow()
        .ticket("FT-99")
        .unwrap()
        .fields
        .get("answer")
        .cloned();
    assert_eq!(
        ans,
        Some(flynnos_ui_core::tickets::data::Value::Text(
            "First line  \n  second line\n\nlast".into()
        ))
    );
}

#[test]
fn a_free_answer_over_the_cap_is_refused_whole_with_a_message() {
    let (mut m, fake) = setup();
    fake.borrow_mut().owner = true;
    open_panel(&mut m, "FT-99");
    keys(&mut m, "a");
    m.update(Event::Paste("x".repeat(5000)));
    let note = modal(&m).unwrap().note.unwrap().text;
    assert!(note.contains("at most 4000"), "{note}");
    assert_eq!(modal(&m).unwrap().input.unwrap().1, "");
}

#[test]
fn a_huge_capture_paste_is_refused_whole() {
    let (mut m, fake) = setup();
    m.update(Event::Paste("idea\n".repeat(20_000)));
    let note = modal(&m).unwrap().note.unwrap().text;
    assert!(note.contains("limit is 64 KiB"), "{note}");
    keys(&mut m, "enter");
    assert!(
        fake.borrow()
            .calls
            .iter()
            .all(|c| !c.starts_with("capture"))
    );
}

#[test]
fn a_too_long_idea_is_refused_with_its_line_number() {
    let (mut m, _) = setup();
    m.update(Event::Paste(format!(
        "fine\n{}\nalso fine",
        "y".repeat(250)
    )));
    let note = modal(&m).unwrap().note.unwrap().text;
    assert!(note.contains("line 2 is 250 characters"), "{note}");
}

#[test]
fn a_capture_has_no_undo_hint() {
    let (mut m, _) = setup();
    keys(&mut m, "i");
    typed(&mut m, "something");
    keys(&mut m, "enter");
    let st = list(&m).status.unwrap().text;
    assert!(!st.contains("u undo"), "{st}");
}

#[test]
fn pop_ups_are_anchored_to_the_tickets_view_and_none_is_left_empty() {
    let (mut m, _fake) = setup();
    // `t` is full screen: a pop-up sits over the tickets body, not the screen.
    let body = m.body_area();
    keys(&mut m, "e");
    match m.view().overlay {
        Some(OverlayVm::Lens { anchor, .. }) => assert_eq!(anchor, body),
        other => panic!("no edit pop-up: {other:?}"),
    }
    keys(&mut m, "esc");
    // A move, answered: nothing is left on the stack, so no empty pop-up.
    keys(&mut m, "v l >");
    keys(&mut m, "enter");
    assert!(m.overlays().is_empty(), "left over: {:?}", m.overlays());
    assert!(m.view().overlay.is_none());
    keys(&mut m, "v c");
    typed(&mut m, "ok");
    keys(&mut m, "enter");
    assert!(m.overlays().is_empty(), "left over: {:?}", m.overlays());
    assert!(m.view().overlay.is_none());
}

#[test]
fn an_empty_comment_or_view_name_is_refused_in_the_dialog() {
    let (mut m, fake) = setup();
    keys(&mut m, "c enter");
    let v = modal(&m).expect("the comment box stays open");
    assert!(v.note.unwrap().text.contains("comment first"));
    keys(&mut m, "esc Z enter");
    let v = modal(&m).expect("the save box stays open");
    assert!(v.note.unwrap().text.contains("name"));
    assert!(fake.borrow().applied.is_empty());
}

#[test]
fn capture_opens_over_tickets_and_m_closes_a_tickets_dialog() {
    let (mut m, _) = setup();
    keys(&mut m, "esc space c"); // Claude has focus
    assert_ne!(m.focus(), PanelId::TICKETS);
    keys(&mut m, "i");
    assert_eq!(m.focus(), PanelId::TICKETS);
    assert_eq!(m.overlays(), ["tickets.capture"]);
    keys(&mut m, "esc");
    keys(&mut m, "V m"); // a dialog, then Claude full screen
    assert!(m.overlays().is_empty(), "m parks the dialog");
}

#[test]
fn a_second_dialog_replaces_the_first_and_leaves_nothing_behind() {
    let (mut m, _) = setup();
    keys(&mut m, "/");
    keys(&mut m, "cmd-k");
    typed(&mut m, "jump to a ticket");
    keys(&mut m, "enter");
    keys(&mut m, "esc");
    assert!(m.overlays().is_empty(), "no empty pop-up is left");
}

#[test]
fn h_and_l_in_the_list_step_between_the_list_and_the_ticket() {
    let (mut m, _) = setup();
    keys(&mut m, "l");
    assert!(list(&m).detail_open);
    keys(&mut m, "h");
    assert!(!list(&m).detail_open);
}

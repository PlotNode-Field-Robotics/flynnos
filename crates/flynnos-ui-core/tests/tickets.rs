//! The tickets view through the UI core's public API: keys in, view-model
//! and backend calls out. The service is the in-memory fake.

use std::cell::RefCell;
use std::rc::Rc;

use flynnos_ui_core::tickets::vm::{ModalVm, TicketsVm};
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
    assert_eq!(list(&m).count, 2, "closed: done and canceled");
    keys(&mut m, "S");
    assert_eq!(list(&m).count, 16, "any");
    keys(&mut m, "S");
    keys(&mut m, "s");
    assert!(list(&m).filter.contains("sort: due"));
    keys(&mut m, "r");
    assert!(list(&m).filter.contains("sort: -due"));
    keys(&mut m, "b");
    assert_eq!(list(&m).chips.last().unwrap().label, "group ▾ kind");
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
            to: "FT-81".into()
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
fn comment_and_release() {
    let (mut m, fake) = setup();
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
            .any(|c| c.starts_with("release FT-88"))
    );
    assert_eq!(field(&m, "holder"), "—");
}

#[test]
fn a_stale_edit_is_refused_with_the_reason() {
    let (mut m, fake) = setup();
    select(&mut m, "FT-74");
    edit_field(&mut m, "priority");
    // Someone else writes the ticket while the editor is open.
    fake.borrow_mut()
        .poke("FT-74", |t| t.row.priority = "urgent".into());
    keys(&mut m, "j");
    keys(&mut m, "enter");
    let mv = modal(&m).expect("the editor stays up");
    assert!(mv.note.unwrap().text.contains("conflict"));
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

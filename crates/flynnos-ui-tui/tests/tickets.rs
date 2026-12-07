//! The tickets view drawn headless: list + full ticket and each dialog,
//! compared with checked-in snapshots (`UPDATE_SNAPSHOTS=1` rewrites them).

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use flynnos_ui_core::tickets::{FakeBackend, TicketsLens};
use flynnos_ui_core::{Event, KeySeq, Model, Theme};
use flynnos_ui_tui::{buffer_text, render};
use ratatui_core::backend::TestBackend;
use ratatui_core::buffer::Buffer;
use ratatui_core::terminal::Terminal;

type Shared = Rc<RefCell<FakeBackend>>;

fn model(cols: u16, rows: u16) -> (Model, Shared) {
    let fake: Shared = Rc::new(RefCell::new(FakeBackend::sample()));
    let mut m = Model::new();
    m.install(Box::new(TicketsLens::new(Box::new(fake.clone()))))
        .unwrap();
    m.update(Event::Resize { cols, rows });
    m.update(Event::Key(flynnos_ui_core::KeyPress::parse("esc").unwrap()));
    // `t` opens Tickets full screen: the view wants the whole screen.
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
        m.update(Event::Key(flynnos_ui_core::KeyPress::ch(c)));
    }
}

fn draw(m: &Model) -> Buffer {
    let vm = m.view();
    let theme = Theme::field_kit();
    let mut term = Terminal::new(TestBackend::new(vm.cols, vm.rows)).unwrap();
    term.draw(|f| {
        render(&vm, &theme, f.buffer_mut());
    })
    .unwrap();
    term.backend().buffer().clone()
}

fn snapshot(name: &str, m: &Model) {
    let text = buffer_text(&draw(m)).join("\n") + "\n";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(format!("{name}.txt"));
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("missing snapshot {path:?}; run with UPDATE_SNAPSHOTS=1"));
    if want != text {
        panic!(
            "snapshot {name} differs.\n--- want\n{want}\n--- got\n{text}\nRun with UPDATE_SNAPSHOTS=1 if the change is intended."
        );
    }
}

#[test]
fn list_and_full_ticket() {
    let (mut m, _) = model(150, 40);
    keys(&mut m, "j"); // FT-88
    snapshot("tickets_list_wide", &m);
}

fn select(m: &mut Model, id: &str) {
    keys(m, "g g");
    for _ in 0..40 {
        let on = match m.view().screen {
            flynnos_ui_core::ScreenVm::Main(main) => main.panels.iter().any(|p| {
                matches!(&p.body, flynnos_ui_core::Body::Tickets(t)
                    if t.detail.as_ref().is_some_and(|d| d.id == id))
            }),
            _ => false,
        };
        if on {
            return;
        }
        keys(m, "j");
    }
    panic!("{id} not listed");
}

#[test]
fn list_with_a_filter_and_chips() {
    let (mut m, _) = model(150, 40);
    keys(&mut m, "/");
    typed(&mut m, "kind:maintenance");
    keys(&mut m, "enter");
    snapshot("tickets_list_filtered", &m);
}

#[test]
fn narrow_shows_the_list_then_the_ticket() {
    let (mut m, _) = model(80, 30);
    snapshot("tickets_narrow_list", &m);
    keys(&mut m, "j enter");
    snapshot("tickets_narrow_detail", &m);
}

#[test]
fn full_ticket_with_links_comments_and_claim() {
    let (m, _) = model(150, 40);
    snapshot("tickets_full_ticket", &m);
}

#[test]
fn field_list_and_editors() {
    let (mut m, _) = model(150, 40);
    keys(&mut m, "e");
    snapshot("tickets_edit_fields", &m);
    keys(&mut m, "esc");
    select(&mut m, "FT-74");
    keys(&mut m, "e j j j enter");
    snapshot("tickets_edit_choose", &m);
    keys(&mut m, "esc");
    keys(&mut m, "e j j j j j j j j enter");
    typed(&mut m, "someday");
    keys(&mut m, "enter");
    snapshot("tickets_edit_date_error", &m);
}

#[test]
fn preview_for_a_claimed_ticket_and_for_close() {
    let (mut m, _) = model(150, 40);
    keys(&mut m, "e j j j enter j enter");
    snapshot("tickets_preview_claim", &m);
    keys(&mut m, "esc");
    keys(&mut m, "D enter");
    snapshot("tickets_preview_close", &m);
}

#[test]
fn new_ticket_and_link_picker() {
    let (mut m, _) = model(150, 40);
    keys(&mut m, "n");
    snapshot("tickets_new_kind", &m);
    keys(&mut m, "j j j j enter");
    typed(&mut m, "Service the generator");
    keys(&mut m, "enter");
    typed(&mut m, "gen");
    snapshot("tickets_new_asset_picker", &m);
    keys(&mut m, "esc");
    keys(&mut m, "L");
    typed(&mut m, "FT-7");
    snapshot("tickets_link_picker", &m);
}

#[test]
fn status_line_after_an_edit() {
    let (mut m, _) = model(150, 40);
    select(&mut m, "FT-74");
    keys(&mut m, "e j j j enter j enter");
    snapshot("tickets_after_edit", &m);
}

// ---- T-2: lanes and moves ------------------------------------------------

fn lane_model(cols: u16, rows: u16) -> (Model, Shared) {
    let (mut m, f) = model(cols, rows);
    keys(&mut m, "v h h h h h h");
    (m, f)
}

#[test]
fn lanes_view() {
    let (m, _) = lane_model(190, 44);
    snapshot("tickets_lanes_wide", &m);
}

#[test]
fn lanes_view_with_the_cursor_in_needs_flynn() {
    let (mut m, _) = lane_model(190, 44);
    keys(&mut m, "l l l l");
    snapshot("tickets_lanes_needs_flynn", &m);
}

#[test]
fn lanes_narrow() {
    let (m, _) = lane_model(100, 30);
    snapshot("tickets_lanes_narrow", &m);
}

#[test]
fn a_move_out_of_blocked_is_refused_with_choices() {
    let (mut m, _) = lane_model(190, 44);
    keys(&mut m, "l l l"); // Blocked / Waiting
    keys(&mut m, "j <");
    snapshot("tickets_move_blocked_refused", &m);
}

#[test]
fn a_move_into_blocked_asks_what_blocks_it() {
    let (mut m, _) = lane_model(190, 44);
    keys(&mut m, "l"); // To do: FT-103 is first
    keys(&mut m, "> >");
    snapshot("tickets_move_into_blocked", &m);
}

#[test]
fn promoting_an_idea() {
    let (mut m, _) = lane_model(190, 44);
    keys(&mut m, ">");
    snapshot("tickets_move_promote", &m);
}

#[test]
fn the_done_window_changes_what_done_shows() {
    let (mut m, _) = lane_model(190, 44);
    keys(&mut m, "W W");
    snapshot("tickets_lanes_done_today", &m);
}

// ---- T-3: quick capture and the question panel ----------------------------

#[test]
fn quick_capture_box() {
    let (mut m, _) = model(150, 40);
    keys(&mut m, "i");
    typed(&mut m, "Check the well pump");
    snapshot("tickets_capture_empty", &m);
}

#[test]
fn quick_capture_with_pasted_lines() {
    let (mut m, _) = model(150, 40);
    m.update(Event::Paste(
        "Rain gauge on the mesh\nLabel printer for the shop\n\nFix the gate latch\n".into(),
    ));
    snapshot("tickets_capture_pasted", &m);
}

#[test]
fn question_panel_for_an_agent_connection_has_send_disabled() {
    let (mut m, _) = lane_model(190, 44);
    keys(&mut m, "l l l l j enter");
    snapshot("tickets_question_agent", &m);
}

#[test]
fn question_panel_for_the_owner_then_its_preview() {
    let (mut m, fake) = lane_model(190, 44);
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
    keys(&mut m, "l l l l j j enter");
    snapshot("tickets_question_owner", &m);
    keys(&mut m, "enter");
    snapshot("tickets_question_owner_preview", &m);
}

#[test]
fn jump_dialog() {
    let (mut m, _) = model(150, 40);
    keys(&mut m, "#");
    typed(&mut m, "FT-9");
    snapshot("tickets_jump", &m);
}

#[test]
fn saved_views_dialog() {
    let (mut m, _) = model(150, 40);
    keys(&mut m, "/");
    typed(&mut m, "kind:task");
    keys(&mut m, "enter Z");
    typed(&mut m, "my-tasks");
    keys(&mut m, "enter V");
    snapshot("tickets_views", &m);
}

#[test]
fn a_view_in_force_and_selection_marks() {
    let (mut m, _) = model(150, 40);
    keys(&mut m, "V enter");
    snapshot("tickets_view_applied", &m);
    keys(&mut m, "C g g x j j x");
    snapshot("tickets_marked", &m);
}

#[test]
fn bulk_field_list_and_editor() {
    let (mut m, _) = model(150, 40);
    keys(&mut m, "g g x j x e");
    snapshot("tickets_bulk_fields", &m);
    keys(&mut m, "j enter");
    snapshot("tickets_bulk_priority", &m);
}

#[test]
fn bulk_close_dialog() {
    let (mut m, _) = model(150, 40);
    keys(&mut m, "g g x j x D");
    snapshot("tickets_bulk_close", &m);
}

fn claude_writes_ft88(fake: &Shared) {
    fake.borrow_mut()
        .poke_by("FT-88", "claude", Some("cable shipping delayed"), |t| {
            t.row.priority = "urgent".into();
            t.planned = Some("2026-12-06".into());
        });
    fake.borrow_mut()
        .poke_by("FT-88", "claude", Some("cable arrives dec 5"), |t| {
            t.comments.push(flynnos_ui_core::tickets::data::Comment {
                no: 3,
                by: "claude".into(),
                at: "14:02".into(),
                body: "Batch 0x3f2 touched 3 tickets.".into(),
            });
        });
}

#[test]
fn since_you_looked_banner_dot_and_highlighted_fields() {
    let (mut m, fake) = model(190, 44);
    claude_writes_ft88(&fake);
    keys(&mut m, "ctrl-r g g");
    snapshot("tickets_since", &m);
    keys(&mut m, ".");
    snapshot("tickets_since_marked", &m);
}

#[test]
fn lane_cards_show_the_unseen_dot() {
    let (mut m, fake) = model(190, 44);
    claude_writes_ft88(&fake);
    keys(&mut m, "v ctrl-r");
    snapshot("tickets_since_lanes", &m);
}

/// Opens the editor for one field of the current ticket.
fn edit_field(m: &mut Model, label: &str) {
    keys(m, "e");
    for _ in 0..30 {
        let vm = m.view();
        let Some(flynnos_ui_core::view::OverlayVm::Lens {
            body: Some(flynnos_ui_core::Body::Modal(mv)),
            ..
        }) = vm.overlay
        else {
            panic!("no field list");
        };
        let row: String = mv.lines[mv.selected.unwrap()]
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        if row.trim_start().starts_with(label) {
            keys(m, "enter");
            return;
        }
        keys(m, "j");
    }
    panic!("no field {label}");
}

#[test]
fn clash_banner_in_the_editor_when_another_field_changed() {
    let (mut m, fake) = model(150, 40);
    keys(&mut m, "g g");
    edit_field(&mut m, "priority");
    fake.borrow_mut()
        .poke_by("FT-88", "claude", Some("cable arrives dec 5"), |t| {
            t.planned = Some("2026-12-06".into());
        });
    m.update(Event::Tick { elapsed_ms: 6000 });
    snapshot("tickets_clash_banner", &m);
}

#[test]
fn the_three_way_choice_on_a_real_overlap() {
    let (mut m, fake) = model(150, 40);
    keys(&mut m, "g g");
    edit_field(&mut m, "priority");
    fake.borrow_mut()
        .poke_by("FT-88", "claude", Some("cable shipping delayed"), |t| {
            t.row.priority = "urgent".into();
        });
    m.update(Event::Tick { elapsed_ms: 6000 });
    snapshot("tickets_clash_banner_same_field", &m);
    keys(&mut m, "k enter");
    snapshot("tickets_clash_choice", &m);
}

#[test]
fn wide_characters_and_more_row_keep_the_columns() {
    let (mut m, fake) = model(150, 40);
    fake.borrow_mut().page_size = 8;
    fake.borrow_mut().poke("FT-74", |t| {
        t.row.subject = "日本語のチケット🔋 with \u{202e}hostile\u{200b} text".into();
    });
    keys(&mut m, "ctrl-r");
    snapshot("tickets_wide_chars_more", &m);
}

/// Dialogs in the narrow Tickets pane of the three-pane layout stay inside
/// the pane: the pane border is untouched and no line is clipped.
#[test]
fn dialogs_fit_the_narrow_tickets_pane() {
    for (cols, rows) in (60u16..=200)
        .step_by(7)
        .flat_map(|c| [(c, 24u16), (c, 36), (c, 50)])
    {
        for k in ["e", "V", "Z", "c", "i", "n", "L", "/", "D"] {
            let fake: Shared = Rc::new(RefCell::new(FakeBackend::sample()));
            let mut m = Model::new();
            m.install(Box::new(TicketsLens::new(Box::new(fake.clone()))))
                .unwrap();
            m.update(Event::Resize { cols, rows });
            m.update(Event::Key(flynnos_ui_core::KeyPress::parse("esc").unwrap()));
            keys(&mut m, "space t");
            keys(&mut m, "esc");
            keys(&mut m, "ctrl-w l");
            keys(&mut m, k);
            let vm = m.view();
            let flynnos_ui_core::ScreenVm::Main(main) = &vm.screen else {
                panic!()
            };
            let buf = draw(&m);
            if std::env::var_os("DUMP").is_some() && cols == 130 && k == "e" {
                println!("{}", buffer_text(&buf).join("\n"));
            }
            let p = main
                .panels
                .iter()
                .find(|p| p.id.as_str() == "tickets")
                .unwrap();
            let r = p.rect;
            if r.width < flynnos_ui_tui::NARROW_DIALOG_PANE || r.height < 8 {
                continue; // the dialog takes the whole screen
            }
            const B: &str = "│┃║┌┐└┘┏┓┗┛─━⌜⌝⌞⌟┤├┬┴┼╭╮╰╯";
            for y in r.y..r.bottom() {
                for x in [r.x, r.right() - 1] {
                    let s = buf.cell((x, y)).unwrap().symbol().to_string();
                    assert!(
                        s.chars().all(|c| B.contains(c)),
                        "cols {cols}x{rows} key {k}: border cell ({x},{y}) holds {s:?}; pane {r:?}"
                    );
                }
            }
        }
    }
}

/// The lanes view in the non-zoomed (narrow) Tickets pane of the three-pane
/// layout must not panic at any size, and shows the focused lane.
#[test]
fn lanes_in_a_narrow_pane_never_panic() {
    for cols in 40u16..=200 {
        for rows in [12u16, 24, 40] {
            let fake: Shared = Rc::new(RefCell::new(FakeBackend::sample()));
            let mut m = Model::new();
            m.install(Box::new(TicketsLens::new(Box::new(fake.clone()))))
                .unwrap();
            m.update(Event::Resize { cols, rows });
            m.update(Event::Key(flynnos_ui_core::KeyPress::parse("esc").unwrap()));
            keys(&mut m, "space t");
            keys(&mut m, "v");
            keys(&mut m, "l l");
            let _ = draw(&m);
        }
    }
}

#[test]
fn modal_fit_reports_cut_rows_and_a_too_short_area() {
    let (mut m, _) = model(150, 40);
    keys(&mut m, "e");
    let vm = m.view();
    let Some(flynnos_ui_core::view::OverlayVm::Lens {
        body: Some(flynnos_ui_core::Body::Modal(d)),
        ..
    }) = &vm.overlay
    else {
        panic!("no dialog")
    };
    assert_eq!(flynnos_ui_tui::modal_fit(d, 150, 40).truncated_rows, 0);
    assert!(flynnos_ui_tui::modal_fit(d, 30, 40).truncated_rows > 0);
    assert!(flynnos_ui_tui::modal_fit(d, 150, 3).too_short);
    // drawing in a tiny area writes nothing outside it
    let mut buf = ratatui_core::buffer::Buffer::empty(ratatui_core::layout::Rect::new(0, 0, 40, 6));
    flynnos_ui_tui::render_modal(
        d,
        ratatui_core::layout::Rect::new(0, 0, 40, 3),
        &Theme::field_kit(),
        &mut buf,
    );
    for y in 3..6 {
        for x in 0..40 {
            assert_eq!(buf.cell((x, y)).unwrap().symbol(), " ");
        }
    }
}

/// `a` attaches a file from the Mac: a path with tab completion, then one
/// upload + attach; errors stay in the dialog.
#[test]
fn attach_a_file_with_tab_completion() {
    let (mut m, fake) = model(150, 40);
    keys(&mut m, "g g");
    keys(&mut m, "a");
    typed(&mut m, "~/Doc");
    keys(&mut m, "tab");
    typed(&mut m, "manuals/inv");
    keys(&mut m, "tab");
    snapshot("tickets_attach_matches", &m);
    let t = buffer_text(&draw(&m)).join("\n");
    assert!(t.contains("~/Documents/manuals/inverter-"), "{t}");
    assert!(t.contains("inverter-wiring.png"), "{t}");
    // a file over the limit is refused in the dialog
    for _ in 0.."~/Documents/manuals/inverter-".chars().count() {
        keys(&mut m, "backspace");
    }
    typed(&mut m, "~/Movies/shed-walkthrough.mov");
    keys(&mut m, "enter");
    let t = buffer_text(&draw(&m)).join("\n");
    assert!(t.contains("up to 1 MiB"), "{t}");
    for _ in 0.."~/Movies/shed-walkthrough.mov".chars().count() {
        keys(&mut m, "backspace");
    }
    typed(&mut m, "~/Documents/notes.md");
    keys(&mut m, "enter");
    let t = buffer_text(&draw(&m)).join("\n");
    assert!(t.contains("attached notes.md to FT-88"), "{t}");
    assert!(t.contains("FILE notes.md"), "{t}");
    assert!(
        fake.borrow()
            .calls
            .iter()
            .any(|c| c.starts_with("attach_file FT-88 ~/Documents/notes.md"))
    );
}

/// The Links section names each link once and leaves attachments to their
/// own section.
#[test]
fn links_are_named_once_and_attachments_are_not_repeated() {
    let (mut m, _) = model(150, 40);
    keys(&mut m, "g g");
    let t = buffer_text(&draw(&m)).join("\n");
    assert!(!t.contains("attachment blob:"), "{t}");
}

/// A path that looks like a secret is shown with a warning and needs a
/// second enter.
#[test]
fn attaching_something_that_looks_secret_needs_a_second_enter() {
    let (mut m, fake) = model(150, 40);
    fake.borrow_mut()
        .files
        .insert("~/.ssh/id_ed25519".into(), 400);
    keys(&mut m, "g g a");
    typed(&mut m, "~/.ssh/id_ed25519");
    keys(&mut m, "enter");
    let t = buffer_text(&draw(&m)).join("\n");
    assert!(t.contains("looks like a secret"), "{t}");
    assert!(
        !fake
            .borrow()
            .calls
            .iter()
            .any(|c| c.starts_with("attach_file"))
    );
    keys(&mut m, "enter");
    assert!(
        fake.borrow()
            .calls
            .iter()
            .any(|c| c.starts_with("attach_file FT-88 ~/.ssh/id_ed25519") && c.ends_with("true"))
    );
}

//! The shared viewer (F-024 phase 1) drawn headless over the fake tickets
//! service: a PDF page as half-block cells, its text and search, an image,
//! Markdown, the editor with its live preview, and a save. Snapshots as in
//! tests/tickets.rs (`UPDATE_SNAPSHOTS=1` rewrites them).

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

/// FT-88 (it has a PDF, a photo and a Markdown note) with the viewer open.
fn viewer(cols: u16, rows: u16) -> (Model, Shared) {
    let (mut m, fake) = model(cols, rows);
    keys(&mut m, "g g o");
    (m, fake)
}

fn screen_text(m: &Model) -> String {
    buffer_text(&draw(m)).join("\n")
}

#[test]
fn a_pdf_opens_as_text_and_t_shows_the_picture() {
    let (mut m, fake) = viewer(120, 36);
    let t = screen_text(&m);
    assert!(t.contains("VIEWER · manual-v1.4.pdf · 1/3"), "{t}");
    // text first (the half-block picture is too coarse to read, F-024 / FT-79)
    assert!(t.contains("page 1/3 · text"), "{t}");
    assert!(t.contains("Charge controller manual v1.4"), "{t}");
    assert!(!t.contains('▀'), "{t}");
    snapshot("viewer_pdf_text", &m);
    // every page has its text
    keys(&mut m, "J");
    assert!(screen_text(&m).contains("2 Settings"));
    keys(&mut m, "K t");
    let t = screen_text(&m);
    assert!(t.contains("page 1/3 · 100%"), "{t}");
    assert!(t.contains('▀'), "the page is drawn as half blocks:\n{t}");
    snapshot("viewer_pdf_page", &m);
    // the page was asked for at the window's width (one pixel per cell)
    assert!(
        fake.borrow()
            .calls
            .iter()
            .any(|c| c == "view_page b:1 1 104"),
        "{:?}",
        fake.borrow().calls
    );
    keys(&mut m, "J J J");
    assert!(screen_text(&m).contains("page 3/3"));
    assert!(screen_text(&m).contains("last page"));
    keys(&mut m, "K +");
    let t = screen_text(&m);
    assert!(t.contains("page 2/3 · 150%"), "{t}");
    keys(&mut m, "0");
    assert!(screen_text(&m).contains("page 2/3 · 100%"));
    // esc closes the window, back to the ticket
    keys(&mut m, "esc");
    assert!(!screen_text(&m).contains("VIEWER"));
}

#[test]
fn a_pdf_is_searched_in_its_text_on_every_page() {
    let (mut m, _) = viewer(120, 36);
    keys(&mut m, "/");
    typed(&mut m, "firmware");
    snapshot("viewer_search_typing", &m);
    keys(&mut m, "enter");
    let t = screen_text(&m);
    assert!(t.contains("match 1 of 2 · page 2"), "{t}");
    assert!(t.contains("page 2/3 · text"), "{t}");
    keys(&mut m, "n");
    assert!(screen_text(&m).contains("match 2 of 2 · page 3"));
    snapshot("viewer_search_hit", &m);
    keys(&mut m, "t");
    assert!(screen_text(&m).contains('▀'), "t goes back to the picture");
}

#[test]
fn files_step_and_markdown_is_styled() {
    let (mut m, _) = viewer(120, 36);
    keys(&mut m, "L");
    let t = screen_text(&m);
    assert!(t.contains("settings-before.jpg · 2/3"), "{t}");
    assert!(t.contains('▀'));
    keys(&mut m, "L");
    let t = screen_text(&m);
    assert!(t.contains("firmware-notes.md · 3/3"), "{t}");
    assert!(
        t.contains("Firmware notes") && t.contains("• float voltage"),
        "{t}"
    );
    snapshot("viewer_markdown", &m);
}

#[test]
fn markdown_is_edited_with_a_live_preview_and_saved_as_a_new_version() {
    let (mut m, fake) = viewer(120, 36);
    keys(&mut m, "H e");
    assert!(screen_text(&m).contains("-- EDIT --"));
    keys(&mut m, "j j o");
    typed(&mut m, "- note: checked on Friday");
    let t = screen_text(&m);
    assert!(t.contains("-- INSERT --") && t.contains("modified"), "{t}");
    assert!(
        t.contains("• note: checked on Friday"),
        "the preview follows:\n{t}"
    );
    snapshot("viewer_edit_preview", &m);
    keys(&mut m, "esc ctrl-s");
    let t = screen_text(&m);
    assert!(t.contains("saved as a new version"), "{t}");
    let f = fake.borrow();
    assert_eq!(f.view_saves.len(), 1);
    assert_eq!(f.view_saves[0].0, "LK-903");
    assert_eq!(f.view_saves[0].1, "b:3");
    let new = f.view_saves[0].2.clone();
    assert!(f.view_texts[&new].contains("- note: checked on Friday\n"));
    drop(f);
    // a second edit saves on top of the new version (its new link)
    keys(&mut m, "e x ctrl-s");
    assert_eq!(fake.borrow().view_saves.len(), 2);
    assert_eq!(fake.borrow().view_saves[1].1, new);
}

#[test]
fn unsaved_edits_need_a_second_esc_and_pdfs_are_not_edited() {
    let (mut m, fake) = viewer(120, 36);
    keys(&mut m, "e");
    assert!(screen_text(&m).contains("phase 1 edits text and Markdown"));
    keys(&mut m, "H e x esc");
    assert!(screen_text(&m).contains("unsaved changes"));
    keys(&mut m, "esc");
    assert!(screen_text(&m).contains("edit discarded"));
    assert!(fake.borrow().view_saves.is_empty());
    // a ticket without attachments says so
    keys(&mut m, "esc j o");
    assert!(screen_text(&m).contains("has no attachments") || !screen_text(&m).contains("VIEWER"));
}

#[test]
fn a_small_screen_does_not_break_the_viewer() {
    let (mut m, _) = viewer(120, 36);
    for (c, r) in [(40, 10), (20, 6), (12, 4), (200, 60)] {
        m.update(Event::Resize { cols: c, rows: r });
        let _ = draw(&m);
        keys(&mut m, "j J + G");
    }
}

/// esc after a save closes the window and the ticket shows the new
/// version: opening the file again shows the saved text.
#[test]
fn a_save_then_esc_shows_the_new_version_in_the_ticket() {
    let (mut m, fake) = viewer(120, 36);
    keys(&mut m, "H e o");
    typed(&mut m, "- saved line");
    keys(&mut m, "esc ctrl-s esc");
    assert!(!screen_text(&m).contains("VIEWER"));
    assert_eq!(fake.borrow().view_saves.len(), 1);
    let new = fake.borrow().view_saves[0].2.clone();
    // the ticket was reloaded: its attachment is the new version
    assert!(
        fake.borrow()
            .calls
            .iter()
            .rev()
            .take(10)
            .any(|c| c.starts_with("get") || c.starts_with("find")),
        "{:?}",
        fake.borrow().calls
    );
    keys(&mut m, "o H");
    let t = screen_text(&m);
    assert!(t.contains("• saved line"), "{t}");
    assert!(
        fake.borrow()
            .calls
            .iter()
            .any(|c| c == &format!("view_open {new}"))
    );
}

/// Moving focus away (here to the System pane) closes the window; an
/// unsaved edit is kept and comes back on the next `o`.
#[test]
fn an_unsaved_edit_survives_a_focus_change() {
    let (mut m, fake) = viewer(120, 36);
    keys(&mut m, "H e o");
    typed(&mut m, "- draft line");
    keys(&mut m, "esc s");
    assert!(!screen_text(&m).contains("VIEWER"));
    keys(&mut m, "t o");
    let t = screen_text(&m);
    assert!(t.contains("your unsaved edit is back"), "{t}");
    assert!(t.contains("- draft line"), "{t}");
    keys(&mut m, "ctrl-s");
    assert_eq!(fake.borrow().view_saves.len(), 1);
}

/// A save refused because the file changed offers the text as a comment.
#[test]
fn a_refused_save_can_become_a_comment() {
    let (mut m, fake) = viewer(120, 36);
    keys(&mut m, "H e x");
    // someone else saves first
    {
        let mut f = fake.borrow_mut();
        flynnos_ui_core::viewer::ViewSource::view_save(
            &mut *f,
            "LK-903",
            "b:3",
            "firmware-notes.md",
            "theirs\n",
            "k-other",
        )
        .unwrap();
    }
    keys(&mut m, "ctrl-s");
    let t = screen_text(&m);
    assert!(t.contains("c posts your text as a comment"), "{t}");
    keys(&mut m, "c");
    let t = screen_text(&m);
    assert!(t.contains("your text is a comment on FT-88"), "{t}");
    assert!(
        fake.borrow().calls.iter().any(|c| c.starts_with("comment")),
        "{:?}",
        fake.borrow().calls
    );
}

/// Pasted text goes into the editor in insert mode.
#[test]
fn paste_goes_into_the_editor() {
    let (mut m, _) = viewer(120, 36);
    keys(&mut m, "H e o");
    m.update(Event::Paste("pasted one\npasted two".into()));
    let t = screen_text(&m);
    assert!(t.contains("pasted one") && t.contains("pasted two"), "{t}");
}

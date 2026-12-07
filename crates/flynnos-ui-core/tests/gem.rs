//! The GEM viewer through the UI core's public API: keys in, view model out.

use flynnos_ui_core::gem::{FakeGem, GemLens, PageDoc};
use flynnos_ui_core::view::{Body, DocVm, OverlayVm};
use flynnos_ui_core::{Effect, Event, KeyPress, KeySeq, Model, PanelId, ScreenVm};

fn keys(m: &mut Model, seq: &str) -> Vec<Effect> {
    let mut out = Vec::new();
    for k in KeySeq::parse(seq).unwrap().keys() {
        out.extend(m.update(Event::Key(*k)));
    }
    out
}

fn typed(m: &mut Model, text: &str) {
    for c in text.chars() {
        m.update(Event::Key(KeyPress::ch(c)));
    }
}

/// `K`, then a tick so the (fake, instant) load finishes.
fn open(m: &mut Model) {
    keys(m, "K");
    m.update(Event::Tick { elapsed_ms: 1_000 });
}

fn pages() -> Vec<PageDoc> {
    let p = |kind: &str, slug: &str, id: &str, summary: &str, body: &str| {
        PageDoc::new(kind, slug, id, summary, body, body.contains("TODO: write"))
    };
    let long: String = (1..=80)
        .map(|i| format!("Line number {i} of the long page.\n\n"))
        .collect();
    vec![
        p(
            "mcp-tool",
            "get",
            "get",
            "Get items by id",
            "# get\n\nReads items by id. See `plan` and the [lens](gem://ui-lens/system).\nOutside: [site](https://example.org/a).\n",
        ),
        p(
            "mcp-tool",
            "plan",
            "plan",
            "Plan a batch of changes",
            "# plan\n\nChecks a batch of changes before `apply`. Needs an expected version.\n",
        ),
        p(
            "registry",
            "system",
            "@system",
            "get registry @system",
            "# @system\n\nThe health of the box: CPU, memory, disk.\n",
        ),
        p(
            "ui-lens",
            "system",
            "system",
            "The System panel",
            "# system\n\nThe System panel shows `@system`.\n",
        ),
        p(
            "ui-lens",
            "tickets",
            "tickets",
            "The Tickets panel",
            "TODO: write",
        ),
        p("registry", "long", "@long", "A long page", &long),
    ]
}

fn model_with(backend: FakeGem) -> Model {
    let mut m = Model::new();
    m.update(Event::Resize {
        cols: 140,
        rows: 40,
    });
    m.update(Event::Key(KeyPress::parse("esc").unwrap())); // skip the load screen
    m.install(Box::new(GemLens::new(Box::new(backend))))
        .unwrap();
    m
}

fn model() -> Model {
    model_with(FakeGem::new(pages()))
}

fn doc(m: &mut Model) -> DocVm {
    // lenses poll on ticks
    m.update(Event::Tick { elapsed_ms: 10_000 });
    match m.view().overlay {
        Some(OverlayVm::Lens {
            body: Some(Body::Doc(d)),
            ..
        }) => *d,
        other => panic!("no document overlay: {other:?}"),
    }
}

fn page_text(d: &DocVm) -> String {
    d.lines
        .iter()
        .map(|l| l.iter().map(|s| s.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn labels(d: &DocVm) -> Vec<String> {
    d.list.iter().map(|r| r.label.clone()).collect()
}

#[test]
fn k_opens_the_page_of_the_focused_panel() {
    let mut m = model();
    keys(&mut m, "s"); // focus System
    assert_eq!(m.focus(), PanelId::SYSTEM);
    open(&mut m);
    assert_eq!(m.overlays(), ["gem.viewer"]);
    let d = doc(&mut m);
    assert_eq!(
        d.selected.map(|i| d.list[i].label.clone()).as_deref(),
        Some("system")
    );
    assert!(d.head[0].iter().any(|s| s.text == "system"), "{:?}", d.head);
    assert!(page_text(&d).contains("shows"), "{}", page_text(&d));
    // it covers the whole body, not just the focused pane
    let Some(OverlayVm::Lens { anchor, .. }) = m.view().overlay else {
        panic!()
    };
    assert_eq!(anchor, m.body_area());
    keys(&mut m, "q");
    assert!(m.overlays().is_empty());
}

#[test]
fn the_list_is_sorted_by_kind_and_a_stub_is_dim() {
    let mut m = model();
    open(&mut m);
    let d = doc(&mut m);
    assert_eq!(
        labels(&d),
        ["system", "tickets", "get", "plan", "@long", "@system"]
    );
    assert!(d.list[1].dim, "tickets is a placeholder");
    assert!(!d.list[0].dim);
    assert!(d.right.starts_with("6 pages"), "{}", d.right);
}

#[test]
fn loading_then_failing_then_retrying() {
    let mut f = FakeGem::new(pages());
    f.fail = Some("no link".into());
    let mut m = model_with(f);
    keys(&mut m, "K");
    // before the first tick the pages are still loading
    let Some(OverlayVm::Lens {
        body: Some(Body::Doc(d)),
        ..
    }) = m.view().overlay
    else {
        panic!()
    };
    assert!(d.empty.contains("loading"));
    let d = doc(&mut m);
    assert!(d.empty.contains("could not be read"), "{}", d.empty);
    assert!(d.status.as_ref().unwrap().text.contains("no link"));
    keys(&mut m, "r");
    let d = doc(&mut m);
    assert_eq!(d.list.len(), 6, "the retry loaded");
}

#[test]
fn j_k_move_the_list_and_scroll_the_page_after_l() {
    let mut m = model();
    open(&mut m);
    keys(&mut m, "G");
    let d = doc(&mut m);
    assert_eq!(d.selected, Some(5));
    assert!(d.head[0].iter().any(|s| s.text == "@system"));
    keys(&mut m, "k");
    let d = doc(&mut m);
    assert!(d.head[0].iter().any(|s| s.text == "@long"), "{:?}", d.head);
    // read it: j now scrolls
    keys(&mut m, "l");
    let d = doc(&mut m);
    assert!(!d.list_focused);
    assert_eq!(d.scroll, "top");
    assert!(page_text(&d).contains("Line number 1 "));
    keys(&mut m, "j");
    keys(&mut m, "j");
    let d = doc(&mut m);
    assert!(
        !page_text(&d).contains("Line number 1 "),
        "{}",
        page_text(&d)
    );
    keys(&mut m, "ctrl-d");
    let before = page_text(&doc(&mut m));
    keys(&mut m, "G");
    let d = doc(&mut m);
    assert_eq!(d.scroll, "end");
    assert!(page_text(&d).contains("Line number 80 "));
    assert_ne!(before, page_text(&d));
    keys(&mut m, "g g");
    assert_eq!(doc(&mut m).scroll, "top");
    // J/K change pages from either pane
    keys(&mut m, "K");
    let d = doc(&mut m);
    assert!(d.head[0].iter().any(|s| s.text == "plan"), "{:?}", d.head);
}

#[test]
fn search_is_offline_ranked_and_cancels_cleanly() {
    let mut m = model();
    open(&mut m);
    keys(&mut m, "/");
    let d = doc(&mut m);
    assert_eq!(d.search, Some((String::new(), true)));
    typed(&mut m, "batch");
    let d = doc(&mut m);
    assert_eq!(
        labels(&d),
        ["plan"],
        "only plan mentions a batch... and get? no"
    );
    // enter keeps the filter
    keys(&mut m, "enter");
    let d = doc(&mut m);
    assert_eq!(d.search, Some(("batch".into(), false)));
    assert_eq!(labels(&d), ["plan"]);
    assert!(
        d.lines
            .iter()
            .flatten()
            .any(|s| s.text.to_lowercase() == "batch"),
        "the word is marked in the page"
    );
    keys(&mut m, "c");
    assert_eq!(labels(&doc(&mut m)).len(), 6);
    // an id beats a body mention: `plan` is named by get's page too
    keys(&mut m, "/");
    typed(&mut m, "plan");
    let d = doc(&mut m);
    assert_eq!(labels(&d)[0], "plan");
    assert!(labels(&d).contains(&"get".to_string()));
    // esc puts the old query back and the full list
    keys(&mut m, "esc");
    let d = doc(&mut m);
    assert_eq!(labels(&d).len(), 6);
    assert_eq!(d.search, None);
    // no hits is said plainly
    keys(&mut m, "/");
    typed(&mut m, "zzzzzz");
    let d = doc(&mut m);
    assert!(d.empty.contains("no page matches"), "{}", d.empty);
}

#[test]
fn a_placeholder_page_is_found_by_its_name_not_its_text() {
    let mut m = model();
    open(&mut m);
    keys(&mut m, "/");
    typed(&mut m, "todo");
    assert!(doc(&mut m).list.is_empty());
    keys(&mut m, "ctrl-u");
    typed(&mut m, "tickets");
    assert_eq!(labels(&doc(&mut m)), ["tickets"]);
}

#[test]
fn stars_are_saved_and_the_favourites_tab_filters() {
    let mut m = model_with(FakeGem::new(pages()).with_favourites(&["registry/long"]));
    open(&mut m);
    let d = doc(&mut m);
    assert_eq!(d.right, "6 pages · ★ 1");
    assert!(d.list.iter().find(|r| r.label == "@long").unwrap().star);
    keys(&mut m, "j"); // second page: tickets
    keys(&mut m, "*");
    assert!(
        m.view()
            .toast
            .as_deref()
            .is_some_and(|t| t.contains("starred")),
        "{:?}",
        m.view().toast
    );
    let d = doc(&mut m);
    assert_eq!(d.right, "6 pages · ★ 2");
    keys(&mut m, "F");
    let d = doc(&mut m);
    assert_eq!(labels(&d), ["tickets", "@long"]);
    assert_eq!(
        d.tabs,
        [("ALL".into(), false), ("★ FAVOURITES".into(), true)]
    );
    // unstarring inside the favourites tab drops the row
    keys(&mut m, "*");
    assert_eq!(labels(&doc(&mut m)), ["@long"]);
    keys(&mut m, "*");
    let d = doc(&mut m);
    assert!(d.empty.contains("no favourites"), "{}", d.empty);
}

fn run_hints(m: &mut Model) {
    keys(m, "f");
}

#[test]
fn f_labels_the_links_and_following_one_opens_its_page() {
    let mut m = model();
    open(&mut m);
    keys(&mut m, "j");
    keys(&mut m, "j"); // get
    keys(&mut m, "l");
    run_hints(&mut m);
    assert_eq!(m.mode().label(), "HINTS");
    let d = doc(&mut m);
    let text = page_text(&d);
    // `plan`, `lens` and `site` are labelled a, s, d in reading order; the
    // label is written over the first letter of its link
    assert!(text.contains("See alan and the sens."), "{text}");
    assert!(text.contains("Outside: dite."), "{text}");
    // the shell draws none of these itself
    assert!(m.view().hints.is_empty());
    // `a` is the first label: it jumps to plan
    keys(&mut m, "a");
    assert_eq!(m.mode().label(), "NORMAL");
    let d = doc(&mut m);
    assert!(d.head[0].iter().any(|s| s.text == "plan"), "{:?}", d.head);
    assert!(!page_text(&d).contains("alan"), "labels are gone");
    // backspace goes back to get
    keys(&mut m, "backspace");
    let d = doc(&mut m);
    assert!(d.head[0].iter().any(|s| s.text == "get"));
    // an outside link is shown, never opened
    run_hints(&mut m);
    keys(&mut m, "d");
    let t = m.view().toast.unwrap_or_default();
    assert!(
        t.contains("outside FlynnOS") && t.contains("example.org"),
        "{t}"
    );
}

#[test]
fn hints_with_no_links_say_so_and_esc_leaves_hint_mode() {
    let mut m = model();
    open(&mut m);
    keys(&mut m, "G"); // @system, no links
    run_hints(&mut m);
    assert_eq!(m.mode().label(), "NORMAL");
    assert_eq!(m.view().toast.as_deref(), Some("no links on this screen"));
    keys(&mut m, "g g");
    keys(&mut m, "j");
    keys(&mut m, "j"); // get
    run_hints(&mut m);
    assert_eq!(m.mode().label(), "HINTS");
    keys(&mut m, "esc");
    assert_eq!(m.mode().label(), "NORMAL");
    assert!(
        m.overlays().contains(&"gem.viewer".to_string()),
        "still open"
    );
    assert!(!page_text(&doc(&mut m)).contains("alan"), "labels are gone");
}

#[test]
fn without_the_lens_k_says_so() {
    let mut m = Model::new();
    m.update(Event::Resize {
        cols: 140,
        rows: 40,
    });
    m.update(Event::Key(KeyPress::parse("esc").unwrap()));
    keys(&mut m, "K");
    assert_eq!(
        m.view().toast.as_deref(),
        Some("GEM ui-lens/claude: no GEM viewer is installed")
    );
}

#[test]
fn the_screen_stays_a_main_view_under_the_viewer() {
    let mut m = model();
    open(&mut m);
    assert!(matches!(m.view().screen, ScreenVm::Main(_)));
    // a small screen still lays out without panicking
    m.update(Event::Resize { cols: 40, rows: 14 });
    let d = doc(&mut m);
    assert!(d.list_w >= 10);
    m.update(Event::Resize { cols: 20, rows: 6 });
    let _ = doc(&mut m);
}

/// A key page like the generated ones: jump links, then a long group each.
fn key_page() -> PageDoc {
    let mut body =
        String::from("# Demo keys\n\nJump to: [m Move (30)](#move) · [d Finish (30)](#finish)\n\n");
    for g in ["Move", "Finish"] {
        body.push_str(&format!("## {g}\n\n"));
        for i in 1..=30 {
            body.push_str(&format!("{g} entry {i}.\n\n"));
        }
    }
    PageDoc::new("screens", "demo", "demo", "Demo keys", &body, false)
}

fn key_page_model() -> Model {
    let mut m = model_with(FakeGem::new(vec![key_page()]));
    open(&mut m);
    keys(&mut m, "l");
    m
}

#[test]
fn a_letter_jumps_to_its_group_on_a_key_page() {
    let mut m = key_page_model();
    let d = doc(&mut m);
    assert_eq!(d.scroll, "top");
    keys(&mut m, "d");
    let d = doc(&mut m);
    let text = page_text(&d);
    assert!(text.starts_with("Finish"), "page starts at Finish: {text}");
    assert!(!text.contains("Move entry"));
    // m goes back to Move; the page may sit at the top again
    keys(&mut m, "m");
    assert!(page_text(&doc(&mut m)).contains("Move"));
    // a group the page does not have is said, not guessed
    keys(&mut m, "a");
    assert!(page_text(&doc(&mut m)).contains("Move"));
    let t = m.view().toast.unwrap_or_default();
    assert!(t.contains("no such part"), "{t}");
}

#[test]
fn an_anchor_link_scrolls_to_the_heading() {
    let mut m = key_page_model();
    run_hints(&mut m);
    // the links are labelled a, s in reading order: `#move`, `#finish`
    keys(&mut m, "s");
    let text = page_text(&doc(&mut m));
    assert!(text.starts_with("Finish"), "{text}");
}

#[test]
fn group_letters_do_nothing_off_the_key_pages() {
    let mut m = model();
    open(&mut m);
    keys(&mut m, "G");
    keys(&mut m, "k");
    keys(&mut m, "l"); // the long page
    keys(&mut m, "j");
    let before = doc(&mut m).scroll;
    for k in ["d", "m", "a"] {
        keys(&mut m, k);
    }
    let d = doc(&mut m);
    assert_eq!(d.scroll, before);
    assert!(m.view().toast.is_none_or(|t| t.is_empty()));
}

#[test]
fn backspace_after_a_jump_returns_to_where_you_were() {
    let mut m = key_page_model();
    let top = page_text(&doc(&mut m));
    keys(&mut m, "d");
    assert!(page_text(&doc(&mut m)).starts_with("Finish"));
    keys(&mut m, "backspace");
    assert_eq!(page_text(&doc(&mut m)), top);
}

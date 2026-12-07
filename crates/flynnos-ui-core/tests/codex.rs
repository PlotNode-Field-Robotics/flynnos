//! The Codex view through the UI core's public API: keys in, view model out.

use flynnos_ui_core::codex::{CodexLens, FakeCodex};
use flynnos_ui_core::view::{Body, DocVm, OverlayVm};
use flynnos_ui_core::{Effect, Event, KeyPress, KeySeq, Model};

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

fn model_with(f: FakeCodex) -> Model {
    let mut m = Model::new();
    m.update(Event::Resize {
        cols: 140,
        rows: 40,
    });
    m.update(Event::Key(KeyPress::parse("esc").unwrap()));
    m.install(Box::new(CodexLens::new(Box::new(f)))).unwrap();
    m
}

fn model() -> Model {
    let mut m = model_with(FakeCodex::sample());
    keys(&mut m, "p");
    m
}

fn doc(m: &mut Model) -> DocVm {
    m.update(Event::Tick { elapsed_ms: 10_000 });
    match m.view().overlay {
        Some(OverlayVm::Lens {
            body: Some(Body::Doc(d)),
            ..
        }) => *d,
        other => panic!("no document overlay: {other:?}"),
    }
}

fn text(d: &DocVm) -> String {
    d.lines
        .iter()
        .map(|l| l.iter().map(|s| s.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn labels(d: &DocVm) -> Vec<String> {
    d.list.iter().map(|r| r.label.clone()).collect()
}

fn open_top(m: &mut Model) {
    keys(m, "tab"); // TOP 10: CDX-3 is the most used
    keys(m, "enter");
}

#[test]
fn p_opens_the_landing_with_pinned_first_and_the_areas() {
    let mut m = model();
    assert_eq!(m.overlays(), ["codex.landing"]);
    let d = doc(&mut m);
    assert!(d.right.contains("3 articles"), "{}", d.right);
    let l = labels(&d);
    assert!(l[0].contains("Flynn's preferences"), "{l:?}");
    assert!(l.iter().any(|x| x.trim() == "solar"), "{l:?}");
    assert_eq!(d.tabs.len(), 5);
    keys(&mut m, "q");
    assert!(m.overlays().is_empty());
}

#[test]
fn the_lists_are_most_used_last_used_and_favourites() {
    let mut m = model();
    keys(&mut m, "tab");
    let d = doc(&mut m);
    assert!(labels(&d)[0].contains("CDX-3"), "{:?}", labels(&d));
    assert_eq!(d.list[0].tag, "41×");
    keys(&mut m, "tab");
    assert_eq!(doc(&mut m).tabs[2], ("LAST 10".to_owned(), true));
    keys(&mut m, "tab");
    let d = doc(&mut m);
    assert!(d.tabs[3].1);
    assert_eq!(labels(&d).len(), 2, "{:?}", labels(&d));
    keys(&mut m, "tab");
    let d = doc(&mut m);
    assert!(
        labels(&d)[0].contains("CDX-3"),
        "the disputed claim needs Flynn"
    );
}

#[test]
fn search_finds_by_words_and_clears() {
    let mut m = model();
    keys(&mut m, "/");
    typed(&mut m, "firmware");
    keys(&mut m, "enter");
    let d = doc(&mut m);
    assert_eq!(d.tabs[0].0, "RESULTS");
    assert!(
        labels(&d).iter().any(|l| l.contains("CDX-3")),
        "{:?}",
        labels(&d)
    );
    keys(&mut m, "c");
    assert_eq!(doc(&mut m).tabs[0].0, "INDEX");
    keys(&mut m, "/");
    typed(&mut m, "zzzzz");
    keys(&mut m, "enter");
    assert!(doc(&mut m).empty.contains("no article matches"));
}

#[test]
fn the_article_pops_up_and_scrolls_like_vim() {
    let mut m = model();
    open_top(&mut m);
    assert_eq!(m.overlays(), ["codex.landing", "codex.article"]);
    let d = doc(&mut m);
    assert!(d.title.contains("CDX-3"), "{}", d.title);
    assert!(
        text(&d).contains("Switch the inverter to bypass"),
        "{}",
        text(&d)
    );
    assert!(
        text(&d).contains("Disputed") || text(&d).contains("disputed") || text(&d).contains("▲")
    );
    keys(&mut m, "j");
    keys(&mut m, "G");
    let end = doc(&mut m);
    assert!(
        end.scroll == "100%" || end.scroll.is_empty(),
        "{}",
        end.scroll
    );
    keys(&mut m, "g g");
    keys(&mut m, "q");
    assert_eq!(m.overlays(), ["codex.landing"]);
}

/// Opens CDX-3, labels its links and follows hint number `n` (0 is `a`).
fn follow_hint(n: usize) -> Model {
    let mut m = model();
    open_top(&mut m);
    keys(&mut m, "f");
    assert_eq!(m.mode().label(), "HINTS");
    keys(&mut m, &"asdfghjkl".chars().nth(n).unwrap().to_string());
    m
}

#[test]
fn f_labels_links_and_following_one_opens_that_article() {
    // the file is the first link of CDX-3; then CDX-2, AS-12, FT-88
    let mut m = follow_hint(1);
    assert_eq!(m.mode().label(), "NORMAL");
    assert_eq!(
        m.overlays().last().map(String::as_str),
        Some("codex.article")
    );
    let d = doc(&mut m);
    assert!(d.title.contains("CDX-2"), "{}", d.title);
    // backspace goes back to where it came from
    keys(&mut m, "backspace");
    assert!(doc(&mut m).title.contains("CDX-3"));
    // a link to another view is named, not followed
    let mut m = follow_hint(2);
    assert!(m.view().toast.unwrap_or_default().contains("AS-12"));
    assert!(doc(&mut m).title.contains("CDX-3"));
}

#[test]
fn a_file_opens_in_the_shared_viewer_on_top() {
    let mut m = follow_hint(0);
    assert_eq!(
        m.overlays().last().map(String::as_str),
        Some("codex.viewer")
    );
    m.update(Event::Tick { elapsed_ms: 10_000 });
    match m.view().overlay {
        Some(OverlayVm::Lens {
            body: Some(Body::Viewer(v)),
            ..
        }) => {
            assert!(v.title.contains("firmware-3.4.bin"), "{}", v.title);
        }
        other => panic!("no viewer: {other:?}"),
    }
    // the article is still under it; esc comes back to it
    keys(&mut m, "esc");
    assert_eq!(
        m.overlays().last().map(String::as_str),
        Some("codex.article")
    );
}

#[test]
fn the_editor_creates_an_article_and_shows_it() {
    let mut m = model();
    keys(&mut m, "n");
    assert_eq!(
        m.overlays().last().map(String::as_str),
        Some("codex.editor")
    );
    typed(&mut m, "Pump notes");
    keys(&mut m, "tab");
    keys(&mut m, "ctrl-u");
    typed(&mut m, "how-to");
    keys(&mut m, "tab");
    typed(&mut m, "water.pump");
    keys(&mut m, "ctrl-s");
    let d = doc(&mut m);
    assert!(d.title.contains("CDX-4"), "{}", d.title);
    assert!(d.head[0].iter().any(|s| s.text.contains("Pump notes")));
}

#[test]
fn an_edit_saves_a_new_version_and_history_rolls_back() {
    let mut m = model();
    open_top(&mut m);
    keys(&mut m, "e");
    assert_eq!(
        m.overlays().last().map(String::as_str),
        Some("codex.editor")
    );
    typed(&mut m, " v2");
    keys(&mut m, "ctrl-s");
    let d = doc(&mut m);
    assert!(d.right.contains("v2"), "{}", d.right);
    keys(&mut m, "H");
    assert_eq!(
        m.overlays().last().map(String::as_str),
        Some("codex.history")
    );
    keys(&mut m, "j"); // the older version
    keys(&mut m, "d");
    keys(&mut m, "R");
    keys(&mut m, "R");
    let d = doc(&mut m);
    assert!(d.right.contains("v3"), "{}", d.right);
}

#[test]
fn starring_and_pinning_from_the_article() {
    let mut m = model();
    open_top(&mut m);
    keys(&mut m, "b");
    assert!(doc(&mut m).right.contains('★'));
    keys(&mut m, "P");
    assert!(doc(&mut m).right.contains("pinned"));
}

#[test]
fn a_down_server_is_said_plainly_and_r_retries() {
    let mut f = FakeCodex::sample();
    f.fail = Some(flynnos_ui_core::codex::CodexError::new(
        "no_link",
        "ARCADE is not answering",
    ));
    let mut m = model_with(f);
    keys(&mut m, "p");
    let d = doc(&mut m);
    assert!(d.empty.contains("could not be read"), "{}", d.empty);
    assert!(
        d.status
            .as_ref()
            .unwrap()
            .text
            .contains("ARCADE is not answering")
    );
    keys(&mut m, "r");
    assert!(!doc(&mut m).list.is_empty());
}

fn editor_text(m: &mut Model) -> String {
    match m.view().overlay {
        Some(OverlayVm::Lens {
            body: Some(Body::Modal(v)),
            ..
        }) => {
            let mut s: Vec<String> = v
                .lines
                .iter()
                .map(|l| l.iter().map(|x| x.text.as_str()).collect::<String>())
                .collect();
            if let Some(n) = &v.note {
                s.push(n.text.clone());
            }
            s.join("\n")
        }
        other => panic!("no editor: {other:?}"),
    }
}

#[test]
fn esc_on_unsaved_text_asks_first_and_a_second_esc_discards() {
    let mut m = model();
    keys(&mut m, "n");
    typed(&mut m, "Half written");
    keys(&mut m, "esc");
    assert_eq!(
        m.overlays().last().map(String::as_str),
        Some("codex.editor")
    );
    assert!(editor_text(&mut m).contains("esc again discards"));
    // typing on cancels the question
    typed(&mut m, "!");
    keys(&mut m, "esc");
    assert_eq!(
        m.overlays().last().map(String::as_str),
        Some("codex.editor")
    );
    keys(&mut m, "esc");
    assert_eq!(m.overlays(), ["codex.landing"]);
    // it was discarded: a new editor is empty
    keys(&mut m, "n");
    assert!(!editor_text(&mut m).contains("Half written"));
    // an untouched editor closes on the first esc
    keys(&mut m, "esc");
    assert_eq!(m.overlays(), ["codex.landing"]);
}

#[test]
fn a_draft_cut_off_by_a_lens_switch_is_parked_and_comes_back() {
    use flynnos_ui_core::{ActionId, Lens};
    let mut l = CodexLens::new(Box::new(FakeCodex::sample()));
    l.run(&ActionId::new("codex.open"));
    l.run(&ActionId::new("codex.new"));
    for c in "Pump notes".chars() {
        l.text_key("codex.editor", KeyPress::ch(c));
    }
    // something else took the screen
    l.overlay_closed("codex.editor");
    l.run(&ActionId::new("codex.new"));
    let Some(Body::Modal(v)) = l.overlay_body("codex.editor") else {
        panic!()
    };
    let text: String = v.lines.iter().flatten().map(|s| s.text.as_str()).collect();
    assert!(text.contains("Pump notes"), "{text}");
    assert!(v.note.unwrap().text.contains("restored your unsaved draft"));
    // saved text is not parked
    l.run(&ActionId::new("codex.editor.save"));
    l.overlay_closed("codex.editor");
    l.run(&ActionId::new("codex.new"));
    let Some(Body::Modal(v)) = l.overlay_body("codex.editor") else {
        panic!()
    };
    let text: String = v.lines.iter().flatten().map(|s| s.text.as_str()).collect();
    assert!(!text.contains("Pump notes"), "{text}");
}

#[test]
fn a_very_long_body_says_what_is_not_shown() {
    let mut m = model();
    keys(&mut m, "n");
    for _ in 0..10 {
        keys(&mut m, "tab");
    }
    for i in 0..60 {
        typed(&mut m, &format!("line {i}"));
        keys(&mut m, "enter");
    }
    let t = editor_text(&mut m);
    assert!(t.contains("earlier line(s) not shown"), "{t}");
    assert!(t.contains("line 59"));
}

#[test]
fn p_in_the_article_pins_and_does_not_open_the_roadmap() {
    use flynnos_ui_core::roadmap::{FakeRoadmap, RoadmapLens};
    let mut m = Model::new();
    m.update(Event::Resize {
        cols: 140,
        rows: 40,
    });
    m.update(Event::Key(KeyPress::parse("esc").unwrap()));
    m.install(Box::new(RoadmapLens::new(Box::new(FakeRoadmap::sample()))))
        .unwrap();
    m.install(Box::new(CodexLens::new(Box::new(FakeCodex::sample()))))
        .unwrap();
    keys(&mut m, "p");
    open_top(&mut m);
    keys(&mut m, "P");
    assert_eq!(
        m.overlays().last().map(String::as_str),
        Some("codex.article")
    );
    assert!(doc(&mut m).right.contains("pinned"));
    // outside the Codex the global P is the roadmap's
    keys(&mut m, "q");
    keys(&mut m, "q");
    keys(&mut m, "P");
    assert!(
        m.overlays().iter().all(|o| !o.starts_with("codex")),
        "{:?}",
        m.overlays()
    );
    assert!(!m.overlays().is_empty(), "the roadmap opened");
}

#[test]
fn the_editor_and_history_cover_the_landing_and_p_leaves_the_codex() {
    use flynnos_ui_core::roadmap::{FakeRoadmap, RoadmapLens};
    let mut m = Model::new();
    m.update(Event::Resize {
        cols: 140,
        rows: 40,
    });
    m.update(Event::Key(KeyPress::parse("esc").unwrap()));
    m.install(Box::new(RoadmapLens::new(Box::new(FakeRoadmap::sample()))))
        .unwrap();
    m.install(Box::new(CodexLens::new(Box::new(FakeCodex::sample()))))
        .unwrap();
    keys(&mut m, "p");
    keys(&mut m, "n");
    // the editor covers the same area the landing did, not the main view
    let Some(OverlayVm::Lens { anchor, .. }) = m.view().overlay else {
        panic!()
    };
    assert_eq!(anchor, m.body_area());
    keys(&mut m, "esc");
    // P in the landing closes the Codex instead of stacking the roadmap on it
    keys(&mut m, "P");
    assert!(m.overlays().is_empty(), "{:?}", m.overlays());
    keys(&mut m, "P");
    assert!(
        m.overlays().iter().all(|o| !o.starts_with("codex")),
        "{:?}",
        m.overlays()
    );
}

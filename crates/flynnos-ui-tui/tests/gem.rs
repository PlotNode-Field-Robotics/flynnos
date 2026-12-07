//! The GEM viewer drawn headless into ratatui's TestBackend and compared with
//! checked-in snapshots. To update after an intended change:
//! `UPDATE_SNAPSHOTS=1 cargo test -p flynnos-ui-tui --test gem`.

use std::path::PathBuf;

use flynnos_ui_core::gem::{FakeGem, GemLens, PageDoc};
use flynnos_ui_core::{Event, KeyPress, KeySeq, Model, Theme};
use flynnos_ui_tui::{buffer_text, render};
use ratatui_core::backend::TestBackend;
use ratatui_core::buffer::Buffer;
use ratatui_core::terminal::Terminal;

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

fn snapshot(name: &str, buf: &Buffer) {
    let text = buffer_text(buf).join("\n") + "\n";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(format!("{name}.txt"));
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, &text).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("missing snapshot {path:?}; run with UPDATE_SNAPSHOTS=1"));
    if want != text {
        panic!("snapshot {name} differs.\n--- want\n{want}\n--- got\n{text}");
    }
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

fn pages() -> Vec<PageDoc> {
    let p = |kind: &str, slug: &str, id: &str, summary: &str, body: &str| {
        PageDoc::new(kind, slug, id, summary, body, body.contains("TODO: write"))
    };
    vec![
        p(
            "ui-lens",
            "system",
            "system",
            "The System · ARCADE panel",
            "# system\n\nThe System panel is a health check of the box FlynnOS runs on: CPU, memory, disk and temperature, the busiest processes, pending updates and the newest backup. Its data is `@system`.\n\n- `s` focuses it, `z` gives it the whole screen\n- every reading is read-only\n\nSee also [the registry](gem://registry/system) and `get`.\n",
        ),
        p(
            "ui-lens",
            "tickets",
            "tickets",
            "The Tickets panel",
            "TODO: write",
        ),
        p(
            "mcp-tool",
            "get",
            "get",
            "Get items by id (several at once)",
            "# get\n\nReads items, registries and device state by id, several at once.\n\n```\nget {\"ids\": [\"T-12\", \"@devices\"]}\n```\n\nRegistries: `@system`, `@devices`, `@gem`.\n",
        ),
        p(
            "mcp-tool",
            "plan",
            "plan",
            "Plan a batch of changes (preview, nothing is written)",
            "# plan\n\nChecks a batch of changes without making any, and returns a plan id to apply.\n",
        ),
        p(
            "registry",
            "system",
            "@system",
            "`get` registry @system",
            "# @system\n\n`get @system` is a health check of the box.\n",
        ),
    ]
}

fn model(backend: FakeGem) -> Model {
    let mut m = Model::new();
    m.update(Event::Resize {
        cols: 120,
        rows: 36,
    });
    m.update(Event::Key(KeyPress::parse("esc").unwrap()));
    m.install(Box::new(GemLens::new(Box::new(backend))))
        .unwrap();
    m
}

fn open(m: &mut Model) {
    keys(m, "s");
    keys(m, "K");
    m.update(Event::Tick { elapsed_ms: 5_000 });
}

#[test]
fn list_and_page() {
    let mut m = model(FakeGem::new(pages()).with_favourites(&["mcp-tool/get"]));
    open(&mut m);
    snapshot("gem_list_page", &draw(&m));
}

#[test]
fn page_with_link_hints() {
    let mut m = model(FakeGem::new(pages()));
    open(&mut m);
    keys(&mut m, "l");
    keys(&mut m, "f");
    snapshot("gem_link_hints", &draw(&m));
}

#[test]
fn search_results() {
    let mut m = model(FakeGem::new(pages()));
    open(&mut m);
    keys(&mut m, "/");
    typed(&mut m, "registr");
    snapshot("gem_search_typing", &draw(&m));
    keys(&mut m, "enter");
    snapshot("gem_search_applied", &draw(&m));
}

#[test]
fn loading_and_failed() {
    let mut f = FakeGem::new(pages());
    f.fail = Some("no answer".into());
    let mut m = model(f);
    keys(&mut m, "K");
    snapshot("gem_loading", &draw(&m));
    m.update(Event::Tick { elapsed_ms: 5_000 });
    snapshot("gem_failed", &draw(&m));
}

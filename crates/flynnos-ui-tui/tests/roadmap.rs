//! The projects roadmap drawn headless into ratatui's TestBackend and
//! compared with checked-in snapshots. To update after an intended change:
//! `UPDATE_SNAPSHOTS=1 cargo test -p flynnos-ui-tui --test roadmap`.

use std::path::PathBuf;

use flynnos_ui_core::roadmap::{FakeRoadmap, RoadmapLens};
use flynnos_ui_core::{Event, KeySeq, Model, Theme};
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

fn open() -> Model {
    let mut m = Model::new();
    m.update(Event::Resize {
        cols: 150,
        rows: 44,
    });
    keys(&mut m, "esc");
    m.install(Box::new(RoadmapLens::new(Box::new(FakeRoadmap::sample()))))
        .unwrap();
    keys(&mut m, "P");
    m.update(Event::Tick { elapsed_ms: 10_000 });
    m
}

#[test]
fn the_chart_draws_boxes_legend_and_dependencies() {
    let m = open();
    let buf = draw(&m);
    let text = buffer_text(&buf).join("\n");
    assert!(text.contains("STATUS"), "the legend");
    assert!(text.contains("software") && text.contains("firmware"));
    assert!(text.contains('▶'), "a dependency arrow");
    snapshot("roadmap-chart", &buf);
}

#[test]
fn the_stage_popup_shows_goal_exit_chips_and_steps() {
    let mut m = open();
    keys(&mut m, "l l enter");
    m.update(Event::Tick { elapsed_ms: 10_100 });
    let buf = draw(&m);
    let text = buffer_text(&buf).join("\n");
    assert!(text.contains("GOAL") && text.contains("EXIT REQUIREMENTS"));
    assert!(text.contains("DEPENDS ON") && text.contains("STEPS"));
    snapshot("roadmap-stage", &buf);
}

#[test]
fn a_small_terminal_does_not_panic() {
    let mut m = open();
    for (c, r) in [(20, 8), (40, 12), (80, 24)] {
        m.update(Event::Resize { cols: c, rows: r });
        draw(&m);
        keys(&mut m, "enter");
        draw(&m);
        keys(&mut m, "q");
    }
}

//! Headless render path: the view-model drawn into ratatui's TestBackend,
//! compared with checked-in snapshots. No GPU needed.
//!
//! To update the snapshots after an intended change:
//! `UPDATE_SNAPSHOTS=1 cargo test -p flynnos-ui-tui`.

use std::path::PathBuf;

use flynnos_ui_core::{
    BootCheck, CheckState, Event, GriddStatus, KeyPress, KeySeq, Model, Role, Theme,
};
use flynnos_ui_tui::{RenderInfo, buffer_text, color, render};
use ratatui_core::backend::TestBackend;
use ratatui_core::buffer::Buffer;
use ratatui_core::terminal::Terminal;

fn draw(m: &Model) -> (Buffer, RenderInfo) {
    let vm = m.view();
    let theme = Theme::field_kit();
    let mut term = Terminal::new(TestBackend::new(vm.cols, vm.rows)).unwrap();
    let mut info = RenderInfo::default();
    term.draw(|f| info = render(&vm, &theme, f.buffer_mut()))
        .unwrap();
    (term.backend().buffer().clone(), info)
}

fn snapshot(name: &str, buf: &Buffer) {
    let text = buffer_text(buf).join("\n") + "\n";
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

fn keys(m: &mut Model, seq: &str) {
    for k in KeySeq::parse(seq).unwrap().keys() {
        m.update(Event::Key(*k));
    }
}

fn boot_model(cols: u16, rows: u16) -> Model {
    let mut m = Model::new();
    m.update(Event::Resize { cols, rows });
    for (id, label, detail, state) in [
        ("ui", "ui core", "22 actions", CheckState::Ok),
        ("theme", "theme · field kit", "apca ok", CheckState::Ok),
        ("font", "font · IBM Plex Mono", "14 pt", CheckState::Ok),
        ("gridd", "gridd", "connecting", CheckState::Pending),
    ] {
        m.update(Event::BootCheck(BootCheck {
            id: id.into(),
            label: label.into(),
            detail: detail.into(),
            state,
        }));
    }
    m
}

fn main_model(cols: u16, rows: u16) -> Model {
    let mut m = boot_model(cols, rows);
    m.update(Event::Key(KeyPress::parse("esc").unwrap()));
    m.update(Event::Gridd(GriddStatus::NotConnected));
    m.update(Event::Clock("14:22 MST".into()));
    m
}

#[test]
fn main_view_skeleton_160x45() {
    let (buf, _) = draw(&main_model(160, 45));
    snapshot("main_160x45", &buf);
}

#[test]
fn main_view_skeleton_100x30() {
    let (buf, _) = draw(&main_model(100, 30));
    snapshot("main_100x30", &buf);
}

#[test]
fn main_view_narrow_80x24_stacks() {
    let (buf, _) = draw(&main_model(80, 24));
    snapshot("main_80x24", &buf);
}

#[test]
fn load_screen_120x36() {
    let (buf, info) = draw(&boot_model(120, 36));
    snapshot("boot_120x36", &buf);
    assert_eq!(info.glow.len(), 2, "the art and the tagline glow");
    let art = info.glow[0];
    assert_eq!((art.width, art.height), (63, 6));
    let lit = buf.cell((art.x, art.y)).unwrap();
    assert_eq!(lit.symbol(), "█");
    assert_eq!(lit.fg, color(&Theme::field_kit(), Role::Accent));
}

#[test]
fn load_screen_small_falls_back_to_plain_title() {
    let (buf, info) = draw(&boot_model(50, 16));
    let text = buffer_text(&buf).join("\n");
    assert!(text.contains("FLYNN OS"));
    assert!(text.contains("E N T E R   T H E   G R I D"));
    assert_eq!(info.glow[0].height, 1);
}

#[test]
fn focused_panel_is_heavy_and_cyan() {
    let m = main_model(160, 45);
    let (buf, _) = draw(&m);
    let theme = Theme::field_kit();
    let rects = m.panel_rects();
    for (p, r) in rects {
        let corner = buf.cell((r.x, r.y)).unwrap();
        if p == m.focus() {
            assert_eq!(corner.symbol(), "⌜", "{p:?}");
            assert_eq!(buf.cell((r.x + 1, r.y)).unwrap().symbol(), "━", "{p:?}");
            assert_eq!(corner.fg, color(&theme, Role::LineFocus));
        } else {
            assert_eq!(corner.symbol(), "┌", "{p:?}");
            assert_eq!(corner.fg, color(&theme, Role::Line));
        }
    }
}

#[test]
fn status_bar_shows_registry_hints() {
    let m = main_model(160, 45);
    let (buf, _) = draw(&m);
    let last = buffer_text(&buf).pop().unwrap();
    assert!(last.starts_with(" NORMAL "));
    for h in m.footer() {
        assert!(
            last.contains(&format!("{} {}", h.keys, h.label)),
            "{last:?} lacks {}",
            h.label
        );
    }
}

#[test]
fn overlays_draw() {
    let mut m = main_model(120, 36);
    keys(&mut m, "cmd-k");
    for c in "zoom".chars() {
        m.update(Event::Key(KeyPress::ch(c)));
    }
    let (buf, _) = draw(&m);
    snapshot("palette_120x36", &buf);

    let mut m = main_model(120, 36);
    keys(&mut m, "space");
    let text = buffer_text(&draw(&m).0).join("\n");
    assert!(text.contains("Command palette"));

    let mut m = main_model(120, 36);
    keys(&mut m, "f");
    let (buf, _) = draw(&m);
    snapshot("hints_120x36", &buf);
}

#[test]
fn every_size_renders_without_panicking() {
    for cols in [0u16, 1, 2, 5, 10, 33, 64, 99, 100, 101, 200, 300] {
        for rows in [0u16, 1, 2, 3, 5, 8, 12, 16, 24, 60] {
            let mut m = main_model(cols, rows);
            draw(&m);
            for seq in ["cmd-k", "esc", "?", "esc", "cmd-t", "esc", "f"] {
                keys(&mut m, seq);
                draw(&m);
            }
            draw(&boot_model(cols, rows));
        }
    }
}

#[test]
fn help_key_stays_in_the_footer_when_narrow() {
    for (cols, rows) in [(80u16, 24u16), (60, 20), (40, 12), (24, 8)] {
        let (buf, _) = draw(&main_model(cols, rows));
        let last = buffer_text(&buf).pop().unwrap();
        assert!(last.contains("? keys"), "{cols}x{rows}: {last:?}");
    }
}

#[test]
fn focused_pane_has_viewfinder_corners() {
    let m = main_model(160, 45);
    let (buf, _) = draw(&m);
    let theme = Theme::field_kit();
    for (p, r) in m.panel_rects() {
        let corners = [
            (r.x, r.y),
            (r.right() - 1, r.y),
            (r.x, r.bottom() - 1),
            (r.right() - 1, r.bottom() - 1),
        ]
        .map(|xy| buf.cell(xy).unwrap().symbol().to_string());
        if p == m.focus() {
            assert_eq!(corners, ["⌜", "⌝", "⌞", "⌟"], "{p:?}");
            assert_eq!(
                buf.cell((r.x, r.y)).unwrap().fg,
                color(&theme, Role::LineFocus)
            );
        } else {
            assert_eq!(corners, ["┌", "┐", "└", "┘"], "{p:?}");
        }
    }
    let top = buffer_text(&buf).remove(0);
    assert!(top.starts_with(" ⌜FLYNNOS⌟"), "{top:?}");
}

#[test]
fn terminal_popup_draws_the_session_grid_and_cursor() {
    use flynnos_ui_core::{Span, TerminalVm};
    let mut m = main_model(120, 36);
    keys(&mut m, "cmd-t");
    let (cols, rows) = flynnos_ui_core::terminal_grid(120, 36);
    let line = |t: &str, r: Role| vec![Span::new(t.to_string(), r)];
    m.update(Event::Terminal(Some(TerminalVm {
        title: "arcade".into(),
        lines: vec![
            line("arcade> arcade status", Role::Text),
            line("backup  3h ago  ok", Role::Accent),
            line("updates 4 pending", Role::Warn),
            line("arcade> ", Role::Accent),
        ],
        cursor: Some((8, 3)),
        live: true,
        status: "ssh".into(),
    })));
    assert!(cols >= 80 && rows >= 20, "a usable grid: {cols}x{rows}");
    let (buf, _) = draw(&m);
    let text = buffer_text(&buf);
    assert!(text.iter().any(|l| l.contains("TERMINAL · arcade")));
    assert!(text.iter().any(|l| l.contains("ssh · ⌘T hide")));
    let at = |needle: &str| {
        text.iter()
            .enumerate()
            .find_map(|(y, l)| {
                l.find(needle)
                    .map(|b| (l[..b].chars().count() as u16, y as u16))
            })
            .unwrap()
    };
    let (x, y) = at("updates 4 pending");
    assert_eq!(buf[(x, y)].fg, color(&Theme::field_kit(), Role::Warn));
    // the cursor cell is the accent, drawn after the prompt
    let (lx, ly) = at("backup");
    let cursor = &buf[(lx + 8, ly + 2)];
    assert_eq!(cursor.bg, color(&Theme::field_kit(), Role::Accent));
    snapshot("terminal_120x36", &buf);
}

/// A lens whose Logs panel is a `Body::Tail` of 100 numbered lines.
struct TailLens;

impl flynnos_ui_core::Lens for TailLens {
    fn id(&self) -> &'static str {
        "tailtest"
    }
    fn register(
        &self,
        _r: &mut flynnos_ui_core::Registrar<'_>,
    ) -> Result<(), flynnos_ui_core::RegistryError> {
        Ok(())
    }
    fn panel_body(&self, p: flynnos_ui_core::PanelId) -> Option<flynnos_ui_core::Body> {
        if p != flynnos_ui_core::PanelId::LOGS {
            return None;
        }
        let l = |t: String| vec![flynnos_ui_core::Span::new(t, Role::Text)];
        Some(flynnos_ui_core::Body::Tail {
            head: vec![l("HEAD".into())],
            lines: (1..=100).map(|n| l(format!("line {n:03}"))).collect(),
        })
    }
}

#[test]
fn a_tail_body_keeps_its_head_and_shows_the_newest_lines_at_the_bottom() {
    let mut m = main_model(120, 36);
    m.install(Box::new(TailLens)).unwrap();
    let (buf, _) = draw(&m);
    let text = buffer_text(&buf).join("\n");
    assert!(text.contains("HEAD"), "{text}");
    assert!(
        text.contains("line 100"),
        "the newest line is shown\n{text}"
    );
    assert!(
        !text.contains("line 001"),
        "the oldest scrolled off\n{text}"
    );
    let pos = |s: &str| text.find(s).unwrap();
    assert!(pos("HEAD") < pos("line 099") && pos("line 099") < pos("line 100"));
}

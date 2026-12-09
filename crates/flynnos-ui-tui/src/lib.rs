//! FlynnOS screens, written once with ratatui.
//!
//! [`render`] draws a [`flynnos_ui_core::ViewModel`] into a ratatui
//! [`Buffer`] using theme roles. Every shell uses it: PORTAL (the Mac GPU
//! window) draws the buffer's cells on the GPU, a terminal shell would hand
//! it to a terminal backend, and tests render into `TestBackend`.

#![forbid(unsafe_code)]

mod doc;
mod roadmap;
mod tickets;
mod viewer;
pub use roadmap::{status_role, wrap};
pub use tickets::{ModalFit, modal_fit, render_modal, render_tickets};
pub use viewer::render_viewer;

use flynnos_ui_core::view::{Line, OverlayVm, StatusVm, TopBarVm};
use flynnos_ui_core::{
    Body, BootVm, CheckState, Hint, MainVm, PanelVm, Role, ScreenVm, Span, Theme, ViewModel,
};
use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::{Color, Modifier, Style};
use ratatui_core::widgets::Widget;
use ratatui_widgets::block::Block;
use ratatui_widgets::borders::{BorderType, Borders};

/// The load-screen block art ("FLYNN OS"), 63 cells wide.
pub const BOOT_ART: [&str; 6] = [
    "███████╗██╗  ██╗   ██╗███╗   ██╗███╗   ██╗     ██████╗ ███████╗",
    "██╔════╝██║  ╚██╗ ██╔╝████╗  ██║████╗  ██║    ██╔═══██╗██╔════╝",
    "█████╗  ██║   ╚████╔╝ ██╔██╗ ██║██╔██╗ ██║    ██║   ██║███████╗",
    "██╔══╝  ██║    ╚██╔╝  ██║╚██╗██║██║╚██╗██║    ██║   ██║╚════██║",
    "██║     ███████╗██║   ██║ ╚████║██║ ╚████║    ╚██████╔╝███████║",
    "╚═╝     ╚══════╝╚═╝   ╚═╝  ╚═══╝╚═╝  ╚═══╝     ╚═════╝ ╚══════╝",
];

/// What the shell may add on top of the cells (GPU-only effects).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RenderInfo {
    /// Regions whose lit glyphs should glow (the load-screen art).
    pub glow: Vec<Rect>,
    /// Images a shell that can should draw, sharp, over their cells (the
    /// cells hold a half-block fallback).
    pub images: Vec<ImageDraw>,
}

/// An image to draw over a block of cells: `cols` x `rows` cells from
/// (`x`, `y`). The image's `src` part fills their width; its height follows
/// the image's aspect, cut at the last row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageDraw {
    pub image: flynnos_ui_core::view::ImageRef,
    pub x: u16,
    pub y: u16,
    pub cols: u16,
    pub rows: u16,
}

/// Converts a theme colour to a ratatui colour.
pub fn color(theme: &Theme, role: Role) -> Color {
    let c = theme.color(role);
    Color::Rgb(c.0, c.1, c.2)
}

fn style(theme: &Theme, fg: Role, bg: Role) -> Style {
    Style::default().fg(color(theme, fg)).bg(color(theme, bg))
}

fn fill(buf: &mut Buffer, area: Rect, theme: &Theme, bg: Role) {
    let area = area.intersection(buf.area);
    let st = style(theme, Role::Text, bg);
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.reset();
                cell.set_symbol(" ");
                cell.set_style(st);
            }
        }
    }
}

/// Writes spans from (x, y), clipped to `max_x`. Returns the next x.
fn put(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    max_x: u16,
    spans: &[Span],
    theme: &Theme,
    bg: Role,
) -> u16 {
    let area = buf.area;
    if y < area.top() || y >= area.bottom() {
        return x;
    }
    let max_x = max_x.min(area.right());
    let mut x = x;
    for s in spans {
        if x >= max_x {
            break;
        }
        let mut st = style(theme, s.role, bg);
        if s.bold {
            st = st.add_modifier(Modifier::BOLD);
        }
        let (nx, _) = buf.set_stringn(x, y, &s.text, usize::from(max_x - x), st);
        x = nx;
    }
    x
}

fn text_width(spans: &[Span]) -> u16 {
    spans
        .iter()
        .map(|s| unicode_width::UnicodeWidthStr::width(s.text.as_str()))
        .sum::<usize>()
        .min(usize::from(u16::MAX)) as u16
}

fn to_rect(r: flynnos_ui_core::Rect) -> Rect {
    Rect::new(r.x, r.y, r.width, r.height)
}

/// Draws the view-model into `buf` (sized `vm.cols` × `vm.rows`).
pub fn render(vm: &ViewModel, theme: &Theme, buf: &mut Buffer) -> RenderInfo {
    let mut info = RenderInfo::default();
    if buf.area.is_empty() {
        return info;
    }
    match &vm.screen {
        ScreenVm::Boot(boot) => render_boot(boot, theme, buf, &mut info),
        ScreenVm::Main(main) => render_main(main, theme, buf),
    }
    match &vm.overlay {
        // the viewer floats over the whole screen and may carry a real image
        Some(OverlayVm::Lens {
            body: Some(Body::Viewer(v)),
            ..
        }) => {
            if let Some(img) = viewer::render_viewer_image(v, buf.area, theme, buf) {
                info.images.push(img);
            }
        }
        Some(overlay) => render_overlay(overlay, theme, buf),
        None => {}
    }
    for h in &vm.hints {
        render_hint(h, &vm.hint_typed, theme, buf);
    }
    if let Some(t) = &vm.toast {
        let area = buf.area;
        if area.height >= 2 {
            let y = area.bottom() - 2;
            let w = (t.chars().count() as u16 + 2).min(area.width);
            let x = area.right().saturating_sub(w + 1);
            put(
                buf,
                x,
                y,
                area.right(),
                &[Span::new(format!(" {t} "), Role::Warn)],
                theme,
                Role::Pane,
            );
        }
    }
    info
}

fn render_boot(vm: &BootVm, theme: &Theme, buf: &mut Buffer, info: &mut RenderInfo) {
    let area = buf.area;
    fill(buf, area, theme, Role::BootBg);
    // A faint grid of points, like the mockup's background grid.
    for y in (area.top()..area.bottom()).step_by(3) {
        for x in (area.left()..area.right()).step_by(6) {
            if let Some(c) = buf.cell_mut((x, y)) {
                c.set_symbol("·").set_fg(color(theme, Role::Grid));
            }
        }
    }

    let art_w = BOOT_ART[0].chars().count() as u16;
    let big = area.width >= art_w + 4 && area.height >= 20;
    let art_h = if big { BOOT_ART.len() as u16 } else { 1 };
    let checks = vm.checks.len() as u16;
    let block_h = art_h + 2 + 2 + 2 + checks + 2;
    let mut y = area.top() + area.height.saturating_sub(block_h) / 2;
    let cx = |w: u16| area.left() + area.width.saturating_sub(w) / 2;

    // The art.
    let glow_style = style(theme, Role::Accent, Role::BootBg).add_modifier(Modifier::BOLD);
    if big {
        let x = cx(art_w);
        for (i, line) in BOOT_ART.iter().enumerate() {
            buf.set_stringn(x, y + i as u16, line, usize::from(art_w), glow_style);
        }
        info.glow
            .push(Rect::new(x, y, art_w, art_h).intersection(area));
    } else {
        let t = "FLYNN OS";
        let x = cx(t.len() as u16);
        buf.set_stringn(x, y, t, t.len(), glow_style);
        info.glow
            .push(Rect::new(x, y, t.len() as u16, 1).intersection(area));
    }
    y += art_h + 1;

    // The rule under the art: cyan, amber in the middle.
    let rule_w = area.width.saturating_sub(4).min(art_w + 8);
    let rx = cx(rule_w);
    for i in 0..rule_w {
        let mid = i >= rule_w * 2 / 5 && i < rule_w * 3 / 5;
        let role = if mid { Role::Warn } else { Role::Accent };
        if let Some(c) = buf.cell_mut((rx + i, y)) {
            c.set_symbol("─").set_fg(color(theme, role));
        }
    }
    y += 2;

    // Tagline, letter-spaced.
    let tag: String = vm
        .tagline
        .chars()
        .map(|c| {
            if c == ' ' {
                "  ".to_string()
            } else {
                format!("{c} ")
            }
        })
        .collect::<String>()
        .trim_end()
        .to_string();
    let tw = tag.chars().count() as u16;
    let tx = cx(tw);
    put(
        buf,
        tx,
        y,
        area.right(),
        &[Span::bold(tag, Role::Warn)],
        theme,
        Role::BootBg,
    );
    info.glow.push(Rect::new(tx, y, tw, 1).intersection(area));
    y += 2;

    // Check lines: [ ok ] label ........ detail
    let w = area.width.saturating_sub(4).min(art_w);
    let x0 = cx(w);
    for c in &vm.checks {
        let (mark, mark_role, detail_role) = match c.state {
            CheckState::Ok => ("[ ok ]", Role::Accent, Role::TextDim),
            CheckState::Pending => ("[ .. ]", Role::Warn, Role::Warn),
            CheckState::Failed => ("[fail]", Role::Danger, Role::Danger),
            CheckState::Skipped => ("[ -- ]", Role::TextMuted, Role::TextMuted),
        };
        let left = format!("{mark} ");
        let used = left.chars().count() + c.label.chars().count() + c.detail.chars().count() + 2;
        let dots = usize::from(w).saturating_sub(used);
        let line = [
            Span::new(left, mark_role),
            Span::new(c.label.clone(), Role::Text),
            Span::new(format!(" {} ", ".".repeat(dots)), Role::LineStrong),
            Span::new(c.detail.clone(), detail_role),
        ];
        put(buf, x0, y, x0 + w, &line, theme, Role::BootBg);
        y += 1;
    }
    y += 1;

    // Progress bar.
    let filled = u32::from(w) * u32::from(vm.progress.min(100)) / 100;
    for i in 0..w {
        let (sym, role) = if u32::from(i) < filled {
            ("━", Role::Accent)
        } else {
            ("─", Role::Line)
        };
        if let Some(c) = buf.cell_mut((x0 + i, y)) {
            c.set_symbol(sym).set_fg(color(theme, role));
        }
    }

    if area.height >= 2 {
        let fw = vm.footer.chars().count() as u16;
        put(
            buf,
            cx(fw),
            area.bottom() - 1,
            area.right(),
            &[Span::new(vm.footer.clone(), Role::TextMuted)],
            theme,
            Role::BootBg,
        );
    }
}

fn render_main(vm: &MainVm, theme: &Theme, buf: &mut Buffer) {
    let area = buf.area;
    fill(buf, area, theme, Role::Bg);
    render_top(&vm.top, theme, buf);
    for p in &vm.panels {
        render_panel(p, theme, buf);
    }
    render_status(&vm.status, theme, buf);
}

fn render_top(top: &TopBarVm, theme: &Theme, buf: &mut Buffer) {
    let area = buf.area;
    if area.height == 0 {
        return;
    }
    let rw = text_width(&top.right);
    let right_x = area.right().saturating_sub(rw + 1);
    put(
        buf,
        1,
        0,
        right_x.saturating_sub(1),
        &top.left,
        theme,
        Role::Bg,
    );
    if right_x > text_width(&top.left) + 2 {
        put(buf, right_x, 0, area.right(), &top.right, theme, Role::Bg);
    }
}

fn render_panel(p: &PanelVm, theme: &Theme, buf: &mut Buffer) {
    let r = to_rect(p.rect).intersection(buf.area);
    if r.is_empty() {
        return;
    }
    fill(buf, r, theme, Role::Pane);
    // Focus is shown by a heavy border as well as colour (never colour alone).
    let (border, line) = if p.focused {
        (BorderType::Thick, Role::LineFocus)
    } else {
        (BorderType::Plain, Role::Line)
    };
    Block::default()
        .borders(Borders::ALL)
        .border_type(border)
        .border_style(style(theme, line, Role::Pane))
        .render(r, buf);
    if r.width < 4 || r.height < 3 {
        return;
    }
    if p.focused {
        // Viewfinder corners on the focused pane (Field Kit motif): the
        // heavy border's corners become ⌜ ⌝ ⌞ ⌟. PORTAL joins them to the
        // border; a terminal shows the corner glyphs.
        let st = style(theme, Role::LineFocus, Role::Pane);
        let (l, rt, t, b) = (r.x, r.right() - 1, r.y, r.bottom() - 1);
        for (x, y, c) in [(l, t, '⌜'), (rt, t, '⌝'), (l, b, '⌞'), (rt, b, '⌟')] {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_char(c).set_style(st);
            }
        }
    }
    let inner = Rect::new(r.x + 2, r.y + 1, r.width - 4, r.height - 2);
    let title_role = if p.focused { Role::Accent } else { Role::Text };
    let key_w = p.key.chars().count() as u16;
    let key_x = inner.right().saturating_sub(key_w);
    let mut title = vec![Span::bold(p.title.clone(), title_role)];
    // The Grid name only when it fits whole beside the title and key.
    let tag_room = p.title.chars().count() + p.tag.chars().count() + 2 + usize::from(key_w) + 2;
    if !p.tag.is_empty() && tag_room <= usize::from(inner.width) {
        title.push(Span::new(format!("  {}", p.tag), Role::TextMuted));
    }
    let title_end = if key_w + 2 < inner.width {
        put(
            buf,
            key_x,
            inner.y,
            inner.right(),
            &[Span::new(p.key.clone(), Role::TextMuted)],
            theme,
            Role::Pane,
        );
        key_x.saturating_sub(1)
    } else {
        inner.right()
    };
    put(buf, inner.x, inner.y, title_end, &title, theme, Role::Pane);

    if inner.height < 3 {
        return;
    }
    let body = Rect::new(inner.x, inner.y + 2, inner.width, inner.height - 2);
    render_body(&p.body, body, theme, buf);
}

fn render_body(body: &Body, area: Rect, theme: &Theme, buf: &mut Buffer) {
    match body {
        Body::Empty(msg) => {
            let w = msg.chars().count() as u16;
            let x = area.x + area.width.saturating_sub(w) / 2;
            let y = area.y + area.height.saturating_sub(1) / 2;
            put(
                buf,
                x.max(area.x),
                y,
                area.right(),
                &[Span::new(msg.clone(), Role::TextMuted)],
                theme,
                Role::Pane,
            );
        }
        Body::Text(lines) => {
            for (i, line) in lines.iter().take(usize::from(area.height)).enumerate() {
                put(
                    buf,
                    area.x,
                    area.y + i as u16,
                    area.right(),
                    line,
                    theme,
                    Role::Pane,
                );
            }
        }
        Body::Tail { head, lines } => {
            let h = usize::from(area.height);
            for (i, line) in head.iter().take(h).enumerate() {
                put(
                    buf,
                    area.x,
                    area.y + i as u16,
                    area.right(),
                    line,
                    theme,
                    Role::Pane,
                );
            }
            let rows = h.saturating_sub(head.len());
            let from = lines.len().saturating_sub(rows);
            for (i, line) in lines[from..].iter().enumerate() {
                put(
                    buf,
                    area.x,
                    area.y + (head.len() + i) as u16,
                    area.right(),
                    line,
                    theme,
                    Role::Pane,
                );
            }
        }
        Body::Tickets(vm) => render_tickets(vm, area, theme, buf),
        Body::Modal(m) => render_modal(m, area, theme, buf),
        Body::Viewer(vm) => render_viewer(vm, buf.area, theme, buf),
        Body::Doc(d) => doc::render_doc(d, area, theme, buf),
        Body::Roadmap(r) => roadmap::render_roadmap(r, area, theme, buf),
        Body::List { items, selected } => {
            for (i, line) in items.iter().take(usize::from(area.height)).enumerate() {
                let sel = *selected == Some(i);
                let mut row: Line = vec![Span::new(if sel { "▌ " } else { "  " }, Role::Accent)];
                row.extend(line.iter().cloned());
                put(
                    buf,
                    area.x,
                    area.y + i as u16,
                    area.right(),
                    &row,
                    theme,
                    Role::Pane,
                );
            }
        }
    }
}

fn render_status(st: &StatusVm, theme: &Theme, buf: &mut Buffer) {
    let area = buf.area;
    if area.height < 2 {
        return;
    }
    let y = area.bottom() - 1;
    let hint_spans = |keys: &str, label: &str| {
        [
            Span::new(keys.to_string(), Role::Accent),
            Span::new(format!(" {label}   "), Role::TextDim),
        ]
    };
    let hint_w =
        |keys: &str, label: &str| (keys.chars().count() + label.chars().count() + 4) as u16;

    // Right end: the text size, then the pinned hints (always shown; the
    // help key must stay findable at any width).
    let right = format!(" {} ", st.right);
    let mut right_x = area.right().saturating_sub(right.chars().count() as u16);
    let pinned: Vec<_> = st.hints.iter().filter(|h| h.pinned).collect();
    let pinned_w: u16 = pinned.iter().map(|h| hint_w(&h.keys, &h.label)).sum();
    let show_size = right_x >= pinned_w + 10;
    if !show_size {
        right_x = area.right();
    }
    let pinned_x = right_x.saturating_sub(pinned_w);

    let mode = format!(" {} ", st.mode);
    let mut x = put(
        buf,
        0,
        y,
        pinned_x,
        &[Span::bold(mode, Role::Bg)],
        theme,
        Role::Accent,
    );
    let crumb = format!(" {}   ", st.breadcrumb);
    if x + crumb.chars().count() as u16 <= pinned_x {
        x = put(
            buf,
            x,
            y,
            pinned_x,
            &[Span::new(crumb, Role::TextDim)],
            theme,
            Role::Bg,
        );
    } else {
        x = x.saturating_add(1);
    }
    for h in st.hints.iter().filter(|h| !h.pinned) {
        if x + hint_w(&h.keys, &h.label) > pinned_x {
            break;
        }
        x = put(
            buf,
            x,
            y,
            pinned_x,
            &hint_spans(&h.keys, &h.label),
            theme,
            Role::Bg,
        );
    }
    let mut px = pinned_x;
    for h in &pinned {
        px = put(
            buf,
            px,
            y,
            right_x,
            &hint_spans(&h.keys, &h.label),
            theme,
            Role::Bg,
        );
    }
    if show_size {
        put(
            buf,
            right_x,
            y,
            area.right(),
            &[Span::new(right, Role::TextMuted)],
            theme,
            Role::Bg,
        );
    }
}

/// A bordered pop-up box; returns the inner area.
fn popup(area: Rect, title: &str, theme: &Theme, buf: &mut Buffer) -> Rect {
    let area = area.intersection(buf.area);
    fill(buf, area, theme, Role::Pane);
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Thick)
        .border_style(style(theme, Role::LineFocus, Role::Pane))
        .render(area, buf);
    if area.width > 4 {
        put(
            buf,
            area.x + 2,
            area.y,
            area.right() - 2,
            &[Span::bold(format!(" {title} "), Role::Accent)],
            theme,
            Role::Pane,
        );
    }
    Rect::new(
        area.x + 2.min(area.width),
        area.y + 1.min(area.height),
        area.width.saturating_sub(4),
        area.height.saturating_sub(2),
    )
}

fn centered(outer: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(outer.width);
    let h = h.min(outer.height);
    Rect::new(
        outer.x + (outer.width - w) / 2,
        outer.y + (outer.height - h) / 2,
        w,
        h,
    )
}

/// A row with text on the left and a key on the right.
fn key_row(buf: &mut Buffer, inner: Rect, y: u16, left: &[Span], key: &str, theme: &Theme) {
    let kw = key.chars().count() as u16;
    let kx = inner.right().saturating_sub(kw);
    put(
        buf,
        inner.x,
        y,
        kx.saturating_sub(1),
        left,
        theme,
        Role::Pane,
    );
    put(
        buf,
        kx,
        y,
        inner.right(),
        &[Span::new(key.to_string(), Role::Accent)],
        theme,
        Role::Pane,
    );
}

/// A pane narrower than this cannot hold a dialog: the dialog takes the screen.
pub const NARROW_DIALOG_PANE: u16 = 32;

fn render_overlay(o: &OverlayVm, theme: &Theme, buf: &mut Buffer) {
    let area = buf.area;
    match o {
        OverlayVm::Palette {
            query,
            entries,
            selected,
        } => {
            let shown = entries.len().clamp(1, 12) as u16;
            let r = centered(area, 72, shown + 4);
            let r = Rect::new(r.x, area.y + area.height / 6, r.width, r.height).intersection(area);
            let inner = popup(r, "COMMAND", theme, buf);
            if inner.height == 0 {
                return;
            }
            put(
                buf,
                inner.x,
                inner.y,
                inner.right(),
                &[
                    Span::new("› ", Role::Accent),
                    Span::new(query.clone(), Role::Text),
                    Span::new("▏", Role::Accent),
                ],
                theme,
                Role::Pane,
            );
            // Scroll so the selected row is visible.
            let rows = usize::from(inner.height.saturating_sub(2));
            let start = selected.saturating_sub(rows.saturating_sub(1));
            if entries.is_empty() && inner.height > 2 {
                put(
                    buf,
                    inner.x,
                    inner.y + 2,
                    inner.right(),
                    &[Span::new("no match", Role::TextMuted)],
                    theme,
                    Role::Pane,
                );
            }
            for (i, e) in entries.iter().enumerate().skip(start).take(rows) {
                let y = inner.y + 2 + (i - start) as u16;
                let sel = i == *selected;
                let left = [
                    Span::new(if sel { "▌ " } else { "  " }, Role::Accent),
                    Span::new(e.title.clone(), if sel { Role::Accent } else { Role::Text }),
                ];
                key_row(buf, inner, y, &left, &e.keys, theme);
            }
        }
        OverlayVm::WhichKey { prefix, entries } => {
            let h = (entries.len() as u16 + 2).min(area.height.saturating_sub(2));
            let w = 44.min(area.width);
            let r = Rect::new(
                area.right().saturating_sub(w + 1),
                area.bottom().saturating_sub(h + 2),
                w,
                h,
            );
            let inner = popup(r, prefix, theme, buf);
            for (i, e) in entries.iter().take(usize::from(inner.height)).enumerate() {
                let role = if e.action.is_some() {
                    Role::Text
                } else {
                    Role::Warn
                };
                let left = [
                    Span::bold(format!("{:<6}", e.key.to_string()), Role::Accent),
                    Span::new(e.label.clone(), role),
                ];
                put(
                    buf,
                    inner.x,
                    inner.y + i as u16,
                    inner.right(),
                    &left,
                    theme,
                    Role::Pane,
                );
            }
        }
        OverlayVm::Help { entries } => {
            let h = (entries.len() as u16 + 2).min(area.height.saturating_sub(2));
            let r = centered(area, 60, h);
            let inner = popup(r, "KEYS · esc to close", theme, buf);
            for (i, e) in entries.iter().take(usize::from(inner.height)).enumerate() {
                let role = if e.action.is_some() {
                    Role::Text
                } else {
                    Role::Warn
                };
                let left = [
                    Span::bold(format!("{:<8}", e.key.to_string()), Role::Accent),
                    Span::new(e.label.clone(), role),
                ];
                put(
                    buf,
                    inner.x,
                    inner.y + i as u16,
                    inner.right(),
                    &left,
                    theme,
                    Role::Pane,
                );
            }
        }
        // the viewer floats over the whole screen, like ⌘T
        OverlayVm::Lens {
            body: Some(Body::Viewer(vm)),
            ..
        } => render_viewer(vm, area, theme, buf),
        OverlayVm::Lens {
            body: Some(body),
            anchor,
            ..
        } => {
            let a = to_rect(*anchor).intersection(area);
            // A pane too narrow for a dialog gives way to the whole screen.
            let a = if a.width < NARROW_DIALOG_PANE || a.height < 8 {
                area
            } else {
                a
            };
            render_body(body, if a.is_empty() { area } else { a }, theme, buf)
        }
        OverlayVm::Lens {
            name,
            body: None,
            anchor,
        } => {
            let a = to_rect(*anchor).intersection(area);
            let r = centered(if a.is_empty() { area } else { a }, 48, 5);
            let inner = popup(r, &name.to_uppercase(), theme, buf);
            if inner.height > 0 {
                put(
                    buf,
                    inner.x,
                    inner.y + inner.height / 2,
                    inner.right(),
                    &[Span::new("open · esc to close", Role::TextDim)],
                    theme,
                    Role::Pane,
                );
            }
        }
        OverlayVm::Terminal { message, screen } => {
            let r = to_rect(flynnos_ui_core::terminal_rect(area.width, area.height));
            let title = match screen {
                Some(t) => format!("TERMINAL · {}", t.title),
                None => "TERMINAL · ARCADE".to_string(),
            };
            let inner = popup(r, &title, theme, buf);
            let Some(t) = screen else {
                if inner.height > 0 {
                    put(
                        buf,
                        inner.x,
                        inner.y,
                        inner.right(),
                        &[
                            Span::new("$ ", Role::Accent),
                            Span::new(message.clone(), Role::TextDim),
                        ],
                        theme,
                        Role::Pane,
                    );
                }
                return;
            };
            // The border's right-hand note and the hint to close.
            let note = format!(" {} · ⌘T hide ", t.status);
            let w = note.chars().count() as u16;
            if r.width > w + 4 {
                put(
                    buf,
                    r.right() - w - 2,
                    r.y,
                    r.right() - 1,
                    &[Span::new(note, Role::TextDim)],
                    theme,
                    Role::Pane,
                );
            }
            for (i, line) in t.lines.iter().take(usize::from(inner.height)).enumerate() {
                put(
                    buf,
                    inner.x,
                    inner.y + i as u16,
                    inner.right(),
                    line,
                    theme,
                    Role::Pane,
                );
            }
            if let (true, Some((cx, cy))) = (t.live, t.cursor)
                && cx < inner.width
                && cy < inner.height
            {
                let (x, y) = (inner.x + cx, inner.y + cy);
                let cell = &mut buf[(x, y)];
                if cell.symbol().is_empty() {
                    cell.set_symbol(" ");
                }
                cell.set_style(style(theme, Role::Bg, Role::Accent));
            }
        }
    }
}

fn render_hint(h: &Hint, typed: &str, theme: &Theme, buf: &mut Buffer) {
    if !h.label.starts_with(typed) {
        return;
    }
    let rest = &h.label[typed.len()..];
    let st = style(theme, Role::Bg, Role::Warn).add_modifier(Modifier::BOLD);
    let mut x = h.x;
    let label = format!("{typed}{rest}");
    for (i, ch) in label.chars().enumerate() {
        let st = if i < typed.chars().count() {
            st.fg(color(theme, Role::TextMuted))
        } else {
            st
        };
        if let Some(c) = buf.cell_mut((x, h.y)) {
            c.set_char(ch).set_style(st);
        }
        x = x.saturating_add(1);
    }
}

/// The buffer's text, one string per row (for snapshots and debugging).
pub fn buffer_text(buf: &Buffer) -> Vec<String> {
    let area = buf.area;
    (area.top()..area.bottom())
        .map(|y| {
            let mut s = String::new();
            for x in area.left()..area.right() {
                if let Some(c) = buf.cell((x, y)) {
                    s.push_str(c.symbol());
                }
            }
            s.trim_end().to_string()
        })
        .collect()
}

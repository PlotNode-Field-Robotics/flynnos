//! Draws the shared viewer/editor's floating window (F-024): centred over the
//! screen like ⌘T's terminal, whatever opened it. The lens has laid out the
//! text and cut the picture for [`flynnos_ui_core::terminal_grid`]; this only
//! draws. Pictures are half-block cells (`▀`: the glyph is the top pixel,
//! the cell's background the bottom one), in true colour.

use flynnos_ui_core::view::ViewerVm;
use flynnos_ui_core::{Role, Span, Theme};
use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::{Color, Style};

use super::{popup, put, style};

/// Draws the viewer over `screen` (the whole buffer area).
pub fn render_viewer(vm: &ViewerVm, screen: Rect, theme: &Theme, buf: &mut Buffer) {
    let _ = render_viewer_image(vm, screen, theme, buf);
}

/// As [`render_viewer`], and returns where the real image goes, for a shell
/// that draws images over the half-block cells.
pub fn render_viewer_image(
    vm: &ViewerVm,
    screen: Rect,
    theme: &Theme,
    buf: &mut Buffer,
) -> Option<crate::ImageDraw> {
    let screen = screen.intersection(buf.area);
    if screen.width < 20 || screen.height < 6 {
        return None;
    }
    let r = flynnos_ui_core::terminal_rect(screen.width, screen.height);
    let r = Rect::new(screen.x + r.x, screen.y + r.y, r.width, r.height).intersection(screen);
    let a = popup(r, &vm.title, theme, buf);
    if a.width < 8 || a.height < 3 {
        return None;
    }
    // top row: what it is (or the search line), and where you are
    put(buf, a.x, a.y, a.right(), &vm.top, theme, Role::Pane);
    let rw = vm.right.chars().count() as u16;
    if rw > 0 && rw + 2 < a.width {
        put(
            buf,
            a.right() - rw,
            a.y,
            a.right(),
            &[Span::new(vm.right.clone(), Role::TextMuted)],
            theme,
            Role::Pane,
        );
    }
    // bottom row: the last result, else the keys
    let foot = a.bottom() - 1;
    let bottom = match &vm.status {
        Some(s) => vec![s.clone()],
        None => vec![Span::new(vm.footer.clone(), Role::TextMuted)],
    };
    put(buf, a.x, foot, a.right(), &bottom, theme, Role::Pane);

    let body = Rect::new(a.x, a.y + 1, a.width, foot.saturating_sub(a.y + 1));
    if body.height == 0 {
        return None;
    }
    if let Some(p) = &vm.picture {
        // centred when narrower than the window
        let x0 = body.x + body.width.saturating_sub(p.cols) / 2;
        for row in 0..p.rows.min(body.height) {
            for col in 0..p.cols.min(body.width) {
                let Some(&(top, bot)) = p
                    .cells
                    .get(usize::from(row) * usize::from(p.cols) + usize::from(col))
                else {
                    continue;
                };
                if let Some(cell) = buf.cell_mut((x0 + col, body.y + row)) {
                    cell.reset();
                    cell.set_symbol("▀");
                    cell.set_style(
                        Style::default()
                            .fg(Color::Rgb(top[0], top[1], top[2]))
                            .bg(Color::Rgb(bot[0], bot[1], bot[2])),
                    );
                }
            }
        }
        return p.image.as_ref().map(|im| crate::ImageDraw {
            image: im.clone(),
            x: x0,
            y: body.y,
            cols: p.cols.min(body.width),
            rows: p.rows.min(body.height),
        });
    }
    let left_w = match &vm.side {
        Some(_) => body.width / 2,
        None => body.width,
    };
    for (i, l) in vm.lines.iter().take(usize::from(body.height)).enumerate() {
        put(
            buf,
            body.x,
            body.y + i as u16,
            body.x + left_w,
            l,
            theme,
            Role::Pane,
        );
    }
    if let Some(side) = &vm.side {
        let sx = body.x + left_w;
        for y in body.y..body.bottom() {
            put(
                buf,
                sx,
                y,
                sx + 1,
                &[Span::new("│", Role::Line)],
                theme,
                Role::Pane,
            );
        }
        for (i, l) in side.iter().take(usize::from(body.height)).enumerate() {
            put(
                buf,
                sx + 2,
                body.y + i as u16,
                body.right(),
                l,
                theme,
                Role::Pane,
            );
        }
    }
    if let Some((cx, cy)) = vm.cursor
        && cx < left_w
        && cy < body.height
        && let Some(cell) = buf.cell_mut((body.x + cx, body.y + cy))
    {
        if cell.symbol().is_empty() || cell.symbol() == "\0" {
            cell.set_symbol(" ");
        }
        cell.set_style(style(theme, Role::Bg, Role::Accent));
    }
    None
}

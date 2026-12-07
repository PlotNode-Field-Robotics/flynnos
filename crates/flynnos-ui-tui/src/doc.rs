//! Draws a document reader (the GEM viewer): tabs and a search line on top,
//! the page list on the left, the page on the right, the keys at the bottom.
//! The lens has already laid the page out for this size
//! ([`flynnos_ui_core::doc_viewport`]); this only draws.

use flynnos_ui_core::view::DocVm;
use flynnos_ui_core::{Role, Span, Theme};
use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use unicode_width::UnicodeWidthStr;

use super::{popup, put};

/// Rows the pop-up spends above and below the two panes.
const TOP_ROWS: u16 = 2;

fn clip(s: &str, w: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = UnicodeWidthStr::width(c.to_string().as_str());
        if used + cw > w {
            break;
        }
        out.push(c);
        used += cw;
    }
    out
}

/// Draws the reader over `area` (the whole body).
pub fn render_doc(vm: &DocVm, area: Rect, theme: &Theme, buf: &mut Buffer) {
    let area = area.intersection(buf.area);
    if area.width < 12 || area.height < 6 {
        return;
    }
    let a = popup(area, &vm.title, theme, buf);
    if a.width < 8 || a.height < 4 {
        return;
    }

    // Tabs, and the counts on the right.
    let mut tabs: Vec<Span> = Vec::new();
    for (i, (name, on)) in vm.tabs.iter().enumerate() {
        if i > 0 {
            tabs.push(Span::new("   ", Role::Text));
        }
        tabs.push(if *on {
            Span::bold(format!("[{name}]"), Role::Accent)
        } else {
            Span::new(format!(" {name} "), Role::TextDim)
        });
    }
    let rw = vm.right.chars().count() as u16;
    put(buf, a.x, a.y, a.right(), &tabs, theme, Role::Pane);
    if rw + 2 < a.width {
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

    // The search line.
    let search = match &vm.search {
        Some((q, true)) => vec![
            Span::new("search › ", Role::Accent),
            Span::new(q.clone(), Role::Text),
            Span::new("▏", Role::Accent),
        ],
        Some((q, false)) => vec![
            Span::new("search › ", Role::TextDim),
            Span::new(q.clone(), Role::Text),
            Span::new("   c clears", Role::TextMuted),
        ],
        None => vec![Span::new("/ searches every page, offline", Role::TextMuted)],
    };
    put(buf, a.x, a.y + 1, a.right(), &search, theme, Role::Pane);

    let foot_y = a.bottom() - 1;
    put(
        buf,
        a.x,
        foot_y,
        a.right(),
        &[Span::new(
            clip(&vm.footer, usize::from(a.width)),
            Role::TextMuted,
        )],
        theme,
        Role::Pane,
    );

    let body_y = a.y + TOP_ROWS;
    let body_h = foot_y.saturating_sub(body_y);
    if body_h == 0 {
        return;
    }

    // Nothing to read: say why, in the middle.
    if vm.list.is_empty() {
        let mid = body_y + body_h / 2;
        let w = vm.empty.chars().count() as u16;
        put(
            buf,
            a.x + a.width.saturating_sub(w) / 2,
            mid.saturating_sub(1),
            a.right(),
            &[Span::new(vm.empty.clone(), Role::TextDim)],
            theme,
            Role::Pane,
        );
        if let Some(s) = &vm.status {
            let sw = s.text.chars().count() as u16;
            put(
                buf,
                a.x + a.width.saturating_sub(sw) / 2,
                mid + 1,
                a.right(),
                std::slice::from_ref(s),
                theme,
                Role::Pane,
            );
        }
        return;
    }

    // The list: a mark for the current row, a star for favourites, the kind
    // at the right end.
    let lw = vm.list_w.min(a.width.saturating_sub(4));
    let focus_role = if vm.list_focused {
        Role::Accent
    } else {
        Role::TextDim
    };
    for (i, row) in vm.list.iter().take(usize::from(body_h)).enumerate() {
        let y = body_y + i as u16;
        let sel = vm.selected == Some(i);
        let name_role = if row.dim { Role::TextMuted } else { Role::Text };
        let mut spans = vec![
            Span::new(if sel { "▌ " } else { "  " }, focus_role),
            Span::new(if row.star { "★ " } else { "  " }, Role::Warn),
        ];
        let used = 4 + row.label.chars().count() + row.tag.chars().count();
        spans.push(if sel {
            Span::bold(row.label.clone(), name_role)
        } else {
            Span::new(row.label.clone(), name_role)
        });
        // one blank cell before the separator
        let gap = usize::from(lw).saturating_sub(used + 1).max(1);
        spans.push(Span::new(" ".repeat(gap), Role::Text));
        spans.push(Span::new(row.tag.clone(), Role::TextMuted));
        put(buf, a.x, y, a.x + lw, &spans, theme, Role::Pane);
    }
    for y in body_y..body_y + body_h {
        put(
            buf,
            a.x + lw,
            y,
            a.x + lw + 1,
            &[Span::new("│", Role::Line)],
            theme,
            Role::Pane,
        );
    }

    // The page.
    let px = a.x + lw + 1;
    for (i, l) in vm.head.iter().enumerate() {
        put(buf, px, body_y + i as u16, a.right(), l, theme, Role::Pane);
    }
    let sw = vm.scroll.chars().count() as u16;
    if sw > 0 && sw + 2 < a.right().saturating_sub(px) {
        put(
            buf,
            a.right() - sw,
            body_y,
            a.right(),
            &[Span::new(vm.scroll.clone(), Role::TextMuted)],
            theme,
            Role::Pane,
        );
    }
    let text_y = body_y + vm.head.len() as u16;
    for (i, l) in vm.lines.iter().enumerate() {
        let y = text_y + i as u16;
        if y >= body_y + body_h {
            break;
        }
        put(buf, px, y, a.right(), l, theme, Role::Pane);
    }
}

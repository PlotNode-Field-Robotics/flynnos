//! Draws the tickets view (list + full ticket) and its dialogs.

use flynnos_ui_core::tickets::vm::{DetailVm, ModalVm, TicketsVm};
use flynnos_ui_core::{Role, Span, Theme};
use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::{centered, fill, popup, put, text_width};

/// Below this width the list and the ticket are shown one at a time.
const SPLIT_MIN: u16 = 84;
/// Below this width the field table goes under the ticket text.
const COLUMNS_MIN: u16 = 66;
const FIELDS_W: u16 = 30;

fn dim(s: impl Into<String>) -> Span {
    Span::new(s, Role::TextDim)
}

/// Columns a string takes on screen (wide characters take two).
fn width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// `s` cut to at most `w` columns, with `…` when it was cut.
fn clip(s: &str, w: usize) -> String {
    if width(s) <= w {
        return s.to_string();
    }
    let mut t = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = UnicodeWidthChar::width(c).unwrap_or(0);
        if used + cw + 1 > w {
            break;
        }
        t.push(c);
        used += cw;
    }
    if w > 0 {
        t.push('…');
    }
    t
}

/// `s` clipped to `w` columns and padded with spaces to exactly `w`.
fn pad(s: &str, w: usize) -> String {
    let mut t = clip(s, w);
    let used = width(&t);
    t.push_str(&" ".repeat(w.saturating_sub(used)));
    t
}

/// Draws the tickets view into `area` (a panel's body).
pub fn render_tickets(vm: &TicketsVm, area: Rect, theme: &Theme, buf: &mut Buffer) {
    if area.width < 20 || area.height < 4 {
        return;
    }
    if area.width >= SPLIT_MIN {
        let lw = (area.width * 2 / 5).clamp(40, 64).min(area.width - 30);
        let list = Rect::new(area.x, area.y, lw - 1, area.height);
        let detail = Rect::new(area.x + lw + 1, area.y, area.width - lw - 1, area.height);
        render_list(vm, list, theme, buf);
        for y in area.y..area.bottom() {
            put(
                buf,
                area.x + lw,
                y,
                area.right(),
                &[Span::new("│", Role::Line)],
                theme,
                Role::Pane,
            );
        }
        match &vm.detail {
            Some(d) => render_detail(d, detail, theme, buf),
            None => {
                put(
                    buf,
                    detail.x + 1,
                    detail.y + 1,
                    detail.right(),
                    &[dim("no ticket selected")],
                    theme,
                    Role::Pane,
                );
            }
        }
    } else if vm.detail_open
        && let Some(d) = &vm.detail
    {
        render_detail(d, area, theme, buf);
    } else {
        render_list(vm, area, theme, buf);
    }
}

fn render_list(vm: &TicketsVm, a: Rect, theme: &Theme, buf: &mut Buffer) {
    let w = a.width;
    let count = vm.count.to_string();
    let filter_w = usize::from(w).saturating_sub(count.len() + 4);
    put(
        buf,
        a.x,
        a.y,
        a.right(),
        &[
            Span::new("/ ", Role::Accent),
            Span::new(clip(&vm.filter, filter_w), Role::TextSoft),
        ],
        theme,
        Role::Pane,
    );
    put(
        buf,
        a.right() - count.len() as u16,
        a.y,
        a.right(),
        &[dim(count)],
        theme,
        Role::Pane,
    );
    // Chips, as many as fit on one row.
    let mut x = a.x;
    for chip in &vm.chips {
        let label = format!("[{}] ", chip.label);
        let lw = width(&label) as u16;
        if x + lw > a.right() {
            break;
        }
        let role = if chip.active {
            Role::Accent
        } else {
            Role::TextDim
        };
        x = put(
            buf,
            x,
            a.y + 1,
            a.right(),
            &[Span::new(label, role)],
            theme,
            Role::Pane,
        );
    }
    // Columns: marker(2) id(8) subject(flex) status(11) due(7).
    let (id_w, st_w, due_w) = (7u16, 11u16, 7u16);
    let subj_w = w.saturating_sub(2 + id_w + 1 + st_w + due_w + 1).max(8);
    let head_y = a.y + 3;
    put(
        buf,
        a.x,
        head_y,
        a.right(),
        &[Span::new(
            format!(
                "  {:<id$} {:<sj$} {:<st$}{}",
                "ID",
                "SUBJECT",
                "STATUS",
                "DUE",
                id = usize::from(id_w),
                sj = usize::from(subj_w),
                st = usize::from(st_w)
            ),
            Role::TextMuted,
        )],
        theme,
        Role::Pane,
    );
    let foot = 3; // status line + two legend lines
    let rows_top = head_y + 1;
    let more_h = u16::from(vm.more.is_some());
    let rows_h = a.bottom().saturating_sub(rows_top + foot + more_h);
    if vm.rows.is_empty() {
        put(
            buf,
            a.x + 2,
            rows_top + 1,
            a.right(),
            &[dim(vm.empty.clone())],
            theme,
            Role::Pane,
        );
    }
    let sel = vm.selected.unwrap_or(0);
    let offset = if usize::from(rows_h) == 0 {
        0
    } else {
        sel.saturating_sub(usize::from(rows_h) - 1)
    };
    for (i, row) in vm
        .rows
        .iter()
        .enumerate()
        .skip(offset)
        .take(usize::from(rows_h))
    {
        let y = rows_top + (i - offset) as u16;
        let text_role = if row.dim { Role::TextMuted } else { Role::Text };
        let mut spans = vec![
            Span::new(if row.current { "▌" } else { " " }, Role::Accent),
            row.marker.clone(),
            Span::new(
                format!(" {} ", pad(&row.id, usize::from(id_w))),
                if row.current {
                    Role::Accent
                } else {
                    Role::TextDim
                },
            ),
            Span {
                text: format!("{} ", pad(&row.subject, usize::from(subj_w))),
                role: text_role,
                bold: row.current,
            },
            Span::new(
                pad(&row.status, usize::from(st_w)),
                if row.dim { Role::TextMuted } else { Role::Warn },
            ),
            row.due.clone(),
        ];
        if !row.current {
            spans[0] = Span::new(" ", Role::Pane);
        }
        put(buf, a.x, y, a.right(), &spans, theme, Role::Pane);
    }
    if let Some(more) = &vm.more {
        put(
            buf,
            a.x + 2,
            rows_top + rows_h,
            a.right(),
            &[Span::new(clip(more, usize::from(a.width) - 3), Role::Warn)],
            theme,
            Role::Pane,
        );
    }
    let status_y = a.bottom() - 3;
    if let Some(st) = &vm.status {
        put(
            buf,
            a.x,
            status_y,
            a.right(),
            &[Span::new(clip(&st.text, usize::from(w)), st.role)],
            theme,
            Role::Pane,
        );
    }
    for (i, l) in wrap(&vm.legend, usize::from(w))
        .into_iter()
        .take(2)
        .enumerate()
    {
        put(
            buf,
            a.x,
            a.bottom() - 2 + i as u16,
            a.right(),
            &[Span::new(l, Role::TextMuted)],
            theme,
            Role::Pane,
        );
    }
}

/// Breaks text at spaces into lines of at most `w` characters.
fn wrap(s: &str, w: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in s.split(' ') {
        if !cur.is_empty() && width(&cur) + 1 + width(word) > w {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn render_detail(d: &DetailVm, a: Rect, theme: &Theme, buf: &mut Buffer) {
    let mut head = vec![
        Span::bold(d.id.clone(), Role::Accent),
        dim(format!("  {}", d.meta)),
    ];
    if let Some(c) = &d.claim {
        head.push(Span::new(format!("  ◐ {c}"), Role::Warn));
    }
    put(buf, a.x + 1, a.y, a.right(), &head, theme, Role::Pane);
    put(
        buf,
        a.x + 1,
        a.y + 1,
        a.right(),
        &[Span::bold(
            clip(&d.subject, usize::from(a.width) - 2),
            Role::Text,
        )],
        theme,
        Role::Pane,
    );
    put(
        buf,
        a.x + 1,
        a.y + 2,
        a.right(),
        &[Span::new(
            clip(&d.actions, usize::from(a.width) - 2),
            Role::TextMuted,
        )],
        theme,
        Role::Pane,
    );
    let top = a.y + 4;
    let h = a.bottom().saturating_sub(top);
    if h == 0 {
        return;
    }
    let two = a.width >= COLUMNS_MIN + FIELDS_W;
    let (text_w, fields_x) = if two {
        (a.width - FIELDS_W - 2, Some(a.right() - FIELDS_W))
    } else {
        (a.width - 1, None)
    };
    // Text column: body, then sections.
    let mut y = top;
    let limit = a.bottom();
    let mut line = |spans: Vec<Span>, y: &mut u16| {
        if *y < limit {
            put(
                buf,
                a.x + 1,
                *y,
                a.x + 1 + text_w,
                &spans,
                theme,
                Role::Pane,
            );
        }
        *y += 1;
    };
    for l in &d.body {
        line(
            vec![Span::new(clip(l, usize::from(text_w)), Role::Text)],
            &mut y,
        );
    }
    if !d.body.is_empty() {
        y += 1;
    }
    for s in &d.sections {
        line(vec![Span::new(s.title.clone(), Role::TextMuted)], &mut y);
        for l in &s.lines {
            line(l.clone(), &mut y);
        }
        y += 1;
    }
    // Field table.
    match fields_x {
        Some(fx) => {
            for (i, f) in d.fields.iter().enumerate() {
                let fy = top + i as u16;
                if fy >= limit {
                    break;
                }
                let mut spans = vec![Span::new(format!("{:<11}", f.label), Role::TextDim)];
                spans.extend(f.value.iter().cloned());
                put(buf, fx, fy, a.right(), &spans, theme, Role::Pane);
                put(
                    buf,
                    fx - 1,
                    fy,
                    fx,
                    &[Span::new("│", Role::Line)],
                    theme,
                    Role::Pane,
                );
            }
        }
        None => {
            for (fy, f) in (y..).zip(d.fields.iter()) {
                if fy >= limit {
                    break;
                }
                let mut spans = vec![Span::new(format!("{:<11}", f.label), Role::TextDim)];
                spans.extend(f.value.iter().cloned());
                put(buf, a.x + 1, fy, a.right(), &spans, theme, Role::Pane);
            }
        }
    }
}

/// Draws a dialog centred in `area`.
pub fn render_modal(m: &ModalVm, area: Rect, theme: &Theme, buf: &mut Buffer) {
    let w = area.width.saturating_sub(4).clamp(20, 76);
    let fixed =
        m.prompt.len() + usize::from(m.input.is_some()) * 2 + usize::from(m.note.is_some()) + 2;
    let room = usize::from(area.height).saturating_sub(fixed + 2).max(1);
    let shown = m.lines.len().min(room);
    let h = (fixed + shown + 2) as u16;
    let r = centered(area, w, h);
    fill(buf, r, theme, Role::Pane);
    let inner = popup(r, &m.title, theme, buf);
    let mut y = inner.y;
    for l in &m.prompt {
        put(buf, inner.x, y, inner.right(), l, theme, Role::Pane);
        y += 1;
    }
    if let Some((label, text)) = &m.input {
        let spans = [
            Span::new(format!("{label} › "), Role::Accent),
            Span::new(text.clone(), Role::Text),
            Span::new("▏", Role::Accent),
        ];
        put(buf, inner.x, y, inner.right(), &spans, theme, Role::Pane);
        y += 2;
    }
    let sel = m.selected.unwrap_or(0);
    let offset = if shown == 0 {
        0
    } else {
        sel.saturating_sub(shown - 1)
    };
    for (i, l) in m.lines.iter().enumerate().skip(offset).take(shown) {
        let is_sel = m.selected == Some(i);
        let mut spans = vec![Span::new(if is_sel { "▌ " } else { "  " }, Role::Accent)];
        spans.extend(l.iter().cloned());
        if is_sel {
            for s in spans.iter_mut().skip(1) {
                s.bold = true;
            }
        }
        put(buf, inner.x, y, inner.right(), &spans, theme, Role::Pane);
        y += 1;
    }
    if let Some(n) = &m.note {
        put(
            buf,
            inner.x,
            y,
            inner.right(),
            std::slice::from_ref(n),
            theme,
            Role::Pane,
        );
        y += 1;
    }
    let foot_y = inner.bottom().saturating_sub(1).max(y);
    put(
        buf,
        inner.x,
        foot_y,
        inner.right(),
        &[Span::new(
            clip(&m.footer, usize::from(inner.width)),
            Role::TextMuted,
        )],
        theme,
        Role::Pane,
    );
    let _ = text_width;
}

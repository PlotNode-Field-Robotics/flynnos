//! Draws the tickets view (list + full ticket) and its dialogs.

use flynnos_ui_core::tickets::vm::{DetailVm, LanesVm, ModalVm, SinceVm, TicketsVm};
use flynnos_ui_core::{Role, Span, Theme};
use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::Style;
use ratatui_core::widgets::Widget;
use ratatui_widgets::block::Block;
use ratatui_widgets::borders::{BorderType, Borders};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::{centered, color, fill, popup, put, text_width};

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
    // The two views as tabs, on the quiet row above the body.
    if area.y > 0 {
        let mut spans = Vec::new();
        for (name, on) in &vm.tabs {
            spans.push(Span::new(
                format!(" {name} "),
                if *on { Role::Accent } else { Role::TextDim },
            ));
        }
        spans.push(dim(" v switch"));
        let w = text_width(&spans);
        put(
            buf,
            area.right().saturating_sub(w),
            area.y - 1,
            area.right(),
            &spans,
            theme,
            Role::Pane,
        );
    }
    if let Some(lanes) = &vm.lanes {
        if vm.detail_open
            && let Some(d) = &vm.detail
        {
            render_detail(d, area, theme, buf);
        } else {
            render_lanes(vm, lanes, area, theme, buf);
        }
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

fn render_lanes(vm: &TicketsVm, lanes: &LanesVm, a: Rect, theme: &Theme, buf: &mut Buffer) {
    put(
        buf,
        a.x,
        a.y,
        a.right(),
        &[
            Span::new("/ ", Role::Accent),
            Span::new(clip(&vm.filter, usize::from(a.width) / 2), Role::TextSoft),
            dim(format!(
                "   lanes come from status groups · {}",
                lanes.scope
            )),
        ],
        theme,
        Role::Pane,
    );
    let top = a.y + 2;
    let h = a.bottom().saturating_sub(top + 2);
    let total = lanes.lanes.len();
    if total == 0 {
        return;
    }
    let gap = 1u16;
    // Narrow pane: show only as many lanes as fit at a readable width (14
    // cells, never fewer than one), the window following the focused lane.
    let min_w = 14u16;
    let fit = usize::from((a.width.saturating_add(gap) / (min_w + gap)).max(1));
    let shown = fit.min(total);
    let focus = lanes.lanes.iter().position(|l| l.focused).unwrap_or(0);
    let first = focus.saturating_sub(shown / 2).min(total - shown);
    let n = shown as u16;
    let w = (a.width.saturating_sub(gap * (n - 1)) / n).max(8);
    for (i, lane) in lanes.lanes.iter().enumerate().skip(first).take(shown) {
        let x = a.x + (i - first) as u16 * (w + gap);
        if x + w > a.right() {
            break;
        }
        let r = Rect::new(x, top, w, h);
        let (border, role) = if lane.alert {
            (BorderType::Thick, Role::Warn)
        } else if lane.focused {
            (BorderType::Thick, Role::LineFocus)
        } else {
            (BorderType::Plain, Role::Line)
        };
        Block::default()
            .borders(Borders::ALL)
            .border_type(border)
            .border_style(
                Style::default()
                    .fg(color(theme, role))
                    .bg(color(theme, Role::Pane)),
            )
            .render(r, buf);
        let inner = Rect::new(
            r.x + 1,
            r.y + 1,
            r.width.saturating_sub(2),
            r.height.saturating_sub(2),
        );
        if inner.width < 6 || inner.height < 3 {
            continue;
        }
        let title_role = if lane.alert {
            Role::Warn
        } else if lane.focused {
            Role::Accent
        } else {
            Role::Text
        };
        let count = lane.count.to_string();
        put(
            buf,
            inner.x,
            inner.y,
            inner.right(),
            &[
                lane.glyph.clone(),
                Span::bold(
                    format!(
                        " {}",
                        clip(
                            &lane.title,
                            usize::from(inner.width).saturating_sub(count.len() + 3)
                        )
                    ),
                    title_role,
                ),
            ],
            theme,
            Role::Pane,
        );
        put(
            buf,
            inner
                .right()
                .saturating_sub(count.len() as u16)
                .max(inner.x),
            inner.y,
            inner.right(),
            &[dim(count)],
            theme,
            Role::Pane,
        );
        // Cards: id and note, subject (up to two lines), foot, a gap.
        let mut y = inner.y + 2;
        let card_h = 5u16;
        // Keep the current card in view.
        let cur = lane.cards.iter().position(|c| c.current).unwrap_or(0);
        let fit = usize::from(inner.height.saturating_sub(2) / card_h).max(1);
        let first = cur.saturating_sub(fit - 1);
        for c in lane.cards.iter().skip(first) {
            if y + card_h > inner.bottom() + 1 {
                break;
            }
            let (idr, txt) = if c.dim {
                (Role::TextMuted, Role::TextMuted)
            } else {
                (Role::TextDim, Role::Text)
            };
            let mark = if c.current {
                "▌"
            } else if c.marked {
                "●"
            } else {
                " "
            };
            let note_w = c.note.text.chars().count() as u16;
            put(
                buf,
                inner.x,
                y,
                inner.right(),
                &[
                    Span::new(mark, Role::Accent),
                    Span::new(c.id.clone(), if c.current { Role::Accent } else { idr }),
                    if c.unseen > 0 {
                        Span::new(format!(" ● {}", c.unseen), Role::Warn)
                    } else {
                        Span::new("", Role::Pane)
                    },
                ],
                theme,
                Role::Pane,
            );
            let nx = inner
                .right()
                .saturating_sub(note_w)
                .max(inner.x + 9)
                .min(inner.right());
            put(
                buf,
                nx,
                y,
                inner.right(),
                &[Span::new(
                    clip(&c.note.text, usize::from(inner.right().saturating_sub(nx))),
                    c.note.role,
                )],
                theme,
                Role::Pane,
            );
            for (k, l) in wrap(&c.subject, usize::from(inner.width).saturating_sub(1))
                .into_iter()
                .take(2)
                .enumerate()
            {
                put(
                    buf,
                    inner.x + 1,
                    y + 1 + k as u16,
                    inner.right(),
                    &[Span {
                        text: l,
                        role: txt,
                        bold: c.current,
                    }],
                    theme,
                    Role::Pane,
                );
            }
            put(
                buf,
                inner.x + 1,
                y + 3,
                inner.right(),
                &[Span::new(
                    clip(&c.foot, usize::from(inner.width).saturating_sub(1)),
                    Role::TextMuted,
                )],
                theme,
                Role::Pane,
            );
            y += card_h;
        }
    }
    put(
        buf,
        a.x,
        a.bottom() - 1,
        a.right(),
        &[Span::new(
            clip(
                "h/l lane · j/k card · < > move card · enter open · v list · W done window",
                usize::from(a.width),
            ),
            Role::TextMuted,
        )],
        theme,
        Role::Pane,
    );
    if let Some(st) = &vm.status {
        put(
            buf,
            a.x,
            a.bottom() - 2,
            a.right(),
            &[Span::new(clip(&st.text, usize::from(a.width)), st.role)],
            theme,
            Role::Pane,
        );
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
    // the display list: a heading line before the first row of each group
    let mut flat: Vec<(Option<&str>, usize)> = Vec::new();
    for (i, row) in vm.rows.iter().enumerate() {
        if let Some(h) = &row.heading {
            flat.push((Some(h.as_str()), i));
        }
        flat.push((None, i));
    }
    let sel = vm.selected.unwrap_or(0);
    let sel_at = flat
        .iter()
        .position(|(h, i)| h.is_none() && *i == sel)
        .unwrap_or(0);
    let offset = if usize::from(rows_h) == 0 {
        0
    } else {
        sel_at.saturating_sub(usize::from(rows_h) - 1)
    };
    for (n, (head, i)) in flat
        .iter()
        .enumerate()
        .skip(offset)
        .take(usize::from(rows_h))
    {
        let y = rows_top + (n - offset) as u16;
        if let Some(h) = head {
            put(
                buf,
                a.x + 1,
                y,
                a.right(),
                &[Span::bold(
                    format!("▾ {}", h.to_uppercase()),
                    Role::AccentDim,
                )],
                theme,
                Role::Pane,
            );
            continue;
        }
        let row = &vm.rows[*i];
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
                text: format!(
                    "{} ",
                    pad(
                        &with_unseen(&row.subject, row.unseen, usize::from(subj_w)),
                        usize::from(subj_w)
                    )
                ),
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
            spans[0] = if row.marked {
                Span::new("●", Role::Accent)
            } else {
                Span::new(" ", Role::Pane)
            };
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

/// A subject clipped to `w` columns, with `● n` after it when others
/// changed the ticket since Flynn looked.
fn with_unseen(subject: &str, unseen: u32, w: usize) -> String {
    if unseen == 0 {
        return clip(subject, w);
    }
    let tag = format!(" ● {unseen}");
    let room = w.saturating_sub(tag.chars().count());
    format!("{}{tag}", clip(subject, room))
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
    let mut top = a.y + 4;
    if let Some(sv) = &d.since {
        top = render_since(sv, a, top, theme, buf);
    }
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

/// The since-you-looked banner at the top of the detail pane; returns the
/// row where the rest starts.
fn render_since(sv: &SinceVm, a: Rect, top: u16, theme: &Theme, buf: &mut Buffer) -> u16 {
    let w = usize::from(a.width).saturating_sub(2);
    let mut y = top;
    let right = clip(&sv.right, w.saturating_sub(sv.title.chars().count() + 2));
    let gap = w.saturating_sub(sv.title.chars().count() + right.chars().count());
    put(
        buf,
        a.x + 1,
        y,
        a.right(),
        &[
            Span::bold(sv.title.clone(), Role::Warn),
            Span::new(" ".repeat(gap), Role::Pane),
            Span::new(right, Role::TextDim),
        ],
        theme,
        Role::Pane,
    );
    y += 1;
    for l in sv.lines.iter().take(5) {
        let mut spans = vec![Span::new(format!("{:<7}", l.time), Role::TextDim)];
        spans.extend(l.text.iter().cloned());
        if let Some(why) = &l.why {
            spans.push(Span::new(format!("  \"{why}\""), Role::TextDim));
        }
        put(buf, a.x + 1, y, a.right(), &spans, theme, Role::Pane);
        y += 1;
    }
    if sv.lines.len() > 5 {
        put(
            buf,
            a.x + 1,
            y,
            a.right(),
            &[Span::new(
                format!("+{} more · h history", sv.lines.len() - 5),
                Role::TextDim,
            )],
            theme,
            Role::Pane,
        );
        y += 1;
    }
    y + 1
}

/// Draws a dialog centred in `area`.
/// Spans cut to `w` columns in all, with `…` where the last one is cut.
fn clip_spans(spans: &[Span], w: usize) -> Vec<Span> {
    let total: usize = spans.iter().map(|s| width(&s.text)).sum();
    if total <= w {
        return spans.to_vec();
    }
    let mut out = Vec::new();
    let mut used = 0usize;
    for s in spans {
        let sw = width(&s.text);
        if used + sw <= w.saturating_sub(1) {
            used += sw;
            out.push(s.clone());
        } else {
            let mut c = s.clone();
            c.text = clip(&s.text, w.saturating_sub(used));
            out.push(c);
            break;
        }
    }
    out
}

/// A prompt line wrapped to `w` columns (one role for the whole line).
fn wrap_spans(spans: &[Span], w: usize) -> Vec<Vec<Span>> {
    let text: String = spans.iter().map(|s| s.text.as_str()).collect();
    if width(&text) <= w || spans.is_empty() {
        return vec![spans.to_vec()];
    }
    let first = &spans[0];
    wrap(&text, w.max(1))
        .into_iter()
        .map(|l| {
            vec![Span {
                text: clip(&l, w),
                role: first.role,
                bold: first.bold,
            }]
        })
        .collect()
}

/// What `render_modal` could not show in full in an area of `width` x
/// `height`: rows cut with an ellipsis, and whether the frame, prompt, note
/// and footer alone (without any row) are taller than the area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModalFit {
    pub truncated_rows: usize,
    pub too_short: bool,
}

/// How `m` fits in an area of `width` x `height` (same sizing as the drawing).
pub fn modal_fit(m: &ModalVm, cols: u16, height: u16) -> ModalFit {
    let w = cols.saturating_sub(4).clamp(20, 76).min(cols);
    let iw = usize::from(w.saturating_sub(4));
    let prompt: usize = m.prompt.iter().map(|l| wrap_spans(l, iw).len()).sum();
    let note = m.note.as_ref().map_or(0, |n| wrap(&n.text, iw).len());
    let foot = wrap(&m.footer, iw).len();
    let fixed = prompt + usize::from(m.input.is_some()) * 2 + note + foot + 2;
    ModalFit {
        truncated_rows: m
            .lines
            .iter()
            .filter(|l| l.iter().map(|s| width(&s.text)).sum::<usize>() > iw.saturating_sub(2))
            .count(),
        too_short: fixed > usize::from(height),
    }
}

/// A dialog, sized to `area` (a narrow pane gets a narrow dialog): prompt,
/// note and footer wrap, rows are cut with `…`, and a long list scrolls with
/// the selection. Nothing is drawn outside `area`.
pub fn render_modal(m: &ModalVm, area: Rect, theme: &Theme, buf: &mut Buffer) {
    let w = area.width.saturating_sub(4).clamp(20, 76).min(area.width);
    let iw = usize::from(w.saturating_sub(4));
    let prompt: Vec<Vec<Span>> = m.prompt.iter().flat_map(|l| wrap_spans(l, iw)).collect();
    let note_lines = m
        .note
        .as_ref()
        .map(|n| wrap(&n.text, iw))
        .unwrap_or_default();
    let foot_lines = wrap(&m.footer, iw);
    let fixed =
        prompt.len() + usize::from(m.input.is_some()) * 2 + note_lines.len() + foot_lines.len() + 2;
    let room = usize::from(area.height).saturating_sub(fixed).max(1);
    let shown = m.lines.len().min(room);
    let h = (fixed + shown) as u16;
    let r = centered(area, w, h);
    fill(buf, r, theme, Role::Pane);
    let inner = popup(r, &m.title, theme, buf);
    let mut y = inner.y;
    let bottom = inner.bottom();
    for l in &prompt {
        if y >= bottom {
            break;
        }
        put(buf, inner.x, y, inner.right(), l, theme, Role::Pane);
        y += 1;
    }
    if let Some((label, text)) = m.input.as_ref().filter(|_| y < bottom) {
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
        if y >= bottom {
            break;
        }
        let is_sel = m.selected == Some(i);
        let mut spans = vec![Span::new(if is_sel { "▌ " } else { "  " }, Role::Accent)];
        spans.extend(clip_spans(l, iw.saturating_sub(2)));
        if is_sel {
            for s in spans.iter_mut().skip(1) {
                s.bold = true;
            }
        }
        put(buf, inner.x, y, inner.right(), &spans, theme, Role::Pane);
        y += 1;
    }
    if let Some(n) = &m.note {
        for l in &note_lines {
            if y >= bottom {
                break;
            }
            put(
                buf,
                inner.x,
                y,
                inner.right(),
                &[Span::new(clip(l, iw), n.role)],
                theme,
                Role::Pane,
            );
            y += 1;
        }
    }
    let foot_y = inner
        .bottom()
        .saturating_sub(foot_lines.len() as u16)
        .max(y);
    for (k, l) in foot_lines.iter().enumerate() {
        if foot_y + k as u16 >= bottom {
            break;
        }
        put(
            buf,
            inner.x,
            foot_y + k as u16,
            inner.right(),
            &[Span::new(clip(l, iw), Role::TextMuted)],
            theme,
            Role::Pane,
        );
    }
}

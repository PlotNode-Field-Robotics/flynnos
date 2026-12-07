//! Draws the projects roadmap: the project name large over a dotted grid,
//! stage boxes in flow order with their dependency lines, the legend at the
//! bottom and, over it all, the stage pop-up.
//!
//! A box's shape is its kind (square corners software, cut corners hardware,
//! rounded firmware); its border is drawn cell by cell round the perimeter,
//! clockwise from the top-left, the first `pct` per cent in the status colour
//! and the rest dim; the line style (light, heavy, double) is the effort.

use flynnos_ui_core::roadmap::geom::{BOX_H, BOX_W, FOOT_ROWS, GAP_X, GAP_Y, HEAD_ROWS, origin};
use flynnos_ui_core::roadmap::{BoxVm, ChipVm, PopupVm, RoadmapVm, StageKind, StageStatus};
use flynnos_ui_core::{Role, Span, Theme};
use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::Modifier;
use unicode_width::UnicodeWidthStr;

use super::{centered, color, popup, put, style};

/// The role of a status (border and label colour).
pub fn status_role(s: StageStatus) -> Role {
    match s {
        StageStatus::InDesign => Role::Design,
        StageStatus::Ready => Role::Ready,
        StageStatus::InProgress => Role::Accent,
        StageStatus::Waiting => Role::Warn,
        StageStatus::Blocked => Role::Danger,
        StageStatus::Done => Role::Done,
        StageStatus::Deferred => Role::Deferred,
    }
}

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

/// Words wrapped to `w` cells.
pub fn wrap(s: &str, w: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for para in s.lines() {
        let mut cur = String::new();
        for word in para.split_whitespace() {
            let need = UnicodeWidthStr::width(word) + usize::from(!cur.is_empty());
            if !cur.is_empty() && UnicodeWidthStr::width(cur.as_str()) + need > w {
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
    }
    lines
}

fn set(buf: &mut Buffer, x: u16, y: u16, ch: char, st: ratatui_core::style::Style) {
    if let Some(c) = buf.cell_mut((x, y)) {
        c.set_char(ch).set_style(st);
    }
}

/// The glyphs of one line style: horizontal, vertical.
fn lines_of(thick: u8) -> (char, char) {
    match thick {
        1 => ('─', '│'),
        2 => ('━', '┃'),
        _ => ('═', '║'),
    }
}

/// The four corners (top-left, top-right, bottom-right, bottom-left).
fn corners(kind: StageKind, thick: u8) -> [char; 4] {
    match kind {
        StageKind::Software => match thick {
            1 => ['┌', '┐', '┘', '└'],
            2 => ['┏', '┓', '┛', '┗'],
            _ => ['╔', '╗', '╝', '╚'],
        },
        StageKind::Hardware => ['╱', '╲', '╱', '╲'],
        StageKind::Firmware => ['╭', '╮', '╯', '╰'],
    }
}

/// The perimeter cells of a `w` x `h` box at (x, y), clockwise from the
/// top-left corner, with the glyph each one gets.
fn perimeter(x: u16, y: u16, kind: StageKind, thick: u8) -> Vec<(u16, u16, char)> {
    let (hz, vt) = lines_of(thick);
    let [tl, tr, br, bl] = corners(kind, thick);
    let (w, h) = (BOX_W, BOX_H);
    let mut v = Vec::new();
    v.push((x, y, tl));
    for i in 1..w - 1 {
        v.push((x + i, y, hz));
    }
    v.push((x + w - 1, y, tr));
    for i in 1..h - 1 {
        v.push((x + w - 1, y + i, vt));
    }
    v.push((x + w - 1, y + h - 1, br));
    for i in (1..w - 1).rev() {
        v.push((x + i, y + h - 1, hz));
    }
    v.push((x, y + h - 1, bl));
    for i in (1..h - 1).rev() {
        v.push((x, y + i, vt));
    }
    v
}

fn draw_box(buf: &mut Buffer, x: u16, y: u16, b: &BoxVm, pulse: bool, theme: &Theme, clipr: Rect) {
    let inside = |cx: u16, cy: u16| {
        cx >= clipr.x && cx < clipr.right() && cy >= clipr.y && cy < clipr.bottom()
    };
    // the interior hides the grid dots and any line that runs behind
    for cy in y + 1..y + BOX_H - 1 {
        for cx in x + 1..x + BOX_W - 1 {
            if inside(cx, cy) {
                set(buf, cx, cy, ' ', style(theme, Role::Text, Role::Pane));
            }
        }
    }
    let role = status_role(b.status);
    let lit = if b.status == StageStatus::InProgress && !pulse {
        Role::AccentDim
    } else {
        role
    };
    let ring = perimeter(x, y, b.kind, b.thick);
    let filled = (ring.len() * usize::from(b.pct) + 50) / 100;
    for (i, (cx, cy, ch)) in ring.iter().enumerate() {
        if !inside(*cx, *cy) {
            continue;
        }
        // the corners always show the status, so it reads at 0% too
        let corner = (*cx == x || *cx == x + BOX_W - 1) && (*cy == y || *cy == y + BOX_H - 1);
        let r = if i < filled || corner {
            lit
        } else {
            Role::LineStrong
        };
        set(buf, *cx, *cy, *ch, style(theme, r, Role::Pane));
    }
    // text: name, the goal's first words, status and steps
    let tx = x + 2;
    let tw = usize::from(BOX_W - 4);
    let name_role = if b.selected {
        Role::AccentBright
    } else {
        Role::Text
    };
    let rows: [(u16, Vec<Span>); 3] = [
        (1, vec![Span::bold(clip(&b.name, tw), name_role)]),
        (2, vec![Span::new(clip(&b.sub, tw), Role::TextDim)]),
        (
            3,
            vec![Span::new(
                clip(
                    &format!(
                        "{} · {}%",
                        b.status.label().split(" on ").next().unwrap_or(""),
                        b.pct
                    ),
                    tw.saturating_sub(7),
                ),
                role,
            )],
        ),
    ];
    for (dy, spans) in rows {
        if inside(tx, y + dy) {
            put(
                buf,
                tx,
                y + dy,
                (x + BOX_W - 2).min(clipr.right()),
                &spans,
                theme,
                Role::Pane,
            );
        }
    }
    let count = format!("{}/{}", b.done, b.total);
    let cx = (x + BOX_W - 2).saturating_sub(count.chars().count() as u16);
    if inside(cx, y + 3) {
        put(
            buf,
            cx,
            y + 3,
            (x + BOX_W - 1).min(clipr.right()),
            &[Span::new(count, role)],
            theme,
            Role::Pane,
        );
    }
    if b.selected && inside(x.saturating_sub(1), y + 2) && x > clipr.x {
        set(
            buf,
            x - 1,
            y + 2,
            '▸',
            style(theme, Role::AccentBright, Role::Pane),
        );
    }
    if !b.label.is_empty() {
        let st = style(theme, Role::Bg, Role::Warn).add_modifier(Modifier::BOLD);
        let lx0 = x.saturating_sub(1).max(clipr.x);
        let ly = y.saturating_sub(0);
        for (i, ch) in b.label.chars().enumerate() {
            let lx = lx0 + i as u16;
            let st = if i < b.typed {
                st.fg(color(theme, Role::TextMuted))
            } else {
                st
            };
            if inside(lx, ly) {
                set(buf, lx, ly, ch, st);
            }
        }
    }
}

/// One cell of an edge path and the glyph that joins its neighbours.
fn path_glyph(prev: Option<(i32, i32)>, cur: (i32, i32), next: Option<(i32, i32)>) -> char {
    let d = |a: (i32, i32), b: (i32, i32)| (b.0 - a.0, b.1 - a.1);
    let (din, dout) = (prev.map(|p| d(p, cur)), next.map(|n| d(cur, n)));
    match (din, dout) {
        (Some((a, 0)), Some((b, 0))) if a != 0 && b != 0 => '─',
        (Some((0, a)), Some((0, b))) if a != 0 && b != 0 => '│',
        (Some((_, 0)), None) | (None, Some((_, 0))) => '─',
        (Some((0, _)), None) | (None, Some((0, _))) => '│',
        // a turn: arriving going right/left then leaving down/up, and so on
        (Some((1, 0)), Some((0, 1))) | (Some((0, -1)), Some((-1, 0))) => '┐',
        (Some((1, 0)), Some((0, -1))) | (Some((0, 1)), Some((-1, 0))) => '┘',
        (Some((-1, 0)), Some((0, 1))) | (Some((0, -1)), Some((1, 0))) => '┌',
        (Some((-1, 0)), Some((0, -1))) | (Some((0, 1)), Some((1, 0))) => '└',
        _ => '┼',
    }
}

fn draw_path(buf: &mut Buffer, pts: &[(i32, i32)], arrow: char, theme: &Theme, clipr: Rect) {
    let st = style(theme, Role::TextMuted, Role::Pane);
    for (i, p) in pts.iter().enumerate() {
        let (x, y) = (p.0, p.1);
        if x < i32::from(clipr.x)
            || y < i32::from(clipr.y)
            || x >= i32::from(clipr.right())
            || y >= i32::from(clipr.bottom())
        {
            continue;
        }
        let ch = if i + 1 == pts.len() {
            arrow
        } else {
            path_glyph(
                i.checked_sub(1).map(|j| pts[j]),
                *p,
                pts.get(i + 1).copied(),
            )
        };
        set(buf, x as u16, y as u16, ch, st);
    }
}

fn line(a: (i32, i32), b: (i32, i32), out: &mut Vec<(i32, i32)>) {
    let (dx, dy) = ((b.0 - a.0).signum(), (b.1 - a.1).signum());
    let mut p = a;
    if out.last() != Some(&p) {
        out.push(p);
    }
    while p != b {
        p = (p.0 + dx, p.1 + dy);
        out.push(p);
    }
}

/// The route of one dependency from box `from` to box `to`, drawn with the
/// chart's top-left at (cx, cy).
fn route(
    from: (usize, usize),
    to: (usize, usize),
    first_row: usize,
    c: (u16, u16),
) -> Option<(Vec<(i32, i32)>, char)> {
    let pos = |(r, col): (usize, usize)| {
        let (x, y) = origin(r, col, first_row);
        (i32::from(c.0 + x), i32::from(c.1 + y))
    };
    let (a, b) = (pos(from), pos(to));
    let (w, h) = (i32::from(BOX_W), i32::from(BOX_H));
    let mut pts = Vec::new();
    if from.0 == to.0 && to.1 == from.1 + 1 {
        let y = a.1 + h / 2;
        line((a.0 + w, y), (b.0 - 1, y), &mut pts);
        return Some((pts, '▶'));
    }
    let gap = i32::from(GAP_Y);
    if to.0 > from.0 {
        let gy = a.1 + h + gap / 2;
        line((a.0 + w / 2, a.1 + h), (a.0 + w / 2, gy), &mut pts);
        line((a.0 + w / 2, gy), (b.0 + w / 2, gy), &mut pts);
        line((b.0 + w / 2, gy), (b.0 + w / 2, b.1 - 1), &mut pts);
        return Some((pts, '▼'));
    }
    if to.0 < from.0 {
        let gy = a.1 - 1 - gap / 2;
        line((a.0 + w / 2, a.1 - 1), (a.0 + w / 2, gy), &mut pts);
        line((a.0 + w / 2, gy), (b.0 + w / 2, gy), &mut pts);
        line((b.0 + w / 2, gy), (b.0 + w / 2, b.1 + h), &mut pts);
        return Some((pts, '▲'));
    }
    // the same row, not neighbours: round under the boxes between
    let gy = a.1 + h + gap / 2;
    line((a.0 + w / 2, a.1 + h), (a.0 + w / 2, gy), &mut pts);
    line((a.0 + w / 2, gy), (b.0 + w / 2, gy), &mut pts);
    line((b.0 + w / 2, gy), (b.0 + w / 2, b.1 + h), &mut pts);
    Some((pts, '▲'))
}

fn legend(buf: &mut Buffer, a: Rect, theme: &Theme) {
    let y1 = a.bottom().saturating_sub(FOOT_ROWS);
    let mut status: Vec<Span> = vec![Span::bold("STATUS ", Role::TextDim)];
    for s in StageStatus::ALL {
        status.push(Span::new("▬▬ ", status_role(s)));
        let l = if s == StageStatus::InProgress {
            "in progress (pulses)"
        } else {
            s.label()
        };
        status.push(Span::new(format!("{l}   "), Role::TextSoft));
    }
    put(buf, a.x, y1, a.right(), &status, theme, Role::Pane);
    let shape = vec![
        Span::bold("SHAPE ", Role::TextDim),
        Span::new("┌┐ software   ╱╲ hardware   ╭╮ firmware   ", Role::TextSoft),
        Span::bold("f ", Role::Warn),
        Span::new("letters   ", Role::TextSoft),
        Span::new(
            "border share = progress · line weight = effort · x/y = steps",
            Role::TextDim,
        ),
    ];
    put(buf, a.x, y1 + 1, a.right(), &shape, theme, Role::Pane);
}

/// Draws the roadmap over `area` (the whole body).
pub fn render_roadmap(vm: &RoadmapVm, area: Rect, theme: &Theme, buf: &mut Buffer) {
    let area = area.intersection(buf.area);
    if area.width < 12 || area.height < 8 {
        return;
    }
    let a = popup(area, "PROJECTS › ROADMAP", theme, buf);
    if a.width < 8 || a.height < 6 {
        return;
    }
    // the faint grid
    for y in (a.top()..a.bottom()).step_by(2) {
        for x in (a.left()..a.right()).step_by(4) {
            set(buf, x, y, '·', style(theme, Role::Grid, Role::Pane));
        }
    }
    // the project name, large: letter-spaced and bold
    let spaced: String = vm.title.chars().flat_map(|c| [c, ' ']).collect();
    put(
        buf,
        a.x,
        a.y,
        a.right(),
        &[Span::bold(spaced.trim_end().to_string(), Role::Accent)],
        theme,
        Role::Pane,
    );
    if !vm.which.is_empty() {
        let w = vm.which.chars().count() as u16;
        put(
            buf,
            a.right().saturating_sub(w),
            a.y,
            a.right(),
            &[Span::new(vm.which.clone(), Role::TextDim)],
            theme,
            Role::Pane,
        );
    }
    put(
        buf,
        a.x,
        a.y + 1,
        a.right(),
        &[Span::new(vm.subtitle.clone(), Role::TextSoft)],
        theme,
        Role::Pane,
    );
    legend(buf, a, theme);
    put(
        buf,
        a.x,
        a.bottom() - 1,
        a.right(),
        &[Span::new(vm.footer.clone(), Role::TextDim)],
        theme,
        Role::Pane,
    );

    if let Some(m) = &vm.message {
        let w = m.chars().count() as u16;
        put(
            buf,
            a.x + a.width.saturating_sub(w) / 2,
            a.y + a.height / 2,
            a.right(),
            &[Span::new(m.clone(), Role::TextDim)],
            theme,
            Role::Pane,
        );
        return;
    }

    let top = a.y + HEAD_ROWS;
    let chart_h = a.height.saturating_sub(HEAD_ROWS + FOOT_ROWS);
    let clipr = Rect::new(a.x, top, a.width, chart_h);
    let per = vm.per_row.max(1);
    let visible = |i: usize| {
        i / per >= vm.first_row
            && ((i / per) - vm.first_row) * usize::from(BOX_H + GAP_Y) + usize::from(BOX_H)
                <= usize::from(chart_h)
    };
    // lines first, so a box covers any line that runs behind it
    for (from, to) in &vm.edges {
        if !visible(*from) || !visible(*to) {
            continue;
        }
        let cell = |i: usize| (i / per, i % per);
        if let Some((pts, arrow)) = route(cell(*from), cell(*to), vm.first_row, (a.x, top)) {
            draw_path(buf, &pts, arrow, theme, clipr);
        }
    }
    for (i, b) in vm.boxes.iter().enumerate() {
        if !visible(i) {
            continue;
        }
        let (x, y) = origin(i / per, i % per, vm.first_row);
        draw_box(buf, a.x + x, top + y, b, vm.pulse, theme, clipr);
    }
    // more rows above or below
    if vm.first_row > 0 {
        put(
            buf,
            a.right().saturating_sub(6),
            top,
            a.right(),
            &[Span::new("▲ more", Role::TextMuted)],
            theme,
            Role::Pane,
        );
    }
    if let Some(last) = vm.boxes.len().checked_sub(1)
        && !visible(last)
    {
        put(
            buf,
            a.right().saturating_sub(6),
            a.bottom().saturating_sub(FOOT_ROWS + 1),
            a.right(),
            &[Span::new("▼ more", Role::TextMuted)],
            theme,
            Role::Pane,
        );
    }
    let _ = GAP_X;

    if let Some(p) = &vm.popup {
        render_popup(p, a, theme, buf);
    }
}

fn chip_spans(c: &ChipVm) -> Vec<Span> {
    let role = status_role(c.status);
    let label = if c.label.is_empty() {
        "·".to_string()
    } else {
        c.label.clone()
    };
    vec![
        Span::bold(format!("[{label}] "), Role::Warn),
        Span::new(format!("{} · {}%", c.name, c.pct), role),
    ]
}

fn chip_width(c: &ChipVm) -> usize {
    let label = if c.label.is_empty() {
        1
    } else {
        c.label.chars().count()
    };
    label + 3 + UnicodeWidthStr::width(c.name.as_str()) + 3 + c.pct.to_string().len() + 1
}

/// Chips laid out in rows no wider than `w`; returns the rows' spans.
fn chip_rows(chips: &[ChipVm], w: usize) -> Vec<Vec<Span>> {
    let mut rows: Vec<Vec<Span>> = vec![Vec::new()];
    let mut used = 0usize;
    for c in chips {
        let cw = chip_width(c) + 2;
        if used > 0 && used + cw > w {
            rows.push(Vec::new());
            used = 0;
        }
        if let Some(r) = rows.last_mut() {
            r.extend(chip_spans(c));
            r.push(Span::new("  ", Role::Text));
        }
        used += cw;
    }
    rows
}

fn render_popup(p: &PopupVm, a: Rect, theme: &Theme, buf: &mut Buffer) {
    let r = centered(a, a.width.min(110), a.height.min(34));
    let title = format!("STAGE · {}", p.name.to_uppercase());
    let inner = popup(r, &title, theme, buf);
    if inner.width < 20 || inner.height < 6 {
        return;
    }
    let role = status_role(p.status);
    // the status line: id, status, progress, effort, steps
    let head = vec![
        Span::bold(format!("{} ", p.id), Role::Accent),
        Span::new(format!("{} · ", p.kind.label()), Role::TextDim),
        Span::bold(format!("{} · {}%", p.status.label(), p.pct), role),
        Span::new(
            format!(
                "   effort {}   steps {}/{}",
                p.effort, p.steps_done, p.steps_total
            ),
            Role::TextDim,
        ),
    ];
    put(
        buf,
        inner.x,
        inner.y,
        inner.right(),
        &head,
        theme,
        Role::Pane,
    );
    let body = Rect::new(
        inner.x,
        inner.y + 2,
        inner.width,
        inner.height.saturating_sub(3),
    );
    put(
        buf,
        inner.x,
        inner.bottom() - 1,
        inner.right(),
        &[Span::new(p.footer.clone(), Role::TextDim)],
        theme,
        Role::Pane,
    );
    let side_w: u16 = if body.width >= 78 { 30 } else { 0 };
    let main_w = body
        .width
        .saturating_sub(if side_w > 0 { side_w + 2 } else { 0 });
    let mut y = body.y;
    let end = body.bottom();
    let head_line = |buf: &mut Buffer, y: &mut u16, text: &str| {
        if *y < end {
            put(
                buf,
                body.x,
                *y,
                body.x + main_w,
                &[Span::bold(text.to_string(), Role::TextSoft)],
                theme,
                Role::Pane,
            );
        }
        *y += 1;
    };
    if !p.blocked_note.is_empty() {
        head_line(buf, &mut y, "BLOCKED");
        for l in wrap(&p.blocked_note, usize::from(main_w)) {
            if y < end {
                put(
                    buf,
                    body.x,
                    y,
                    body.x + main_w,
                    &[Span::new(l, Role::Danger)],
                    theme,
                    Role::Pane,
                );
            }
            y += 1;
        }
        y += 1;
    }
    head_line(buf, &mut y, "GOAL");
    let goal = if p.goal.is_empty() {
        "no goal written yet".to_string()
    } else {
        p.goal.clone()
    };
    for l in wrap(&goal, usize::from(main_w)) {
        if y < end {
            put(
                buf,
                body.x,
                y,
                body.x + main_w,
                &[Span::new(l, Role::Text)],
                theme,
                Role::Pane,
            );
        }
        y += 1;
    }
    y += 1;
    head_line(buf, &mut y, "EXIT REQUIREMENTS");
    if p.exit.is_empty() {
        if y < end {
            put(
                buf,
                body.x,
                y,
                body.x + main_w,
                &[Span::new("none written yet", Role::TextDim)],
                theme,
                Role::Pane,
            );
        }
        y += 1;
    }
    for (met, e) in &p.exit {
        let mark = if *met {
            ("✓ ", Role::Done)
        } else {
            ("○ ", Role::TextDim)
        };
        for (i, l) in wrap(e, usize::from(main_w).saturating_sub(2))
            .into_iter()
            .enumerate()
        {
            if y < end {
                let lead = if i == 0 { mark.0 } else { "  " };
                put(
                    buf,
                    body.x,
                    y,
                    body.x + main_w,
                    &[Span::new(lead, mark.1), Span::new(l, Role::Text)],
                    theme,
                    Role::Pane,
                );
            }
            y += 1;
        }
    }
    y += 1;
    for (label, chips) in [("DEPENDS ON", &p.needs), ("UNLOCKS", &p.needed_by)] {
        if chips.is_empty() && label == "UNLOCKS" {
            continue;
        }
        head_line(buf, &mut y, label);
        if chips.is_empty() {
            if y < end {
                put(
                    buf,
                    body.x,
                    y,
                    body.x + main_w,
                    &[Span::new("nothing: it can start any time", Role::TextDim)],
                    theme,
                    Role::Pane,
                );
            }
            y += 1;
        }
        for row in chip_rows(chips, usize::from(main_w)) {
            if y < end && !row.is_empty() {
                put(buf, body.x, y, body.x + main_w, &row, theme, Role::Pane);
            }
            if !row.is_empty() {
                y += 1;
            }
        }
        y += 1;
    }
    // the steps take the rows that are left, scrolling to the selected one
    head_line(
        buf,
        &mut y,
        &format!("STEPS · {} / {}", p.steps_done, p.steps_total),
    );
    let rows = usize::from(end.saturating_sub(y));
    if p.steps.is_empty() && y < end {
        put(
            buf,
            body.x,
            y,
            body.x + main_w,
            &[Span::new("no steps yet", Role::TextDim)],
            theme,
            Role::Pane,
        );
    }
    let sel = p.selected_step.unwrap_or(0);
    let from = if rows == 0 {
        0
    } else {
        (sel + 1).saturating_sub(rows)
    };
    for (i, s) in p.steps.iter().enumerate().skip(from).take(rows) {
        let (mark, mrole) = if s.finished {
            ("✓", Role::Done)
        } else {
            ("○", Role::TextDim)
        };
        let cur = if s.selected { "▌" } else { " " };
        let track_w = 16usize;
        let text_w = usize::from(main_w).saturating_sub(4 + track_w + 4);
        let text = clip(&s.text, text_w);
        let pad = text_w.saturating_sub(UnicodeWidthStr::width(text.as_str()));
        let spans = vec![
            Span::new(cur, Role::Accent),
            Span::new(format!("{mark} "), mrole),
            Span::new(
                text,
                if s.selected {
                    Role::AccentBright
                } else {
                    Role::Text
                },
            ),
            Span::new(" ".repeat(pad + 1), Role::Text),
            Span::new(clip(&s.tracks, track_w), Role::Accent),
        ];
        let yy = y + (i - from) as u16;
        put(buf, body.x, yy, body.x + main_w, &spans, theme, Role::Pane);
        let e = format!("e{}", s.effort);
        let ex = body.x + main_w.saturating_sub(e.len() as u16);
        put(
            buf,
            ex,
            yy,
            body.x + main_w,
            &[Span::new(e, Role::TextMuted)],
            theme,
            Role::Pane,
        );
    }
    // the side column: what the selected step is linked to
    if side_w > 0 {
        let sx = body.right() - side_w;
        for yy in body.y..end {
            set(buf, sx - 1, yy, '│', style(theme, Role::Line, Role::Pane));
        }
        let mut sy = body.y;
        put(
            buf,
            sx,
            sy,
            body.right(),
            &[Span::bold("LINKED", Role::TextSoft)],
            theme,
            Role::Pane,
        );
        sy += 1;
        if p.links.is_empty() && sy < end {
            put(
                buf,
                sx,
                sy,
                body.right(),
                &[Span::new("nothing tracked", Role::TextDim)],
                theme,
                Role::Pane,
            );
        }
        for l in &p.links {
            if sy >= end {
                break;
            }
            let state = if l.closed { " closed" } else { "" };
            put(
                buf,
                sx,
                sy,
                body.right(),
                &[
                    Span::new(format!("{} ", l.what), Role::TextDim),
                    Span::new(l.id.clone(), Role::Accent),
                    Span::new(state, Role::Done),
                ],
                theme,
                Role::Pane,
            );
            sy += 1;
            for t in wrap(&l.title, usize::from(side_w)).into_iter().take(2) {
                if sy < end {
                    put(
                        buf,
                        sx,
                        sy,
                        body.right(),
                        &[Span::new(t, Role::Text)],
                        theme,
                        Role::Pane,
                    );
                }
                sy += 1;
            }
        }
    }
}

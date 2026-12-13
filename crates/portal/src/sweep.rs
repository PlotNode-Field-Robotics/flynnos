//! `portal --sweep`: the key sweep.
//!
//! ```text
//! portal --sweep --out DIR [--config flynnos.toml] [--size 1440x900] [--scale 1.5]
//!        [--budget SECS] [--max-depth N] [--max-states N] [--gem docs/gem] [--noops FILE]
//!        [--start "KEYS"]
//! ```
//!
//! It drives the real UI core (the same `Model` the window uses, over a real
//! `flynnos-mcp` on a temporary ledger) through every reachable state and
//! presses every bound key once from each, starting each press from a fresh
//! model and the key path that reaches the state (so a press never starts from
//! what an earlier press left behind).
//!
//! * **The key lists come from the action registry**, not from a file: the
//!   keymap of the active scopes (global, screen, focused panel, innermost
//!   overlay), the leader (`space`) and `ctrl-w` menus, every row of the
//!   ⌘K palette, and a few unbound probe keys and a paste. A new action or key
//!   is swept the next time it runs.
//! * **The states are found, not listed**: a breadth-first walk from the main
//!   view. A press that lands in a state not seen before adds that state (and
//!   the keys that reach it) to the walk, so a new dialog is swept as soon as
//!   some key opens it.
//! * **After every press** it looks for: a panic anywhere in update, view or
//!   render; a refused or failed server call (through the tap in
//!   `portal_live::tickets_backend::tap`); an error banner; a bound key that
//!   did nothing; a pop-up left empty; focus lost; and render trouble
//!   (garbage glyphs, text on a panel border or in the gutters, a dialog
//!   whose footer or lines do not fit).
//! * **Static checks**: every registered action has a GEM page, and no GEM
//!   page names a key nothing is bound to.
//! * **Side effects stay inside the temporary ledger**: ⌘T never starts a
//!   terminal (the sweep only sees the effect, then plays a stub session to
//!   check the keys are handed to it) and ⌘Q is only checked for its effect.
//!
//! * **`--start "t # 1 enter o"`**: a second root, reached by those keys from
//!   the main view (the viewer over FT-1's attachments, from the tour seed).
//!   It is swept first, with a quarter of the time budget and of the state
//!   cap reserved for it, so states deep behind a ticket are not left out
//!   when the main walk fills the cap. The viewer's mode (picture, text,
//!   search, edit, insert) is part of a state's name.
//!
//! Output: `report.md` (issues first), `report.json`, and `shots/*.ppm` for
//! issues only (when a GPU is there). Exit 0 when clean of crashes and
//! UI-caused server errors, 1 when there is one, 2 when the sweep could not run.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use flynnos_ui_core::tickets::vm::ModalVm;
use flynnos_ui_core::view::{Body, MainVm, OverlayVm, ScreenVm, TerminalVm, ViewModel};
use flynnos_ui_core::{Effect, Event, KeyPress, KeySeq, Mode, Model, PanelId, Role, Theme};
use portal_live::Live;
use portal_live::codex_backend::CodexFactory;
use portal_live::tickets_backend::{TicketsFactory, tap};
use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use serde_json::{Value, json};

use crate::glyphs::Glyphs;
use crate::gpu::Renderer;

/// Server refusals that mean the UI sent something wrong (or the link broke):
/// these fail the job. Any other refusal (a conflict, a rule such as
/// `illegal_state`, `not_found`) is reported and does not.
const FATAL_CODES: &[&str] = &[
    "invalid_argument",
    "unavailable",
    "outcome_unknown",
    "unknown_tool",
    "protocol",
    "internal",
    "error",
];

/// Keys that are not bound to anything in most states: each is pressed in
/// every state where it is not bound, to see that nothing panics.
const PROBE_KEYS: &[&str] = &[
    "q",
    "Q",
    "9",
    "~",
    "backspace",
    "tab",
    "backtab",
    "left",
    "right",
    "up",
    "down",
    "enter",
    "ctrl-c",
    "alt-x",
    "cmd-j",
];

/// What is pasted as a probe (two lines, so a paste that splits lines runs).
const PASTE_PROBE: &str = "sweep probe one\nsweep probe two";

/// Routes through the viewer window (key sequences, as for `--start`).
const VIEWER_ROUTES: &[(&str, &str)] = &[
    ("search and step", "/ s h e d enter n N"),
    ("search with no match", "/ z z q enter"),
    ("edit, type, save", "e o s w e e p esc ctrl-s"),
    ("edit, change, discard", "e x esc esc"),
    ("every page and back", "J J J J K K K K"),
    ("zoom to the ends and pan", "+ + + + l l l h - - - - - 0"),
    ("every file", "L L L H H H"),
    ("top and bottom", "G g g ctrl-d ctrl-u"),
];

/// Palette rows run through the palette in every state up to this depth; deeper
/// states run only the rows that have no key there.
const PALETTE_ALL_DEPTH: usize = 2;
/// At most this many states of one shape (the state without the kind of the
/// current ticket), so the walk visits a few kinds of ticket, not all.
const PER_SHAPE: usize = 4;

static LAST_PANIC: Mutex<String> = Mutex::new(String::new());

// ---------------------------------------------------------------- data

/// What one check found in a frame or a press.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Finding {
    kind: &'static str,
    detail: String,
}

fn f(kind: &'static str, detail: impl Into<String>) -> Finding {
    Finding {
        kind,
        detail: detail.into(),
    }
}

/// Kinds that fail the job.
fn fails(kind: &str) -> bool {
    matches!(kind, "crash" | "server-error")
}

struct Issue {
    kind: &'static str,
    state: String,
    key: String,
    action: String,
    detail: String,
    items: Vec<String>,
    shot: Option<String>,
    frame: Vec<String>,
    count: usize,
    also: Vec<String>,
}

struct Row {
    state: usize,
    key: String,
    action: String,
    result: String,
    flags: Vec<&'static str>,
}

struct StateInfo {
    sig: String,
    route: Vec<KeyPress>,
    depth: usize,
    keys: usize,
    lost: bool,
}

#[derive(Clone)]
struct Node {
    idx: usize,
    sig: String,
    shape: String,
    route: Vec<KeyPress>,
    depth: usize,
}

#[derive(Clone)]
enum Act {
    Keys(Vec<KeyPress>),
    Paste(String),
    /// esc until clean (at most N presses).
    EscChain,
}

#[derive(Clone)]
struct Probe {
    label: String,
    /// The action it should run, or empty for an unbound probe.
    action: String,
    act: Act,
    /// A probe of an unbound key: no-op is fine.
    unbound: bool,
}

struct Press {
    effects: Vec<Effect>,
    panic: Option<String>,
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
}

struct NoopRule {
    action: String,
    state: String,
    why: String,
}

// ---------------------------------------------------------------- small helpers

/// `*` matches any run of characters.
fn glob(pat: &str, text: &str) -> bool {
    let parts: Vec<&str> = pat.split('*').collect();
    if parts.len() == 1 {
        return pat == text;
    }
    let mut rest = text;
    for (i, p) in parts.iter().enumerate() {
        if p.is_empty() {
            continue;
        }
        match rest.find(p) {
            Some(at) if i > 0 || at == 0 || pat.starts_with('*') => rest = &rest[at + p.len()..],
            _ => return false,
        }
    }
    parts.last().is_none_or(|l| l.is_empty()) || text.ends_with(parts.last().unwrap_or(&""))
}

/// `action-glob | state-substring | why`, one per line, `#` comments.
fn parse_noops(text: &str) -> Vec<NoopRule> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut it = l.splitn(3, '|').map(str::trim);
            let action = it.next()?.to_string();
            let state = it.next().unwrap_or("").to_string();
            let why = it.next().unwrap_or("").to_string();
            (!action.is_empty()).then_some(NoopRule { action, state, why })
        })
        .collect()
}

/// Digits become `#`, so `comment on FT-12` and `FT-3` are one state.
fn squash_digits(s: &str) -> String {
    let mut out = String::new();
    let mut in_num = false;
    for c in s.chars() {
        if c.is_ascii_digit() {
            if !in_num {
                out.push('#');
            }
            in_num = true;
        } else {
            in_num = false;
            out.push(c);
        }
    }
    out
}

/// The GEM page file name of an id (the rule `gem-check` uses).
fn slug(id: &str) -> String {
    id.chars()
        .filter(|c| !matches!(c, '@' | '[' | ']'))
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Key sequences written in backticks in a GEM page's text.
fn gem_key_tokens(text: &str) -> Vec<String> {
    // the page body: after the front matter
    let body = match text.strip_prefix("---") {
        Some(rest) => rest.split_once("\n---").map_or(rest, |(_, b)| b),
        None => text,
    };
    let mut out = Vec::new();
    let mut parts = body.split('`');
    parts.next();
    while let Some(inside) = parts.next() {
        if !inside.is_empty()
            && !inside.contains('\n')
            && KeySeq::parse(inside).is_ok()
            && inside.split_whitespace().count() <= 3
        {
            out.push(inside.to_string());
        }
        // skip the text between spans
        parts.next();
    }
    out
}

fn short(s: &str, n: usize) -> String {
    let one: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if one.chars().count() <= n {
        one
    } else {
        let mut t: String = one.chars().take(n.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

fn panel_visible(vm: &ViewModel, id: PanelId) -> bool {
    match &vm.screen {
        ScreenVm::Main(m) => m.panels.iter().any(|p| p.id == id),
        ScreenVm::Boot(_) => false,
    }
}

fn main_vm(vm: &ViewModel) -> Option<&MainVm> {
    match &vm.screen {
        ScreenVm::Main(m) => Some(m),
        ScreenVm::Boot(_) => None,
    }
}

/// The kind and status of the current ticket, as a class (`bug/confirmed`).
fn ticket_class(vm: &ViewModel) -> String {
    let Some(m) = main_vm(vm) else {
        return String::new();
    };
    let Some(Body::Tickets(t)) = m
        .panels
        .iter()
        .find(|p| p.id == PanelId::TICKETS)
        .map(|p| &p.body)
    else {
        return String::new();
    };
    let class = |id: &str, extra: &str| {
        let prefix: String = id.chars().take_while(|c| *c != '-').collect();
        format!("{}/{}", prefix.to_lowercase(), extra)
    };
    if let Some(l) = &t.lanes {
        return l
            .lanes
            .iter()
            .find(|l| l.focused)
            .map(|l| {
                let cur = l.cards.iter().find(|c| c.current);
                format!(
                    "lane {}{}",
                    l.title.to_lowercase(),
                    cur.map(|c| format!(" {}", class(&c.id, &short(&c.foot, 18))))
                        .unwrap_or_default()
                )
            })
            .unwrap_or_default();
    }
    t.selected
        .and_then(|i| t.rows.get(i))
        .map(|r| class(&r.id, &r.status))
        .unwrap_or_else(|| "no rows".into())
}

/// The state's name and its shape (the name without the ticket class).
fn signature(model: &Model, vm: &ViewModel) -> (String, String) {
    let mut s = String::new();
    let focus = model.focus();
    s.push_str(focus.as_str());
    if model.zoomed().is_some() {
        s.push_str(" (full)");
    }
    let mut shape;
    if (focus == PanelId::TICKETS || model.zoomed() == Some(PanelId::TICKETS))
        && let Some(Body::Tickets(t)) = main_vm(vm)
            .and_then(|m| m.panels.iter().find(|p| p.id == PanelId::TICKETS))
            .map(|p| &p.body)
    {
        {
            s.push_str(if t.lanes.is_some() { " lanes" } else { " list" });
            if t.detail_open {
                s.push_str(" detail");
            }
            if t.rows.iter().any(|r| r.marked)
                || t.lanes
                    .as_ref()
                    .is_some_and(|l| l.lanes.iter().any(|l| l.cards.iter().any(|c| c.marked)))
            {
                s.push_str(" marked");
            }
        }
    }
    shape = s.clone();
    if focus == PanelId::TICKETS {
        let c = ticket_class(vm);
        if !c.is_empty() {
            s.push_str(&format!(" [{c}]"));
        }
    }
    let mut tail = String::new();
    if !model.overlays().is_empty() {
        tail.push_str(&format!(" ▸ {}", model.overlays().join(" ▸ ")));
    }
    match &vm.overlay {
        Some(OverlayVm::Palette { .. }) => tail.push_str(" ▸ palette"),
        Some(OverlayVm::WhichKey { prefix, .. }) => tail.push_str(&format!(" ▸ menu {prefix}")),
        Some(OverlayVm::Help { .. }) => tail.push_str(" ▸ help"),
        Some(OverlayVm::Terminal { .. }) => tail.push_str(" ▸ terminal"),
        Some(OverlayVm::Lens {
            body: Some(Body::Modal(m)),
            ..
        }) => tail.push_str(&format!(" ▸ “{}”", squash_digits(&m.title))),
        Some(OverlayVm::Lens {
            body: Some(Body::Viewer(v)),
            ..
        }) => tail.push_str(&format!(" ▸ viewer {}", viewer_mode(v))),
        Some(OverlayVm::Lens { body: None, .. }) => tail.push_str(" ▸ (empty)"),
        Some(OverlayVm::Lens { .. }) | None => {}
    }
    if !vm.hints.is_empty() {
        tail.push_str(" ▸ hints");
    }
    s.push_str(&tail);
    shape.push_str(&tail);
    (s, shape)
}

/// The viewer's mode, for a state's name: the kind of file and what the
/// window does with it (picture, text, search, edit, insert).
fn viewer_mode(v: &flynnos_ui_core::view::ViewerVm) -> String {
    let kind = v.top.first().map(|s| s.text.clone()).unwrap_or_default();
    let mode = if v.right.contains("INSERT") {
        "insert"
    } else if v.right.contains("EDIT") {
        "edit"
    } else if kind.starts_with("search") {
        "search"
    } else if v.picture.is_some() {
        "picture"
    } else {
        "text"
    };
    let kind = if kind.starts_with("search") {
        String::new()
    } else {
        format!(
            "{} ",
            kind.split_whitespace().next().unwrap_or("").to_lowercase()
        )
    };
    format!("[{kind}{mode}]")
}

fn is_clean(model: &Model, vm: &ViewModel) -> bool {
    model.overlays().is_empty()
        && model.mode() == Mode::Normal
        && vm.overlay.is_none()
        && model.zoomed().is_none()
}

fn modal_text(m: &ModalVm) -> String {
    let mut t = m.title.clone();
    for l in m.prompt.iter().chain(m.lines.iter()) {
        for s in l {
            t.push_str(&s.text);
        }
    }
    t
}

/// What is wrong with this frame, from the view-model and the cells.
fn frame_findings(model: &Model, vm: &ViewModel, theme: &Theme) -> BTreeSet<Finding> {
    let mut out = BTreeSet::new();
    let focus = model.focus();

    // -- the view-model
    if let Some(m) = main_vm(vm) {
        let focused: Vec<&str> = m
            .panels
            .iter()
            .filter(|p| p.focused)
            .map(|p| p.id.as_str())
            .collect();
        if focused.len() != 1 {
            out.push_finding(f(
                "focus-lost",
                format!("{} panels draw as focused: {:?}", focused.len(), focused),
            ));
        }
        if !panel_visible(vm, focus) {
            out.push_finding(f(
                "focus-lost",
                format!("the focused panel {} is not on screen", focus.as_str()),
            ));
        }
        for p in &m.panels {
            if let Body::Tickets(t) = &p.body
                && let Some(s) = &t.status
                && s.role == Role::Danger
            {
                out.push_finding(f(
                    "error-banner",
                    format!("tickets status: {}", short(&s.text, 100)),
                ));
            }
        }
    } else {
        out.push_finding(f("focus-lost", "the UI is on the load screen"));
    }
    for o in model.overlays() {
        let owner = o.split('.').next().unwrap_or_default();
        // the GEM viewer and the roadmap belong to no panel: they open over whichever has focus
        if owner != "gem" && owner != "roadmap" && owner != focus.as_str() {
            out.push_finding(f(
                "focus-lost",
                format!("overlay {o} is open while focus is on {}", focus.as_str()),
            ));
        }
    }
    match &vm.overlay {
        Some(OverlayVm::Lens {
            name, body: None, ..
        }) => {
            out.push_finding(f(
                "empty-overlay",
                format!("{name} is open with nothing to show"),
            ));
        }
        Some(OverlayVm::Lens {
            name,
            body: Some(Body::Viewer(v)),
            ..
        }) => {
            if v.lines.is_empty() && v.picture.is_none() {
                out.push_finding(f(
                    "empty-overlay",
                    format!("{name}: the viewer shows nothing (no text, no picture)"),
                ));
            }
            if let Some(st) = &v.status
                && st.role == Role::Danger
            {
                out.push_finding(f(
                    "error-banner",
                    format!(
                        "viewer “{}”: {}",
                        squash_digits(&v.title),
                        short(&st.text, 100)
                    ),
                ));
            }
            if vm.cols < 40 || vm.rows < 10 {
                out.push_finding(f(
                    "render-clipped",
                    format!("viewer: the screen is only {}x{} cells", vm.cols, vm.rows),
                ));
            }
        }
        Some(OverlayVm::Lens {
            name,
            body: Some(Body::Modal(m)),
            anchor,
        }) => {
            if m.lines.is_empty() && m.prompt.is_empty() && m.input.is_none() && m.note.is_none() {
                out.push_finding(f(
                    "empty-overlay",
                    format!("{name}: the dialog has no content"),
                ));
            }
            if let Some(n) = &m.note
                && n.role == Role::Danger
            {
                out.push_finding(f(
                    "error-banner",
                    format!(
                        "dialog “{}”: {}",
                        squash_digits(&m.title),
                        short(&n.text, 100)
                    ),
                ));
            }
            // render_modal wraps the prompt, note and footer, cuts rows with
            // an ellipsis and scrolls long lists; a pane narrower than
            // NARROW_DIALOG_PANE hands the dialog the whole screen. What is
            // left to report is a dialog that cannot fit even so.
            let shown_in = if anchor.width < flynnos_ui_tui::NARROW_DIALOG_PANE || anchor.height < 8
            {
                vm.cols
            } else {
                anchor.width
            };
            if shown_in < 24 {
                out.push_finding(f(
                    "render-clipped",
                    format!(
                        "dialog “{}”: the screen is only {shown_in} cells wide",
                        squash_digits(&m.title)
                    ),
                ));
            }
            let shown_h = if anchor.width < flynnos_ui_tui::NARROW_DIALOG_PANE || anchor.height < 8
            {
                vm.rows
            } else {
                anchor.height
            };
            let fit = flynnos_ui_tui::modal_fit(m, shown_in, shown_h);
            if fit.too_short {
                out.push_finding(f(
                    "render-clipped",
                    format!(
                        "dialog “{}”: its frame, prompt and footer need more than the {shown_h} rows it has",
                        squash_digits(&m.title)
                    ),
                ));
            }
            if fit.truncated_rows > 0 {
                out.push_finding(f(
                    "row-truncated",
                    format!(
                        "dialog “{}”: {} row(s) are cut with an ellipsis ({shown_in} cells wide)",
                        squash_digits(&m.title),
                        fit.truncated_rows
                    ),
                ));
            }
            let _ = modal_text(m);
        }
        Some(OverlayVm::Palette { entries, query, .. })
            if entries.is_empty() && query.is_empty() =>
        {
            out.push_finding(f("empty-overlay", "the command palette lists nothing"));
        }
        Some(OverlayVm::Help { entries }) if entries.is_empty() => {
            out.push_finding(f("empty-overlay", "the keys list (?) is empty"));
        }
        Some(OverlayVm::WhichKey { prefix, entries }) if entries.is_empty() => {
            out.push_finding(f("empty-overlay", format!("the {prefix} menu is empty")));
        }
        _ => {}
    }

    // -- the cells
    if vm.cols == 0 || vm.rows == 0 {
        return out;
    }
    let mut buf = Buffer::empty(Rect::new(0, 0, vm.cols, vm.rows));
    let drawn = catch_unwind(AssertUnwindSafe(|| {
        flynnos_ui_tui::render(vm, theme, &mut buf);
    }));
    if drawn.is_err() {
        out.push_finding(f("crash", format!("render panicked: {}", last_panic())));
        return out;
    }
    let mut bad = Vec::new();
    for y in 0..vm.rows {
        for x in 0..vm.cols {
            if let Some(c) = buf.cell((x, y))
                && c.symbol()
                    .chars()
                    .any(|ch| ch.is_control() || ch == '\u{fffd}' || ch == '\u{200b}')
            {
                bad.push((x, y, c.symbol().escape_debug().to_string()));
            }
        }
    }
    if let Some((x, y, s)) = bad.first() {
        out.push_finding(f(
            "render-garbage",
            format!(
                "{} cell(s) hold a control or replacement character, first at col {x} row {y}: {s}",
                bad.len()
            ),
        ));
    }
    // a dialog that took the whole screen (its pane was too narrow) draws over
    // the panes, so their borders are not checked then
    let full_screen_dialog = matches!(
        &vm.overlay,
        Some(OverlayVm::Lens { body: Some(Body::Modal(_)), anchor, .. })
            if anchor.width < flynnos_ui_tui::NARROW_DIALOG_PANE || anchor.height < 8
    ) || matches!(
        // the viewer floats over the whole screen, like ⌘T's terminal
        &vm.overlay,
        Some(OverlayVm::Lens {
            body: Some(Body::Viewer(_)),
            ..
        })
    );
    let plain_frame = vm.hints.is_empty()
        && !full_screen_dialog
        && matches!(vm.overlay, None | Some(OverlayVm::Lens { .. }));
    if let (Some(m), true) = (main_vm(vm), plain_frame) {
        let blank = |x: u16, y: u16| {
            buf.cell((x, y))
                .is_none_or(|c| c.symbol().trim().is_empty())
        };
        let inside = |x: u16, y: u16| {
            m.panels.iter().any(|p| {
                x >= p.rect.x && x < p.rect.right() && y >= p.rect.y && y < p.rect.bottom()
            })
        };
        // text in the gutters: outside every panel, the top bar and the status rows
        let mut stray = Vec::new();
        for y in 1..vm.rows.saturating_sub(2) {
            for x in 0..vm.cols {
                if !inside(x, y) && !blank(x, y) {
                    stray.push((x, y));
                }
            }
        }
        if let Some((x, y)) = stray.first() {
            let sym = buf
                .cell((*x, *y))
                .map(|c| c.symbol().to_string())
                .unwrap_or_default();
            out.push_finding(f(
                "render-overflow",
                format!(
                    "{} cell(s) outside every panel hold text, first at col {x} row {y}: “{}”",
                    stray.len(),
                    sym
                ),
            ));
        }
        // panel borders must be border glyphs all the way round
        const BORDER: &str = "│┃║┌┐└┘┏┓┗┛─━⌜⌝⌞⌟┤├┬┴┼╭╮╰╯";
        for p in &m.panels {
            let r = p.rect;
            if r.width < 2 || r.height < 2 || r.right() > vm.cols || r.bottom() > vm.rows {
                continue;
            }
            let mut hit = Vec::new();
            let mut check = |x: u16, y: u16| {
                if let Some(c) = buf.cell((x, y))
                    && !c.symbol().chars().all(|ch| BORDER.contains(ch))
                {
                    hit.push((x, y, c.symbol().to_string()));
                }
            };
            for x in r.x..r.right() {
                check(x, r.y);
                check(x, r.bottom() - 1);
            }
            for y in r.y..r.bottom() {
                check(r.x, y);
                check(r.right() - 1, y);
            }
            if let Some((x, y, s)) = hit.first() {
                out.push_finding(f(
                    "render-overflow",
                    format!(
                        "{} panel: {} border cell(s) are not border glyphs (text over the border), first at col {x} row {y}: “{s}”",
                        p.id.as_str(),
                        hit.len()
                    ),
                ));
            }
        }
    }
    out
}

trait PushFinding {
    fn push_finding(&mut self, x: Finding);
}
impl PushFinding for BTreeSet<Finding> {
    fn push_finding(&mut self, x: Finding) {
        self.insert(x);
    }
}

fn last_panic() -> String {
    LAST_PANIC.lock().map(|g| g.clone()).unwrap_or_default()
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let loc = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_default();
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "panic".to_string()
        };
        let text = format!("{msg} at {loc}");
        eprintln!("sweep: PANIC {text}");
        if let Ok(mut g) = LAST_PANIC.lock() {
            *g = text;
        }
    }));
}

// ---------------------------------------------------------------- the sweep

struct Opts {
    out: PathBuf,
    size: (u32, u32),
    scale: f32,
    budget: Duration,
    max_depth: usize,
    max_states: usize,
    gem: PathBuf,
    noops: String,
    /// The keys to a second root state, swept first (`--start`).
    start: Vec<KeyPress>,
}

impl Opts {
    fn parse(args: &[String]) -> Result<Opts, String> {
        let get = |flag: &str| {
            args.iter()
                .position(|a| a == flag)
                .and_then(|i| args.get(i + 1))
                .cloned()
        };
        let num = |flag: &str, default: usize| -> Result<usize, String> {
            match get(flag) {
                Some(v) => v.parse().map_err(|_| format!("{flag} needs a number")),
                None => Ok(default),
            }
        };
        let size = get("--size")
            .and_then(|s| {
                let (a, b) = s.split_once('x')?;
                Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?))
            })
            .unwrap_or((1440, 900));
        let noops = match get("--noops") {
            Some(p) => std::fs::read_to_string(&p).map_err(|e| format!("{p}: {e}"))?,
            None => include_str!("../tour/keysweep-noops.txt").to_string(),
        };
        Ok(Opts {
            out: PathBuf::from(get("--out").ok_or("--sweep needs --out DIR")?),
            size,
            scale: get("--scale")
                .and_then(|s| s.parse().ok())
                .filter(|s: &f32| *s > 0.0)
                .unwrap_or(1.5),
            budget: Duration::from_secs(num("--budget", 900)? as u64),
            max_depth: num("--max-depth", 7)?,
            max_states: num("--max-states", 500)?,
            gem: PathBuf::from(get("--gem").unwrap_or_else(|| "docs/gem".into())),
            noops,
            start: match get("--start") {
                Some(k) => KeySeq::parse(&k)
                    .map_err(|e| format!("--start: {e:?}"))?
                    .keys()
                    .to_vec(),
                None => Vec::new(),
            },
        })
    }
}

struct Sweep<'a> {
    opts: Opts,
    live: &'a Live,
    factory: TicketsFactory,
    codex: CodexFactory,
    theme: Theme,
    glyphs: Glyphs,
    cols: u16,
    rows: u16,
    size: [u32; 2],
    gpu: Option<Gpu>,
    model: Model,
    elapsed: u64,
    noops: Vec<NoopRule>,

    states: Vec<StateInfo>,
    issues: Vec<Issue>,
    issue_at: HashMap<String, usize>,
    rows_out: Vec<Row>,
    exercised: BTreeSet<String>,
    presses: u64,
    replays: u64,
    shots: usize,
    shots_by_kind: HashMap<&'static str, usize>,
    started: Instant,
    /// When the current walk must stop (the whole budget, or the start
    /// root's share of it).
    deadline: Instant,
    truncated: Option<String>,
    notes: Vec<String>,
}

impl<'a> Sweep<'a> {
    // ----- models

    fn fresh(&mut self) {
        let mut m = Model::new();
        for l in self.live.lenses() {
            if l.id() == "tickets" || l.id() == "codex" {
                continue; // the summary panel gives way to the full view; the Codex shares one link
            }
            if let Err(e) = m.install(l) {
                eprintln!("sweep: cannot install a lens: {e}");
            }
        }
        if let Err(e) = m.install(self.factory.lens()) {
            eprintln!("sweep: cannot install the tickets view: {e}");
        }
        if let Err(e) = m.install(self.codex.lens()) {
            eprintln!("sweep: cannot install the Codex view: {e}");
        }
        crate::boot_checks(&mut m, &self.theme, &self.glyphs, "sweep");
        m.update(Event::Gridd(flynnos_ui_core::GriddStatus::Running {
            version: "sweep".into(),
        }));
        m.update(Event::Tick { elapsed_ms: 10_000 });
        m.update(Event::Resize {
            cols: self.cols,
            rows: self.rows,
        });
        self.elapsed = 10_000;
        self.model = m;
    }

    fn send(&mut self, ev: Event) -> Press {
        let model = &mut self.model;
        let r = catch_unwind(AssertUnwindSafe(|| model.update(ev)));
        self.elapsed += 250;
        let t = self.elapsed;
        let model = &mut self.model;
        let ticked = catch_unwind(AssertUnwindSafe(|| {
            model.update(Event::Tick { elapsed_ms: t });
        }));
        match (r, ticked) {
            (Ok(effects), Ok(())) => Press {
                effects,
                panic: None,
            },
            (Err(_), _) | (_, Err(_)) => Press {
                effects: Vec::new(),
                panic: Some(last_panic()),
            },
        }
    }

    fn view(&mut self) -> Result<ViewModel, String> {
        let model = &self.model;
        catch_unwind(AssertUnwindSafe(|| model.view())).map_err(|_| last_panic())
    }

    /// The view-model with the toast cleared (what "changed" compares).
    fn view_nt(&mut self) -> Result<ViewModel, String> {
        let mut vm = self.view()?;
        vm.toast = None;
        Ok(vm)
    }

    fn sig_now(&mut self) -> Option<(String, String)> {
        let vm = self.view_nt().ok()?;
        Some(signature(&self.model, &vm))
    }

    // ----- screenshots and issues

    fn shoot(&mut self, kind: &'static str) -> Option<String> {
        let cap = if fails(kind) { 12 } else { 5 };
        let n = self.shots_by_kind.entry(kind).or_insert(0);
        if *n >= cap || self.shots >= 80 {
            return None;
        }
        let scale = self.opts.scale;
        let gpu = self.gpu.as_mut()?;
        let _ = std::fs::create_dir_all(self.opts.out.join("shots"));
        let name = format!("{:03}-{kind}", self.shots + 1);
        let path = self.opts.out.join("shots").join(format!("{name}.ppm"));
        let model = &mut self.model;
        let (theme, glyphs, size) = (&self.theme, &mut self.glyphs, self.size);
        let r = catch_unwind(AssertUnwindSafe(|| {
            crate::write_ppm(
                &gpu.device,
                &gpu.queue,
                &mut gpu.renderer,
                model,
                theme,
                glyphs,
                size,
                scale,
                &path.to_string_lossy(),
            )
        }))
        .unwrap_or_else(|_| Err("the renderer panicked".to_string()));
        match r {
            Ok(()) => {
                *self.shots_by_kind.entry(kind).or_insert(0) += 1;
                self.shots += 1;
                Some(format!("{name}.ppm"))
            }
            Err(e) => {
                eprintln!("sweep: screenshot failed: {e}");
                None
            }
        }
    }

    fn frame_lines(&mut self) -> Vec<String> {
        let Ok(vm) = self.view() else {
            return Vec::new();
        };
        let mut buf = Buffer::empty(Rect::new(0, 0, vm.cols.max(1), vm.rows.max(1)));
        let theme = &self.theme;
        let ok = catch_unwind(AssertUnwindSafe(|| {
            flynnos_ui_tui::render(&vm, theme, &mut buf);
        }));
        if ok.is_err() {
            return Vec::new();
        }
        flynnos_ui_tui::buffer_text(&buf)
    }

    #[allow(clippy::too_many_arguments)]
    fn issue(
        &mut self,
        kind: &'static str,
        state: &str,
        key: &str,
        action: &str,
        detail: String,
        with_frame: bool,
    ) {
        // one issue per thing wrong, with the states it was seen in
        let who = if kind == "crash" {
            ""
        } else if action.is_empty() {
            key
        } else {
            action
        };
        let id = format!("{kind}|{who}|{}", squash_digits(&detail));
        if let Some(&at) = self.issue_at.get(&id) {
            let i = &mut self.issues[at];
            i.count += 1;
            if i.also.len() < 6 && !i.also.iter().any(|s| s == state) && i.state != state {
                i.also.push(state.to_string());
            }
            return;
        }
        self.issue_at.insert(id, self.issues.len());
        let (shot, frame) = if with_frame {
            let shot = self.shoot(kind);
            let take = if fails(kind) || shot.is_some() || self.issues.len() < 60 {
                self.frame_lines()
            } else {
                Vec::new()
            };
            (shot, take)
        } else {
            (None, Vec::new())
        };
        self.issues.push(Issue {
            kind,
            state: state.to_string(),
            key: key.to_string(),
            action: action.to_string(),
            detail,
            items: Vec::new(),
            shot,
            frame,
            count: 1,
            also: Vec::new(),
        });
    }

    // ----- the walk

    fn replay(&mut self, node: &Node) -> bool {
        self.fresh();
        self.replays += 1;
        tap::drain();
        for k in &node.route {
            let p = self.send(Event::Key(*k));
            if p.panic.is_some() {
                return false;
            }
        }
        tap::drain();
        self.sig_now().is_some_and(|(_, sh)| sh == node.shape)
    }

    fn probes(&mut self, node: &Node) -> Vec<Probe> {
        let Ok(vm) = self.view_nt() else {
            return Vec::new();
        };
        let mut out: Vec<Probe> = Vec::new();
        let key = |s: &str| KeyPress::parse(s).expect("a literal key");
        match &vm.overlay {
            Some(OverlayVm::Palette { entries, .. }) => {
                for (label, keys) in [
                    ("esc", vec![key("esc")]),
                    ("⌘K (toggles)", vec![key("cmd-k")]),
                    ("down", vec![key("down")]),
                    ("up", vec![key("up")]),
                    ("tab", vec![key("tab")]),
                    ("shift-tab", vec![key("backtab")]),
                    ("^N", vec![key("ctrl-n")]),
                    ("^P", vec![key("ctrl-p")]),
                    ("backspace", vec![key("backspace")]),
                    ("type “tick”", "tick".chars().map(KeyPress::ch).collect()),
                    (
                        "type “zzzz” enter (no match)",
                        "zzzz"
                            .chars()
                            .map(KeyPress::ch)
                            .chain([key("enter")])
                            .collect(),
                    ),
                    ("enter (runs the first row)", vec![key("enter")]),
                    ("⌘Q (quit)", vec![key("cmd-q")]),
                ] {
                    let quit = label.contains("quit");
                    out.push(Probe {
                        label: label.into(),
                        action: if quit {
                            "ui.quit".into()
                        } else {
                            String::new()
                        },
                        act: Act::Keys(keys),
                        unbound: !quit,
                    });
                }
                let _ = entries;
            }
            _ if !vm.hints.is_empty() => {
                out.push(Probe {
                    label: "esc".into(),
                    action: String::new(),
                    act: Act::Keys(vec![key("esc")]),
                    unbound: true,
                });
                out.push(Probe {
                    label: "backspace".into(),
                    action: String::new(),
                    act: Act::Keys(vec![key("backspace")]),
                    unbound: true,
                });
                for h in vm.hints.iter() {
                    out.push(Probe {
                        label: format!("hint “{}”", h.label),
                        action: "ui.hints".into(),
                        act: Act::Keys(h.label.chars().map(KeyPress::ch).collect()),
                        unbound: false,
                    });
                }
                out.push(Probe {
                    label: "⌘Q (quit)".into(),
                    action: "ui.quit".into(),
                    act: Act::Keys(vec![key("cmd-q")]),
                    unbound: false,
                });
                out.push(Probe {
                    label: "no such hint “!”".into(),
                    action: String::new(),
                    act: Act::Keys(vec![KeyPress::ch('!')]),
                    unbound: true,
                });
            }
            Some(OverlayVm::WhichKey { prefix, entries }) => {
                for e in entries {
                    out.push(Probe {
                        label: format!("{prefix} {}", e.key),
                        action: e
                            .action
                            .as_ref()
                            .map(ToString::to_string)
                            .unwrap_or_default(),
                        act: Act::Keys(vec![e.key]),
                        unbound: e.action.is_none(),
                    });
                }
                for (label, k) in [("esc", "esc"), ("~ (not in the menu)", "~")] {
                    out.push(Probe {
                        label: format!("{prefix} {label}"),
                        action: String::new(),
                        act: Act::Keys(vec![key(k)]),
                        unbound: true,
                    });
                }
            }
            _ => {
                let km = self.model.keymap();
                let mut prefixes: BTreeSet<KeyPress> = BTreeSet::new();
                let mut bound: BTreeSet<KeyPress> = BTreeSet::new();
                for (seq, id) in km.iter() {
                    if seq.keys().len() > 1 {
                        prefixes.insert(seq.keys()[0]);
                    }
                    bound.insert(seq.keys()[0]);
                    out.push(Probe {
                        label: seq.to_string(),
                        action: id.to_string(),
                        act: Act::Keys(seq.keys().to_vec()),
                        unbound: false,
                    });
                }
                for p in prefixes {
                    out.push(Probe {
                        label: format!("{p} (menu)"),
                        action: String::new(),
                        act: Act::Keys(vec![p]),
                        unbound: false,
                    });
                }
                // every row of the ⌘K palette, run through the palette
                let rows = self.model.palette("");
                for (i, e) in rows.iter().enumerate() {
                    if node.depth > PALETTE_ALL_DEPTH && !e.keys.is_empty() {
                        continue;
                    }
                    let mut keys = vec![key("cmd-k")];
                    keys.extend(std::iter::repeat_n(key("down"), i));
                    keys.push(key("enter"));
                    out.push(Probe {
                        label: format!("⌘K ▸ {}", short(&e.title, 40)),
                        action: e.id.to_string(),
                        act: Act::Keys(keys),
                        unbound: false,
                    });
                }
                for k in PROBE_KEYS {
                    let kp = key(k);
                    if bound.contains(&kp) {
                        continue;
                    }
                    out.push(Probe {
                        label: format!("(probe) {kp}"),
                        action: String::new(),
                        act: Act::Keys(vec![kp]),
                        unbound: true,
                    });
                }
                out.push(Probe {
                    label: "(probe) paste".into(),
                    action: String::new(),
                    act: Act::Paste(PASTE_PROBE.into()),
                    unbound: true,
                });
                // the viewer's multi-key routes: a search, an edit that is
                // saved, one that is thrown away, paging and zoom to the ends
                if matches!(
                    &vm.overlay,
                    Some(OverlayVm::Lens {
                        body: Some(Body::Viewer(_)),
                        ..
                    })
                ) {
                    for (label, seq) in VIEWER_ROUTES {
                        if let Ok(k) = KeySeq::parse(seq) {
                            out.push(Probe {
                                label: format!("(viewer) {label}"),
                                action: String::new(),
                                act: Act::Keys(k.keys().to_vec()),
                                unbound: true,
                            });
                        }
                    }
                }
            }
        }
        out.push(Probe {
            label: "esc ×N (close everything)".into(),
            action: String::new(),
            act: Act::EscChain,
            unbound: true,
        });
        out
    }

    fn allowed_noop(&self, action: &str, state: &str) -> Option<&str> {
        self.noops
            .iter()
            .find(|r| {
                glob(&r.action, action)
                    && (r.state.is_empty()
                        || match r.state.strip_prefix('^') {
                            Some(p) => state.starts_with(p),
                            None => state.contains(&r.state),
                        })
            })
            .map(|r| r.why.as_str())
    }

    /// Presses one probe from the current (replayed) state. Returns the
    /// state it landed in and whether the model is still the node's state
    /// (so the next probe can start without a replay).
    fn run_probe(
        &mut self,
        node: &Node,
        probe: &Probe,
        pre: &BTreeSet<Finding>,
    ) -> (Option<(String, String)>, bool) {
        self.presses += 1;
        let Ok(before) = self.view_nt() else {
            self.issue(
                "crash",
                &self.states[node.idx].sig.clone(),
                &probe.label,
                &probe.action,
                format!("view panicked before the key: {}", last_panic()),
                false,
            );
            return (None, false);
        };
        let msgs0 = self.model.messages().len();
        let calls0 = tap::calls();
        tap::drain();
        let state_name = self.states[node.idx].sig.clone();
        let mut effects: Vec<Effect> = Vec::new();
        let mut panicked: Option<String> = None;
        let mut esc_note = String::new();
        match &probe.act {
            Act::Keys(keys) => {
                for k in keys {
                    let p = self.send(Event::Key(*k));
                    effects.extend(p.effects);
                    if p.panic.is_some() {
                        panicked = p.panic;
                        break;
                    }
                }
            }
            Act::Paste(text) => {
                let p = self.send(Event::Paste(text.clone()));
                effects.extend(p.effects);
                panicked = p.panic;
            }
            Act::EscChain => {
                let max = before_overlay_depth(&self.model) + 4;
                let esc = KeyPress::parse("esc").expect("esc");
                let mut n = 0;
                loop {
                    let clean = self
                        .view_nt()
                        .map(|v| is_clean(&self.model, &v))
                        .unwrap_or(true);
                    if clean || n >= max {
                        break;
                    }
                    let p = self.send(Event::Key(esc));
                    effects.extend(p.effects);
                    n += 1;
                    if p.panic.is_some() {
                        panicked = p.panic;
                        break;
                    }
                    // an empty pop-up in the middle of closing
                    if let Ok(v) = self.view_nt() {
                        for fd in frame_findings(&self.model, &v, &self.theme) {
                            if fd.kind == "empty-overlay" && !pre.contains(&fd) {
                                esc_note = format!("{} (after esc #{n})", fd.detail);
                            }
                        }
                    }
                }
                esc_note = if esc_note.is_empty() {
                    format!("{n} esc")
                } else {
                    esc_note
                };
            }
        }
        let faults = tap::drain();
        let calls = tap::calls() - calls0;
        let mut flags: Vec<&'static str> = Vec::new();
        let mut result;
        let mut findings: BTreeSet<Finding> = BTreeSet::new();

        if let Some(msg) = panicked {
            findings.insert(f("crash", format!("panic in update: {msg}")));
            result = "CRASH".to_string();
            flags.push("crash");
            self.finish_probe(node, probe, &state_name, &findings, &faults, true);
            self.push_row(node, probe, result, flags);
            return (None, false);
        }
        let after = match self.view_nt() {
            Ok(v) => v,
            Err(msg) => {
                findings.insert(f("crash", format!("panic in view: {msg}")));
                self.finish_probe(node, probe, &state_name, &findings, &faults, true);
                self.push_row(node, probe, "CRASH".into(), vec!["crash"]);
                return (None, false);
            }
        };
        let (sig, shape) = signature(&self.model, &after);
        let all_after = frame_findings(&self.model, &after, &self.theme);
        for fd in all_after {
            if !pre.contains(&fd) {
                findings.insert(fd);
            }
        }
        let new_msgs: Vec<String> =
            self.model.messages()[msgs0.min(self.model.messages().len())..].to_vec();
        let changed = after != before;
        let moved = sig != state_name;
        let effect_note = effects
            .iter()
            .map(|e| match e {
                Effect::Quit => "quit".to_string(),
                Effect::TerminalOpen => "terminal open".to_string(),
                Effect::TerminalClose => "terminal close".to_string(),
                Effect::TerminalKey(_) => "terminal key".to_string(),
            })
            .collect::<Vec<_>>()
            .join(", ");
        result = if moved {
            format!("→ {sig}")
        } else if changed {
            "changed".to_string()
        } else {
            String::new()
        };
        if !new_msgs.is_empty() {
            let m = short(new_msgs.last().map(String::as_str).unwrap_or(""), 70);
            result = if result.is_empty() {
                format!("message: {m}")
            } else {
                format!("{result}; message: {m}")
            };
        }
        if !effect_note.is_empty() {
            result = if result.is_empty() {
                format!("effect: {effect_note}")
            } else {
                format!("{result}; effect: {effect_note}")
            };
        }
        if calls > 0 && result.is_empty() {
            result = format!("server call ×{calls}");
        }
        if matches!(probe.act, Act::EscChain) {
            result = if result.is_empty() {
                esc_note.clone()
            } else {
                format!("{result}; {esc_note}")
            };
            let clean = is_clean(&self.model, &after);
            if !clean {
                findings.insert(f(
                    "overlay-stuck",
                    format!(
                        "esc ×{} did not close everything; still in {sig}",
                        esc_note.split(' ').next().unwrap_or("?")
                    ),
                ));
            }
        }
        // a bound key that did nothing
        let did_nothing = !changed && new_msgs.is_empty() && effects.is_empty() && calls == 0;
        if did_nothing && !probe.unbound && !matches!(probe.act, Act::EscChain) {
            if self.allowed_noop(&probe.action, &state_name).is_some() {
                result = "no-op (intended)".into();
            } else {
                result = "no-op".into();
                findings.insert(f(
                    "no-op",
                    format!(
                        "{} is bound but nothing changed, no message, no server call",
                        probe.label
                    ),
                ));
            }
        } else if did_nothing && result.is_empty() {
            result = "no effect".into();
        }
        // effects the action promises
        match probe.action.as_str() {
            "ui.quit" if !effects.contains(&Effect::Quit) => {
                findings.insert(f("no-op", "⌘Q did not ask to quit"));
            }
            "ui.terminal"
                if !effects
                    .iter()
                    .any(|e| matches!(e, Effect::TerminalOpen | Effect::TerminalClose)) =>
            {
                findings.insert(f("no-op", "⌘T did not open or close the terminal"));
            }
            _ => {}
        }
        if probe.label.ends_with("(menu)") && self.states[node.idx].sig.find('▸').is_none() {
            let ok = matches!(&after.overlay, Some(OverlayVm::WhichKey { entries, .. }) if !entries.is_empty());
            if !ok {
                findings.insert(f(
                    "empty-overlay",
                    format!("{} did not open a menu with entries", probe.label),
                ));
            }
        }
        if !faults.is_empty() {
            flags.push("server");
        }
        if findings.iter().any(|x| x.kind == "error-banner") {
            flags.push("error");
        }
        if findings.iter().any(|x| x.kind.starts_with("render")) {
            flags.push("render");
        }
        if findings.iter().any(|x| x.kind == "no-op") {
            flags.push("no-op");
        }
        if findings
            .iter()
            .any(|x| matches!(x.kind, "focus-lost" | "empty-overlay" | "overlay-stuck"))
        {
            flags.push("ui");
        }
        let _ = effects;
        self.finish_probe(node, probe, &state_name, &findings, &faults, false);
        if !probe.action.is_empty() {
            self.exercised.insert(probe.action.clone());
        }
        self.push_row(node, probe, result, flags);
        // the walk: a state not seen before
        let pristine = !changed && calls == 0 && !matches!(probe.act, Act::EscChain);
        (Some((sig, shape)), pristine)
    }

    fn push_row(&mut self, node: &Node, probe: &Probe, result: String, flags: Vec<&'static str>) {
        self.rows_out.push(Row {
            state: node.idx,
            key: probe.label.clone(),
            action: probe.action.clone(),
            result,
            flags,
        });
    }

    fn finish_probe(
        &mut self,
        node: &Node,
        probe: &Probe,
        state: &str,
        findings: &BTreeSet<Finding>,
        faults: &[tap::Fault],
        _crashed: bool,
    ) {
        let _ = node;
        for fd in findings {
            self.issue(
                fd.kind,
                state,
                &probe.label,
                &probe.action,
                fd.detail.clone(),
                true,
            );
        }
        for fault in faults {
            let kind = if FATAL_CODES.contains(&fault.code.as_str()) {
                "server-error"
            } else {
                "server-refused"
            };
            self.issue(
                kind,
                state,
                &probe.label,
                &probe.action,
                format!(
                    "{} refused: {}: {}",
                    fault.tool,
                    fault.code,
                    short(&fault.message, 140)
                ),
                true,
            );
        }
    }

    fn over_budget(&self) -> bool {
        Instant::now() >= self.deadline
    }

    /// The walk: the `--start` root first, with its reserved share of the
    /// time and the state cap, then the main view with the rest.
    fn explore(&mut self) {
        let end = self.started + self.opts.budget;
        let cap = self.opts.max_states;
        if !self.opts.start.is_empty() {
            self.deadline = (self.started + self.opts.budget / 4).min(end);
            let start = self.opts.start.clone();
            self.explore_from(start, cap / 4);
            if self.truncated.take().is_some() {
                self.notes
                    .push("the --start walk used all of its reserved share".into());
            }
        }
        self.deadline = end;
        self.explore_from(Vec::new(), cap);
    }

    fn explore_from(&mut self, root: Vec<KeyPress>, max_states: usize) {
        let base = self.states.len();
        self.fresh();
        for k in &root {
            if self.send(Event::Key(*k)).panic.is_some() {
                self.notes.push("the --start keys crash the UI".into());
                return;
            }
        }
        let Some((root_sig, root_shape)) = self.sig_now() else {
            self.notes.push("the root view could not be drawn".into());
            return;
        };
        if !root.is_empty() {
            eprintln!("sweep: --start root: {root_sig}");
        }
        self.states.push(StateInfo {
            sig: root_sig.clone(),
            route: root.clone(),
            depth: 0,
            keys: 0,
            lost: false,
        });
        let mut seen: HashSet<String> = HashSet::from([root_sig.clone()]);
        let mut shapes: HashMap<String, usize> = HashMap::from([(root_shape.clone(), 1)]);
        let mut queue: VecDeque<Node> = VecDeque::from([Node {
            idx: base,
            sig: root_sig,
            shape: root_shape,
            route: root,
            depth: 0,
        }]);
        let mut done = 0usize;
        while let Some(node) = queue.pop_front() {
            if self.over_budget() {
                self.truncated = Some(format!(
                    "the time budget ({} s) ran out with {} state(s) not swept",
                    self.opts.budget.as_secs(),
                    queue.len() + 1
                ));
                break;
            }
            done += 1;
            if done % 10 == 1 {
                eprintln!(
                    "sweep: state {done} of {} · {} presses · {} issue(s) · {:.0}s · {}",
                    self.states.len(),
                    self.presses,
                    self.issues.len(),
                    self.started.elapsed().as_secs_f32(),
                    node.sig
                );
            }
            if !self.replay(&node) {
                self.states[node.idx].lost = true;
                self.notes.push(format!(
                    "state “{}” could not be reached again by `{}` (the ledger changed under it); not swept",
                    node.sig,
                    node.route.iter().map(ToString::to_string).collect::<Vec<_>>().join(" ")
                ));
                continue;
            }
            let probes = self.probes(&node);
            let pre = match self.view_nt() {
                Ok(vm) => frame_findings(&self.model, &vm, &self.theme),
                Err(_) => BTreeSet::new(),
            };
            // problems the state itself shows are reported once, against the key that led here
            for fd in &pre {
                let key = node
                    .route
                    .last()
                    .map(ToString::to_string)
                    .unwrap_or_default();
                let sig = node.sig.clone();
                self.issue(fd.kind, &sig, &key, "", fd.detail.clone(), true);
            }
            if let Some(c) = pre.iter().find(|x| x.kind == "crash") {
                self.notes.push(format!(
                    "state “{}” crashes on its own ({}); its keys were not swept",
                    node.sig, c.detail
                ));
                continue;
            }
            self.states[node.idx].keys = probes.len();
            let mut live_state = true;
            for probe in &probes {
                if self.over_budget() {
                    break;
                }
                if !live_state && !self.replay(&node) {
                    self.notes.push(format!("lost state “{}” midway", node.sig));
                    break;
                }
                let (landed, pristine) = self.run_probe(&node, probe, &pre);
                live_state = pristine;
                if let Some((sig, shape)) = landed {
                    let route_keys = match &probe.act {
                        Act::Keys(k) => Some(k.clone()),
                        _ => None,
                    };
                    let transient = |x: &str| {
                        ["▸ help", "▸ terminal", "▸ hints", "▸ palette", "▸ menu"]
                            .iter()
                            .any(|t| x.contains(t))
                    };
                    // help, terminal, hints, palette and menus are swept once, from the
                    // plain states, not on top of every dialog
                    let skip = transient(&shape) && node.shape.contains('▸');
                    if let Some(keys) = route_keys
                        && !skip
                        && !seen.contains(&sig)
                        && node.depth < self.opts.max_depth
                        && self.states.len() - base < max_states
                        && *shapes.get(&shape).unwrap_or(&0) < PER_SHAPE
                    {
                        seen.insert(sig.clone());
                        *shapes.entry(shape.clone()).or_insert(0) += 1;
                        let mut route = node.route.clone();
                        route.extend(keys);
                        let idx = self.states.len();
                        self.states.push(StateInfo {
                            sig: sig.clone(),
                            route: route.clone(),
                            depth: node.depth + 1,
                            keys: 0,
                            lost: false,
                        });
                        queue.push_back(Node {
                            idx,
                            sig,
                            shape: shape.clone(),
                            route,
                            depth: node.depth + 1,
                        });
                    } else if !seen.contains(&sig)
                        && self.truncated.is_none()
                        && node.depth >= self.opts.max_depth
                    {
                        // not an error: just how deep the walk goes
                    }
                }
            }
        }
        if self.states.len() - base >= max_states && self.truncated.is_none() {
            self.truncated = Some(format!(
                "the state cap ({max_states}) was reached; deeper states were not added"
            ));
        }
    }

    // ----- scenarios

    /// ⌘T with a (stub) live session: every key goes to the session except ⌘T and ⌘Q.
    fn terminal_scenario(&mut self) {
        let idx = self.states.len();
        self.states.push(StateInfo {
            sig: "terminal with a live session (stub)".into(),
            route: vec![KeyPress::parse("cmd-t").expect("key")],
            depth: 1,
            keys: 0,
            lost: false,
        });
        let node = Node {
            idx,
            sig: String::new(),
            shape: String::new(),
            route: vec![KeyPress::parse("cmd-t").expect("key")],
            depth: 1,
        };
        let stub = TerminalVm {
            title: "flynn@sweep".into(),
            lines: Vec::new(),
            cursor: None,
            live: true,
            status: "stub".into(),
        };
        let mut keys: Vec<String> = Vec::new();
        self.fresh();
        for (seq, _) in self.model.keymap().iter() {
            keys.extend(seq.keys().iter().map(ToString::to_string));
        }
        let mut list: Vec<KeyPress> = PROBE_KEYS
            .iter()
            .chain(["esc", "space", "?", "f", "ctrl-w"].iter())
            .map(|k| KeyPress::parse(k).expect("key"))
            .collect();
        for (seq, _) in self.model.keymap().iter() {
            list.extend(seq.keys().iter().copied());
        }
        list.sort();
        list.dedup();
        let state = self.states[idx].sig.clone();
        for k in list {
            self.fresh();
            let open = self.send(Event::Key(KeyPress::parse("cmd-t").expect("key")));
            if open.effects != vec![Effect::TerminalOpen] {
                self.issue(
                    "no-op",
                    &state,
                    "⌘T",
                    "ui.terminal",
                    format!("⌘T gave {:?}, not TerminalOpen", open.effects),
                    true,
                );
                return;
            }
            self.send(Event::Terminal(Some(stub.clone())));
            let label = k.to_string();
            let p = self.send(Event::Key(k));
            self.presses += 1;
            let want: Vec<Effect> = match label.as_str() {
                "⌘T" => vec![Effect::TerminalClose],
                "⌘Q" => vec![Effect::Quit],
                _ => vec![Effect::TerminalKey(k)],
            };
            let (result, flags): (String, Vec<&'static str>) = if let Some(m) = &p.panic {
                self.issue(
                    "crash",
                    &state,
                    &label,
                    "",
                    format!("panic with a live terminal: {m}"),
                    true,
                );
                ("CRASH".into(), vec!["crash"])
            } else if p.effects != want {
                self.issue(
                    "terminal-keys",
                    &state,
                    &label,
                    "",
                    format!(
                        "with a live terminal {label} gave {:?}, expected {:?}",
                        p.effects, want
                    ),
                    true,
                );
                (format!("{:?}", p.effects), vec!["ui"])
            } else {
                (format!("{:?}", want[0]), vec![])
            };
            self.rows_out.push(Row {
                state: idx,
                key: label,
                action: String::new(),
                result,
                flags,
            });
        }
        let _ = (node, keys);
    }

    // ----- static checks

    fn gem_checks(&mut self) {
        self.fresh();
        let reg_ids: Vec<(String, Vec<KeySeq>)> = self
            .model
            .registry()
            .iter()
            .map(|a| (a.id.to_string(), a.keys.clone()))
            .collect();
        // what gem-check enumerates: the main-view lenses over an unconnected state
        let mut gm = Model::new();
        for l in portal_live::registry_lenses() {
            let _ = gm.install(l);
        }
        let seen_by_gem: BTreeSet<String> =
            gm.registry().iter().map(|a| a.id.to_string()).collect();

        let dir = self.opts.gem.join("ui-action");
        let mut missing = Vec::new();
        let mut stubs = Vec::new();
        for (id, _) in &reg_ids {
            let p = dir.join(format!("{}.md", slug(id)));
            match std::fs::read_to_string(&p) {
                Err(_) => missing.push(id.clone()),
                Ok(t) if t.contains("TODO: write") => stubs.push(id.clone()),
                Ok(_) => {}
            }
        }
        let not_seen: Vec<String> = reg_ids
            .iter()
            .map(|(i, _)| i.clone())
            .filter(|i| !seen_by_gem.contains(i))
            .collect();
        if !self.opts.gem.is_dir() {
            self.notes.push(format!(
                "GEM pages not checked: {} is not a folder",
                self.opts.gem.display()
            ));
            return;
        }
        // the per-action pages were removed with the old app's GEM pages
        // (FT-700): with no folder there is nothing to compare, not a page
        // missing for every action
        if !dir.is_dir() {
            self.notes.push(format!(
                "GEM action pages not checked: {} is not a folder",
                dir.display()
            ));
            return;
        }
        if !missing.is_empty() {
            let mut i = Issue {
                kind: "gem-missing",
                state: "static".into(),
                key: String::new(),
                action: String::new(),
                detail: format!(
                    "{} of {} registered actions have no GEM page in docs/gem/ui-action; {} of those are actions `gem-check` never enumerates (it installs the summary tickets panel, not the full tickets view): {}",
                    missing.len(),
                    reg_ids.len(),
                    missing.iter().filter(|m| not_seen.contains(m)).count(),
                    short(
                        &missing
                            .iter()
                            .take(6)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", "),
                        120
                    )
                ),
                items: missing,
                shot: None,
                frame: Vec::new(),
                count: 1,
                also: Vec::new(),
            };
            i.detail.push_str(" …");
            self.issues.push(i);
        }
        if !stubs.is_empty() {
            self.issues.push(Issue {
                kind: "gem-stub",
                state: "static".into(),
                key: String::new(),
                action: String::new(),
                detail: format!(
                    "{} action page(s) are still stubs (`TODO: write`)",
                    stubs.len()
                ),
                items: stubs,
                shot: None,
                frame: Vec::new(),
                count: 1,
                also: Vec::new(),
            });
        }
        // pages that name keys nothing is bound to
        let bound: BTreeSet<KeySeq> = reg_ids
            .iter()
            .flat_map(|(_, k)| k.iter().cloned())
            .collect();
        let mut named = Vec::new();
        for sub in ["ui-action", "ui-screen", "ui-lens"] {
            let Ok(rd) = std::fs::read_dir(self.opts.gem.join(sub)) else {
                continue;
            };
            let mut files: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
            files.sort();
            for p in files {
                let Ok(text) = std::fs::read_to_string(&p) else {
                    continue;
                };
                for tok in gem_key_tokens(&text) {
                    if let Ok(seq) = KeySeq::parse(&tok)
                        && !bound.contains(&seq)
                    {
                        named.push(format!(
                            "{}/{}: `{tok}`",
                            sub,
                            p.file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_default()
                        ));
                    }
                }
            }
        }
        if !named.is_empty() {
            self.issues.push(Issue {
                kind: "gem-unbound-key",
                state: "static".into(),
                key: String::new(),
                action: String::new(),
                detail: format!(
                    "{} GEM page mention(s) name a key that nothing is bound to: {}",
                    named.len(),
                    short(&named.join("; "), 200)
                ),
                items: named,
                shot: None,
                frame: Vec::new(),
                count: 1,
                also: Vec::new(),
            });
        }
        // the pages' ids that are not registered at all
        let ids: BTreeSet<String> = reg_ids.iter().map(|(i, _)| slug(i)).collect();
        if let Ok(rd) = std::fs::read_dir(&dir) {
            let orphans: Vec<String> = rd
                .filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().to_str().map(str::to_string))
                .filter_map(|n| n.strip_suffix(".md").map(str::to_string))
                .filter(|n| !ids.contains(n))
                .collect();
            if !orphans.is_empty() {
                self.issues.push(Issue {
                    kind: "gem-orphan",
                    state: "static".into(),
                    key: String::new(),
                    action: String::new(),
                    detail: format!(
                        "{} GEM action page(s) match no registered action: {}",
                        orphans.len(),
                        short(&orphans.join(", "), 160)
                    ),
                    items: orphans,
                    shot: None,
                    frame: Vec::new(),
                    count: 1,
                    also: Vec::new(),
                });
            }
        }
    }

    fn coverage(&mut self) {
        let all: Vec<(String, String)> = self
            .model
            .registry()
            .iter()
            .map(|a| (a.id.to_string(), a.scope.to_string()))
            .collect();
        let missing: Vec<String> = all
            .iter()
            .filter(|(id, _)| !self.exercised.contains(id))
            .map(|(id, scope)| format!("{id} ({scope})"))
            .collect();
        if !missing.is_empty() {
            self.issues.push(Issue {
                kind: "not-exercised",
                state: "coverage".into(),
                key: String::new(),
                action: String::new(),
                detail: format!(
                    "{} of {} actions were never run by the sweep (their state was not reached: {})",
                    missing.len(),
                    all.len(),
                    short(&missing.iter().take(8).cloned().collect::<Vec<_>>().join(", "), 200)
                ),
                items: missing,
                shot: None,
                frame: Vec::new(),
                count: 1,
                also: Vec::new(),
            });
        }
    }
}

fn before_overlay_depth(model: &Model) -> usize {
    model.overlays().len()
}

// ---------------------------------------------------------------- reports

fn md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

impl Sweep<'_> {
    fn failing(&self) -> usize {
        self.issues.iter().filter(|i| fails(i.kind)).count()
    }

    fn markdown(&self, total_actions: usize) -> String {
        let mut o = String::new();
        let failing = self.failing();
        o.push_str("### PORTAL key sweep\n\n");
        o.push_str(&format!(
            "**{}** · {} state(s) swept · {} key press(es) · {} replay(s) · {} registered action(s) ({} never run) · {:.0} s\n\n",
            if failing == 0 { "PASS (no crashes, no UI-caused server errors)" } else { "FAIL" },
            self.states.iter().filter(|s| !s.lost).count(),
            self.presses,
            self.replays,
            total_actions,
            self.issues.iter().find(|i| i.kind == "not-exercised").map_or(0, |i| i.items.len()),
            self.started.elapsed().as_secs_f32()
        ));
        if let Some(t) = &self.truncated {
            o.push_str(&format!("> Truncated: {t}.\n\n"));
        }
        if self.gpu.is_none() {
            o.push_str(
                "> No GPU: issues have the frame as text in `report.json`, no screenshots.\n\n",
            );
        }
        o.push_str("Only crashes and UI-caused server errors fail the job; everything else is reported.\n\n");

        // issues first
        let mut by_kind: BTreeMap<&str, Vec<&Issue>> = BTreeMap::new();
        for i in &self.issues {
            by_kind.entry(i.kind).or_default().push(i);
        }
        let order = [
            "crash",
            "server-error",
            "server-refused",
            "error-banner",
            "focus-lost",
            "empty-overlay",
            "overlay-stuck",
            "render-garbage",
            "render-overflow",
            "render-clipped",
            "row-truncated",
            "terminal-keys",
            "no-op",
            "gem-missing",
            "gem-unbound-key",
            "gem-orphan",
            "gem-stub",
            "not-exercised",
        ];
        o.push_str(&format!("#### Issues ({})\n\n", self.issues.len()));
        if self.issues.is_empty() {
            o.push_str("None.\n\n");
        } else {
            o.push_str("| kind | count | fails the job |\n|---|---|---|\n");
            let mut kinds: Vec<&&str> = by_kind.keys().collect();
            kinds.sort_by_key(|k| order.iter().position(|x| *x == **k).unwrap_or(99));
            for k in &kinds {
                o.push_str(&format!(
                    "| {k} | {} | {} |\n",
                    by_kind[**k].len(),
                    if fails(k) { "yes" } else { "no" }
                ));
            }
            o.push('\n');
            o.push_str("| kind | state | key | detail | frame |\n|---|---|---|---|---|\n");
            for k in &kinds {
                for i in by_kind[**k].iter().take(25) {
                    o.push_str(&format!(
                        "| {} | {} | {} | {} | {} |\n",
                        i.kind,
                        md_cell(&i.state),
                        md_cell(&format!("`{}`", i.key)),
                        md_cell(&format!(
                            "{}{}",
                            short(&i.detail, 260),
                            if i.count > 1 {
                                format!(" (×{})", i.count)
                            } else {
                                String::new()
                            }
                        )),
                        i.shot
                            .as_deref()
                            .map(|s| s.replace(".ppm", ".png"))
                            .unwrap_or_default()
                    ));
                }
                if by_kind[**k].len() > 25 {
                    o.push_str(&format!(
                        "| {} | … | | {} more in report.json | |\n",
                        k,
                        by_kind[**k].len() - 25
                    ));
                }
            }
            o.push('\n');
        }
        if !self.notes.is_empty() {
            o.push_str("#### Notes\n\n");
            for n in self.notes.iter().take(30) {
                o.push_str(&format!("- {}\n", md_cell(n)));
            }
            o.push('\n');
        }

        // state x key -> result
        o.push_str("#### State × key → result\n\nEach state lists its keys by result. The whole table is in `report.json`.\n\n");
        let mut per_state: BTreeMap<usize, Vec<&Row>> = BTreeMap::new();
        for r in &self.rows_out {
            per_state.entry(r.state).or_default().push(r);
        }
        for (idx, rows) in &per_state {
            let st = &self.states[*idx];
            o.push_str(&format!(
                "<details><summary><b>{}</b> · {} key(s){}</summary>\n\nreached by `{}`\n\n| result | keys |\n|---|---|\n",
                md_cell(&st.sig),
                rows.len(),
                {
                    let bad = rows.iter().filter(|r| !r.flags.is_empty()).count();
                    if bad > 0 { format!(" · {bad} flagged") } else { String::new() }
                },
                st.route.iter().map(ToString::to_string).collect::<Vec<_>>().join(" ")
            ));
            let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for r in rows {
                let head = if r.result.starts_with("→ ") {
                    "→ opens another state".to_string()
                } else if r.result.starts_with("message") {
                    "message".to_string()
                } else {
                    r.result.split(';').next().unwrap_or("").to_string()
                };
                let mut label = format!("`{}`", r.key);
                if !r.flags.is_empty() {
                    label.push_str(&format!(" **[{}]**", r.flags.join(",")));
                }
                groups.entry(head).or_default().push(label);
            }
            for (head, keys) in groups {
                o.push_str(&format!(
                    "| {} | {} |\n",
                    md_cell(&short(&head, 60)),
                    md_cell(&keys.join(" "))
                ));
            }
            o.push_str("\n</details>\n\n");
            if o.len() > 900_000 {
                o.push_str("(summary cut here: the rest is in report.json)\n");
                break;
            }
        }
        o
    }

    fn json(&self, total_actions: usize) -> Value {
        let issue = |i: &Issue| {
            json!({
                "kind": i.kind,
                "fails_job": fails(i.kind),
                "state": i.state,
                "key": i.key,
                "action": i.action,
                "detail": i.detail,
                "seen_times": i.count,
                "also_in_states": i.also,
                "items": i.items,
                "screenshot": i.shot,
                "frame": i.frame,
            })
        };
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for i in &self.issues {
            *counts.entry(i.kind).or_default() += 1;
        }
        json!({
            "summary": {
                "pass": self.failing() == 0,
                "failing_issues": self.failing(),
                "issues_by_kind": counts,
                "states": self.states.iter().filter(|s| !s.lost).count(),
                "presses": self.presses,
                "replays": self.replays,
                "registered_actions": total_actions,
                "seconds": self.started.elapsed().as_secs(),
                "truncated": self.truncated,
                "gpu": self.gpu.is_some(),
                "size": [self.cols, self.rows],
            },
            "issues": self.issues.iter().map(issue).collect::<Vec<_>>(),
            "notes": self.notes,
            "states": self.states.iter().map(|s| json!({
                "state": s.sig,
                "route": s.route.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "depth": s.depth,
                "keys": s.keys,
                "reachable_again": !s.lost,
            })).collect::<Vec<_>>(),
            "results": self.rows_out.iter().map(|r| json!({
                "state": self.states[r.state].sig,
                "key": r.key,
                "action": r.action,
                "result": r.result,
                "flags": r.flags,
            })).collect::<Vec<_>>(),
            "exercised_actions": self.exercised,
        })
    }
}

// ---------------------------------------------------------------- entry

fn try_gpu() -> Option<Gpu> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .ok()?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
    let renderer = Renderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    Some(Gpu {
        device,
        queue,
        renderer,
    })
}

/// Refuses a connector whose `--data` ledger is not under a temp dir.
fn ensure_temp_ledger(args: &[String]) -> Result<(), String> {
    let data = args
        .iter()
        .position(|a| a == "--data")
        .and_then(|i| args.get(i + 1))
        .ok_or("the connector has no --data PATH: the sweep only runs on a temporary ledger")?;
    let mut roots = vec![std::env::temp_dir()];
    if let Ok(r) = std::env::var("RUNNER_TEMP")
        && !r.is_empty()
    {
        roots.push(PathBuf::from(r));
    }
    if ledger_under(Path::new(data), &roots) {
        Ok(())
    } else {
        Err(format!(
            "the ledger {data} is not under the temp dir or $RUNNER_TEMP: the sweep writes to it, so it refuses"
        ))
    }
}

/// True when `data` (a file that may not exist yet) is inside one of `roots`,
/// after resolving links and `..`.
fn ledger_under(data: &Path, roots: &[PathBuf]) -> bool {
    let resolve = |p: &Path| -> Option<PathBuf> {
        // the file's folder must exist; the file itself may not
        let dir = p.parent()?;
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        };
        Some(dir.canonicalize().ok()?.join(p.file_name()?))
    };
    let Some(d) = resolve(data) else {
        return false;
    };
    roots
        .iter()
        .filter_map(|r| r.canonicalize().ok())
        .any(|r| d.starts_with(&r) && d != r)
}

/// Runs the sweep. The exit code: 0 clean, 1 crashes or UI-caused server
/// errors, 2 could not run.
pub fn run(args: &[String]) -> i32 {
    match run_inner(args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("portal: sweep: {e}");
            2
        }
    }
}

fn run_inner(args: &[String]) -> Result<i32, String> {
    let opts = Opts::parse(args)?;
    install_panic_hook();
    std::fs::create_dir_all(&opts.out).map_err(|e| format!("{}: {e}", opts.out.display()))?;
    tap::enable();

    // The sweep presses Enter on commit, comment, close and save: it may only
    // ever talk to a throwaway ledger. No --config means no sweep (the default
    // would be the user's real config), and the connector's --data file must
    // sit under the OS temp dir or $RUNNER_TEMP.
    if !args.iter().any(|a| a == "--config") {
        return Err("--sweep needs an explicit --config pointing at a temporary ledger".into());
    }
    let cfg = crate::load_live_config(args);
    if let Some(c) = &cfg.arcade {
        ensure_temp_ledger(&c.spawn.args)?;
    }
    let Some(arcade) = cfg.arcade.clone() else {
        return Err(
            "no [connectors.arcade] in the config: the sweep needs a real flynnos-mcp".into(),
        );
    };
    let live = Live::start(cfg.arcade);
    // wait for the link: the sweep is only worth running against the real server
    let up = Instant::now();
    loop {
        if live.take_full_tickets().is_some() {
            break;
        }
        if up.elapsed() > Duration::from_secs(60) {
            return Err("ARCADE did not answer within 60 s".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // let the panels' first reads land
    std::thread::sleep(Duration::from_millis(1500));

    let theme = Theme::field_kit();
    let mut glyphs = Glyphs::new(28.0);
    let factory = TicketsFactory::new(arcade.spawn.clone());
    // start states the walk cannot reach on an empty ledger: an article with
    // claims, a link, two versions and a related article (the Codex pop-ups)
    let codex = CodexFactory::new(arcade.spawn.clone());
    if let Err(e) = codex.seed() {
        eprintln!("sweep: could not seed the Codex ({e}); its article pop-ups are not swept");
    }
    let size = [
        (opts.size.0 as f32 * opts.scale).round().max(1.0) as u32,
        (opts.size.1 as f32 * opts.scale).round().max(1.0) as u32,
    ];
    let mut sw = Sweep {
        noops: parse_noops(&opts.noops),
        opts,
        live: &live,
        factory,
        codex,
        theme,
        glyphs: Glyphs::new(28.0),
        cols: 120,
        rows: 36,
        size,
        gpu: try_gpu(),
        model: Model::new(),
        elapsed: 0,
        states: Vec::new(),
        issues: Vec::new(),
        issue_at: HashMap::new(),
        rows_out: Vec::new(),
        exercised: BTreeSet::new(),
        presses: 0,
        replays: 0,
        shots: 0,
        shots_by_kind: HashMap::new(),
        started: Instant::now(),
        deadline: Instant::now(),
        truncated: None,
        notes: Vec::new(),
    };
    // the grid the window would have at this size
    sw.fresh();
    let px = f32::from(sw.model.text_size_pt()) * sw.opts.scale;
    glyphs.set_px(px);
    let (cols, rows, _) = crate::fit(size, &glyphs);
    sw.cols = cols;
    sw.rows = rows;
    sw.glyphs = glyphs;
    eprintln!(
        "sweep: grid {cols}x{rows}, {} action(s), gpu: {}",
        sw.model.registry().len(),
        sw.gpu.is_some()
    );

    sw.explore();
    sw.terminal_scenario();
    sw.gem_checks();
    sw.coverage();
    let total_actions = sw.model.registry().len();

    let md = sw.markdown(total_actions);
    let js = sw.json(total_actions);
    std::fs::write(sw.opts.out.join("report.md"), &md).map_err(|e| e.to_string())?;
    std::fs::write(
        sw.opts.out.join("report.json"),
        serde_json::to_string_pretty(&js).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let failing = sw.failing();
    eprintln!(
        "sweep: {} state(s), {} press(es), {} issue(s), {} failing, {:.0}s",
        sw.states.len(),
        sw.presses,
        sw.issues.len(),
        failing,
        sw.started.elapsed().as_secs_f32()
    );
    drop(sw);
    Ok(i32::from(failing > 0))
}

#[allow(dead_code)]
fn _unused(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matches_stars() {
        assert!(glob("ui.cancel", "ui.cancel"));
        assert!(!glob("ui.cancel", "ui.cancel2"));
        assert!(glob("tickets.*", "tickets.down"));
        assert!(glob("*.next", "tickets.lane.next"));
        assert!(glob("tickets.*.go", "tickets.views.go"));
        assert!(!glob("tickets.*.go", "tickets.views.gone"));
        assert!(glob("*", "x"));
    }

    #[test]
    fn slug_follows_gem_check() {
        assert_eq!(slug("ui.palette.open"), "ui.palette.open");
        assert_eq!(slug("a b@[c]"), "a_bc");
    }

    #[test]
    fn digits_squash() {
        assert_eq!(squash_digits("Comment on FT-12 (3)"), "Comment on FT-# (#)");
    }

    #[test]
    fn noop_rules_parse() {
        let r = parse_noops("# c\n\nui.cancel | main | nothing open\ntickets.* |  | x\n");
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].action, "ui.cancel");
        assert_eq!(r[0].state, "main");
        assert_eq!(r[1].state, "");
        assert_eq!(r[0].why, "nothing open");
    }

    #[test]
    fn gem_tokens_are_keys_in_backticks() {
        let page = "---\nid: x\nsummary: `zz`\n---\nPress `j` or `ctrl-w h`, see `tickets.down` and `edit field`.\n";
        assert_eq!(
            gem_key_tokens(page),
            vec!["j".to_string(), "ctrl-w h".to_string()]
        );
    }

    #[test]
    fn only_a_temp_ledger_is_allowed() {
        let tmp = std::env::temp_dir();
        let roots = vec![tmp.clone()];
        assert!(ledger_under(&tmp.join("x.seg"), &roots));
        assert!(!ledger_under(Path::new("/etc/hosts"), &roots));
        assert!(!ledger_under(&tmp.join("..").join("x.seg"), &roots));
        assert!(
            !ledger_under(Path::new("disc.seg"), &roots)
                || std::env::current_dir().is_ok_and(|c| c.starts_with(&tmp))
        );
        assert!(ensure_temp_ledger(&["--agent".into(), "portal".into()]).is_err());
    }

    #[test]
    fn the_checked_in_noops_parse() {
        let r = parse_noops(include_str!("../tour/keysweep-noops.txt"));
        assert!(
            r.iter().all(|r| !r.why.is_empty()),
            "every intended no-op says why"
        );
    }
}

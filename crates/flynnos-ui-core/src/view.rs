//! The view-model: what a shell draws. A small fixed vocabulary; shells map
//! it to widgets and never decide layout, focus, hints or keys themselves.

use crate::actions::{FooterHint, PaletteEntry, WhichKeyEntry};
use crate::hints::Hint;
use crate::layout::{PanelId, Rect};
use crate::theme::Role;
use crate::tickets::vm::{ModalVm, TicketsVm};

/// A run of text in one role.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub role: Role,
    pub bold: bool,
}

impl Span {
    pub fn new(text: impl Into<String>, role: Role) -> Self {
        Span {
            text: text.into(),
            role,
            bold: false,
        }
    }

    pub fn bold(text: impl Into<String>, role: Role) -> Self {
        Span {
            text: text.into(),
            role,
            bold: true,
        }
    }
}

/// A line of spans.
pub type Line = Vec<Span>;

/// A panel's content. More node kinds (table, detail, form, tree, graph,
/// chart, media) arrive with the lenses that need them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body {
    /// Nothing to show yet; the message says why.
    Empty(String),
    /// Lines of text.
    Text(Vec<Line>),
    /// A list with an optional selected row.
    List {
        items: Vec<Line>,
        selected: Option<usize>,
    },
    /// A log that follows its end: `head` stays on top, and of `lines`
    /// (oldest first) the shell shows the last ones that fit, so the newest
    /// is always at the bottom of the panel.
    Tail { head: Vec<Line>, lines: Vec<Line> },
    /// The tickets view (list + full ticket, or lanes).
    Tickets(Box<TicketsVm>),
    /// A lens dialog: editors, previews, the question panel.
    Modal(Box<ModalVm>),
    /// The shared viewer/editor (F-024): a floating window like ⌘T's,
    /// drawn over the middle of the screen whatever opened it.
    Viewer(Box<ViewerVm>),
}

/// A picture as half-block cells: each cell is two pixels stacked (the top
/// one is the `▀` glyph's colour, the bottom one the cell's background).
/// This is the fallback every shell can draw; it is already cut to the
/// visible part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellPicture {
    pub cols: u16,
    pub rows: u16,
    /// `cols * rows` cells, row by row: (top RGB, bottom RGB).
    pub cells: Vec<([u8; 3], [u8; 3])>,
}

/// What the viewer window draws. The lens has laid everything out for the
/// grid [`terminal_grid`] gives: one top row, the content rows, one bottom
/// row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewerVm {
    /// `VIEWER · manual-v1.4.pdf`.
    pub title: String,
    /// The top row's left: the search line, or what the file is.
    pub top: Line,
    /// The top row's right: `page 2/14 · 100%`.
    pub right: String,
    /// The visible text rows (text, Markdown, a PDF's text, the editor).
    pub lines: Vec<Line>,
    /// The right half, when the editor shows its live preview beside it.
    pub side: Option<Vec<Line>>,
    /// The page as a picture, instead of `lines`.
    pub picture: Option<CellPicture>,
    /// The editor's cursor, in content cells (column, row).
    pub cursor: Option<(u16, u16)>,
    /// The last result or error (bottom row; the footer when none).
    pub status: Option<Span>,
    /// The keys, as hints.
    pub footer: String,
}

/// One panel of the main view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanelVm {
    pub id: PanelId,
    /// Upper-case title, `SYSTEM · ARCADE`.
    pub title: String,
    /// The panel's name inside the Grid, shown quietly beside the title.
    pub tag: String,
    /// The key that focuses it, as shown (`[s]`).
    pub key: String,
    pub rect: Rect,
    pub focused: bool,
    pub body: Body,
}

/// The top bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopBarVm {
    pub left: Line,
    pub right: Line,
}

/// The status bar: mode, where you are, key hints, and the right side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusVm {
    pub mode: &'static str,
    pub breadcrumb: String,
    pub hints: Vec<FooterHint>,
    pub right: String,
}

/// State of one load-screen check line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Ok,
    Pending,
    Failed,
    /// Not wired up yet; does not hold the load screen.
    Skipped,
}

/// One load-screen check line: `[ ok ] label ...... detail`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootCheck {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub state: CheckState,
}

/// The load screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootVm {
    pub tagline: &'static str,
    pub checks: Vec<BootCheck>,
    /// 0..=100.
    pub progress: u8,
    pub footer: String,
}

/// The four-panel main view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MainVm {
    pub top: TopBarVm,
    /// Body area (the panels' region).
    pub area: Rect,
    /// Visible panels; a zoomed or narrow view shows fewer.
    pub panels: Vec<PanelVm>,
    pub status: StatusVm,
}

/// Which screen is up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScreenVm {
    Boot(BootVm),
    Main(MainVm),
}

/// A terminal session's screen, drawn into the pop-up. The shell fills it
/// (the core never touches a pty): `lines` are exactly the grid rows
/// ([`terminal_grid`] says how big it is), in theme roles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalVm {
    /// `flynn@arcade`: what the session is connected to.
    pub title: String,
    pub lines: Vec<Line>,
    /// (column, row) of the cursor in the grid, if visible.
    pub cursor: Option<(u16, u16)>,
    /// True while the session runs; keys then go to it, not the keymap.
    pub live: bool,
    /// The border's right-hand note: `ssh`, `session ended`, ...
    pub status: String,
}

/// Where the pop-up terminal sits for a grid of `cols` x `rows`: centred,
/// nine tenths wide and four fifths tall.
pub fn terminal_rect(cols: u16, rows: u16) -> Rect {
    let w = (cols / 10 * 9).max(40).min(cols);
    let h = (rows / 5 * 4).max(8).min(rows);
    Rect::new((cols - w) / 2, (rows - h) / 2, w, h)
}

/// The cells inside the pop-up's border and padding: (columns, rows). The
/// shell sizes the session's pty to this, the renderer draws exactly this.
pub fn terminal_grid(cols: u16, rows: u16) -> (u16, u16) {
    let r = terminal_rect(cols, rows);
    (r.width.saturating_sub(4), r.height.saturating_sub(2))
}

/// A pop-up over the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OverlayVm {
    /// ⌘K / `:`.
    Palette {
        query: String,
        entries: Vec<PaletteEntry>,
        selected: usize,
    },
    /// After a prefix key (`space`, `ctrl-w`): what can come next.
    WhichKey {
        prefix: String,
        entries: Vec<WhichKeyEntry>,
    },
    /// `?`: the keys you can press now.
    Help { entries: Vec<WhichKeyEntry> },
    /// ⌘T: the pop-up terminal. `screen` is the live session's grid when the
    /// shell has one; `message` says what to do when it does not.
    Terminal {
        message: String,
        screen: Option<TerminalVm>,
    },
    /// A lens overlay (viewer, editor, question panel). `body` is what the
    /// lens fills it with; `None` while the lens has nothing to draw yet.
    /// `anchor` is the pane that opened it: the pop-up is drawn over that
    /// pane, not the whole screen.
    Lens {
        name: String,
        body: Option<Body>,
        anchor: Rect,
    },
}

/// Everything a shell needs for one frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewModel {
    pub cols: u16,
    pub rows: u16,
    /// Text size in points for this screen; the shell sizes its font from it.
    pub text_size_pt: u16,
    pub screen: ScreenVm,
    pub overlay: Option<OverlayVm>,
    /// Shown while `f` hint mode is on.
    pub hints: Vec<Hint>,
    /// The typed part of a hint label.
    pub hint_typed: String,
    /// The latest message (also kept in the messages log).
    pub toast: Option<String>,
}

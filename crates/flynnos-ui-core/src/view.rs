//! The view-model: what a shell draws. A small fixed vocabulary; shells map
//! it to widgets and never decide layout, focus, hints or keys themselves.

use crate::actions::{FooterHint, PaletteEntry, WhichKeyEntry};
use crate::hints::Hint;
use crate::layout::{PanelId, Rect};
use crate::roadmap::RoadmapVm;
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
    /// A document reader: a page list beside a page (the GEM viewer).
    Doc(Box<DocVm>),
    /// The projects roadmap: a flow chart of stages, and the stage pop-up.
    Roadmap(Box<RoadmapVm>),
}

/// One row of a document reader's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocRow {
    /// A favourite.
    pub star: bool,
    /// What the row is called.
    pub label: String,
    /// What kind of page it is, quietly, at the row's right end.
    pub tag: String,
    /// A placeholder page nobody has written yet (drawn dimmed).
    pub dim: bool,
}

/// What a document reader draws. The lens has already laid the text out for
/// the size [`doc_viewport`] gives it: `lines` are exactly the visible rows
/// of the page, so the shell only draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocVm {
    /// `GEM`.
    pub title: String,
    /// The right end of the title row: `228 pages · ★ 3`.
    pub right: String,
    /// The tabs and which one is up (`ALL`, `★ FAVOURITES`).
    pub tabs: Vec<(String, bool)>,
    /// The search line: its text and whether it is being typed.
    pub search: Option<(String, bool)>,
    /// The list, and the row that is current.
    pub list: Vec<DocRow>,
    pub selected: Option<usize>,
    /// The list's width in cells; the page gets the rest.
    pub list_w: u16,
    /// Which pane the movement keys drive.
    pub list_focused: bool,
    /// The page's heading lines (kept on screen while the page scrolls).
    pub head: Vec<Line>,
    /// The visible rows of the page.
    pub lines: Vec<Line>,
    /// `34%`, or empty when the page fits.
    pub scroll: String,
    /// The last result or an error, above the footer.
    pub status: Option<Span>,
    /// Shown instead of the panes when there is nothing to read.
    pub empty: String,
    /// The keys, as hints.
    pub footer: String,
}

/// The cells a document reader's text area has, for a screen of `cols` x
/// `rows`: the pop-up covers the body area and keeps a two-cell margin left
/// and right and one row top and bottom inside its border. The lens lays
/// the page out for this; the shell draws it there.
pub fn doc_viewport(cols: u16, rows: u16) -> (u16, u16) {
    // the body area is the screen without the bars and the outer gap
    let (w, h) = (cols.saturating_sub(2), rows.saturating_sub(4));
    (w.saturating_sub(4), h.saturating_sub(2))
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
    /// The real image, for a shell that draws images (PORTAL's GPU): drawn
    /// sharp over these cells, which stay the fallback (snapshots, TUI).
    pub image: Option<ImageRef>,
}

/// An image a shell may draw at full pixel density over the cells of a
/// [`CellPicture`].
#[derive(Clone, Debug)]
pub struct ImageRef {
    /// Stable for the same page at the same width (a texture cache key).
    pub key: u64,
    pub width: u32,
    pub height: u32,
    /// RGBA, 4 bytes a pixel.
    pub rgba: std::sync::Arc<Vec<u8>>,
    /// The part shown, in image pixels: x, y, w, h.
    pub src: [f32; 4],
}

/// Two image references are the same picture when their key and the part
/// shown match (the pixels are not compared).
impl PartialEq for ImageRef {
    fn eq(&self, o: &Self) -> bool {
        self.key == o.key
            && (self.width, self.height) == (o.width, o.height)
            && self.src == o.src
    }
}
impl Eq for ImageRef {}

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

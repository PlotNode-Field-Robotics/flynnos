//! What the tickets view hands to a shell: plain data, no layout. The
//! shells decide where it goes (spec §11; mockups `tickets-view-r1`).

use crate::view::{Line, Span};

/// A filter chip under the filter line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chip {
    pub label: String,
    /// Active chips (a filter that is on) are drawn lit.
    pub active: bool,
}

/// One list row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowVm {
    /// The state glyph: late, doing, needs Flynn, blocked, repeats...
    pub marker: Span,
    pub id: String,
    pub subject: String,
    pub status: String,
    pub due: Span,
    pub current: bool,
    /// Selected for a bulk edit.
    pub marked: bool,
    /// Changes by others since Flynn looked (the dot and its count).
    pub unseen: u32,
    /// Dimmed (canceled).
    pub dim: bool,
    /// The group heading to draw above this row (the first of its group).
    pub heading: Option<String>,
}

/// One block of the detail pane (links, attachments, comments...).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionVm {
    pub title: String,
    pub lines: Vec<Line>,
}

/// One row of the field table on the right of the detail pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldRowVm {
    pub label: String,
    pub value: Line,
    /// Changed by someone else since Flynn looked (highlighted, with the
    /// old value after `←`).
    pub changed: bool,
}

/// One line of the since-you-looked banner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SinceLineVm {
    /// `14:02`, on the first line of each change only.
    pub time: String,
    pub text: Line,
    /// The writer's reason, quoted.
    pub why: Option<String>,
}

/// "Since you looked" (spec 11.4): what others changed in this ticket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SinceVm {
    /// `SINCE YOU LOOKED · 3 CHANGES BY CLAUDE`.
    pub title: String,
    /// `seen v4 → now v7 · . mark seen`.
    pub right: String,
    pub lines: Vec<SinceLineVm>,
}

/// The full ticket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailVm {
    pub id: String,
    /// `maintenance · home.solar · v7`.
    pub meta: String,
    /// `held by claude · 12m` when claimed.
    pub claim: Option<String>,
    pub subject: String,
    /// The detail keys (`e edit · c comment · ...`), from the registry.
    pub actions: String,
    pub body: Vec<String>,
    pub sections: Vec<SectionVm>,
    pub fields: Vec<FieldRowVm>,
    pub since: Option<SinceVm>,
}

/// One card in a lane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardVm {
    pub id: String,
    /// Top right: what matters most (late, holder, blocker, choose 1 of 3).
    pub note: Span,
    pub subject: String,
    /// The line under it (category, kind and status, canceled and why).
    pub foot: String,
    pub current: bool,
    pub marked: bool,
    pub unseen: u32,
    pub dim: bool,
}

/// One lane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneVm {
    pub glyph: Span,
    pub title: String,
    pub count: usize,
    pub cards: Vec<CardVm>,
    pub focused: bool,
    /// Needs Flynn is drawn with the warning border.
    pub alert: bool,
}

/// The lanes view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanesVm {
    pub lanes: Vec<LaneVm>,
    /// What the lanes show (`open + done in 7d`).
    pub scope: String,
}

/// The whole tickets view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TicketsVm {
    /// `LIST` / `LANES` and which one is up.
    pub tabs: Vec<(String, bool)>,
    /// `filter: open · sort: urgency`, or the filter text typed.
    pub filter: String,
    pub chips: Vec<Chip>,
    pub count: usize,
    pub rows: Vec<RowVm>,
    /// Index of the current row in `rows`.
    pub selected: Option<usize>,
    /// What the glyphs mean, plus the movement keys.
    pub legend: String,
    pub detail: Option<DetailVm>,
    /// Set in the lanes view; the list fields above are then unused.
    pub lanes: Option<LanesVm>,
    /// Narrow shells show the detail instead of the list when this is set.
    pub detail_open: bool,
    /// The last result (`FT-88 priority → high · u undo`) or an error.
    pub status: Option<Span>,
    /// Shown when there is nothing to list.
    pub empty: String,
    /// `more… 500 of 812 · m loads the next page`, when `find` has more.
    pub more: Option<String>,
}

/// What a dialog draws: a title, an optional text input, lines (one may be
/// selected) and a footer of keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModalVm {
    pub title: String,
    /// A prompt above the input or the lines.
    pub prompt: Vec<Line>,
    /// A text input: label and text (the caret is drawn after the text).
    pub input: Option<(String, String)>,
    pub lines: Vec<Line>,
    pub selected: Option<usize>,
    /// An error or hint under the lines.
    pub note: Option<Span>,
    /// The keys, as hints (`enter apply · esc cancel`).
    pub footer: String,
}

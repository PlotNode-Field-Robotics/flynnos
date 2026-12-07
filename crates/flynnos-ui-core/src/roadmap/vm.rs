//! What a shell draws for the roadmap: the chart and, over it, the stage
//! pop-up. The lens has already chosen every word and colour role; the shell
//! lays the boxes out with [`crate::roadmap::geom`] and draws.

use super::data::{StageKind, StageStatus};

/// One stage box of the chart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoxVm {
    pub id: String,
    pub name: String,
    /// A short line under the name (the goal's first words).
    pub sub: String,
    pub kind: StageKind,
    pub status: StageStatus,
    /// 0 to 100: the coloured share of the border.
    pub pct: u8,
    /// 1 to 3: border thickness, from the stage's effort.
    pub thick: u8,
    pub done: u32,
    pub total: u32,
    /// The hint label while `f` is on, else empty.
    pub label: String,
    /// The label's typed prefix length (typed letters are drawn dimmed).
    pub typed: usize,
    pub selected: bool,
}

/// A dependency chip in the pop-up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChipVm {
    pub id: String,
    pub name: String,
    pub status: StageStatus,
    /// 0 to 100.
    pub pct: u8,
    pub label: String,
    pub typed: usize,
}

/// One step row of the pop-up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepVm {
    pub finished: bool,
    pub text: String,
    /// What it tracks, shortly (`FT-87`, `FT-1 … FT-4`).
    pub tracks: String,
    pub effort: u32,
    pub selected: bool,
}

/// One linked item in the pop-up's side column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkVm {
    /// `ticket`, `epic`, `article`, `asset`.
    pub what: String,
    pub id: String,
    pub title: String,
    pub closed: bool,
}

/// The stage pop-up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PopupVm {
    pub id: String,
    pub name: String,
    pub kind: StageKind,
    pub status: StageStatus,
    pub pct: u8,
    pub effort: u32,
    pub steps_done: u32,
    pub steps_total: u32,
    pub goal: String,
    /// Exit requirements, and whether the stage being done meets them.
    pub exit: Vec<(bool, String)>,
    pub blocked_note: String,
    pub needs: Vec<ChipVm>,
    pub needed_by: Vec<ChipVm>,
    pub steps: Vec<StepVm>,
    /// The linked items of the selected step.
    pub links: Vec<LinkVm>,
    pub selected_step: Option<usize>,
    pub footer: String,
}

/// The whole roadmap screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoadmapVm {
    /// The project's name, drawn large.
    pub title: String,
    /// `12 stages · 55 of 104 steps done · 53%`.
    pub subtitle: String,
    /// `1/2` when more than one project; else empty.
    pub which: String,
    pub boxes: Vec<BoxVm>,
    /// Dependencies as `(needed stage index, stage index that needs it)`.
    pub edges: Vec<(usize, usize)>,
    /// The first grid row drawn (the chart scrolls with the selection).
    pub first_row: usize,
    /// How many stage boxes sit in a grid row.
    pub per_row: usize,
    /// The in-progress boxes' pulse: false is the dim half of the cycle.
    pub pulse: bool,
    /// Nothing to draw: loading, an error, or no project yet.
    pub message: Option<String>,
    pub popup: Option<PopupVm>,
    /// The keys, as hints.
    pub footer: String,
}

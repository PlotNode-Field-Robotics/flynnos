//! What the roadmap draws, as plain data. The shell's backend fills it from
//! `get @roadmap` (PORTAL: [`crate::roadmap::RoadmapBackend`] over MCP);
//! tests and demos use [`crate::roadmap::FakeRoadmap`].

/// What a stage builds: the shape of its box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageKind {
    Software,
    Hardware,
    Firmware,
}

impl StageKind {
    pub fn parse(s: &str) -> StageKind {
        match s {
            "hardware" => StageKind::Hardware,
            "firmware" => StageKind::Firmware,
            _ => StageKind::Software,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            StageKind::Software => "software",
            StageKind::Hardware => "hardware",
            StageKind::Firmware => "firmware",
        }
    }
}

/// The status a stage shows (its border colour). `Waiting` is worked out on
/// ARCADE from the stage's dependencies, never stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageStatus {
    InDesign,
    Ready,
    InProgress,
    Waiting,
    Blocked,
    Done,
    Deferred,
}

impl StageStatus {
    pub const ALL: [StageStatus; 7] = [
        StageStatus::InDesign,
        StageStatus::Ready,
        StageStatus::InProgress,
        StageStatus::Waiting,
        StageStatus::Blocked,
        StageStatus::Done,
        StageStatus::Deferred,
    ];

    pub fn parse(s: &str) -> StageStatus {
        match s {
            "ready" => StageStatus::Ready,
            "in_progress" => StageStatus::InProgress,
            "waiting" => StageStatus::Waiting,
            "blocked" => StageStatus::Blocked,
            "done" => StageStatus::Done,
            "deferred" => StageStatus::Deferred,
            _ => StageStatus::InDesign,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            StageStatus::InDesign => "in design",
            StageStatus::Ready => "ready to build",
            StageStatus::InProgress => "in progress",
            StageStatus::Waiting => "waiting on earlier stage",
            StageStatus::Blocked => "blocked",
            StageStatus::Done => "done",
            StageStatus::Deferred => "deferred",
        }
    }
}

/// A ticket, epic, article or asset a step tracks.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackData {
    /// `FT-87`, `CDX-4`, `AS-1`.
    pub id: String,
    pub title: String,
    /// A ticket or epic that is closed (anything else is never "closed").
    pub closed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StepData {
    pub id: String,
    pub text: String,
    pub effort: u32,
    pub finished: bool,
    pub tracks: Vec<TrackData>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StageData {
    pub id: String,
    pub name: String,
    pub kind: StageKind,
    /// What the stage's own record says.
    pub stored: StageStatus,
    /// What it shows: `stored`, or `Waiting`.
    pub status: StageStatus,
    pub goal: String,
    pub exit: Vec<String>,
    pub blocked_note: String,
    /// The weight the border thickness shows.
    pub effort: u32,
    /// 0 to 1, by step effort.
    pub progress: f64,
    pub steps_done: u32,
    pub steps_total: u32,
    /// Ids of the stages this one needs.
    pub needs: Vec<String>,
    /// Ids of the stages that need this one.
    pub needed_by: Vec<String>,
    pub steps: Vec<StepData>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectData {
    pub id: String,
    pub name: String,
    pub status: String,
    pub progress: f64,
    pub steps_done: u32,
    pub steps_total: u32,
    /// In flow order (left to right, then top to bottom).
    pub stages: Vec<StageData>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoadmapData {
    pub projects: Vec<ProjectData>,
}

impl StageData {
    /// The stage with this id's index among `stages`.
    pub fn index_in(stages: &[StageData], id: &str) -> Option<usize> {
        stages.iter().position(|s| s.id == id)
    }
}

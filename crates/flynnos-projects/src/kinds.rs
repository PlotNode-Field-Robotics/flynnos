//! The project kinds and their fields (F-041 #3, GH #50 and #237).
//!
//! Three kinds, each with its own id prefix and counter:
//! - `project` (`PJ-n`): a thing being built, with a roadmap;
//! - `stage` (`ST-n`): one box of the flow chart; its parent is the project;
//! - `step` (`SP-n`): one piece of work in a stage; its parent is the stage,
//!   and it `tracks` tickets, epics, articles and assets.
//!
//! The tables here are the only place a stage kind or status is spelled;
//! adding one is a design change for the owner.

use flynnos_items::schema::{FieldSpec, FieldType, KindSpec};

pub const PROJECT: &str = "project";
pub const PROJECT_PREFIX: &str = "PJ";
pub const STAGE: &str = "stage";
pub const STAGE_PREFIX: &str = "ST";
pub const STEP: &str = "step";
pub const STEP_PREFIX: &str = "SP";

/// The link from a stage to a stage it needs (acyclic).
pub const NEEDS: &str = "needs";
/// The link from a step to an item that does the work (a ticket or epic;
/// also a Codex article or an asset, which are shown but never counted).
pub const TRACKS: &str = "tracks";
/// The id prefix of tickets: only these count toward a step being done.
pub const TICKET_PREFIX: &str = "FT";

/// What a stage builds: the shape of its box.
pub const STAGE_TYPES: &[&str] = &["software", "hardware", "firmware"];
/// The stored status of a stage. The first is a new stage's default.
/// `waiting` is not stored: it is worked out from the stage's `needs`.
pub const STAGE_STATUSES: &[&str] = &[
    "in_design",
    "ready",
    "in_progress",
    "blocked",
    "done",
    "deferred",
];
/// The status a stage shows: the stored one, or `waiting`.
pub const WAITING: &str = "waiting";
/// The status of a project. The first is a new project's default.
pub const PROJECT_STATUSES: &[&str] = &["active", "paused", "done", "dropped"];
/// Whether the owner has confirmed a project (Class 2, Stage 3 §1.3). A new
/// project starts `unconfirmed`; a project made before this field existed
/// has none.
pub const CONFIRM: &[&str] = &["unconfirmed", "confirmed"];

fn text(max: usize) -> FieldType {
    FieldType::Text { max }
}

fn one_of(v: &[&str]) -> FieldType {
    FieldType::Enum(v.iter().map(|s| (*s).to_owned()).collect())
}

fn project() -> KindSpec {
    KindSpec {
        name: PROJECT.into(),
        prefix: PROJECT_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields: vec![
            FieldSpec::new("name", text(120), true, "the project's name, shown large"),
            FieldSpec::new("status", one_of(PROJECT_STATUSES), false, "default active"),
            FieldSpec::new(
                "confirm",
                one_of(CONFIRM),
                false,
                "default unconfirmed for a new project; the owner confirms",
            ),
            FieldSpec::new(
                "body",
                FieldType::Markdown { max: 16 * 1024 },
                false,
                "what it is, the longer text",
            ),
        ],
    }
}

fn stage() -> KindSpec {
    KindSpec {
        name: STAGE.into(),
        prefix: STAGE_PREFIX.into(),
        parent_kinds: vec![PROJECT.into()],
        fields: vec![
            FieldSpec::new("name", text(80), true, "Ticket system, Human view"),
            FieldSpec::new(
                "type",
                one_of(STAGE_TYPES),
                false,
                "software, hardware or firmware; default software",
            ),
            FieldSpec::new(
                "status",
                one_of(STAGE_STATUSES),
                false,
                "default in_design; waiting is worked out from needs, never stored",
            ),
            FieldSpec::new(
                "goal",
                FieldType::Markdown { max: 4 * 1024 },
                false,
                "what this stage is for",
            ),
            FieldSpec::new(
                "exit",
                FieldType::TextList {
                    max_items: 30,
                    max_len: 300,
                },
                false,
                "exit requirements: what must be true to call it done",
            ),
            FieldSpec::new(
                "effort",
                FieldType::Int { min: 1, max: 1000 },
                false,
                "its own weight when it has no steps; with steps, their sum counts",
            ),
            FieldSpec::new(
                "order",
                FieldType::Int {
                    min: 0,
                    max: 1_000_000,
                },
                false,
                "place in the flow (left to right, then top to bottom); default its number",
            ),
            FieldSpec::new("blocked_note", text(300), false, "why it is blocked"),
        ],
    }
}

fn step() -> KindSpec {
    KindSpec {
        name: STEP.into(),
        prefix: STEP_PREFIX.into(),
        parent_kinds: vec![STAGE.into()],
        fields: vec![
            FieldSpec::new("text", text(200), true, "what to do"),
            FieldSpec::new(
                "effort",
                FieldType::Int { min: 1, max: 1000 },
                false,
                "weight in the stage's progress; default 1",
            ),
            FieldSpec::new(
                "done",
                FieldType::Bool,
                false,
                "for a step that tracks no ticket; a tracked ticket's close wins",
            ),
            FieldSpec::new("note", text(300), false, "a short note"),
            FieldSpec::new(
                "order",
                FieldType::Int {
                    min: 0,
                    max: 1_000_000,
                },
                false,
                "place in the stage; default its number",
            ),
        ],
    }
}

/// Every kind as the item store sees it.
pub fn kind_specs() -> Vec<KindSpec> {
    vec![project(), stage(), step()]
}

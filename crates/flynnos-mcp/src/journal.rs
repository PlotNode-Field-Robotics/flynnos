//! The day-file journal of refusals and advice (lane 5D). A line holds the
//! shape of a call only: never argument values or free text. Until built,
//! nothing is kept.

use crate::core::Core;
use crate::gate::CallNote;
use rmcp::model::CallToolResult;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Refused,
    PlanUnused,
    Advice,
    AdviceThen,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Refused => "refused",
            Kind::PlanUnused => "plan_unused",
            Kind::Advice => "advice",
            Kind::AdviceThen => "advice_then",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub t: i64,
    /// Session handle.
    pub s: Option<String>,
    /// Work order.
    pub w: Option<String>,
    pub tool: String,
    pub ms: u64,
    pub code: Option<String>,
    pub ids: Vec<String>,
    pub kind: Kind,
}

/// Where the lines go. `note` must not block or fail the call.
pub trait Journal: Send + Sync {
    fn note(&self, line: Note);
}

/// Keeps nothing.
#[derive(Debug, Default)]
pub struct NoJournal;

impl Journal for NoJournal {
    fn note(&self, _line: Note) {}
}

/// Once after every dispatched call, with its result and how long it took.
pub(crate) fn after_call<S: disc::Store>(
    _core: &Core<S>,
    _tool: &str,
    _ids: &[String],
    _result: &CallToolResult,
    _call: &CallNote,
    _ms: u64,
) {
}

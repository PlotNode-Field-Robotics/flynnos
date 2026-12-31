//! Takeover of a work order (lane 2I). There is no new refusal here: the owner
//! decided on a warning only.
//!
//! The shape of the two hooks:
//! - [`warning`]: asked by `gate_pre` before the handler runs, so a superseded
//!   session's own `claim` still sees the ticket unclaimed. The line is kept on
//!   `CallNote::warning`, and `append_footer` shows it in the answer's words
//!   and in `_footer`, whether or not the call succeeds.
//! - [`after_apply`]: after an apply, or a replay of one, beside
//!   `work_order::answer`.
//!
//! Not built yet: both do nothing.

use crate::core::Core;
use crate::gate::CallNote;
use serde_json::Value;

/// A line to add to this call's answer. Never a refusal. `note.session` is the
/// caller's session, when its handle resolved.
pub(crate) fn warning<S: disc::Store>(
    _core: &Core<S>,
    _name: &str,
    _args: &Value,
    _note: &CallNote,
) -> Option<String>
where
    S::Error: std::fmt::Debug,
{
    None
}

/// Receipt `rc` was written or replayed by `apply`: add to the answer's
/// `data`. Called with no store lock held.
pub(crate) fn after_apply<S: disc::Store>(_core: &Core<S>, _rc: u64, _data: &mut Value)
where
    S::Error: std::fmt::Debug,
{
}

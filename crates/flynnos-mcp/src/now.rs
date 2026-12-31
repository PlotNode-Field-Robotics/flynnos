//! The board of who is doing what and what waits (lane 3B), shared by
//! `get @now`, the Portal and the PM's pack. Not built yet.

use crate::core::{Core, Ident};
use serde_json::{Value, json};

/// The board: `{waiting_on_you: {count, frees, rows}, rows, at_ms}`. Empty
/// until built; `get @now` says so rather than show an empty board.
pub fn board<S: disc::Store>(core: &Core<S>) -> Value
where
    S::Error: std::fmt::Debug,
{
    let now = core.store.read(|_, now| now);
    json!({"waiting_on_you": {"count": 0, "frees": 0, "rows": []}, "rows": [], "at_ms": now})
}

/// The fields of `get @now`.
pub(crate) fn registry<S: disc::Store>(_core: &Core<S>, _who: &Ident, _max_bytes: usize) -> Value
where
    S::Error: std::fmt::Debug,
{
    json!({"status": "not_supported", "note": "@now is not built yet. get @sessions lists live sessions."})
}

//! The board of who is doing what and what waits (lane 3B), shared by
//! `get @now`, the Portal and the PM's pack. Not built yet.

use crate::core::{Core, Ident};
use flynnos_items::model::View;
use serde_json::{Value, json};

/// The board: `{waiting_on_you: {count, frees, rows}, rows, at_ms}`. Empty
/// until built; `get @now` says so rather than show an empty board.
pub fn board<S: disc::Store>(core: &Core<S>) -> Value
where
    S::Error: std::fmt::Debug,
{
    core.store.read(|v, now| board_of(core, v, now))
}

/// [`board`] from the view in hand. It never takes the store's lock, so a part
/// of the wake pack can call it.
pub fn board_of<S: disc::Store>(_core: &Core<S>, _v: &View, now: i64) -> Value
where
    S::Error: std::fmt::Debug,
{
    json!({"waiting_on_you": {"count": 0, "frees": 0, "rows": []}, "rows": [], "at_ms": now})
}

/// The fields of `get @now`.
pub(crate) fn registry<S: disc::Store>(_core: &Core<S>, _who: &Ident, _max_bytes: usize) -> Value
where
    S::Error: std::fmt::Debug,
{
    json!({"status": "not_supported", "note": "@now is not built yet. get @sessions lists live sessions."})
}

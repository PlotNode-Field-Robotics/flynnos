//! `get @session/<handle>`: one session's sheet (lane 2C). Not built yet.

use crate::core::{Core, Ident};
use serde_json::{Value, json};

/// The fields of `get @session/<handle>`; `id` is the whole id asked for.
/// `None`: not found.
pub(crate) fn registry<S: disc::Store>(
    _core: &Core<S>,
    _id: &str,
    _who: &Ident,
    _max_bytes: usize,
) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    Some(
        json!({"status": "not_supported", "note": "@session/<handle> is not built yet. get @sessions lists sessions."}),
    )
}

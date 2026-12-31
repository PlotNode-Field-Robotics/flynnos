//! `get @status`: a status drawn from the ledger (lane 4A). Not built yet.

use crate::core::{Core, Ident};
use serde_json::{Value, json};

/// The fields of `get @status` and `get @status/<SU-n>`; `id` is the whole id
/// asked for. `None`: not found.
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
        json!({"status": "not_supported", "note": "@status is not built yet. find {\"queries\":[{\"kinds\":[\"status_update\"],\"order\":\"-created\"}]} lists the written updates."}),
    )
}

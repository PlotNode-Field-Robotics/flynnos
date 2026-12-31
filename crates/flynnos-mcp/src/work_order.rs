//! Work orders (lane 1A): the server fills a handoff that names only its
//! item, role and objective, and answers with its id, overlaps and a ready
//! prompt. Not built yet: ops and answers pass through unchanged.

use crate::core::Core;
use flynnos_items::model::Actor;
use flynnos_tron::Principal;
use rmcp::model::CallToolResult;
use serde_json::Value;

/// Before `plan`, or an inline `apply` (which gives its `key`). `Ok(Some)`:
/// the ops to use instead. `Err`: the whole answer of the call (a replay or
/// a refusal). `by` is the principal the call writes as.
pub(crate) fn fill<S: disc::Store>(
    _core: &Core<S>,
    _ops: &Value,
    _actor: &Actor,
    _key: Option<&str>,
    _by: &mut Principal,
) -> Result<Option<Value>, Box<CallToolResult>> {
    Ok(None)
}

/// After an apply, or a replay of one, that wrote receipt `rc`: add to the
/// answer's `data`. Called with no store lock held.
pub(crate) fn answer<S: disc::Store>(_core: &Core<S>, _rc: u64, _data: &mut Value) {}

//! A superseded session on its old order's ticket (lane 2I). Not built yet:
//! nothing is refused.

use crate::core::{Core, Ident};
use crate::gate::CallNote;
use rmcp::model::CallToolResult;
use serde_json::Value;

/// Asked of every tool call before the freshness gate. `Some`: the refusal.
pub(crate) fn refuse<S: disc::Store>(
    _core: &Core<S>,
    _name: &str,
    _args: &Value,
    _who: &Ident,
    _note: &CallNote,
) -> Option<CallToolResult> {
    None
}

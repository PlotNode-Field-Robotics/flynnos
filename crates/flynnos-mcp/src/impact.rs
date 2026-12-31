//! What a withdrawn statement reached (lane 8D). Empty until then.

use crate::core::Core;
use crate::result::write_refused;
use flynnos_tron::Principal;
use rmcp::model::CallToolResult;
use serde_json::{Value, json};

/// The principal of a `comment` call, with what `args` take back. Until built,
/// `reverses` is refused.
pub(crate) fn dress<S: disc::Store>(
    _core: &Core<S>,
    args: &Value,
    who: Principal,
) -> Result<Principal, Box<CallToolResult>> {
    if args.get("reverses").is_none() {
        return Ok(who);
    }
    Err(Box::new(write_refused(
        "comment",
        "not_supported",
        "reverses is not built yet, so nothing was written. Leave reverses out and say in body what you take back".into(),
        json!({"legal_next": [{"tool": "comment", "why": "send it again without reverses"}]}),
        json!({"argument": "/reverses"}),
    )))
}

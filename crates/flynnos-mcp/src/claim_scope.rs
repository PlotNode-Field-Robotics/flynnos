//! `paths` and `devices` on claims (lane 2H). Not built yet: both are
//! refused.

use crate::core::Core;
use crate::result::write_refused;
use flynnos_items::model::Actor;
use flynnos_tron::Principal;
use rmcp::model::CallToolResult;
use serde_json::{Value, json};

/// The principal of a `claim` (new or renew), with what `args` add to it.
pub(crate) fn dress<S: disc::Store>(
    _core: &Core<S>,
    args: &Value,
    who: Principal,
) -> Result<Principal, Box<CallToolResult>> {
    let Some(arg) = ["paths", "devices"]
        .into_iter()
        .find(|k| args.get(k).is_some())
    else {
        return Ok(who);
    };
    Err(Box::new(write_refused(
        "claim",
        "not_supported",
        format!("{arg} is not built yet, so nothing was written. Leave paths and devices out"),
        json!({"legal_next": [{"tool": "claim", "why": "send it again without paths and devices"}]}),
        json!({"argument": format!("/{arg}")}),
    )))
}

/// After a new claim of `items`: add to the answer's `data`; the returned
/// line, if any, is added to its words.
pub(crate) fn answer<S: disc::Store>(
    _core: &Core<S>,
    _args: &Value,
    _actor: &Actor,
    _items: &[u64],
    _data: &mut Value,
) -> Option<String> {
    None
}

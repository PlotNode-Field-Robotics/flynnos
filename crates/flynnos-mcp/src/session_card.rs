//! What a receipt says about its session (lane 1C): `card`, `w` and
//! `model_src`. Not built yet.

use crate::core::Core;
use flynnos_items::model::Actor;
use flynnos_tron::Principal;
use serde_json::json;

/// Every principal the tool core writes as goes through here.
pub(crate) fn dress<S: disc::Store>(core: &Core<S>, _actor: &Actor, who: Principal) -> Principal {
    read_position(core, who)
}

/// Lane 8C: `rl`, where the read log stood at this write, as `{d, n}`: the
/// UTC day number and the lines in that day's file. A server without
/// sessions keeps no read log and adds nothing.
fn read_position<S: disc::Store>(core: &Core<S>, who: Principal) -> Principal {
    match core.sextant.as_ref().and_then(|s| s.read_position()) {
        Some((d, n)) => who.with_server("rl", json!({"d": d, "n": n})),
        None => who,
    }
}

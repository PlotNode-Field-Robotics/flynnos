//! What a receipt says about its session (lane 1C): `card`, `w` and
//! `model_src`. Not built yet.

use crate::core::Core;
use flynnos_items::model::Actor;
use flynnos_tron::Principal;

/// Every principal the tool core writes as goes through here.
pub(crate) fn dress<S: disc::Store>(_core: &Core<S>, _actor: &Actor, who: Principal) -> Principal {
    who
}

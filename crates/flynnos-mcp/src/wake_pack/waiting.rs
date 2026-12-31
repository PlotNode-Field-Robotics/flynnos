//! The pack's `waiting_on_flynn` part (lane 2E). Not built yet.

use super::PackCx;
use crate::core::Core;
use serde_json::Value;

pub(crate) fn part<S: disc::Store>(_core: &Core<S>, _cx: &PackCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    None
}

//! The pack's `rules_scope` part (lane 2B). Not built yet.

use super::PackCx;
use crate::core::Core;
use serde_json::Value;

pub(crate) fn part<S: disc::Store>(_core: &Core<S>, _cx: &PackCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    None
}

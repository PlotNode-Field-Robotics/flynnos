//! Advice part `dead_ends` (lane 5C). Not built yet.

use super::AdviceCx;
use crate::core::Core;
use serde_json::Value;

pub(crate) fn part<S: disc::Store>(_core: &Core<S>, _cx: &AdviceCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    None
}

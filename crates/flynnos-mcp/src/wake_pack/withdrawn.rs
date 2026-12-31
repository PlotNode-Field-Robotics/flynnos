//! The pack's `withdrawn` part (lane 2D). Not built yet.

use super::PackCx;
use crate::core::Core;
use serde_json::Value;

pub(crate) fn part<S: disc::Store>(_core: &Core<S>, _cx: &PackCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    None
}

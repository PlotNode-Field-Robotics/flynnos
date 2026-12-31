//! Typed waits (lane 3A): what a ticket waits for and whether it has come.
//! Not built yet: `wake` on `release` is refused and no ticket has a wait.
//! Build a [`WaitCx`] only with [`WaitCx::of`], so fields can be added here
//! without touching its users.

use crate::core::Core;
use crate::result::write_refused;
use flynnos_devices::reach::Reach;
use flynnos_items::model::View;
use flynnos_tron::Principal;
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum On {
    Flynn,
    Item,
    Ci,
    Review,
    Merge,
    Live,
    Job,
    Returned,
    Time,
    Other,
}

impl On {
    /// The word the `on` field of a wait holds.
    pub fn as_str(self) -> &'static str {
        match self {
            On::Flynn => "flynn",
            On::Item => "item",
            On::Ci => "ci",
            On::Review => "review",
            On::Merge => "merge",
            On::Live => "live",
            On::Job => "job",
            On::Returned => "returned",
            On::Time => "time",
            On::Other => "other",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wake {
    pub on: On,
    /// `ref` in JSON.
    pub reff: String,
    pub then: String,
    pub by: Option<String>,
}

/// `Unknown`: the watcher cannot say. Never shown as red.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitState {
    Waiting,
    Met,
    Unknown,
}

/// What the watchers need to judge a wait.
pub struct WaitCx<'a> {
    pub now: i64,
    pub periscope_state: Option<&'a Path>,
    pub reach: Option<&'a Reach>,
}

impl<'a> WaitCx<'a> {
    pub fn of<S: disc::Store>(core: &'a Core<S>, now: i64) -> Self {
        WaitCx {
            now,
            periscope_state: core.brief_cfg.periscope_state.as_deref(),
            reach: core.reach.as_deref(),
        }
    }
}

/// The ticket's wait, its state and since when (ms). `None`: no wait.
pub fn wait_of(_v: &View, _cx: &WaitCx<'_>, _ticket: u64) -> Option<(Wake, WaitState, i64)> {
    None
}

/// `release` before anything is read from `args`: may rewrite them (the
/// reason) and add to the principal. Until built, `wake` is refused.
pub(crate) fn dress<S: disc::Store>(
    _core: &Core<S>,
    args: &mut Value,
    who: Principal,
) -> Result<Principal, Box<CallToolResult>> {
    if args.get("wake").is_none() {
        return Ok(who);
    }
    Err(Box::new(write_refused(
        "release",
        "not_supported",
        "wake is not built yet, so nothing was written. Leave wake out; a waiting release says WAKE: <condition> -> <next step> in reason".into(),
        json!({"legal_next": [{"tool": "release", "why": "send it again without wake"}]}),
        json!({"argument": "/wake"}),
    )))
}

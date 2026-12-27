//! Kora's shared brain library (FT-791, epic FT-771).
//!
//! **Kora** is the brain that runs on ARCADE inside FlynnOS. A **Tentacle**
//! is the small probe on each device. The **Proving Ground** breaks virtual
//! machines on purpose and scores Kora against the truth. All three share
//! this crate, so its types are a contract.
//!
//! Everything here is pure logic: no I/O, no networking, no clock and no
//! unsafe code. Time is always passed in, as unix milliseconds.
//!
//! What is here:
//!
//! * [`wire`]: the versioned JSON wire types: [`Event`], [`Heartbeat`],
//!   [`WouldHave`], [`Order`] (with [`Order::signed_payload`]) and
//!   [`Incident`]. Each carries a `v` field.
//! * [`batch`]: the [`Batch`] a Tentacle posts to Kora, its caps and its
//!   shape check (one type for both sides).
//! * [`grant`]: the watcher [`Grant`] request, its domain tag and its shape
//!   check (FT-821).
//! * [`scrub`]: the [`Scrubber`], which removes secrets, addresses, home
//!   paths and e-mail addresses before anything leaves a device, and is safe
//!   on hostile input.
//! * [`drain`]: the [`Drain`] log template miner, with stable template ids
//!   and state that serialises.
//! * [`detect`]: rate per hour of day, rarity, silence, linear trend with
//!   time to threshold, and CUSUM change points, plus [`detect::Finding`]
//!   which turns a detector result into an [`Event`].
//! * [`playbook`]: TOML playbooks (design v2 section 4) and the fixed action
//!   and check allowlists ([`playbook::ACTION_VERBS`],
//!   [`playbook::CHECKS`]).
//! * [`policy`]: the per-device update policy (design v2 section 6).
//! * [`maintenance`]: ordered maintenance flows such as the NUC's graceful
//!   media maintenance run.
//! * [`allow`]: what may run at all, shared by the planner and the root
//!   helper.
//! * [`planner`]: turns events into [`WouldHave`] plans. It never runs
//!   anything, keeps cooldowns and try counts, and only ever proposes actions
//!   from a playbook's fixed lists.
//! * [`incident`]: the per-device dependency map and the grouper that turns
//!   a drive drop and its follow-on errors into one incident with one cause.
//! * [`pack`]: the starter pack of about 60 playbooks, embedded as TOML.
//!
//! Log text is data, never instructions: no field of an event can choose an
//! action outside a playbook's fixed remedy list (see [`planner`]).

#![forbid(unsafe_code)]

pub mod allow;
pub mod batch;
pub mod detect;
pub mod drain;
pub mod dur;
pub mod expect;
pub mod glob;
pub mod grant;
pub mod hash;
pub mod incident;
pub mod logprefix;
pub mod maintenance;
pub mod names;
pub mod pack;
pub mod planned;
pub mod planner;
pub mod playbook;
pub mod policy;
pub mod reality;
pub mod scrub;
#[doc(hidden)]
pub mod scrub_old;
pub mod wire;

pub use batch::Batch;
pub use drain::Drain;
pub use grant::Grant;
pub use incident::{DependencyMap, IncidentGrouper};
pub use planner::{PlanContext, Planner};
pub use playbook::Playbook;
pub use scrub::Scrubber;
pub use wire::{Event, Heartbeat, Incident, Order, Severity, Source, Step, WouldHave};

/// An error from loading or checking something in this crate. The message
/// says what was wrong and where; it never echoes secret material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// What was being loaded or checked, for example `playbook usb_drive_dropped`.
    pub context: String,
    /// What was wrong.
    pub message: String,
}

impl Error {
    pub(crate) fn new(context: impl Into<String>, message: impl Into<String>) -> Self {
        Error {
            context: context.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.context, self.message)
    }
}

impl std::error::Error for Error {}

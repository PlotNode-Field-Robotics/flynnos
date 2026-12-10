//! The Home Assistant read path for the Portal home tiles (Portal stage 3,
//! F-073: ARCADE subscribes to Home Assistant, the Portal draws its own tiles).
//!
//! * [`config`]: the `[ha_read]` section and the allowlist of entity ids per
//!   tile; the token is named by file, never held in config.
//! * [`store`]: [`Tiles`], the latest allowlisted values and their freshness,
//!   and the JSON the Portal serves.
//! * [`meters`]: the pure rule that turns a run-time counter into a
//!   maintenance meter reading, or says why not (Portal stage 10).
//! * [`client`]: the one WebSocket to Home Assistant, subscribed to the
//!   allowlist.
//!
//! Read-only (RL-62): the client's only outgoing messages are `auth`,
//! `subscribe_entities` and `ping`; a value for an entity not on the
//! allowlist is dropped at the door; a tile without a fresh value says stale
//! or unknown, never a made-up number (RL-16).

// One unsafe call only: `libc::geteuid` in `config` (the token file's owner).
#![deny(unsafe_code)]

pub mod client;
pub mod config;
pub mod meters;
pub mod registry;
pub mod registry_config;
pub mod store;

pub use client::{Host, Level, Timing, start, start_with};
pub use config::{HaRead, MeterCfg};
pub use registry_config::HaRegistry;
pub use store::{Latest, Link, Tiles};

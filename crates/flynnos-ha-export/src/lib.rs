//! FlynnOS to Home Assistant: a read-only status publisher.
//!
//! One Home Assistant device, **ARCADE FlynnOS**, made by MQTT discovery. It
//! adds only what FlynnOS knows; the box's own CPU, temperature, disk,
//! memory and network are Glances' job and are not repeated.
//!
//! | entities | source |
//! |---|---|
//! | FlynnOS version, flynnosd uptime | the running binary |
//! | per service (`flynnosd`, `flynnos-preview`, `vaultwarden`, `caddy`, `glances-api`): a state text and a problem flag | `systemctl show` (30 s) |
//! | open tickets, waiting on Flynn, active, unanswered questions | the ledger, counts only |
//! | per backup (`sea-backup`, `vaultwarden-backup`): last success, result, stale (over 26 h) | `systemctl show` and the newest Sea backup file |
//! | apt upgrades available, reboot required, FlynnOS last updated | RECOGNIZER's dry run, `/var/run/reboot-required`, the update script's stamp |
//! | the Up list (F-046): per target, its health state (`down`, `key_failed`, `stale`, `updating`, `unknown`, `up`, `off`) and last seen | the health board, through [`collect::Inputs::up_list`]; ids are made safe by [`model::clean_up`] |
//!
//! A second, separate publisher, [`ci`] (`[ci_mqtt]`, FT-184), sends PERISCOPE's
//! measured CI facts (queue depth, running jobs, main's colours) for the
//! watched repositories, with its own login and topics.
//!
//! Modules: [`config`] (`[ha_export]`, the password file), [`model`] (what is
//! known and how raw readings map to states), [`entities`] (the table behind
//! both the discovery configs and the state JSON), [`collect`] (reads),
//! [`publish`] (what goes out and when, against a [`publish::Sink`]) and
//! [`mqtt`] (the thin rumqttc runner).
//!
//! Read-only by construction: the [`publish::Sink`] trait has no subscribe,
//! the runner never subscribes, and the only commands run are
//! `systemctl show`.

// One unsafe call only: `libc::geteuid` in `config` (the password file's owner).
#![deny(unsafe_code)]

pub mod ci;
pub mod collect;
pub mod config;
pub mod entities;
pub mod model;
pub mod mqtt;
pub mod publish;
pub mod time;

pub use ci::CiMqtt;
pub use collect::{Collector, Inputs};
pub use config::HaExport;

//! The FlynnOS device hub (docs/design/devices.md, build order step 1).
//!
//! Claude reaches every device through FlynnOS on ARCADE, which holds the
//! keys (D3). This crate is the hub's core:
//!
//! - [`config`]: `[[device]]` sections of `flynnos.toml` (F-017), checked
//!   against real types: an unknown key is an error, secrets are named,
//!   never written (F-017 #6);
//! - [`plugin`]: the [`DevicePlugin`] trait, the two [`Door`]s, typed
//!   [`OpSpec`]s, the [`Risk`] classes and the [`Scope`] each one needs;
//! - [`hub`]: the [`Hub`] (registry, scope checks, op routing) and the
//!   `get @devices` / `get @device/<id>` reads;
//! - [`fake`]: a fake device for tests;
//! - [`arcade`]: the narrow tools for this box (logs, service status,
//!   deploy status, backup now), FT-190.
//!
//! Nothing here opens a socket or starts a process. Plugins do that behind
//! their own doors, and the hub never holds a credential value: it names
//! credentials and a [`Credentials`] source hands them to plugins.
#![forbid(unsafe_code)]

pub mod arcade;
pub mod ca;
pub mod config;
pub mod fake;
pub mod files;
pub mod fingerprint;
pub mod health;
pub mod holds;
pub mod hub;
pub mod linux_host;
pub mod mask;
pub mod plugin;
pub mod reach;
pub mod schema;
pub mod screen;
pub mod secrets;
pub mod ssh;
pub mod tv;
pub mod untrusted;

pub use config::{ConfigError, DeviceConfig, NativeDoor, SshDoor, parse_devices};
pub use holds::{DeviceHolds, Held};
pub use hub::{Call, Checked, Hub, HubError};
pub use plugin::{
    Credentials, Ctx, DevicePlugin, Door, DoorSpec, Grant, NoCredentials, OpSpec, Outcome, Preview,
    Problem, Risk, Scope, Secret, Step,
};

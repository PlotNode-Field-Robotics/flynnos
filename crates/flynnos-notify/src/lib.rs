//! Notifications, both ways, with smart routing (F-063.5, FT-311).
//!
//! Flynn is told about the rare things that matter, on the right device.
//! There are two kinds of message and only two: **something needs you** and
//! **something is down** ([`Kind`]). Each signed-in device registers its kind
//! ([`DeviceKind`], [`Registry`]):
//!
//! * a **desktop browser** gets Web Push;
//! * the **iPhone** gets the Home Assistant Companion app: FlynnOS fires its
//!   HA alert event (`flynnos-ha-export`, an MQTT event entity) and one HA
//!   automation ([`automation::render`]) calls `notify.mobile_app_*`;
//! * an **iPhone browser** is the Web Push fallback, used only while the HA
//!   path is not available.
//!
//! [`route::plan`] is the whole routing decision, pure and testable: kind,
//! count, registry and [`Config`] in; a list of [`route::Delivery`] out (and
//! why anything was skipped). Text stays generic everywhere, a count and no
//! names ([`text`]): the same words at home and away, because what is
//! outside the house is never worth a detail on a lock screen. Only the
//! kind, the count and that generic text ever leave (RL-62).
//!
//! What is here: the model, the routing, the text, the registry file format,
//! the config checks and the HA automation. What is not: the Web Push sender
//! (VAPID keys and encryption, off ARCADE's key store) and the Portal's
//! device-registration screen; both are separate tickets.
//!
//! The Home Assistant notify service name is configuration, never code
//! (`[notify] ha_service`), and the person's name never appears in this repo.

#![forbid(unsafe_code)]

pub mod automation;
pub mod config;
pub mod kinds;
pub mod registry;
pub mod route;
pub mod text;

pub use config::Config;
pub use kinds::{DeviceKind, Kind};
pub use registry::{Device, Registry};

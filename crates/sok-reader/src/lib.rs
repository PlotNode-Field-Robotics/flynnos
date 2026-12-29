//! SOK 48 V battery reader: the PACE ASCII protocol over RS-232, published to
//! MQTT with Home Assistant discovery.
//!
//! Read-only by construction: [`pace::Query`] lists the only two requests this
//! crate can build, and both ask for data. There is no way to pass another
//! command, and nothing subscribes to MQTT commands.

#![forbid(unsafe_code)]

pub mod app;
pub mod config;
pub mod entities;
pub mod pace;

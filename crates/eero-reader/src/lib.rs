//! eero mesh reader: eero's unofficial cloud API in, Home Assistant MQTT
//! discovery and a retained topology JSON out. Read-only. See
//! `docs/design/eero-api.md` for the API and which fields are confirmed.

#![deny(unsafe_code)]

pub mod addon;
pub mod api;
pub mod app;
pub mod cli;
pub mod config;
pub mod http;
pub mod log;
pub mod login;
pub mod model;
pub mod mqtt;
pub mod publish;
pub mod secret;
pub mod service;
pub mod session;
pub mod topology;

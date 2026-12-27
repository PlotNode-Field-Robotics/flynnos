//! EcoFlow DELTA Pro over its local Wi-Fi TCP port (8055): every readable
//! field and every control the unit offers, published to MQTT with Home
//! Assistant discovery. Reads are always on; writes are off unless the
//! operator enables them (`allow_writes`). See `docs/design/ecoflow-wifi.md`.

#![deny(unsafe_code)]

pub mod app;
pub mod bench;
pub mod cli;
pub mod clock;
pub mod config;
pub mod controls;
pub mod crc;
pub mod device;
pub mod discovery;
pub mod entities;
pub mod fake;
pub mod frame;
pub mod layout;
pub mod log;
pub mod mqtt;
pub mod snapshot;

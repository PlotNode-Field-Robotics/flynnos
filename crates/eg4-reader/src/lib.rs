//! EG4 3000EHV-48 reader: Modbus RTU over a serial cable, published to MQTT with
//! Home Assistant discovery. Reads are always on; writes are off unless the
//! operator enables them (see `registers`). See README in the add-on folder.

#![deny(unsafe_code)]

pub mod app;
pub mod cli;
pub mod clock;
pub mod config;
pub mod crc;
pub mod decode;
pub mod device;
pub mod discovery;
pub mod health;
pub mod log;
pub mod modbus;
pub mod mqtt;
pub mod registers;
pub mod serial;

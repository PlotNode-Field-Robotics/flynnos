//! Home Assistant testbench pieces (F-053.2). See `docs/design/ha-testbench.md`.
//! Test tooling only: nothing in this crate is part of an add-on or ARCADE.
//! Everything it serves or checks is synthetic.

#![allow(unsafe_code)] // pty.rs only (libc calls), each with a SAFETY note

pub mod eero;
pub mod ha;
pub mod kora_tls;
pub mod pty;
pub mod report;
pub mod rtu;
pub mod supervisor;
pub mod tentacle;

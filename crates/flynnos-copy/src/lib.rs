//! `flynnos-copy`: the one-time importer of the design repo into FlynnOS
//! records (Stage 3 WP-E), and later the nightly copy.
//!
//! It reads a checkout with `flynnos-mirror`'s parsers, converts the plain
//! structs to record field maps in one place ([`convert`]), and writes only
//! through the normal MCP door (`brief`, `find`, `plan`, `apply`, `upload`).
//! It never opens the store. Nothing it prints or returns carries source
//! text: the dry-run report goes to a file in the private clone.
#![forbid(unsafe_code)]

pub mod check;
pub mod config;
pub mod convert;
pub mod copy;
pub mod door;
pub mod git;
pub mod import;
pub mod lock;
pub mod pin;
pub mod plugin;
pub mod report;
pub mod source;
pub mod state;
pub mod util;

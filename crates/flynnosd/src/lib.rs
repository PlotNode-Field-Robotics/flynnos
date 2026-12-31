//! `flynnosd`: the FlynnOS service binary.
//!
//! One process owns one data dir: it takes the single-instance lock, opens the
//! DISC file store, serves the health endpoint and shuts down cleanly on
//! SIGTERM. Everything OS specific is in `flynnos-platform`; this crate has no
//! `cfg(target_os)`.
//!
//! The same binary installs itself as the service and moves the data between
//! machines (`export` / `import`), so stage 2 is "copy the data dir, start the
//! service".

#![forbid(unsafe_code)]

pub mod approvals;
pub mod archive;
pub mod cert;
pub mod checkpoint;
pub mod ci_mqtt;
pub mod cli;
pub mod commands;
pub mod config;
pub mod custody;
pub mod daemon;
pub mod devices;
mod filing;
pub mod gem;
pub mod grants;
pub mod ha_export;
pub mod ha_meters;
pub mod ha_read;
pub mod ha_registry;
pub mod health;
mod journal_files;
pub mod kora_svc;
pub mod logging;
pub mod owner;
pub mod portal;
pub mod portal_assets;
pub mod portal_blob;
pub mod portal_categories;
pub mod portal_changes;
pub mod portal_codex;
pub mod portal_decisions;
pub mod portal_devices;
pub mod portal_find;
pub mod portal_gem;
pub mod portal_github;
pub mod portal_home;
pub mod portal_item;
pub mod portal_loops;
pub mod portal_marks;
pub mod portal_notes;
pub mod portal_now;
mod portal_proposal;
pub mod portal_registry;
pub mod portal_review;
pub mod portal_said;
pub mod portal_search;
pub mod portal_show;
pub mod portal_smart;
pub mod portal_status;
pub mod portal_upload;
pub mod portal_work;
pub mod previews;
pub mod secrets;
pub mod setup;
pub mod sextant;
pub mod sshpolicy;
pub mod standing_svc;
pub mod store;
pub mod tlog;
pub mod up;
pub mod verify;

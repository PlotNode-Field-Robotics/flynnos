//! The Tentacle (FT-792, epic FT-771): Kora's probe on each Linux device
//! and Mac.
//!
//! It runs as its own unprivileged user and only reads and thinks:
//!
//! * [`collectors`]: the journal, the kernel log, udev, systemd, Docker,
//!   SMART, /proc and /sys metrics, packages, network, and optional app
//!   checks; each behind a trait, each with an on/off switch and a budget;
//! * [`pipeline`]: normalise, scrub (per source), strip the unit prefix,
//!   Drain, fingerprint and deduplicate, the local detectors, and the
//!   local playbooks in **warn mode** (kora-core's planner);
//! * [`spool`]: an on-disk queue with a size cap that keeps critical items
//!   up to a hard ceiling;
//! * [`push`]: signed batches to Kora's ingest over HTTPS, with backoff, a
//!   heartbeat every minute, and the gate in front of `tentacle-act`;
//! * [`sdnotify`]: `Type=notify` and the systemd watchdog, by hand;
//! * [`out`]: the local warn-mode log and the Proving Ground's `--out` file;
//! * [`docker_proxy`]: `tentacle docker-proxy`, a separate service that gives
//!   the Docker collector a read-only door to Docker.
//!
//! Nothing in this crate runs a fix. Orders from Kora reach the separate
//! root helper `tentacle-act` only when the config says `act = "enabled"`
//! and the order's playbook is `enforce` on this device; both are off.
//!
//! Linux and macOS (FT-821 M2): other systems build (so the workspace
//! builds everywhere) but the binary refuses to run there. On a Mac the
//! config says `platform = "macos"`, which turns every Linux collector
//! off ([`config::Platform::Macos`]) and refuses `act = "enabled"`.

#![deny(unsafe_code)]

pub mod agent;
pub mod collectors;
pub mod conditions;
pub mod config;
pub mod docker_proxy;
pub mod keys;
pub mod order;
pub mod out;
pub mod pipeline;
pub mod planned_marker;
pub mod probe;
pub mod push;
pub mod sdnotify;
pub mod spool;
pub mod state_report;
pub mod sys;
pub mod unit_report;
pub mod update_quiet;
pub mod util;

/// This Tentacle's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Is this a system the Tentacle supports?
pub const SUPPORTED_OS: bool = cfg!(any(target_os = "linux", target_os = "macos"));

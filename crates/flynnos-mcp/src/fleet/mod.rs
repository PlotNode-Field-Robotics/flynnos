//! The Tentacle fleet updater (FT-1239): keeps every device's Tentacle on the
//! newest attested release, from ARCADE, with no person in the loop.
//!
//! Run by `tentacle-fleet` (a timer on ARCADE). It reaches devices the way the
//! `device` tool does: through a narrow `flynnos-mcp --join` door, so no new
//! key exists and every command is recorded by the kernel. Logic here is pure
//! and tested with fakes; only [`real`] touches processes.
//!
//! - [`release`]: versions, the trust checks (tag on main, attestation,
//!   checksum, `install.sh` pinned by hash at the tag).
//! - [`script`]: the commands sent to devices, one per kind (plain systemd
//!   Linux, PiKVM read-only root, NixOS, Home Assistant app).
//! - [`mac`]: the Mac's own probe, install, health check and rollback
//!   (launchd, no systemd).
//! - [`rollout`]: canary first, one device at a time, health, rollback, the
//!   halt list, the record in FlynnOS.
//! - [`state`]: the few small files the updater keeps.
//! - [`real`]: `gh`, the MCP door and the clock.

pub mod mac;
pub mod real;
pub mod release;
pub mod rollout;
pub mod script;
pub mod state;

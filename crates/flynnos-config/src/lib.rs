//! `flynnos-config`: the one environment file, `flynnos.toml` (F-017).
//!
//! One file defines the environment. It is TOML only: Rust does the defaults,
//! the per-machine merge, the checks, the preview, the generations and the
//! rollback. Today it covers three areas:
//!
//! - `[home]` and `[service]` plus `[[device]]`: what ARCADE's `flynnosd.toml`
//!   holds today (the home time zone moved to `[home]`);
//! - `[connectors.arcade]` and `[portal.terminal]`: PORTAL on the Mac;
//! - `[machine.NAME]`: per-machine overrides (`mac`, `arcade`, ...) and
//!   `runs`, which components that machine generates.
//!
//! `flynnos apply` resolves the file for one machine, checks each generated
//! file against the real type that reads it (`flynnosd::config::Config`,
//! `portal_live::config`), shows a preview where every line says what it
//! needs (restart, reload, or the owner's yes), then writes the generated files
//! atomically and records a numbered generation. `flynnos rollback N` writes
//! generation N back as a new generation: only the setup, never data.
//! `--try SECS` reverts by itself unless `flynnos keep` comes in time.
//!
//! Secrets are named, never written: the checker refuses a secret-looking
//! string anywhere in the file.
//!
//! On ARCADE every apply is recorded in the ledger first (`record`), and
//! nothing is written if that fails (RL-47). Still not built: generating
//! `authorized_keys` and the Claude desktop JSON, and the MCP tools. Generations live on disk next to the machine's state for now.

#![forbid(unsafe_code)]

pub mod apply;
pub mod bridge;
pub mod cli;
pub mod gem;
pub mod gem_notes;
pub mod gem_render;
pub mod gem_term;
pub mod keys;
pub mod migrate;
pub mod model;
pub mod plan;
pub mod record;
pub mod store;

pub use apply::{Env, Error, Outcome, Targets};
pub use model::{Config, Problem, Resolved};
pub use plan::{Impact, Plan};

//! FlynnOS MCP server over `flynnos-items`.
//!
//! MCP 2026-07-28 on rmcp 3.x. `core` is the transport-free tool dispatch;
//! `server` is the rmcp handler. The server never writes: every write is a
//! call to the kernel (`flynnos-tron`), which owns the store's one writer;
//! `writes` renders its answers.
//!
//! Identity: for local clients the agent name comes from `--agent` (stdio) or
//! the `x-flynnos-agent` header (HTTP) and is self-asserted; the optional
//! bearer token only gates the server as a whole. Remote clients
//! (`remote`, OAuth) get their identity and scopes from their grant, under
//! the reserved `remote-` agent prefix.

pub mod activity;
pub mod budget;
pub mod cli;
pub mod core;
pub mod devices;
pub mod gem;
pub mod hub;
pub mod logs;
pub mod reads;
pub mod remote;
pub mod result;
pub mod seen;
pub mod server;
pub mod tools;
pub mod validate;
pub mod writes;

pub use activity::CallMeta;
pub use core::{Config, Core, Ident, server_instructions};
pub use server::FlynnServer;

/// The plugins a service boots with by default: tickets (with today's date
/// in the home zone, F-013) and assets. `flynnos-mcp` and `flynnosd` both
/// register these, once, at start (kernel spec §2.4).
pub fn default_plugins(
    day: flynnos_tickets::computed::DayFn,
) -> Result<flynnos_tron::Plugins, String> {
    let mut b = flynnos_tron::Plugins::builder();
    b.add(flynnos_tickets::plugin(day))?;
    b.add(flynnos_assets::plugin())?;
    Ok(b.build())
}

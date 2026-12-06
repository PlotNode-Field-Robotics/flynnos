//! FlynnOS MCP server over `flynnos-items`.
//!
//! MCP 2026-07-28 on rmcp 3.x. `core` is the transport-free tool dispatch;
//! `server` is the rmcp handler. The server never writes: every write is a
//! call to the kernel (`flynnos-tron`), which owns the store's one writer;
//! `writes` renders its answers.
//!
//! Identity: the agent name comes from `--agent` (stdio) or the
//! `x-flynnos-agent` header (HTTP) and is self-asserted. Binding a plan, an
//! idempotency key or a claim to an agent is therefore nominal until there is
//! per-agent authentication; the optional bearer token only gates the server
//! as a whole.

pub mod activity;
pub mod budget;
pub mod cli;
pub mod core;
pub mod hub;
pub mod logs;
pub mod reads;
pub mod result;
pub mod seen;
pub mod server;
pub mod tools;
pub mod validate;
pub mod writes;

pub use activity::CallMeta;
pub use core::{Config, Core, Ident, server_instructions};
pub use server::FlynnServer;

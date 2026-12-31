//! Home Assistant for the `home_assistant` MCP tool (FT-67, F-045).
//!
//! Three ways in, one key, which stays on ARCADE:
//!
//! * [`Ha::mcp`]: the tools of Home Assistant's own MCP server.
//! * [`Ha::ws`]: any WebSocket command, what Home Assistant's own screens use
//!   (dashboards, registries, traces, backups, apps).
//! * [`Ha::rest`]: the REST API (automations, scripts and scenes are saved
//!   there).
//!
//! [`lovelace`] changes one card of a dashboard's config (FT-801), and
//! [`patch`] a few values of an automation, script or scene (FT-336).

#![forbid(unsafe_code)]

mod client;
pub mod http;
pub mod lovelace;
pub mod patch;

pub use client::{
    Failed, Ha, for_record, is_read_rest, is_read_tool, is_read_ws, keep_owner, key_owner,
    normal_path, tidy,
};

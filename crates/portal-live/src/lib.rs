//! PORTAL's live side: the connection to FlynnOS on ARCADE and the lenses
//! that turn what comes back into main-view panels. No window code.
//!
//! ```text
//!   PORTAL (Mac)                              ARCADE
//!   worker thread --ssh (forced command)--> flynnos-mcp --> the ledger service
//!        |  MCP on stdio: initialize, tools/call get/find/brief
//!        v
//!   Shared state --> lenses (flynnos-ui-core Lens) --> panels
//! ```
//!
//! PORTAL is a read-mostly MCP client with its own agent name `portal`. The
//! name is fixed on ARCADE by the key's forced command (see
//! `docs/portal-live.md`), not chosen by the client. Owner actions (approvals,
//! settings) are not MCP (F-015); when PORTAL needs them it will use the
//! owner path, not this link.

#![forbid(unsafe_code)]

pub mod claude;
pub mod client;
pub mod codex_backend;
pub mod config;
pub mod fake_tickets;
pub mod fixtures;
pub mod gem;
pub mod gem_backend;
pub mod local_files;
pub mod logs;
pub mod roadmap_backend;
pub mod saved_views;
pub mod state;
pub mod system;
pub mod terminal;
pub mod text;
pub mod tickets;
pub mod tickets_backend;
pub mod worker;

pub use client::{LinkError, McpClient};
pub use config::{LiveConfig, load as load_config};
pub use state::{Link, Shared};
pub use worker::{Live, UiEvent};

/// The lenses the main view installs, over an unconnected state: for tools
/// that list what the lenses register (GEM, `gem-check`). Not for the shells.
pub fn registry_lenses() -> Vec<Box<dyn flynnos_ui_core::Lens>> {
    gem::lenses_as_installed(
        std::sync::Arc::new(Shared::new(Link::Connecting)),
        Box::new(gem_backend::McpGem::new(None, None)),
        Box::new(flynnos_ui_core::roadmap::FakeRoadmap::sample()),
        Box::new(flynnos_ui_core::codex::FakeCodex::empty()),
    )
}

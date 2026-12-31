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
pub mod advice;
pub mod apps;
pub mod blobs;
pub mod brief;
pub mod brief_cfg;
pub mod budget;
mod claim_scope;
pub mod cli;
mod copy;
pub mod core;
pub mod devices;
pub mod drafts;
pub mod fleet;
pub mod forms;
pub mod gate;
pub mod gem;
pub mod gem_marks;
pub mod gem_pages;
pub mod gem_search;
mod ha;
pub mod hub;
mod impact;
mod inbox;
mod job_note;
pub mod journal;
pub mod keyid;
pub mod kora_phone;
mod kora_score;
pub mod loads;
pub mod logs;
mod mentions;
pub mod now;
mod op_words;
pub mod orientation;
pub mod overview;
pub mod reach;
pub mod reads;
pub mod recall;
pub mod remote;
pub mod result;
pub mod said;
pub mod scope;
mod screen;
pub mod seen;
pub mod server;
mod session_card;
mod session_sheet;
pub mod sessions;
pub mod shortcut;
pub mod show;
pub mod skills;
pub mod standing_yes;
pub mod status_draw;
mod takeover;
pub mod tools;
mod tv;
pub mod validate;
pub mod view;
pub mod wait;
pub mod waiting;
pub mod wake;
pub mod wake_pack;
mod work_order;
pub mod writes;

pub use activity::CallMeta;
pub use core::{Config, Core, Ident, server_instructions};
pub use server::FlynnServer;

/// The plugins a service boots with by default: tickets, assets and projects (the roadmap), the first two
/// reading dates in the home zone (F-013), the blob store's (it opens the
/// `blob:` link namespace, so `upload`, `attach` and the viewer's `revise`
/// work; without it they answer `not_supported`), and the Codex. `flynnos-mcp` and `flynnosd` both
/// register these, once, at start (kernel spec §2.4).
pub fn default_plugins(zone: &flynnos_platform::HomeZone) -> Result<flynnos_tron::Plugins, String> {
    let (z1, z2, z3) = (zone.clone(), zone.clone(), zone.clone());
    let mut b = flynnos_tron::Plugins::builder();
    b.add(flynnos_tickets::plugin(std::sync::Arc::new(move |ms| {
        z1.date(ms)
    })))?;
    b.add(flynnos_assets::plugin(std::sync::Arc::new(move |ms| {
        z2.offset_seconds(ms)
    })))?;
    b.add(flynnos_tickets::blobs_plugin())?;
    b.add(flynnos_codex::plugin())?;
    b.add(flynnos_projects::plugin())?;
    b.add(flynnos_records::plugin_in(std::sync::Arc::new(move |ms| {
        z3.offset_seconds(ms)
    })))?;
    let plugins = b.build();
    // every registered kind belongs to one of the fifteen record types
    flynnos_records::check_registry(&**plugins.schema())?;
    Ok(plugins)
}

/// The start-up check of a ledger that is open (R7): no ticket of the
/// removed kind `decision` may be in it, and no item of a kind outside the
/// fifteen types. A service that fails it does not start.
pub fn check_ledger<S>(tron: &flynnos_tron::Tron<S>) -> Result<(), String>
where
    S: disc::Store + Send + 'static,
    S::Error: std::fmt::Debug,
{
    let schema = tron.reader().schema().clone();
    tron.reader()
        .read(|view, _| flynnos_records::check_view(view, &*schema))
}

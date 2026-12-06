//! LIGHTCYCLE: the FlynnOS live activity feed (M-3, issue #90).
//!
//! Every MCP tool call the server handles becomes a short run of structured
//! [`Event`]s: [`Kind::CallStarted`], then exactly one terminal event
//! ([`Kind::CallFinished`] or [`Kind::CallFailed`]); a successful `plan` adds
//! [`Kind::PlanReady`] (the planned ops, for the "ghost" path) and a
//! successful `apply` adds [`Kind::ApplyResult`] (with the ledger receipt).
//!
//! - [`event`]: the schema. Events carry **shape only**: ids, names, counts,
//!   timings and short bounded text. There is no field that holds an argument
//!   or a result value, so a Sensitive value cannot travel in an event by
//!   construction; the producer (the hook in `flynnos-mcp`) also scrubs the
//!   two free-text fields.
//! - [`feed`]: the bounded in-memory ring ([`Feed`]), `subscribe` for UI
//!   clients (an in-process channel per subscriber), `recent(turn)` and
//!   `timeline(turn)`.
//! - [`turn`]: how calls are grouped into turns ([`TurnTracker`]); the
//!   heuristic is documented there.
//! - [`view`]: pure functions over a slice of events: [`view::reconstruct`]
//!   (one turn's timeline, for the Flight recorder) and [`view::aggregate`]
//!   (per-group counts and last-used time, for the Switchboard).
//! - [`replay`]: the stub for rebuilding a turn from the local activity
//!   journal (not DISC; issue #101).
//! - [`group_of`]: the tool-group key from a tool name.
//!
//! std only, no unsafe code, no I/O.

#![forbid(unsafe_code)]

pub mod event;
pub mod feed;
pub mod replay;
pub mod turn;
pub mod view;

pub use event::{CallId, Event, Kind, PlannedOp, TurnId};
pub use feed::{Active, CallStart, Feed, FeedConfig, FeedStats, Subscription};
pub use turn::DEFAULT_IDLE_GAP_MS;
pub use turn::{TurnConfig, TurnTracker};

/// The tool-group key of a tool name, when the name carries one:
///
/// - `mcp__<server>__<tool>` (the Claude Code form) gives `<server>`;
/// - `<group>.<tool>` (`items.find`, `tickets.close`, `logs.tail`,
///   `system.health`) gives `<group>`;
/// - `<group>/<tool>` gives `<group>`.
///
/// A bare name (`find`) has no group here; the caller supplies its own
/// mapping for those.
pub fn group_of(tool: &str) -> Option<&str> {
    if let Some(rest) = tool.strip_prefix("mcp__") {
        return rest
            .split_once("__")
            .map(|(s, _)| s)
            .filter(|s| !s.is_empty());
    }
    tool.split_once(['.', '/'])
        .map(|(g, _)| g)
        .filter(|g| !g.is_empty())
}

#[cfg(test)]
mod tests {
    use super::group_of;

    #[test]
    fn groups_come_from_the_prefix() {
        assert_eq!(group_of("items.find"), Some("items"));
        assert_eq!(group_of("tickets.close"), Some("tickets"));
        assert_eq!(group_of("logs/tail"), Some("logs"));
        assert_eq!(group_of("system.health.deep"), Some("system"));
        assert_eq!(group_of("mcp__flynnos__find"), Some("flynnos"));
        assert_eq!(group_of("find"), None);
        assert_eq!(group_of(".x"), None);
        assert_eq!(group_of("mcp____x"), None);
    }
}

//! The Codex view (CODEX, `CDX-n`; F-043): a landing with search, an index,
//! favourites and the most and last used articles; an article pop-up with vim
//! scrolling, link hints and "possibly related"; the shared viewer on top for
//! files; and an editor with version history, diff and rollback.
//!
//! It reads and writes only through [`CodexBackend`] (MCP: `get @codex...`,
//! `plan` + `apply`), so it adds no write path of its own. Every key is an
//! action in the one registry. Open it from the palette (`⌘K`, "Codex") or `p`.

pub mod backend;
pub mod data;
pub mod fake;
mod lens;
mod page;

pub use backend::{CodexBackend, CodexError, NoViewer, ViewerHook};
pub use data::{
    Article, Brief, Claim, Draft, FileRef, HistoryRow, Hit, Landing, LinkRef, Mark, Related,
    ViewerDoc, claims_text, parse_claims, split_list,
};
pub use fake::{FakeCodex, FakeViewer};
pub use lens::CodexLens;

/// The lens's overlays.
pub const OV_LANDING: &str = "codex.landing";
pub const OV_ARTICLE: &str = "codex.article";
pub const OV_VIEWER: &str = "codex.viewer";
pub const OV_EDITOR: &str = "codex.editor";
pub const OV_HISTORY: &str = "codex.history";

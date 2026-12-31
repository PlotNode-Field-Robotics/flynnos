//! The Portal's door into `flynnosd` (Stage 1 of the Portal build).
//!
//! What is here:
//!
//! * [`router`]: JSON under `/api/v1` (plain GET reads, one POST command
//!   envelope, [`CommandEnvelope`]) and the `/events` change stream.
//! * [`Hub`]: the change notices behind `/events`. A notice is
//!   `changed(kind, id, seq)`; the event id is the ledger seq. A client that
//!   reconnects with `Last-Event-ID` gets the notices it missed, or
//!   `resync` when it is too far behind.
//! * [`show`]: "Show me" (FT-283). Which pages Claude may put on Flynn's
//!   open tab (an allowlist, [`show::check`]); a [`ShowRequest`] goes out on
//!   the same stream as a `show` event through [`Hub::show`], never as a
//!   change and never into the ledger.
//! * [`serve`]: the accept loop, with its own header, request, connection and
//!   stream limits. The caller binds the listener and must bind loopback.
//!
//! **Sign-in (Stage 2).** Every route except `GET /api/v1/health`,
//! `GET /api/v1/build` and the four open sign-in routes asks the [`Gate`]
//! first. The real gate is [`PortalAuth`]: a valid `__Host-session` cookie
//! gives a signed-in person, anything else is 401 (an agent bearer token is
//! refused outright, RL-57). [`DenyAll`] is the gate when no sign-in host is
//! configured. The `/api/v1/auth` routes (`auth_routes`) sign in, enrol with
//! a link, re-check and revoke. Writes through the command route are stamped
//! from the session ([`Commands`]); no request field names a writer.
//!
//! **The physical OK page (Portal stage 11).** `GET /api/v1/approvals` and
//! `POST /api/v1/approvals/{id}/{open,approve,deny}` (`approvals`): an
//! agent-proposed power-equipment change, shown from its stored plan bytes,
//! approved or denied only from the bound approval device (Flynn's iPhone
//! session) with a fresh Face ID answer over that decision's challenge.
//!
//! **The browser extension (F-064.5).** `/api/ext/v1` takes only a
//! short-lived scoped `fos_xt_` bearer token, minted after a passkey tap on
//! the Portal's authorize page (`ext_routes`); it opens nothing else.
//!
//! **Owner step-up (FT-466).** `POST /api/v1/owner/begin` and
//! `POST /api/v1/owner/finish` (`owner`): a fresh passkey check, bound to one
//! planned action, runs that action as the owner on the web. Only confirming
//! an asset and undoing an agent's change can be planned this way.

#![forbid(unsafe_code)]

mod approvals;
#[cfg(test)]
mod approvals_tests;
mod assets;
#[cfg(test)]
mod assets_tests;
mod auth;
mod auth_routes;
#[cfg(test)]
mod auth_tests;
mod blob;
#[cfg(test)]
mod blob_tests;
mod categories;
#[cfg(test)]
mod categories_tests;
mod changes;
#[cfg(test)]
mod changes_tests;
mod codex;
mod codex_review;
#[cfg(test)]
mod codex_review_tests;
#[cfg(test)]
mod codex_tests;
mod commands;
mod decisions;
#[cfg(test)]
mod decisions_tests;
mod devices;
#[cfg(test)]
mod devices_tests;
mod envelope;
mod ext_routes;
#[cfg(test)]
mod ext_tests;
mod find;
#[cfg(test)]
mod find_tests;
mod gate;
mod gem;
#[cfg(test)]
mod gem_tests;
mod github;
#[cfg(test)]
mod github_tests;
mod guard;
mod home;
#[cfg(test)]
mod home_tests;
mod hub;
mod item;
#[cfg(test)]
mod item_tests;
mod kora;
#[cfg(test)]
mod kora_tests;
mod loops;
#[cfg(test)]
mod loops_tests;
mod marks;
#[cfg(test)]
mod marks_tests;
mod notes;
#[cfg(test)]
mod notes_tests;
mod now;
#[cfg(test)]
mod now_tests;
mod owner;
mod owner_reveal;
#[cfg(test)]
mod owner_tests;
mod read_me;
#[cfg(test)]
mod read_me_tests;
mod registry;
#[cfg(test)]
mod registry_tests;
mod review;
#[cfg(test)]
mod review_tests;
mod routes;
mod said;
#[cfg(test)]
mod said_tests;
mod search;
#[cfg(test)]
mod search_tests;
mod serve;
mod setup;
#[cfg(test)]
mod setup_tests;
pub mod show;
#[cfg(test)]
mod show_tests;
mod smart;
#[cfg(test)]
mod smart_tests;
mod status_updates;
#[cfg(test)]
mod status_updates_tests;
#[cfg(test)]
mod test_support;
mod tiles;
#[cfg(test)]
mod tiles_tests;
mod upload;
#[cfg(test)]
mod upload_tests;
mod work;
#[cfg(test)]
mod work_tests;

pub use approvals::{ApprovalFail, ApprovalList, DeviceStatus, OpenedApproval};
pub use assets::AssetsSource;
pub use auth::{Audit, AuthError, Clock, ExtDenied, ExtFail, PortalAuth, system_clock};
pub use blob::{
    BlobAnswer, BlobFile, BlobSource, MAX_BLOB_BYTES, MAX_BLOB_STREAMS, MAX_QUERY_PAGE,
    MAX_VARIANT_BYTES, PageAnswer, VARIANT_WIDTHS, VariantAnswer, markup_name, served_type,
};
pub use categories::CategorySource;
pub use changes::MAX_REASON_CHARS as MAX_CHANGE_REASON_CHARS;
pub use changes::{ChangeRefusal, ChangeSource, DEFAULT_REASON};
pub use codex::{CodexSource, MAX_Q_CHARS as MAX_CODEX_Q_CHARS};
pub use codex_review::mark_read as mark_article_read;
pub use commands::{CommandReply, Commands, NoCommands, OwnerPlanned};
pub use decisions::{DecisionQuery, DecisionSource};
pub use devices::DeviceSource;
pub use envelope::{CommandEnvelope, EnvelopeError, Mode};
pub use find::{IndexPage, IndexQuery, IndexRow, ItemIndex};
pub use gate::{Access, Denied, DenyAll, Gate};
pub use gem::GemSource;
pub use github::GithubSource;
pub use guard::HostPolicy;
pub use home::{CaughtUpError, DigestQuery, HomeSource, MAX_HOURS};
/// The status type `CommandReply` carries, so a runner needs no `http` crate.
pub use http::StatusCode;
pub use hub::{Backlog, Hub, Notice, SHOW_REPLAY, Shown};
pub use item::{ItemAnswer, ItemSource};
pub use kora::KoraSource;
pub use loops::LoopsSource;
pub use marks::{MAX_MARKS, MarkQuery, MarkSource};
pub use notes::{MAX_NOTES, NoteQuery, NoteSource};
pub use now::NowSource;
pub use owner_reveal::{MAX_REVEAL, RevealAsset, reveal_action};
pub use registry::RegistrySource;
pub use review::{
    ASK_PREFIX, DEFAULT_QUESTION, DEFAULT_REJECT_REASON, MAX_QUESTION_CHARS, MAX_REASON_CHARS,
    ReviewSource,
};
pub use routes::{ApiState, BuildInfo, PeerAddr, router};
pub use said::SaidSource;
pub use search::SearchSource;
pub use serve::{Limits, serve};
pub use setup::SetupDesk;
pub use show::ShowRequest;
pub use smart::SmartSource;
pub use status_updates::{StatusQuery, StatusSource};
pub use tiles::TileSource;
pub use upload::{MAX_UPLOAD_BYTES, MAX_UPLOADS, UploadSink};
pub use work::WorkSource;

/// The API version in every `health` and `build` answer.
pub const API_VERSION: u32 = 1;

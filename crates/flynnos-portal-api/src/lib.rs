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
//! * [`serve`]: the accept loop, with its own header, request, connection and
//!   stream limits. The caller binds the listener and must bind loopback.
//!
//! **Nothing here signs anyone in.** Every route except `GET /api/v1/health`
//! and `GET /api/v1/build` asks the [`Gate`] first, and the only gate that
//! exists until Stage 2 is [`DenyAll`]: 401 (RL-57). The command route has the
//! envelope type and the route, and answers 401 too.

#![forbid(unsafe_code)]

mod envelope;
mod guard;
mod hub;
mod routes;
mod serve;

pub use envelope::{CommandEnvelope, EnvelopeError, Mode};
pub use guard::HostPolicy;
pub use hub::{Backlog, Hub, Notice};
pub use routes::{ApiState, BuildInfo, DenyAll, Gate, router};
pub use serve::{Limits, serve};

/// The API version in every `health` and `build` answer.
pub const API_VERSION: u32 = 1;

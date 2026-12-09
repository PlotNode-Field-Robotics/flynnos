//! What runs a signed-in person's command envelope.
//!
//! The route checks the session, reads and shape-checks the envelope, makes a
//! [`Stamp`] from the checked principal and hands both here. The runner is the
//! daemon's (`flynnosd` calls TRON's plan and apply); this crate has no
//! ledger. The runner gets no request, no header and no body field that could
//! name a writer: the stamp's [`Stamp::writer_name`] is the only identity, and
//! for a Portal session it is `flynn`.

use crate::envelope::CommandEnvelope;
use flynnos_auth::portal_session::Stamp;
use http::StatusCode;
use serde_json::{Value, json};

/// The answer to send.
pub struct CommandReply {
    pub status: StatusCode,
    pub body: Value,
}

pub trait Commands: Send + Sync + 'static {
    /// Run the envelope as `who`. Blocking (it may write to disk).
    fn run(&self, who: &Stamp, envelope: CommandEnvelope) -> CommandReply;
}

/// No runner: the gate and the shape check still run, then 501.
pub struct NoCommands;

impl Commands for NoCommands {
    fn run(&self, _who: &Stamp, _envelope: CommandEnvelope) -> CommandReply {
        CommandReply {
            status: StatusCode::NOT_IMPLEMENTED,
            body: json!({"error": "not_implemented"}),
        }
    }
}

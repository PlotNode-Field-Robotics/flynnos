//! What runs a signed-in person's command envelope.
//!
//! The route checks the session, reads and shape-checks the envelope, makes a
//! [`Stamp`] from the checked principal and hands both here. The runner is the
//! daemon's (`flynnosd` calls TRON's plan and apply); this crate has no
//! ledger. The runner gets no request, no header and no body field that could
//! name a writer: the stamp's [`Stamp::writer_name`] is the only identity, and
//! for a Portal session it is `flynn`.

use crate::envelope::CommandEnvelope;
use crate::owner_reveal::RevealAsset;
use flynnos_auth::portal_session::{Stamp, StepUp};
use http::StatusCode;
use serde_json::{Value, json};

/// The answer to send.
pub struct CommandReply {
    pub status: StatusCode,
    pub body: Value,
}

/// A plan made for a passkey step-up (FT-466): the action digest the
/// passkey challenge is bound to, and the plan answer to show.
pub struct OwnerPlanned {
    pub action: String,
    pub reply: CommandReply,
}

pub trait Commands: Send + Sync + 'static {
    /// Run the envelope as `who`. Blocking (it may write to disk).
    fn run(&self, who: &Stamp, envelope: CommandEnvelope) -> CommandReply;

    /// Step-up, part 1 (FT-466): plan `envelope` (mode `plan`) as the owner
    /// on the web for the session's passkey `passkey` (its short id). A dry run: nothing
    /// is written until [`Commands::owner_apply`] gets a verified step-up.
    /// Only the ops a step-up may run plan at all (TRON refuses the rest).
    /// `Err` is the refusal to send.
    fn owner_plan(
        &self,
        _who: &Stamp,
        _passkey: &str,
        _envelope: CommandEnvelope,
    ) -> Result<OwnerPlanned, CommandReply> {
        Err(not_implemented())
    }

    /// What a signed-in person is shown about the stored file `blob`
    /// (`blob:sha256:<hex>`) before they forget it (FT-1554). Read only.
    fn forget_read(&self, _who: &Stamp, _blob: &str) -> CommandReply {
        not_implemented()
    }

    /// The stored files that are on no item (FT-1554), for a signed-in
    /// person: no bytes. Read only.
    fn unattached_files(&self, _who: &Stamp) -> CommandReply {
        not_implemented()
    }

    /// The hidden values (serial, plate, VIN) of `assets`, for the passkey
    /// `proof` that approved reading exactly that set (FT-2012). Read only.
    fn reveal(
        &self,
        _who: &Stamp,
        _proof: StepUp,
        _assets: &[RevealAsset],
        _auth_now: i64,
    ) -> CommandReply {
        not_implemented()
    }

    /// The action digest of plan `plan_id`, when this session made it for
    /// `passkey` and it is still held.
    fn owner_action(&self, _who: &Stamp, _passkey: &str, _plan_id: &str) -> Option<String> {
        None
    }

    /// Step-up, part 2: apply plan `plan_id` as the owner on the web, with
    /// the step-up `proof` that approved exactly its action. `auth_now` is
    /// the sign-in clock (`PortalAuth::now_ms`), the one the proof was
    /// stamped with: its age is measured on that clock, never the wall clock,
    /// which can be behind it (FT-1516).
    fn owner_apply(
        &self,
        _who: &Stamp,
        _proof: StepUp,
        _plan_id: &str,
        _key: &str,
        _auth_now: i64,
    ) -> CommandReply {
        not_implemented()
    }
}

fn not_implemented() -> CommandReply {
    CommandReply {
        status: StatusCode::NOT_IMPLEMENTED,
        body: json!({"error": "not_implemented"}),
    }
}

/// No runner: the gate and the shape check still run, then 501.
pub struct NoCommands;

impl Commands for NoCommands {
    fn run(&self, _who: &Stamp, _envelope: CommandEnvelope) -> CommandReply {
        not_implemented()
    }
}

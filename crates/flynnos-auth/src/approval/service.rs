//! The approval flow over an [`ApprovalBook`] the caller loads and saves
//! (under the store lock, read-modify-write: see [`super::ApprovalStore`]).
//!
//! Every mutating call may change the book even when it returns an error (a
//! counted failure, an expiry); always save what the closure left.
//!
//! Who may call what is in the types:
//!
//! - [`propose`] takes the request's [`Principal`]. A Portal (Flynn) origin
//!   is refused: his own actions never need an approval (FT-319, F-065.1,
//!   F-049). An agent's name comes from its [`AgentPrincipal`], which can
//!   never be `flynn`.
//! - [`open`], [`challenge`], [`approve`], [`deny`] and [`list_pending`]
//!   take a [`PortalPrincipal`], which only `Portal::authenticate` makes from
//!   a live `__Host-session` cookie. An agent token cannot become one.
//! - [`consume`] is the executor's call and takes the plan it is about to
//!   run, nothing else.
//!
//! [`AgentPrincipal`]: crate::portal_session::AgentPrincipal

use super::model::{
    Approval, ApprovalBook, ApprovalState, ChangeClass, Evidence, ProposedBy, SafetyCase,
};
use super::{
    APPROVED_TTL_MS, CHALLENGE_TAG, KEEP_CLOSED_MS, MAX_APPROVE_TRIES, MAX_CITATION, MAX_CITATIONS,
    MAX_LIVE, MAX_LONG_FIELD, MAX_SHORT_FIELD, MAX_SUMMARY, OPENED_TTL_MS, PENDING_TTL_MS,
};
use crate::Rng;
use crate::leak_scan::token_shaped;
use crate::portal_session::{Passkey, PortalPrincipal, PortalState, Principal};
use crate::secret::{self, ct_eq};
use flynnos_webauthn::{
    AssertionInput, ChallengeSource, PublicKey, Purpose, RelyingParty, StoredCredential, b64,
    verify_assertion,
};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalError {
    /// Flynn's own action (a Portal session): it never needs an approval.
    OwnerActionNeedsNoApproval,
    /// The change class does not need Flynn's physical OK.
    NotGated,
    /// The stamped model name is missing, malformed or names the owner.
    BadProposer,
    /// Not 64 lowercase hex characters.
    BadPlanHash,
    BadSummary,
    /// No case, no approval: this field is empty, too long or unsafe text.
    BadCase(&'static str),
    /// Too many proposals waiting at once.
    TooManyLive,
    NotFound,
    Expired,
    /// The record is not in the state this step needs (it holds the state
    /// it is in).
    WrongState(ApprovalState),
    /// The assertion names a credential that is not an enrolled passkey.
    UnknownCredential,
    /// The passkey check refused it (the code says why).
    Webauthn(flynnos_webauthn::Error),
    /// That failure was the last allowed one: the record is now denied.
    TooManyTries,
    /// The plan about to run is not the plan that was approved.
    PlanMismatch,
    /// Re-check: the record holds no evidence.
    NoEvidence,
    /// A device risk code this crate does not know: refused rather than
    /// treated as ungated (fail closed).
    UnknownRiskCode,
    /// A live record for this plan from this proposer already exists with a
    /// different summary or case. Flynn would be approving text he never
    /// saw; wait for it to close (or ask Flynn to deny it) and propose
    /// again.
    ProposalChanged,
}

impl ApprovalError {
    pub fn code(self) -> &'static str {
        match self {
            ApprovalError::OwnerActionNeedsNoApproval => "owner_action_needs_no_approval",
            ApprovalError::NotGated => "not_gated",
            ApprovalError::BadProposer => "bad_proposer",
            ApprovalError::BadPlanHash => "bad_plan_hash",
            ApprovalError::BadSummary => "bad_summary",
            ApprovalError::BadCase(_) => "bad_case",
            ApprovalError::TooManyLive => "too_many_pending",
            ApprovalError::NotFound => "not_found",
            ApprovalError::Expired => "expired",
            ApprovalError::WrongState(_) => "wrong_state",
            ApprovalError::UnknownCredential => "unknown_credential",
            ApprovalError::Webauthn(e) => e.code(),
            ApprovalError::TooManyTries => "too_many_tries",
            ApprovalError::PlanMismatch => "plan_mismatch",
            ApprovalError::NoEvidence => "no_evidence",
            ApprovalError::UnknownRiskCode => "unknown_risk_code",
            ApprovalError::ProposalChanged => "proposal_changed",
        }
    }
}

impl std::fmt::Display for ApprovalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApprovalError::BadCase(field) => write!(f, "bad_case: {field}"),
            ApprovalError::WrongState(s) => write!(f, "wrong_state: {}", s.as_str()),
            e => f.write_str(e.code()),
        }
    }
}

impl std::error::Error for ApprovalError {}

impl From<flynnos_webauthn::Error> for ApprovalError {
    fn from(e: flynnos_webauthn::Error) -> Self {
        ApprovalError::Webauthn(e)
    }
}

// ------------------------------------------------------------------ checks

/// Does this action need Flynn's physical OK? Only an agent's change of a
/// gated class (RL-60). Flynn's own actions, in HA or the Portal, never do
/// (FT-319).
pub fn needs_approval(origin: &Principal, class: ChangeClass) -> bool {
    matches!(origin, Principal::Agent(_)) && class.needs_owner_ok()
}

fn plan_hash_ok(h: &str) -> bool {
    h.len() == 64
        && h.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// One line: trimmed, 1 to `max` characters, no control characters, not
/// token-shaped (a pasted secret never reaches a page).
fn line(s: &str, max: usize) -> Option<String> {
    let t = s.trim();
    let ok = !t.is_empty()
        && t.chars().count() <= max
        && !t.chars().any(char::is_control)
        && !token_shaped(t);
    ok.then(|| t.to_string())
}

/// A paragraph: like [`line`], but newlines are allowed.
fn block(s: &str, max: usize) -> Option<String> {
    let t = s.trim();
    let ok = !t.is_empty()
        && t.chars().count() <= max
        && !t.chars().any(|c| c.is_control() && c != '\n')
        && !token_shaped(t);
    ok.then(|| t.to_string())
}

/// The case as it will be stored, or the first field that fails.
fn clean_case(c: &SafetyCase) -> Result<SafetyCase, ApprovalError> {
    let short = |v: &str, name| line(v, MAX_SHORT_FIELD).ok_or(ApprovalError::BadCase(name));
    let long = |v: &str, name| block(v, MAX_LONG_FIELD).ok_or(ApprovalError::BadCase(name));
    if c.citations.is_empty() || c.citations.len() > MAX_CITATIONS {
        return Err(ApprovalError::BadCase("citations"));
    }
    let citations = c
        .citations
        .iter()
        .map(|x| line(x, MAX_CITATION).ok_or(ApprovalError::BadCase("citations")))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SafetyCase {
        equipment: short(&c.equipment, "equipment")?,
        setting: short(&c.setting, "setting")?,
        old_value: short(&c.old_value, "old_value")?,
        new_value: short(&c.new_value, "new_value")?,
        why: long(&c.why, "why")?,
        hazards: long(&c.hazards, "hazards")?,
        rollback: long(&c.rollback, "rollback")?,
        citations,
    })
}

/// The proposer, from the verified principal only. The model name is what
/// the server knows about the agent's session, never a field the agent
/// filled in.
fn proposer(origin: &Principal, model: &str) -> Result<ProposedBy, ApprovalError> {
    let agent = match origin {
        Principal::Portal(_) => return Err(ApprovalError::OwnerActionNeedsNoApproval),
        Principal::Agent(a) => a.name(),
    };
    if crate::client::is_human_name(agent)
        || !crate::client::name_ok(model)
        || crate::client::is_human_name(model)
    {
        return Err(ApprovalError::BadProposer);
    }
    Ok(ProposedBy {
        agent: agent.to_string(),
        model: model.to_string(),
    })
}

/// A new record id: 128 random bits as lowercase hex in four dot-separated
/// groups of eight. The dots keep a non-secret handle from looking like a
/// token to [`crate::leak_scan`] (which flags 32-character runs).
pub fn new_id(rng: &dyn Rng) -> String {
    let mut b = [0u8; 16];
    rng.fill(&mut b);
    b.chunks(4).map(secret::hex).collect::<Vec<_>>().join(".")
}

fn id_ok(id: &str) -> bool {
    let parts: Vec<&str> = id.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            p.len() == 8
                && p.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

fn find(book: &ApprovalBook, id: &str) -> Result<usize, ApprovalError> {
    if !id_ok(id) {
        return Err(ApprovalError::NotFound);
    }
    book.records
        .iter()
        .position(|r| r.id == id)
        .ok_or(ApprovalError::NotFound)
}

/// Expire every live record whose window has passed, and drop closed
/// records with no evidence after [`KEEP_CLOSED_MS`]. Records with evidence
/// are kept (they are rare, and custody wants them).
fn tidy(book: &mut ApprovalBook, now: i64) {
    for r in &mut book.records {
        if r.state.is_live() && now >= r.expires_ms {
            r.state = ApprovalState::Expired;
            r.closed_ms = Some(r.expires_ms);
        }
    }
    book.records.retain(|r| {
        r.state.is_live()
            || r.evidence.is_some()
            || now - r.closed_ms.unwrap_or(r.created_ms) <= KEEP_CLOSED_MS
    });
}

// ------------------------------------------------------------- the views

/// One row of the pending list: the one-line summary, no case text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PendingRow {
    pub id: String,
    pub summary: String,
    pub agent: String,
    pub model: String,
    pub state: &'static str,
    pub created_ms: i64,
    pub expires_ms: i64,
}

/// What the approval page shows once opened. No nonce, no evidence, and
/// only the first 12 characters of the plan hash (to match by eye).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ApprovalView {
    pub id: String,
    pub summary: String,
    pub agent: String,
    pub model: String,
    pub class: &'static str,
    pub plan_short: String,
    pub case: SafetyCase,
    pub state: &'static str,
    pub created_ms: i64,
    pub opened_ms: Option<i64>,
    pub expires_ms: i64,
}

fn view(r: &Approval) -> ApprovalView {
    ApprovalView {
        id: r.id.clone(),
        summary: r.summary.clone(),
        agent: r.proposed_by.agent.clone(),
        model: r.proposed_by.model.clone(),
        class: r.class.as_str(),
        plan_short: r.plan_hash.chars().take(12).collect(),
        case: r.case.clone(),
        state: r.state.as_str(),
        created_ms: r.created_ms,
        opened_ms: r.opened_ms,
        expires_ms: r.expires_ms,
    }
}

/// The WebAuthn request options the page hands to
/// `navigator.credentials.get`. This is ceremony material, not page text:
/// the challenge is base64url by necessity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ApprovalChallenge {
    /// base64url of the derived 32-byte challenge.
    pub challenge_b64: String,
    /// Always `"required"`: Face ID / Touch ID, never a bare tap. The
    /// verifier refuses an answer without the UV flag regardless.
    pub user_verification: &'static str,
    /// How long the opened window has left.
    pub timeout_ms: i64,
}

// ------------------------------------------------------------- the flow

/// What [`propose`] gives back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposed {
    pub id: String,
    /// True when an identical live proposal (same proposer, plan hash,
    /// summary and case) already existed and its id is returned instead of
    /// a new record.
    pub existing: bool,
    pub expires_ms: i64,
}

/// An agent proposes a change that needs Flynn's physical OK.
///
/// `origin` is the request's verified principal; `model` is the model the
/// server has on record for that agent's session. The same proposer
/// proposing the same `plan_hash` with the same summary and case while a
/// record is still live gets that record's id back, not a second record;
/// with a different summary or case it gets
/// [`ApprovalError::ProposalChanged`] and nothing changes.
#[allow(clippy::too_many_arguments)] // one flat call per proposal field
pub fn propose(
    book: &mut ApprovalBook,
    origin: &Principal,
    model: &str,
    class: ChangeClass,
    plan_hash: &str,
    summary: &str,
    case: &SafetyCase,
    rng: &dyn Rng,
    now: i64,
) -> Result<Proposed, ApprovalError> {
    let by = proposer(origin, model)?;
    if !class.needs_owner_ok() {
        return Err(ApprovalError::NotGated);
    }
    if !plan_hash_ok(plan_hash) {
        return Err(ApprovalError::BadPlanHash);
    }
    let summary = line(summary, MAX_SUMMARY).ok_or(ApprovalError::BadSummary)?;
    let case = clean_case(case)?;
    tidy(book, now);
    if let Some(r) = book
        .records
        .iter()
        .find(|r| r.state.is_live() && r.plan_hash == plan_hash && r.proposed_by == by)
    {
        // only an identical proposal (same cleaned summary and case) gets
        // the live record back: never one whose text changed, so a record
        // (approved or not) is never handed out for words Flynn did not see
        if r.summary != summary || r.case != case {
            return Err(ApprovalError::ProposalChanged);
        }
        return Ok(Proposed {
            id: r.id.clone(),
            existing: true,
            expires_ms: r.expires_ms,
        });
    }
    if book.records.iter().filter(|r| r.state.is_live()).count() >= MAX_LIVE {
        return Err(ApprovalError::TooManyLive);
    }
    let mut id = new_id(rng);
    while book.records.iter().any(|r| r.id == id) {
        id = new_id(rng);
    }
    let expires_ms = now.saturating_add(PENDING_TTL_MS);
    book.records.push(Approval {
        id: id.clone(),
        created_ms: now,
        proposed_by: by,
        class,
        plan_hash: plan_hash.to_string(),
        summary,
        case,
        state: ApprovalState::Pending,
        opened_ms: None,
        expires_ms,
        nonce: None,
        failures: 0,
        approved_ms: None,
        closed_ms: None,
        evidence: None,
    });
    Ok(Proposed {
        id,
        existing: false,
        expires_ms,
    })
}

/// Flynn opens the page. The first open makes the nonce and starts the
/// [`OPENED_TTL_MS`] window; opening again inside the window shows the same
/// record without extending it. An expired, approved, denied or used record
/// never opens.
pub fn open(
    book: &mut ApprovalBook,
    id: &str,
    _who: &PortalPrincipal,
    rng: &dyn Rng,
    now: i64,
) -> Result<ApprovalView, ApprovalError> {
    tidy(book, now);
    let i = find(book, id)?;
    let r = &mut book.records[i];
    match r.state {
        ApprovalState::Pending => {
            r.state = ApprovalState::Opened;
            r.opened_ms = Some(now);
            r.nonce = Some(secret::new_id(rng, 32));
            r.expires_ms = now.saturating_add(OPENED_TTL_MS);
        }
        ApprovalState::Opened => {}
        ApprovalState::Expired => return Err(ApprovalError::Expired),
        s => return Err(ApprovalError::WrongState(s)),
    }
    Ok(view(r))
}

/// `SHA-256("flynnos-approval-v1" || 0x00 || plan_hash || 0x00 || nonce)`,
/// over the stored ASCII forms (64 lowercase hex characters each). Not
/// random: the signature over it is bound to this exact plan and this one
/// opening of this one record.
pub fn derive_challenge(plan_hash: &str, nonce: &str) -> [u8; 32] {
    let mut h = disc_sha256::Sha256::new();
    h.update(CHALLENGE_TAG.as_bytes());
    h.update(&[0]);
    h.update(plan_hash.as_bytes());
    h.update(&[0]);
    h.update(nonce.as_bytes());
    h.finalize()
}

/// The challenge binding string: record id and plan hash.
fn binding(r: &Approval) -> String {
    format!("{}/{}", r.id, r.plan_hash)
}

/// `flynnos-webauthn` has no approval purpose and `challenge.rs` is left
/// alone; the purpose value only routes inside `verify_assertion` to
/// [`Derived`], which accepts nothing else. `SignIn` rather than `Reauth`:
/// a `Reauth` assertion is a proof other flows accept, a `SignIn` one is
/// not, and in any case the `VerifiedAssertion` never leaves [`approve`].
const APPROVAL_PURPOSE: Purpose = Purpose::SignIn;

/// A challenge source holding exactly one derived challenge for one record.
/// Nothing is stored: single use comes from the record's state (`opened`
/// becomes `approved` on the first good answer, and a new opening of another
/// record has another nonce).
struct Derived {
    id: String,
    binding: String,
    challenge: [u8; 32],
}

impl ChallengeSource for Derived {
    fn open(
        &mut self,
        id: &str,
        purpose: Purpose,
        binding: &str,
        _now_ms: i64,
    ) -> Result<[u8; 32], flynnos_webauthn::Error> {
        if id != self.id {
            return Err(flynnos_webauthn::Error::ChallengeUnknown);
        }
        if purpose != APPROVAL_PURPOSE {
            return Err(flynnos_webauthn::Error::ChallengeWrongPurpose);
        }
        if binding != self.binding {
            return Err(flynnos_webauthn::Error::ChallengeWrongBinding);
        }
        Ok(self.challenge)
    }

    fn finish(&mut self, _id: &str, _now_ms: i64) -> Result<(), flynnos_webauthn::Error> {
        Ok(())
    }
}

/// The opened record, its nonce, or why not (read only).
fn opened(r: &Approval, now: i64) -> Result<&str, ApprovalError> {
    match r.state {
        ApprovalState::Opened if now < r.expires_ms => {}
        ApprovalState::Opened | ApprovalState::Expired => return Err(ApprovalError::Expired),
        s => return Err(ApprovalError::WrongState(s)),
    }
    r.nonce.as_deref().ok_or(ApprovalError::WrongState(r.state))
}

/// The WebAuthn options for an opened record.
pub fn challenge(
    book: &ApprovalBook,
    id: &str,
    _who: &PortalPrincipal,
    now: i64,
) -> Result<ApprovalChallenge, ApprovalError> {
    let r = &book.records[find(book, id)?];
    let nonce = opened(r, now)?;
    Ok(ApprovalChallenge {
        challenge_b64: b64::encode(&derive_challenge(&r.plan_hash, nonce)),
        user_verification: "required",
        timeout_ms: r.expires_ms - now,
    })
}

/// What the browser sends back from `navigator.credentials.get`.
pub struct ApprovalAnswer<'a> {
    pub credential_id: &'a [u8],
    pub authenticator_data: &'a [u8],
    pub client_data_json: &'a [u8],
    pub signature: &'a [u8],
}

/// A good approval. Save `new_counter` on the passkey with
/// [`note_passkey_use`] (it lives in `portal.json`, a different file).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approved {
    pub id: String,
    pub passkey_id: String,
    pub credential_id: String,
    pub new_counter: u32,
    /// [`consume`] must come before this.
    pub expires_ms: i64,
}

/// Verify one fresh assertion against an enrolled passkey; the stored
/// counter is the passkey's.
fn check_answer(
    r: &Approval,
    nonce: &str,
    a: &ApprovalAnswer<'_>,
    rp: &RelyingParty,
    passkeys: &[Passkey],
    now: i64,
) -> Result<(usize, u32), ApprovalError> {
    let cid = b64::encode(a.credential_id);
    let i = passkeys
        .iter()
        .position(|p| ct_eq(p.credential_id.as_bytes(), cid.as_bytes()))
        .ok_or(ApprovalError::UnknownCredential)?;
    let p = &passkeys[i];
    let key = b64::decode(&p.key)
        .ok_or(flynnos_webauthn::Error::BadKey)
        .and_then(|k| PublicKey::from_stored(&p.alg, &k))?;
    let mut source = Derived {
        id: r.id.clone(),
        binding: binding(r),
        challenge: derive_challenge(&r.plan_hash, nonce),
    };
    let bind = binding(r);
    let input = AssertionInput {
        challenge_id: &r.id,
        purpose: APPROVAL_PURPOSE,
        binding: &bind,
        credential_id: a.credential_id,
        authenticator_data: a.authenticator_data,
        client_data_json: a.client_data_json,
        signature: a.signature,
    };
    let stored = StoredCredential {
        credential_id: a.credential_id,
        public_key: &key,
        counter: p.counter,
    };
    // the proof stays here: it is never handed to anything else
    let v = verify_assertion(rp, &mut source, now, &input, &stored)?;
    Ok((i, v.new_counter()))
}

/// Flynn signs. Runs a fresh WebAuthn assertion (user verification
/// required) over the derived challenge, with an enrolled passkey's stored
/// key and counter, against `rp`'s RP ID and exact origin. On success the
/// record is `approved` with the raw answer kept as evidence. A failed
/// answer changes nothing but the failure count; at [`MAX_APPROVE_TRIES`]
/// the record is denied.
#[allow(clippy::too_many_arguments)] // one flat call per request field
pub fn approve(
    book: &mut ApprovalBook,
    id: &str,
    _who: &PortalPrincipal,
    answer: &ApprovalAnswer<'_>,
    rp: &RelyingParty,
    passkeys: &[Passkey],
    now: i64,
) -> Result<Approved, ApprovalError> {
    tidy(book, now);
    let i = find(book, id)?;
    let r = &book.records[i];
    let nonce = opened(r, now)?.to_string();
    match check_answer(r, &nonce, answer, rp, passkeys, now) {
        Ok((pi, new_counter)) => {
            let p = &passkeys[pi];
            let r = &mut book.records[i];
            r.state = ApprovalState::Approved;
            r.approved_ms = Some(now);
            r.expires_ms = now.saturating_add(APPROVED_TTL_MS);
            r.evidence = Some(Evidence {
                passkey_id: p.id.clone(),
                credential_id: p.credential_id.clone(),
                authenticator_data: b64::encode(answer.authenticator_data),
                client_data_json: b64::encode(answer.client_data_json),
                signature: b64::encode(answer.signature),
                alg: p.alg.clone(),
                public_key: p.key.clone(),
                counter: new_counter,
                rp_id: rp.rp_id().to_string(),
                origin: rp.origin().to_string(),
                verified_ms: now,
            });
            Ok(Approved {
                id: r.id.clone(),
                passkey_id: p.id.clone(),
                credential_id: p.credential_id.clone(),
                new_counter,
                expires_ms: r.expires_ms,
            })
        }
        Err(e) => {
            let r = &mut book.records[i];
            r.failures += 1;
            if r.failures >= MAX_APPROVE_TRIES {
                r.state = ApprovalState::Denied;
                r.closed_ms = Some(now);
                return Err(ApprovalError::TooManyTries);
            }
            Err(e)
        }
    }
}

/// Save the approving passkey's new counter and last use in the portal
/// store (call inside `PortalStore::update` after the approval is saved).
/// The counter never goes down, even if a sign-in moved it on meanwhile.
pub fn note_passkey_use(st: &mut PortalState, ok: &Approved, now: i64) -> bool {
    match st
        .passkeys
        .iter_mut()
        .find(|p| p.id == ok.passkey_id && p.credential_id == ok.credential_id)
    {
        Some(p) => {
            p.counter = p.counter.max(ok.new_counter);
            p.last_used = Some(p.last_used.unwrap_or(now).max(now));
            true
        }
        None => false,
    }
}

/// What [`consume`] hands the executor to journal with the change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Consumed {
    pub id: String,
    pub plan_hash: String,
    pub proposed_by: ProposedBy,
    pub approved_ms: i64,
    pub passkey_id: String,
}

/// The executor, right before running the change: succeeds only for an
/// `approved` record, inside [`APPROVED_TTL_MS`] of the signature, whose
/// plan hash is exactly the plan about to run. It marks the record `used`;
/// a second call fails. Run it under the store lock
/// ([`super::ApprovalStore::consume`]) so of two racing callers one wins.
/// A refused call leaves the record as it was.
pub fn consume(
    book: &mut ApprovalBook,
    id: &str,
    plan_hash: &str,
    now: i64,
) -> Result<Consumed, ApprovalError> {
    if !plan_hash_ok(plan_hash) {
        return Err(ApprovalError::BadPlanHash);
    }
    tidy(book, now);
    let i = find(book, id)?;
    let r = &mut book.records[i];
    match r.state {
        ApprovalState::Approved => {}
        ApprovalState::Expired => return Err(ApprovalError::Expired),
        s => return Err(ApprovalError::WrongState(s)),
    }
    if !ct_eq(r.plan_hash.as_bytes(), plan_hash.as_bytes()) {
        return Err(ApprovalError::PlanMismatch);
    }
    let (Some(approved_ms), Some(ev)) = (r.approved_ms, r.evidence.as_ref()) else {
        return Err(ApprovalError::NoEvidence);
    };
    let out = Consumed {
        id: r.id.clone(),
        plan_hash: r.plan_hash.clone(),
        proposed_by: r.proposed_by.clone(),
        approved_ms,
        passkey_id: ev.passkey_id.clone(),
    };
    r.state = ApprovalState::Used;
    r.closed_ms = Some(now);
    Ok(out)
}

/// Flynn says no. Works on any live record (an approved one too, until it
/// is used).
pub fn deny(
    book: &mut ApprovalBook,
    id: &str,
    _who: &PortalPrincipal,
    now: i64,
) -> Result<(), ApprovalError> {
    tidy(book, now);
    let i = find(book, id)?;
    let r = &mut book.records[i];
    match r.state {
        s if s.is_live() => {
            r.state = ApprovalState::Denied;
            r.closed_ms = Some(now);
            Ok(())
        }
        ApprovalState::Expired => Err(ApprovalError::Expired),
        s => Err(ApprovalError::WrongState(s)),
    }
}

/// Records waiting for Flynn (pending or opened, not yet expired), newest
/// first: the one-line summary and who asked, never the case text.
pub fn list_pending(book: &ApprovalBook, _who: &PortalPrincipal, now: i64) -> Vec<PendingRow> {
    let mut rows: Vec<PendingRow> = book
        .records
        .iter()
        .filter(|r| {
            matches!(r.state, ApprovalState::Pending | ApprovalState::Opened) && now < r.expires_ms
        })
        .map(|r| PendingRow {
            id: r.id.clone(),
            summary: r.summary.clone(),
            agent: r.proposed_by.agent.clone(),
            model: r.proposed_by.model.clone(),
            state: r.state.as_str(),
            created_ms: r.created_ms,
            expires_ms: r.expires_ms,
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.created_ms));
    rows
}

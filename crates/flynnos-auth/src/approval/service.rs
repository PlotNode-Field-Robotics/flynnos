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
//! - [`open`], [`approve`] and [`deny_signed`] also take a [`DeviceCheck`]
//!   and refuse anyone but the approval device themselves (FT-316), before
//!   anything else: no caller (the HTTP layer, a future executor) can skip
//!   the "iPhone only" check, and a refused call changes nothing.
//! - [`consume`] is the executor's call and takes the plan it is about to
//!   run, nothing else.
//!
//! [`AgentPrincipal`]: crate::portal_session::AgentPrincipal

use super::device::DeviceCheck;
use super::model::{
    Approval, ApprovalBook, ApprovalState, ChangeClass, Evidence, ProposedBy, SafetyCase,
};
use super::{
    APPROVED_TTL_MS, CHALLENGE_TAG, DENY_CHALLENGE_TAG, KEEP_CLOSED_MS, MAX_APPROVE_TRIES,
    MAX_CITATION, MAX_CITATIONS, MAX_LIVE, MAX_LONG_FIELD, MAX_PLAN_BYTES, MAX_SHORT_FIELD,
    MAX_SUMMARY, OPENED_TTL_MS, PENDING_TTL_MS,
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
use serde_json::{Map, Value};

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
    /// The plan bytes are over [`MAX_PLAN_BYTES`].
    PlanTooLarge,
    /// The plan bytes are not a device plan this page can show in full
    /// (not UTF-8 JSON, not `{"device_ops": [...]}` of device ops, an
    /// unknown key, an argument key that is not `[a-z][a-z0-9_]{0,63}`, or
    /// text that holds a hidden character or is token-shaped).
    BadPlan,
    /// The plan bytes do not hash to the plan hash (at propose time, or the
    /// stored bytes were changed since).
    PlanBytesMismatch,
    /// The plan bytes parse, but are not their own canonical (JCS) text: a
    /// repeated key, other key order, spaces. TRON hashes only canonical
    /// text, so such bytes could never be the plan that runs, and a repeated
    /// key could show Flynn one value while another is meant.
    PlanNotCanonical,
    /// The request does not come from the approval device: the one
    /// signed-in session Flynn bound for approvals (FT-316). A session on
    /// another device, or no bound device at all, is refused.
    NotApprovalDevice,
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
            ApprovalError::PlanTooLarge => "plan_too_large",
            ApprovalError::BadPlan => "bad_plan",
            ApprovalError::PlanBytesMismatch => "plan_bytes_mismatch",
            ApprovalError::PlanNotCanonical => "plan_not_canonical",
            ApprovalError::NotApprovalDevice => "not_approval_device",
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

/// General Category Cf (format), Unicode 16.0.0, from the UCD
/// (`extracted/DerivedGeneralCategory.txt`, `; Cf`; adjacent ranges merged). Format
/// characters are invisible by design: bidi overrides and isolates,
/// zero-width spaces and joiners, invisible operators, the TAG block
/// (E0001, E0020..E007F), the Arabic and Syriac number and abbreviation
/// marks, interlinear annotation, shorthand and musical format controls.
/// Sorted, non-overlapping, inclusive.
const FORMAT_CF: &[(u32, u32)] = &[
    (0x00AD, 0x00AD),
    (0x0600, 0x0605),
    (0x061C, 0x061C),
    (0x06DD, 0x06DD),
    (0x070F, 0x070F),
    (0x0890, 0x0891),
    (0x08E2, 0x08E2),
    (0x180E, 0x180E),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x2064),
    (0x2066, 0x206F),
    (0xFEFF, 0xFEFF),
    (0xFFF9, 0xFFFB),
    (0x110BD, 0x110BD),
    (0x110CD, 0x110CD),
    (0x13430, 0x1343F),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0001, 0xE0001),
    (0xE0020, 0xE007F),
];

/// `Default_Ignorable_Code_Point`, Unicode 16.0.0, from the UCD
/// (`DerivedCoreProperties.txt`; adjacent ranges merged). These render as nothing when
/// a font has no glyph for them: besides most of Cf, the combining grapheme
/// joiner (034F), the Hangul fillers (115F, 1160, 3164, FFA0), the Khmer
/// inherent vowels (17B4, 17B5), the Mongolian free variation selectors
/// (180B..180F), the variation selectors (FE00..FE0F, E0100..E01EF), the
/// reserved FFF0..FFF8, and the whole E0000..E0FFF tag and supplement
/// block, assigned or not. Sorted, non-overlapping, inclusive.
const DEFAULT_IGNORABLE: &[(u32, u32)] = &[
    (0x00AD, 0x00AD),
    (0x034F, 0x034F),
    (0x061C, 0x061C),
    (0x115F, 0x1160),
    (0x17B4, 0x17B5),
    (0x180B, 0x180F),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x206F),
    (0x3164, 0x3164),
    (0xFE00, 0xFE0F),
    (0xFEFF, 0xFEFF),
    (0xFFA0, 0xFFA0),
    (0xFFF0, 0xFFF8),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0000, 0xE0FFF),
];

/// The line and paragraph separators (General Category Zl and Zp, Unicode
/// 16.0.0): not ignorable, but they break a line the page shows as one.
const SEPARATORS: &[(u32, u32)] = &[(0x2028, 0x2029)];

/// Every table [`hidden`] refuses, by name (the tests walk each one).
pub(crate) const HIDDEN_TABLES: &[(&str, &[(u32, u32)])] = &[
    ("Cf", FORMAT_CF),
    ("Default_Ignorable_Code_Point", DEFAULT_IGNORABLE),
    ("Zl/Zp", SEPARATORS),
];

fn in_table(table: &[(u32, u32)], c: u32) -> bool {
    table
        .binary_search_by(|&(lo, hi)| {
            if hi < c {
                std::cmp::Ordering::Less
            } else if lo > c {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// A character that changes or hides what the page shows without being
/// seen itself: a control character (Cc), any format character (Cf), any
/// default-ignorable code point (variation selectors, Hangul fillers, the
/// tag block and the rest of [`DEFAULT_IGNORABLE`]), or a line or paragraph
/// separator. `"\u{202E}03"` would show as "30"; TAG characters spell out
/// text nobody sees; a zero-width space inside a secret would slip past
/// the token check. The sets come from the data tables above (Unicode
/// 16.0.0), not from a hand-picked list.
pub(crate) fn hidden(c: char) -> bool {
    c.is_control()
        || HIDDEN_TABLES
            .iter()
            .any(|(_, table)| in_table(table, u32::from(c)))
}

/// An object key the page may show: `[a-z][a-z0-9_]{0,63}`. Plain ASCII
/// only, so two keys can never look alike (`to` and `to `, or `to` with a
/// Cyrillic `о`) and show Flynn two rows that read the same.
fn key_ok(k: &str) -> bool {
    let b = k.as_bytes();
    (1..=64).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

/// One line: trimmed, 1 to `max` characters, no control or hidden
/// characters ([`hidden`]), not token-shaped (a pasted secret never reaches
/// a page).
fn line(s: &str, max: usize) -> Option<String> {
    let t = s.trim();
    let ok =
        !t.is_empty() && t.chars().count() <= max && !t.chars().any(hidden) && !token_shaped(t);
    ok.then(|| t.to_string())
}

/// A paragraph: like [`line`], but newlines are allowed.
fn block(s: &str, max: usize) -> Option<String> {
    let t = s.trim();
    let ok = !t.is_empty()
        && t.chars().count() <= max
        && !t.chars().any(|c| hidden(c) && c != '\n')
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

// ------------------------------------------------------------- the plan

/// One device operation of the plan, parsed from the stored canonical bytes
/// (never from the agent's summary or case).
///
/// `setting`, `from` and `to` are lifted out of `args` where the op carries
/// them (`setting`, else `key`; `from`; `to`, else `value`), so the page can
/// show "setting: from -> to" plainly. `args` is always the op's whole
/// argument object, so nothing the executor will send is hidden.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PlanOp {
    pub device: String,
    pub action: String,
    pub setting: Option<String>,
    pub from: Option<Value>,
    pub to: Option<Value>,
    pub args: Value,
    /// The op's own one-line reason, as TRON recorded it in the plan.
    pub why: String,
}

/// A string safe to put on the page: non-empty, no control or hidden
/// characters ([`hidden`]), not token-shaped.
fn page_text(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(hidden) && !token_shaped(s)
}

/// Every object key in `v` is a plain key ([`key_ok`]), and every string
/// value has no control or hidden characters and is not token-shaped (an
/// empty value is allowed).
fn page_safe(v: &Value) -> bool {
    match v {
        Value::String(s) => s.is_empty() || page_text(s),
        Value::Array(a) => a.iter().all(page_safe),
        Value::Object(m) => m.iter().all(|(k, x)| key_ok(k) && page_safe(x)),
        Value::Null | Value::Bool(_) | Value::Number(_) => true,
    }
}

/// One device op object of TRON's plan: `op` (always `"device"`),
/// `device`, `action`, `why`, and an optional `args` object whose keys (at
/// any depth) are plain keys ([`key_ok`]). Anything else is refused rather
/// than left off the page.
fn parse_op(o: &Value) -> Result<PlanOp, ApprovalError> {
    let m: &Map<String, Value> = o.as_object().ok_or(ApprovalError::BadPlan)?;
    if m.keys()
        .any(|k| !["op", "device", "action", "args", "why"].contains(&k.as_str()))
    {
        return Err(ApprovalError::BadPlan);
    }
    if m.get("op").and_then(Value::as_str) != Some("device") {
        return Err(ApprovalError::BadPlan);
    }
    let text = |k: &str| {
        m.get(k)
            .and_then(Value::as_str)
            .filter(|s| page_text(s))
            .map(str::to_string)
            .ok_or(ApprovalError::BadPlan)
    };
    let (device, action, why) = (text("device")?, text("action")?, text("why")?);
    let args = match m.get("args") {
        None => Value::Object(Map::new()),
        Some(a @ Value::Object(_)) if page_safe(a) => a.clone(),
        Some(_) => return Err(ApprovalError::BadPlan),
    };
    // two names for one thing would show only one of them in the headline:
    // a plan that carries both is refused, not half shown
    if (args.get("to").is_some() && args.get("value").is_some())
        || (args.get("setting").is_some() && args.get("key").is_some())
    {
        return Err(ApprovalError::BadPlan);
    }
    let pick = |keys: &[&str]| keys.iter().find_map(|k| args.get(*k)).cloned();
    let setting = match pick(&["setting", "key"]) {
        None => None,
        Some(Value::String(s)) => Some(s),
        Some(_) => return Err(ApprovalError::BadPlan),
    };
    Ok(PlanOp {
        device,
        action,
        setting,
        from: pick(&["from"]),
        to: pick(&["to", "value"]),
        why,
        args,
    })
}

/// Parse canonical plan bytes into the ops the page shows. Does not check
/// the hash; see [`plan_ops`]. The bytes must be exactly the canonical (JCS)
/// text of what they parse to, as TRON writes it
/// (`flynnos_items::canon::canonical`): a repeated key, another key order or
/// any spacing is [`ApprovalError::PlanNotCanonical`].
fn parse_plan(plan: &[u8]) -> Result<Vec<PlanOp>, ApprovalError> {
    if plan.len() > MAX_PLAN_BYTES {
        return Err(ApprovalError::PlanTooLarge);
    }
    let text = std::str::from_utf8(plan).map_err(|_| ApprovalError::BadPlan)?;
    let v: Value = serde_json::from_str(text).map_err(|_| ApprovalError::BadPlan)?;
    let top = v.as_object().ok_or(ApprovalError::BadPlan)?;
    if top.len() != 1 {
        return Err(ApprovalError::BadPlan);
    }
    let ops = top
        .get("device_ops")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or(ApprovalError::BadPlan)?;
    let ops = ops.iter().map(parse_op).collect::<Result<Vec<_>, _>>()?;
    // the parser keeps the last of a repeated key: only the canonical text
    // of what was parsed proves the page shows every byte that was hashed
    if flynnos_items::canon::canonical(&v) != text {
        return Err(ApprovalError::PlanNotCanonical);
    }
    Ok(ops)
}

/// The record's stored plan bytes still hash to its plan hash.
pub(super) fn plan_intact(r: &Approval) -> Result<(), ApprovalError> {
    if ct_eq(
        super::plan_hash(r.plan.as_bytes()).as_bytes(),
        r.plan_hash.as_bytes(),
    ) {
        Ok(())
    } else {
        Err(ApprovalError::PlanBytesMismatch)
    }
}

/// The record's operations, parsed from its stored plan bytes after
/// checking they still hash to its plan hash.
fn plan_ops(r: &Approval) -> Result<Vec<PlanOp>, ApprovalError> {
    plan_intact(r)?;
    parse_plan(r.plan.as_bytes())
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
///
/// `ops` is the exact change: the device operations parsed from the stored
/// plan bytes, the same bytes the signature is bound to through the plan
/// hash. The agent's `summary` and `case` are shown beside them, never in
/// their place; where they disagree, `ops` is what will run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ApprovalView {
    pub id: String,
    pub summary: String,
    pub agent: String,
    pub model: String,
    pub class: &'static str,
    pub plan_short: String,
    pub ops: Vec<PlanOp>,
    pub case: SafetyCase,
    pub state: &'static str,
    pub created_ms: i64,
    pub opened_ms: Option<i64>,
    pub expires_ms: i64,
}

fn view(r: &Approval) -> Result<ApprovalView, ApprovalError> {
    Ok(ApprovalView {
        id: r.id.clone(),
        summary: r.summary.clone(),
        agent: r.proposed_by.agent.clone(),
        model: r.proposed_by.model.clone(),
        class: r.class.as_str(),
        plan_short: r.plan_hash.chars().take(12).collect(),
        ops: plan_ops(r)?,
        case: r.case.clone(),
        state: r.state.as_str(),
        created_ms: r.created_ms,
        opened_ms: r.opened_ms,
        expires_ms: r.expires_ms,
    })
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
/// server has on record for that agent's session. `plan` is the canonical
/// plan text TRON hashed into `plan_hash` (`{"device_ops": [...]}` in JCS
/// form): it must hash to `plan_hash` exactly
/// ([`ApprovalError::PlanBytesMismatch`]), be at most [`MAX_PLAN_BYTES`]
/// ([`ApprovalError::PlanTooLarge`]) and parse as device ops the page can
/// show in full ([`ApprovalError::BadPlan`]). It is stored in the record.
/// The same proposer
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
    plan: &[u8],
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
    if plan.len() > MAX_PLAN_BYTES {
        return Err(ApprovalError::PlanTooLarge);
    }
    if !ct_eq(super::plan_hash(plan).as_bytes(), plan_hash.as_bytes()) {
        return Err(ApprovalError::PlanBytesMismatch);
    }
    parse_plan(plan)?;
    // parse_plan checked it is UTF-8
    let plan = String::from_utf8(plan.to_vec()).map_err(|_| ApprovalError::BadPlan)?;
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
        plan,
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
/// never opens. A record whose stored plan bytes no longer hash to its plan
/// hash (or no longer parse) never opens either, and is left as it was.
/// Only the approval device opens ([`ApprovalError::NotApprovalDevice`]
/// otherwise, with nothing changed).
pub fn open(
    book: &mut ApprovalBook,
    id: &str,
    who: &PortalPrincipal,
    dev: DeviceCheck<'_>,
    rng: &dyn Rng,
    now: i64,
) -> Result<ApprovalView, ApprovalError> {
    dev.require(who, now)?;
    tidy(book, now);
    let i = find(book, id)?;
    // the exact change first: never open a record whose page could not
    // show the plan the signature binds
    plan_ops(&book.records[i])?;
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
    view(r)
}

/// What Flynn's signature says about a record. Each answer has its own
/// challenge, so a signature made for "deny" can never be sent as "approve"
/// (or the other way round).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Approve,
    Deny,
}

impl Decision {
    pub fn as_str(self) -> &'static str {
        match self {
            Decision::Approve => "approve",
            Decision::Deny => "deny",
        }
    }

    /// The challenge's domain tag.
    fn tag(self) -> &'static str {
        match self {
            Decision::Approve => CHALLENGE_TAG,
            Decision::Deny => DENY_CHALLENGE_TAG,
        }
    }
}

/// `SHA-256("flynnos-approval-v1" || 0x00 || plan_hash || 0x00 || nonce)`,
/// over the stored ASCII forms (64 lowercase hex characters each). Not
/// random: the signature over it is bound to this exact plan and this one
/// opening of this one record. This is the approve challenge, the one the
/// evidence is re-checked against.
pub fn derive_challenge(plan_hash: &str, nonce: &str) -> [u8; 32] {
    derive_decision_challenge(Decision::Approve, plan_hash, nonce)
}

/// The challenge for `decision`: [`derive_challenge`]'s form with that
/// decision's tag (`flynnos-approval-v1` to approve,
/// `flynnos-approval-deny-v1` to deny).
pub fn derive_decision_challenge(decision: Decision, plan_hash: &str, nonce: &str) -> [u8; 32] {
    let mut h = disc_sha256::Sha256::new();
    h.update(decision.tag().as_bytes());
    h.update(&[0]);
    h.update(plan_hash.as_bytes());
    h.update(&[0]);
    h.update(nonce.as_bytes());
    h.finalize()
}

/// The challenge binding string: record id, plan hash and decision.
fn binding(r: &Approval, decision: Decision) -> String {
    format!("{}/{}/{}", r.id, r.plan_hash, decision.as_str())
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

/// The WebAuthn options to approve an opened record.
pub fn challenge(
    book: &ApprovalBook,
    id: &str,
    who: &PortalPrincipal,
    now: i64,
) -> Result<ApprovalChallenge, ApprovalError> {
    challenge_for(book, id, who, Decision::Approve, now)
}

/// The WebAuthn options for `decision` on an opened record.
pub fn challenge_for(
    book: &ApprovalBook,
    id: &str,
    _who: &PortalPrincipal,
    decision: Decision,
    now: i64,
) -> Result<ApprovalChallenge, ApprovalError> {
    let r = &book.records[find(book, id)?];
    let nonce = opened(r, now)?;
    Ok(ApprovalChallenge {
        challenge_b64: b64::encode(&derive_decision_challenge(decision, &r.plan_hash, nonce)),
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

/// Verify one fresh assertion against the enrolled passkey `only` (the
/// one the approval device signed in with); the stored counter is the
/// passkey's. Any other passkey, even one enrolled on the same account, is
/// [`ApprovalError::UnknownCredential`].
#[allow(clippy::too_many_arguments)] // one flat call per check input
fn check_answer(
    r: &Approval,
    decision: Decision,
    nonce: &str,
    a: &ApprovalAnswer<'_>,
    rp: &RelyingParty,
    passkeys: &[Passkey],
    only: &str,
    now: i64,
) -> Result<(usize, u32), ApprovalError> {
    let cid = b64::encode(a.credential_id);
    let i = passkeys
        .iter()
        .position(|p| p.id == only && ct_eq(p.credential_id.as_bytes(), cid.as_bytes()))
        .ok_or(ApprovalError::UnknownCredential)?;
    let p = &passkeys[i];
    let key = b64::decode(&p.key)
        .ok_or(flynnos_webauthn::Error::BadKey)
        .and_then(|k| PublicKey::from_stored(&p.alg, &k))?;
    let mut source = Derived {
        id: r.id.clone(),
        binding: binding(r, decision),
        challenge: derive_decision_challenge(decision, &r.plan_hash, nonce),
    };
    let bind = binding(r, decision);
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

/// Flynn signs. Only the approval device ([`DeviceCheck`]; anyone else gets
/// [`ApprovalError::NotApprovalDevice`] and nothing changes, not even the
/// failure count). Runs a fresh WebAuthn assertion (user verification
/// required) over the derived challenge, with the stored key and counter of
/// the passkey that device signed in with, against `rp`'s RP ID and exact
/// origin. On success the record is `approved` with the raw answer kept as
/// evidence. A failed answer changes nothing but the failure count; at
/// [`MAX_APPROVE_TRIES`] the record is denied.
pub fn approve(
    book: &mut ApprovalBook,
    id: &str,
    who: &PortalPrincipal,
    dev: DeviceCheck<'_>,
    answer: &ApprovalAnswer<'_>,
    rp: &RelyingParty,
    now: i64,
) -> Result<Approved, ApprovalError> {
    dev.require(who, now)?;
    let passkeys = &dev.portal.passkeys;
    tidy(book, now);
    let i = find(book, id)?;
    let r = &book.records[i];
    let nonce = opened(r, now)?.to_string();
    let only = who.passkey_id();
    match check_answer(
        r,
        Decision::Approve,
        &nonce,
        answer,
        rp,
        passkeys,
        only,
        now,
    ) {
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
        Err(e) => Err(count_failure(book, i, e, now)),
    }
}

/// A failed signature on record `i`: count it, and deny the record at the
/// cap. Returns the error to give back.
fn count_failure(book: &mut ApprovalBook, i: usize, e: ApprovalError, now: i64) -> ApprovalError {
    let r = &mut book.records[i];
    r.failures += 1;
    if r.failures >= MAX_APPROVE_TRIES {
        r.state = ApprovalState::Denied;
        r.closed_ms = Some(now);
        return ApprovalError::TooManyTries;
    }
    e
}

/// A good signed "no" (see [`deny_signed`]). Save `new_counter` on the
/// passkey with [`note_deny_use`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedDenial {
    pub id: String,
    pub passkey_id: String,
    pub credential_id: String,
    pub new_counter: u32,
}

/// Flynn says no from the page, with the same device check and fresh
/// passkey check as an approval but over the deny challenge
/// ([`Decision::Deny`]). Only an opened record inside its window; a failed
/// answer counts like a failed approval. Nothing is kept as evidence: a
/// denied record never runs.
pub fn deny_signed(
    book: &mut ApprovalBook,
    id: &str,
    who: &PortalPrincipal,
    dev: DeviceCheck<'_>,
    answer: &ApprovalAnswer<'_>,
    rp: &RelyingParty,
    now: i64,
) -> Result<SignedDenial, ApprovalError> {
    dev.require(who, now)?;
    let passkeys = &dev.portal.passkeys;
    tidy(book, now);
    let i = find(book, id)?;
    let r = &book.records[i];
    let nonce = opened(r, now)?.to_string();
    let only = who.passkey_id();
    match check_answer(r, Decision::Deny, &nonce, answer, rp, passkeys, only, now) {
        Ok((pi, new_counter)) => {
            let p = &passkeys[pi];
            let r = &mut book.records[i];
            r.state = ApprovalState::Denied;
            r.closed_ms = Some(now);
            Ok(SignedDenial {
                id: r.id.clone(),
                passkey_id: p.id.clone(),
                credential_id: p.credential_id.clone(),
                new_counter,
            })
        }
        Err(e) => Err(count_failure(book, i, e, now)),
    }
}

/// Save a passkey's new counter and last use in the portal store. The
/// counter never goes down, even if a sign-in moved it on meanwhile.
fn note_use(
    st: &mut PortalState,
    passkey_id: &str,
    credential_id: &str,
    new_counter: u32,
    now: i64,
) -> bool {
    match st
        .passkeys
        .iter_mut()
        .find(|p| p.id == passkey_id && p.credential_id == credential_id)
    {
        Some(p) => {
            p.counter = p.counter.max(new_counter);
            p.last_used = Some(p.last_used.unwrap_or(now).max(now));
            true
        }
        None => false,
    }
}

/// Save the approving passkey's new counter and last use in the portal
/// store (call inside `PortalStore::update` after the approval is saved).
/// The counter never goes down, even if a sign-in moved it on meanwhile.
pub fn note_passkey_use(st: &mut PortalState, ok: &Approved, now: i64) -> bool {
    note_use(st, &ok.passkey_id, &ok.credential_id, ok.new_counter, now)
}

/// [`note_passkey_use`] for a signed denial.
pub fn note_deny_use(st: &mut PortalState, ok: &SignedDenial, now: i64) -> bool {
    note_use(st, &ok.passkey_id, &ok.credential_id, ok.new_counter, now)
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
/// plan hash is exactly the plan about to run, and whose stored plan bytes
/// still hash to it. It marks the record `used`;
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
    plan_intact(r)?;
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

/// Flynn says no, without a signature. Works on any live record (an approved
/// one too, until it is used). The Portal page does not use this: it denies
/// with a fresh passkey check ([`deny_signed`]). This is for the owner path.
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

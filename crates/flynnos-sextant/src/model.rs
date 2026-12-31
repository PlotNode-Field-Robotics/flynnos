//! The sextant data model (spec section 1). Persisted names are the short
//! keys in [`crate::store::Line`]; these are the long forms.

/// A DISC marker (the head sequence number).
pub type Seq = u64;

/// How the caller reached the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Door {
    Ssh,
    Local,
    Remote,
    Http,
}

impl Door {
    pub fn as_str(self) -> &'static str {
        match self {
            Door::Ssh => "ssh",
            Door::Local => "local",
            Door::Remote => "remote",
            Door::Http => "http",
        }
    }

    /// Unknown text maps to `None`; a caller that wants the spec's "missing
    /// means local" rule uses `parse(..).unwrap_or(Door::Local)`.
    pub fn parse(s: &str) -> Option<Door> {
        match s {
            "ssh" => Some(Door::Ssh),
            "local" => Some(Door::Local),
            "remote" => Some(Door::Remote),
            "http" => Some(Door::Http),
            _ => None,
        }
    }
}

/// The door's identity. Never an argument of a tool call.
#[derive(Clone, Debug)]
pub struct Principal {
    /// Forced-command `--agent`, or `remote-<client>`.
    pub agent: String,
    pub door: Door,
    /// `--human flynn`: never gated, never minted.
    pub human: bool,
    /// `!read_only` and the scopes allow write tools.
    pub can_write: bool,
    /// The SSH key it signed in with (Stage 6, `ExposeAuthInfo`), when known.
    pub key_fp: Option<String>,
}

impl Principal {
    /// C-3: sessions are minted only for write-capable, non-human principals.
    pub fn mints_session(&self) -> bool {
        self.can_write && !self.human
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// `"s-<n>-<r4>"`, see [`crate::state::Sextant::mint`].
    pub id: String,
    /// Bound principal; a handle is only valid for this agent.
    pub agent: String,
    pub door: Door,
    /// Connection label before minting (`stdio`, `mac-app`, a grant id).
    pub conn: String,
    pub created_ms: i64,
    pub last_call_ms: i64,
    pub last_brief_ms: Option<i64>,
    /// Marker of the last brief DELIVERED to this session.
    pub cursor: Option<Seq>,
    pub focus: Option<String>,
    /// When `focus` was last set (ms): an old focus is shown as stale.
    pub focus_ms: Option<i64>,
    /// Bootstrap version reported via `reconcile.wake`.
    pub wake: Option<String>,
    /// The SSH key fingerprint it signed in with (Stage 6), when known.
    pub key_fp: Option<String>,
    /// The model the session's agent says it is (RL-77). Self-reported: a
    /// claim, never checked.
    pub model: Option<String>,
    /// The work order it is bound to (`CP-<n>`, the number).
    pub work: Option<u64>,
    /// The session that issued that order.
    pub parent: Option<String>,
    /// The harness's own id for this session, so it can be found again.
    pub client: Option<String>,
    /// The rules version it was last served.
    pub rules_v: Option<String>,
    /// The hash of the brief it was last served (short hex).
    pub brief_hash: Option<String>,
    /// Its session card is on a receipt.
    pub carded: bool,
    pub briefs: u32,
    pub calls: u32,
    pub writes: u32,
}

/// Live (last call under 30 min), idle (under 24 h) or ended (24 h or more).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionStatus {
    Live,
    Idle,
    Ended,
}

impl SessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionStatus::Live => "live",
            SessionStatus::Idle => "idle",
            SessionStatus::Ended => "ended",
        }
    }
}

/// Read log entry: the item was shown at version `v`, at marker `m`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    pub v: u32,
    pub m: Seq,
}

/// Sort order is display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RClass {
    Safety,
    Behavioural,
    Informational,
}

impl RClass {
    pub fn as_str(self) -> &'static str {
        match self {
            RClass::Safety => "safety",
            RClass::Behavioural => "behavioural",
            RClass::Informational => "informational",
        }
    }

    pub fn parse(s: &str) -> Option<RClass> {
        match s {
            "safety" => Some(RClass::Safety),
            "behavioural" => Some(RClass::Behavioural),
            "informational" => Some(RClass::Informational),
            _ => None,
        }
    }

    /// Safety and behavioural retractions must be acknowledged.
    pub fn ack_required(self) -> bool {
        self != RClass::Informational
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RState {
    Undelivered,
    Delivered,
    Acknowledged,
    /// Reserved, Stage 7.
    Verified,
    Superseded,
}

impl RState {
    pub fn as_str(self) -> &'static str {
        match self {
            RState::Undelivered => "undelivered",
            RState::Delivered => "delivered",
            RState::Acknowledged => "acknowledged",
            RState::Verified => "verified",
            RState::Superseded => "superseded",
        }
    }

    /// Open means still on the brief: undelivered, or delivered and not acked.
    pub fn is_open(self) -> bool {
        matches!(self, RState::Undelivered | RState::Delivered)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Retraction {
    /// `"r:<seq>:<item id>"`, e.g. `r:1254:FT-12`.
    pub id: String,
    pub session: String,
    pub item: u64,
    pub class: RClass,
    pub seen_v: u32,
    pub seen_m: Seq,
    pub now_v: u32,
    /// Seq of the newest material change by someone else.
    pub seq: Seq,
    /// Field names, or `closed` `reopened` `voided` `kind` `parent` `link:blocks`.
    pub changed: Vec<String>,
    /// `status=doing; due=2026-12-09`, each at most 120 chars.
    pub was: String,
    pub is: String,
    /// Agent of the newest material change.
    pub by: String,
    pub state: RState,
    pub delivered_ms: Option<i64>,
    pub acked_ms: Option<i64>,
}

// `Ok` is 248 bytes, the next variant 24; returned by `resolve` once per call and matched at once, never stored
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    Ok(Session),
    /// No handle was sent.
    Missing,
    /// A handle this server does not know (pruned, restored, mistyped).
    Unknown(String),
    /// Another agent's handle: treated as missing, logged `foreign_session`.
    Foreign(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    pub minted: u64,
    pub writes_no_session: u64,
    pub gate_warned: u64,
    pub gate_refused: u64,
    pub acked: u64,
}

/// What caused a session to be minted or a brief to be delivered: the agent's
/// own `brief` call, or the briefing inside a gate refusal (which counts as the
/// orient so one retry passes, but is not the agent orienting first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Brief,
    Gate,
}

/// What the gate decided about one write (the `g` line `y` field).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateVerdict {
    Refused,
    Warned,
}

/// Why a gated write had no usable session (the `f` line `y` field).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailWhy {
    NoSession,
    UnknownSession,
    ForeignSession,
}

impl FailWhy {
    pub fn as_str(self) -> &'static str {
        match self {
            FailWhy::NoSession => "no_session",
            FailWhy::UnknownSession => "unknown_session",
            FailWhy::ForeignSession => "foreign_session",
        }
    }

    pub fn parse(s: &str) -> Option<FailWhy> {
        match s {
            "no_session" => Some(FailWhy::NoSession),
            "unknown_session" => Some(FailWhy::UnknownSession),
            "foreign_session" => Some(FailWhy::ForeignSession),
            _ => None,
        }
    }
}

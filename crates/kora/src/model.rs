//! What Kora keeps: incidents, would-haves with where they came from, and
//! scorecard marks. These are Kora's own records (in her event store), not
//! wire types: a Tentacle never sends them.

use kora_core::wire::{Cause, IncidentEvent, Severity, Urgency, WouldHave};
use serde::{Deserialize, Serialize};

/// The real devices' namespace.
pub const REAL: &str = "real";
/// The Proving Ground's namespace: never mixed with real devices.
pub const LAB: &str = "lab";

/// What kind of incident.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncidentKind {
    /// Related events on one device (kora-core's grouper).
    Events,
    /// A Tentacle stopped sending heartbeats.
    Silence,
    /// The same problem on several devices at once.
    Cross,
}

/// One incident as Kora keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IncidentRecord {
    /// Stable id (`inc-...`, `xinc-...`, `sinc-...`).
    pub id: String,
    /// The incident fingerprint: one ticket per fingerprint, and the alert
    /// cooldown counts per fingerprint. Stable across recurrences.
    pub fingerprint: String,
    pub kind: IncidentKind,
    /// The devices in it (one, except cross-device incidents).
    pub devices: Vec<String>,
    /// One line for people (scrubbed device text, data not instructions).
    pub title: String,
    pub urgency: Urgency,
    pub severity: Severity,
    pub opened_ms: i64,
    pub last_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_ms: Option<i64>,
    /// Events in it, all counts added.
    pub count: u64,
    pub cause: Cause,
    /// One entry per fingerprint, oldest first (capped by kora-core).
    #[serde(default)]
    pub events: Vec<IncidentEvent>,
    /// The playbooks that planned for it.
    #[serde(default)]
    pub playbooks: Vec<String>,
    /// Its would-have ids.
    #[serde(default)]
    pub would_haves: Vec<String>,
    /// The cross-device incident it is part of, if one opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cross: Option<String>,
    /// The ticket (`FT-n`), once written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// When it last alerted the phone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alerted_ms: Option<i64>,
    /// How many times it came back after closing (FT-1360): the same
    /// problem reopens its old incident instead of making a new one.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub reopens: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl IncidentRecord {
    pub fn is_open(&self) -> bool {
        self.closed_ms.is_none()
    }
}

/// Where a would-have came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// Kora's central planner, over the events she received.
    Kora,
    /// The Tentacle's own local rules, sent in a batch.
    Tentacle,
}

/// A would-have as Kora keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredWouldHave {
    /// `real` or `lab`.
    pub ns: String,
    pub origin: Origin,
    /// When Kora stored it.
    pub received_ms: i64,
    /// The incident it belongs to, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incident: Option<String>,
    /// Evidence lines beyond the trigger: the incident's other events,
    /// scrubbed, at the time of planning.
    #[serde(default)]
    pub evidence: Vec<String>,
    pub plan: WouldHave,
}

/// A scorecard verdict (design v2 section 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// A person or Claude later did the same fix.
    Agreed,
    /// A problem was fixed by hand and Kora had no plan for it.
    Missed,
    /// It would have acted, but should not have.
    Wrong,
    /// An alert nobody needed.
    Noise,
}

impl Verdict {
    pub const ALL: [Verdict; 4] = [
        Verdict::Agreed,
        Verdict::Missed,
        Verdict::Wrong,
        Verdict::Noise,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Agreed => "agreed",
            Verdict::Missed => "missed",
            Verdict::Wrong => "wrong",
            Verdict::Noise => "noise",
        }
    }

    pub fn parse(s: &str) -> Option<Verdict> {
        let s = s.trim().to_ascii_lowercase();
        Verdict::ALL.into_iter().find(|v| v.as_str() == s)
    }
}

/// One scorecard mark. The newest mark for a target wins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    /// `real` or `lab`.
    pub ns: String,
    /// A would-have id, or an incident id for `missed`.
    pub target: String,
    pub verdict: Verdict,
    /// Who marked it (the Portal session's person or an agent name).
    pub by: String,
    pub at_ms: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// The longest scorecard note.
pub const MAX_NOTE: usize = 500;

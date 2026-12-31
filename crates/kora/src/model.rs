//! What Kora keeps: incidents, would-haves with where they came from, and
//! scorecard marks. These are Kora's own records (in her event store), not
//! wire types: a Tentacle never sends them.

use kora_core::wire::{Cause, IncidentEvent, Severity, Urgency, WouldHave};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
    /// The systemd unit of each event that has one, by the event's
    /// fingerprint. Kept here and not on [`IncidentEvent`], which the
    /// Tentacle is built with too. Empty in a record from before.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub units: BTreeMap<String, String>,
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
    /// When Home Assistant last took a phone notice about it
    /// ([`crate::phone`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alerted_ms: Option<i64>,
    /// How many times it came back after closing (FT-1360): the same
    /// problem reopens its old incident instead of making a new one.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub reopens: u32,
    /// When it came back, oldest first, the newest [`MAX_RETURNS`]
    /// (FT-1402), by this server's clock. A return from before this list
    /// was kept is counted in `reopens` and has no time here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub returned_ms: Vec<i64>,
    /// Condition incidents only: how long it has gone without the daily
    /// reminder while its device was reporting.
    #[serde(default, skip_serializing_if = "Unheard::is_new")]
    pub unheard: Unheard,
}

/// See [`IncidentRecord::unheard`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unheard {
    /// The device's reporting time since the condition was last said.
    pub ms: i64,
    /// The last heartbeat counted.
    pub beat_ms: i64,
}

impl Unheard {
    fn is_new(&self) -> bool {
        *self == Unheard::default()
    }
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Most return times kept for one incident.
pub const MAX_RETURNS: usize = 20;

impl IncidentRecord {
    pub fn is_open(&self) -> bool {
        self.closed_ms.is_none()
    }

    /// It was closed and is back: one more occurrence.
    pub fn came_back(&mut self, now_ms: i64) {
        self.reopens = self.reopens.saturating_add(1);
        self.returned_ms.push(now_ms);
        let over = self.returned_ms.len().saturating_sub(MAX_RETURNS);
        self.returned_ms.drain(..over);
    }

    /// Which occurrence it is in: 1 when it opened, one more per return.
    pub fn occurrence(&self) -> u32 {
        self.reopens.saturating_add(1)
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
    /// When it was received before it moved to the top to ask for a person
    /// (that happens once). A walk of the list keeps its old place by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_ms: Option<i64>,
    /// The event time it had then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_at_ms: Option<i64>,
    /// The incident it belongs to, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incident: Option<String>,
    /// Evidence lines beyond the trigger: the incident's other events,
    /// scrubbed, at the time of planning.
    #[serde(default)]
    pub evidence: Vec<String>,
    /// A device's copy that was counted on a unit's row after it was
    /// stored (FT-1872): kept on disk, not listed and not counted again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_row: bool,
    /// The row that counted it, when `on_row` (FT-1873): a newer row for
    /// the same unit does not take it over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_row_of: Option<String>,
    /// How often, and when last, its problem was seen: written when a newer
    /// row takes its place (FT-1873). While it is the open row, its row
    /// says this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<(u64, i64)>,
    /// What a job of the device tool was doing at the time of the row's
    /// line, or of a later one (FT-1403). Shown with the plan's notes and
    /// used for nothing else.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub job_notes: Vec<String>,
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

/// Who made a mark. An agent's mark is evidence an agent gathered: it is
/// never shown or counted as Flynn's, and Flynn's mark on the same target
/// always wins over it (FT-1363).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Who {
    /// A signed-in Portal person (and every mark written before agents could
    /// mark).
    #[default]
    Flynn,
    /// An agent, named by the door it came through.
    Agent,
}

impl Who {
    pub fn as_str(self) -> &'static str {
        match self {
            Who::Flynn => "flynn",
            Who::Agent => "agent",
        }
    }
}

/// One scorecard mark. The newest mark for a target wins, except that an
/// agent's mark never replaces Flynn's ([`Mark::replaces`]). Every mark stays
/// in `marks.jsonl`, so a corrected mark leaves its history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    /// `real` or `lab`.
    pub ns: String,
    /// A would-have id, an incident id for `missed`, or a `miss-...` id.
    pub target: String,
    pub verdict: Verdict,
    /// Who marked it (the Portal session's person or an agent name).
    pub by: String,
    pub at_ms: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Flynn or an agent.
    #[serde(default)]
    pub who: Who,
    /// Takes back the owner's newest mark of the same occurrence. The file
    /// keeps both lines.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undo: bool,
    /// The door an agent's mark came through (`remote`, `local`...): from
    /// the connection, never from what the agent said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub door: Option<String>,
    /// The session an agent's mark came from (the connection's, never what
    /// the call said): a mark can only be corrected by the same agent in
    /// the same session, or by Flynn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// A `missed` record with no incident: the device it was about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// A `missed` record with no incident: when it happened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_ms: Option<i64>,
    /// A `missed` record: the playbook that should have caught it, if one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playbook: Option<String>,
    /// A `missed` record about a line of the unexplained-errors digest, or
    /// an incident's problem: the template (fingerprint) it was about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// A `missed` record of an incident (FT-1402): the incident, and which
    /// occurrence of it ([`IncidentRecord::occurrence`]). Marks stored
    /// before say neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incident: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurrence: Option<u32>,
    /// A mark on a suggestion's row (FT-1402): which occurrence of the row,
    /// named by the return that started it, 0 for the first. None is what
    /// marks stored before say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of_return_ms: Option<i64>,
}

impl Mark {
    /// Should this mark become the effective one over `old` (same target)?
    /// Newer wins, but an agent's mark never takes the place of Flynn's.
    pub fn replaces(&self, old: &Mark) -> bool {
        !(old.who == Who::Flynn && self.who == Who::Agent)
    }

    /// Is this a free-standing "missed" record (no incident behind it)?
    pub fn is_miss_record(&self) -> bool {
        self.target.starts_with(MISS_PREFIX)
    }
}

/// The id prefix of a free-standing "missed" record.
pub const MISS_PREFIX: &str = "miss-";

/// The playbook a would-have must not be stored for: a new log line is a
/// note, not a suggestion (FT-1363). The same name as the lab's novel class.
pub const NOTE_PLAYBOOK: &str = "new_template";

/// The longest scorecard note.
pub const MAX_NOTE: usize = 500;

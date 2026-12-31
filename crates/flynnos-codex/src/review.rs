//! Version-bound review receipts (FT-1031).
//!
//! "I've read it" is Flynn's receipt for one exact version of an article:
//! the op `review_article {id, expected_version}` sets the article's
//! `reviewed` field to the version he read, and only he may (rule CDX-015:
//! the owner, or a signed-in Portal person; never an agent). The write
//! fails as a conflict if the article changed since he read it, so a
//! receipt can only name the version on his screen.
//!
//! The review state is worked out on every read, from the item's own
//! history and the role TRON recorded for each change:
//!
//! - `checked`: every change after the version he read was his own (his own
//!   edit counts as read: he wrote it), or he wrote every version;
//! - `unchecked`: someone else (an agent, a connector) changed it after the
//!   version he read, or he never read it. `since` is the first such
//!   version and `agents` who made those changes.
//!
//! The receipt write is itself a new version (version N read, version N+1
//! carries `reviewed: N`); it is his, so it never makes the page unchecked.
//! File attachments are links, not versions, and do not change the state.

use flynnos_items::model::{Event, HistEntry, ItemState, View};
use serde_json::{Value, json};

/// The two states, as `find` filters them (`{"review":"unchecked"}`).
pub const STATES: &[&str] = &["checked", "unchecked"];

/// Whether this change was written by Flynn himself: the owner, or a
/// signed-in Portal person (the same test as CDX-014's `writer_is_flynn`).
pub fn by_flynn(view: &View, h: &HistEntry) -> bool {
    view.journal
        .get(&h.meta.rc)
        .is_some_and(|j| writer_is_flynn(&j.blob.parse()))
}

/// [`by_flynn`], from a write's journal record.
pub(crate) fn writer_is_flynn(blob: &Value) -> bool {
    let role = blob.get("role").and_then(Value::as_str);
    let channel = blob.get("channel").and_then(Value::as_str);
    role == Some("owner") || (role == Some("human") && channel == Some("web"))
}

/// A change to what the article says (not a claim lock or a comment).
fn content(h: &HistEntry) -> bool {
    matches!(
        h.ev,
        Event::Created { .. }
            | Event::Patched { .. }
            | Event::Tagged { .. }
            | Event::KindChanged { .. }
            | Event::Moved { .. }
            | Event::Closed { .. }
            | Event::Reopened { .. }
            | Event::Voided {}
            | Event::Unvoided {}
    )
}

/// Did this change only choose the cover picture? That is not what the page
/// says, so it never spends Flynn's read mark.
fn cover_only(h: &HistEntry) -> bool {
    match &h.ev {
        Event::Patched { set, unset, .. } => {
            let mut keys = set.keys().chain(unset.iter()).peekable();
            keys.peek().is_some() && keys.all(|k| k == "cover")
        }
        _ => false,
    }
}

/// The version Flynn last read, from the `reviewed` field.
pub fn read_version(it: &ItemState) -> Option<u32> {
    it.fields
        .get("reviewed")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n >= 1 && *n <= it.version)
}

/// The review state of an article.
#[derive(Debug, Clone, PartialEq)]
pub struct Review {
    pub checked: bool,
    /// The version Flynn last read, if he has.
    pub read: Option<u32>,
    /// When he wrote that receipt (ms since 1970 UTC).
    pub read_at: Option<i64>,
    /// Unchecked: the first version someone else wrote after `read`.
    pub since: Option<u32>,
    /// Unchecked: who wrote the versions after `read`, first seen first.
    pub agents: Vec<String>,
    /// Checked without a receipt: Flynn wrote every version.
    pub all_his: bool,
    /// The article's version now.
    pub now: u32,
}

impl Review {
    pub fn state(&self) -> &'static str {
        if self.checked { "checked" } else { "unchecked" }
    }

    /// One line, as `get` shows it.
    pub fn note(&self) -> String {
        if self.checked {
            match self.read {
                Some(r) if self.now > r + 1 => format!(
                    "checked: flynn read v:{r}; no one else changed the text since (now v:{})",
                    self.now
                ),
                Some(r) => format!("checked: flynn read v:{r}"),
                None => "checked: flynn wrote all the text".into(),
            }
        } else {
            let since = self.since.unwrap_or(1);
            let who = self.agents.join(", ");
            match self.read {
                Some(r) => {
                    format!("unchecked since v:{since} ({who}); flynn last read v:{r}")
                }
                None => format!("unchecked since v:{since} ({who}); flynn has not read it"),
            }
        }
    }

    pub fn to_json(&self) -> Value {
        let mut j = json!({"state": self.state(), "v": self.now, "note": self.note()});
        if let Some(r) = self.read {
            j["read"] = json!(r);
            j["by"] = json!("flynn");
        }
        if let Some(t) = self.read_at {
            j["read_at"] = json!(t);
        }
        if let Some(s) = self.since {
            j["since"] = json!(s);
            j["agents"] = json!(self.agents);
        }
        j
    }
}

/// Work out the review state of `it`.
pub fn of(view: &View, it: &ItemState) -> Review {
    let read = read_version(it);
    let r = read.unwrap_or(0);
    let mut since = None;
    let mut agents: Vec<String> = Vec::new();
    let mut read_at = None;
    for h in it.history.iter().filter(|h| content(h) && !cover_only(h)) {
        if read.is_some()
            && let Event::Patched { set, .. } = &h.ev
            && set.get("reviewed").and_then(Value::as_u64) == Some(u64::from(r))
            && by_flynn(view, h)
        {
            read_at = Some(h.meta.t);
        }
        if h.version > r && !by_flynn(view, h) {
            since.get_or_insert(h.version);
            // the one who wrote last is last
            agents.retain(|a| *a != h.meta.agent);
            agents.push(h.meta.agent.clone());
        }
    }
    Review {
        checked: since.is_none(),
        read,
        read_at,
        since,
        agents,
        all_his: read.is_none() && since.is_none(),
        now: it.version,
    }
}

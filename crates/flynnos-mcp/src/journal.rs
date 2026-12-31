//! The day-file journal of refusals and advice (lane 5D).
//!
//! A line holds the shape of a call only: a session handle, a work order, a
//! tool name, a time taken, a result code and item ids. Never an argument
//! value or free text ([`shape`] drops anything that is not shaped like one of
//! those). Nothing here can fail or change a call.

use crate::core::Core;
use crate::gate::CallNote;
use flynnos_items::plan::parse_id;
use rmcp::model::CallToolResult;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Refused,
    PlanUnused,
    Advice,
    AdviceThen,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Refused => "refused",
            Kind::PlanUnused => "plan_unused",
            Kind::Advice => "advice",
            Kind::AdviceThen => "advice_then",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub t: i64,
    /// Session handle.
    pub s: Option<String>,
    /// Work order.
    pub w: Option<String>,
    pub tool: String,
    pub ms: u64,
    pub code: Option<String>,
    pub ids: Vec<String>,
    pub kind: Kind,
}

/// Where the lines go. `note` must not block or fail the call.
pub trait Journal: Send + Sync {
    fn note(&self, line: Note);

    /// The plans waiting to be applied, for a journal that records the ones
    /// that never are. Its `note` hands every line to [`PlanWatch::saw`].
    fn plans(&self) -> Option<&PlanWatch> {
        None
    }
}

/// Keeps nothing.
#[derive(Debug, Default)]
pub struct NoJournal;

impl Journal for NoJournal {
    fn note(&self, _line: Note) {}
}

/// The most ids on one line (an advice line names up to this many).
const MAX_IDS: usize = 40;
/// The most refusals one call writes (a `find` batch).
const MAX_CODES: usize = 8;
/// The most plans watched at once; the oldest is settled to make room.
pub const MAX_PENDING_PLANS: usize = 256;

fn word(s: &str, max: usize, extra: &[u8]) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || extra.contains(&b))
}

/// `FT-12`, `RL-3`, `rc-9`: up to four letters, a dash, digits.
fn is_id(s: &str) -> bool {
    s.split_once('-').is_some_and(|(p, n)| {
        (1..=4).contains(&p.len())
            && p.bytes().all(|b| b.is_ascii_alphabetic())
            // as long as `parse_id` reads: a plan's number is 48 random bits
            && (1..=15).contains(&n.len())
            && n.bytes().all(|b| b.is_ascii_digit())
    })
}

/// `s-12-ab3c`
fn is_handle(s: &str) -> bool {
    s.len() <= 48
        && s.strip_prefix("s-")
            .is_some_and(|rest| word(rest, 46, b"-"))
}

/// `line` with everything that is not shaped like its field taken out.
pub fn shape(line: Note) -> Note {
    let mut ids = line.ids;
    ids.retain(|i| is_id(i));
    ids.truncate(MAX_IDS);
    Note {
        t: line.t,
        s: line.s.filter(|s| is_handle(s)),
        w: line.w.filter(|w| is_id(w)),
        tool: if word(&line.tool, 32, b"_") {
            line.tool
        } else {
            "unknown".into()
        },
        ms: line.ms,
        code: line.code.map(|c| {
            // an advice line joins the names of its parts with `+`
            if word(&c, 64, b"_+") {
                c
            } else {
                "unknown".into()
            }
        }),
        ids,
        kind: line.kind,
    }
}

/// A plan that has not been settled.
#[derive(Clone, Debug)]
struct Pending {
    at: i64,
    until: i64,
    s: Option<String>,
    w: Option<String>,
    ids: Vec<String>,
    /// Advice was shown on it and nothing has been said about what followed.
    advised: bool,
}

#[derive(Debug, Default)]
struct Watched {
    plans: BTreeMap<String, Pending>,
    /// Sessions shown advice by the plan call now running.
    advised: BTreeSet<String>,
}

/// Plans in memory, bounded; a restart forgets them.
#[derive(Debug, Default)]
pub struct PlanWatch(Mutex<Watched>);

impl PlanWatch {
    fn lock(&self) -> std::sync::MutexGuard<'_, Watched> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A journal calls this from `note`, so an advice line marks the plan its
    /// session is making.
    pub fn saw(&self, line: &Note) {
        if line.kind != Kind::Advice {
            return;
        }
        if let Some(s) = line.s.as_ref().filter(|s| is_handle(s)) {
            let mut g = self.lock();
            if g.advised.len() < MAX_PENDING_PLANS {
                g.advised.insert(s.clone());
            }
        }
    }

    /// Watch a new plan. Returns the advised plans of the same session on the
    /// same items that it replaces, and the plan dropped to make room.
    fn add(&self, plan: String, mut p: Pending) -> (Vec<Pending>, Option<(String, Pending)>) {
        let mut g = self.lock();
        p.advised = p.s.as_ref().is_some_and(|s| g.advised.remove(s));
        let mut changed = Vec::new();
        if p.s.is_some() {
            for old in g.plans.values_mut() {
                if old.advised && old.s == p.s && old.ids.iter().any(|i| p.ids.contains(i)) {
                    old.advised = false;
                    changed.push(old.clone());
                }
            }
        }
        let mut out = None;
        if g.plans.len() >= MAX_PENDING_PLANS {
            let oldest = g
                .plans
                .iter()
                .min_by_key(|(_, p)| p.at)
                .map(|(k, _)| k.clone());
            out = oldest.and_then(|k| g.plans.remove_entry(&k));
        }
        g.plans.insert(plan, p);
        (changed, out)
    }

    /// Take the plan that was just applied.
    fn take(&self, plan: &str) -> Option<Pending> {
        self.lock().plans.remove(plan)
    }

    /// A `plan` call of this session made no plan: its advice goes with it.
    fn forget(&self, session: &str) {
        self.lock().advised.remove(session);
    }

    /// Take the plans that can no longer be applied.
    fn expired(&self, now: i64) -> Vec<(String, Pending)> {
        let mut g = self.lock();
        let ids: Vec<String> = g
            .plans
            .iter()
            .filter(|(_, p)| p.until < now)
            .map(|(k, _)| k.clone())
            .collect();
        ids.into_iter()
            .filter_map(|k| g.plans.remove_entry(&k))
            .collect()
    }
}

/// The result codes of a refused call, or of the queries of a batch that
/// failed.
fn codes(r: &CallToolResult) -> Vec<String> {
    let Some(sc) = r.structured_content.as_ref() else {
        return match r.is_error {
            Some(true) => vec!["unknown".into()],
            _ => Vec::new(),
        };
    };
    let code = |v: &Value, at: &str| v.pointer(at).and_then(Value::as_str).map(str::to_owned);
    if r.is_error == Some(true) {
        let c = code(sc, "/error/code").or_else(|| code(sc, "/mws/code"));
        return vec![c.unwrap_or_else(|| "unknown".into())];
    }
    sc.get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| row.get("error").is_some())
        .take(MAX_CODES)
        .map(|row| code(row, "/error/code").unwrap_or_else(|| "unknown".into()))
        .collect()
}

/// The id and life of the plan a good `plan` answered with.
fn planned(r: &CallToolResult) -> Option<(String, i64)> {
    let sc = r.structured_content.as_ref()?;
    let body = match sc.get("plan_id") {
        Some(_) => sc,
        None => sc.get("data")?,
    };
    let id = body.get("plan_id")?.as_str()?;
    if !id.starts_with("pl-") || !is_id(id) {
        return None;
    }
    let life = body
        .get("expires_in_s")
        .and_then(Value::as_i64)
        .map_or(flynnos_tron::PLAN_TTL_MS, |s| s.saturating_mul(1000));
    Some((id.to_owned(), life))
}

/// Once after every dispatched call, with its result and how long it took.
pub(crate) fn after_call<S: disc::Store>(
    core: &Core<S>,
    tool: &str,
    ids: &[String],
    result: &CallToolResult,
    call: &CallNote,
    ms: u64,
) where
    S::Error: std::fmt::Debug,
{
    let journal = &core.journal;
    // never a string as sent: item ids read by the schema, and a plan's id
    let schema = core.store.schema();
    let mut applied_plan = None;
    let ids: Vec<String> = ids
        .iter()
        .filter_map(|raw| {
            if raw.starts_with("pl-") && is_id(raw) {
                applied_plan = Some(raw.clone());
                return Some(raw.clone());
            }
            parse_id(&**schema, raw)
                .ok()
                .map(flynnos_items::ids::display)
        })
        .collect();
    let watch = journal.plans();
    let codes = codes(result);
    let new_plan = match watch {
        Some(_) if tool == "plan" && result.is_error != Some(true) => planned(result),
        _ => None,
    };
    if codes.is_empty() && watch.is_none() {
        return;
    }
    let now = core.store.read(|_, now| now);
    // the session and its work order, only when the handle is a real one
    let (s, w) = if codes.is_empty() && tool != "plan" {
        (None, None)
    } else {
        let session = core.sextant.as_ref().and_then(|sx| {
            let handle = call.session.as_deref().or(call.handle.as_deref())?;
            sx.session(handle)
        });
        let w = session
            .as_ref()
            .and_then(|s| s.work)
            // the work order's own number, not an item id
            .map(|n| format!("CP-{n}"));
        (session.map(|s| s.id), w)
    };
    let tool = if core.knows(tool) { tool } else { "unknown" };
    let line = |kind, code: Option<String>, p: &Pending| {
        shape(Note {
            t: now,
            s: p.s.clone(),
            w: p.w.clone(),
            tool: "plan".into(),
            ms: 0,
            code,
            ids: p.ids.clone(),
            kind,
        })
    };
    for code in codes {
        journal.note(shape(Note {
            t: now,
            s: s.clone(),
            w: w.clone(),
            tool: tool.into(),
            ms,
            code: Some(code),
            ids: ids.clone(),
            kind: Kind::Refused,
        }));
    }
    let Some(watch) = watch else { return };
    if tool == "apply"
        && result.is_error != Some(true)
        && let Some(p) = applied_plan.and_then(|plan| watch.take(&plan))
        && p.advised
    {
        journal.note(line(Kind::AdviceThen, Some("applied".into()), &p));
    }
    if tool == "plan"
        && new_plan.is_none()
        && let Some(s) = s.as_deref()
    {
        watch.forget(s);
    }
    let mut settle = watch.expired(now);
    if let Some((plan, life)) = new_plan {
        let pending = Pending {
            at: now,
            until: now.saturating_add(life),
            s,
            w,
            ids,
            advised: false,
        };
        let (changed, evicted) = watch.add(plan, pending);
        for p in &changed {
            journal.note(line(Kind::AdviceThen, Some("changed".into()), p));
        }
        settle.extend(evicted);
    }
    for (plan, p) in settle {
        // every applied plan's receipt names it
        let applied = core.store.read(|v, _| {
            v.journal
                .values()
                .rev()
                .take_while(|r| r.meta.t >= p.at)
                .any(|r| r.blob.get("plan").and_then(Value::as_str) == Some(plan.as_str()))
        });
        if !applied {
            journal.note(line(Kind::PlanUnused, None, &p));
        }
        if p.advised {
            let then = if applied { "applied" } else { "dropped" };
            journal.note(line(Kind::AdviceThen, Some(then.into()), &p));
        }
    }
}

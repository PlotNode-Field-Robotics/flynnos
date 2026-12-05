//! Pure views over events, for the UI. No lock, no clock: give them a slice
//! (from [`crate::Feed::snapshot`], [`crate::Feed::recent`] or a replay) and
//! they compute the same answer every time.
//!
//! - [`reconstruct`]: one turn's timeline (the Flight recorder): a span per
//!   call in start order, the plans with their ghost ops and whether they
//!   were applied, and the apply results.
//! - [`aggregate`]: per-group counts and last-used time (the Switchboard),
//!   with [`GroupStats::glow`] for the afterglow.
//!
//! Events may come in any order; both views sort by `seq`. A call whose
//! `CallStarted` is no longer in the slice (pushed out of the ring) still
//! shows in [`reconstruct`], without a start, and marks the timeline
//! `partial`; [`aggregate`] skips it because it cannot know its group.
//! A call cut out whole leaves no trace in the slice, so a slice alone
//! cannot tell; [`reconstruct_with`] takes the seq of the turn's first event
//! (the feed remembers it, see [`crate::Feed::timeline`]) and marks the
//! timeline `partial` when the slice starts later.

use crate::event::{CallId, Event, Kind, PlannedOp, TurnId};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallState {
    Running,
    Ok,
    Failed { code: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallSpan {
    pub call_id: CallId,
    /// Unknown when the start was pushed out of the ring.
    pub group: Option<String>,
    pub tool: Option<String>,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    pub state: CallState,
    /// The summary of a finished call or the message of a failed one.
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanGhost {
    pub call_id: CallId,
    pub plan_id: String,
    pub ops: Vec<PlannedOp>,
    pub more_ops: u32,
    /// The apply of this plan in the same turn, if any: (call, receipt).
    pub applied_by: Option<(CallId, Option<String>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyMark {
    pub call_id: CallId,
    pub plan_id: Option<String>,
    pub applied_ops: u32,
    pub items_touched: u32,
    pub receipt: Option<String>,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnTimeline {
    pub turn: TurnId,
    pub first_ms: Option<u64>,
    pub last_ms: Option<u64>,
    /// In order of each call's first event.
    pub calls: Vec<CallSpan>,
    pub plans: Vec<PlanGhost>,
    pub applies: Vec<ApplyMark>,
    pub ok: u32,
    pub failed: u32,
    pub running: u32,
    /// Some events of the turn are missing (pushed out of the ring).
    pub partial: bool,
}

fn sorted(events: &[Event], keep: impl Fn(&Event) -> bool) -> Vec<&Event> {
    let mut v: Vec<&Event> = events.iter().filter(|e| keep(e)).collect();
    v.sort_by_key(|e| e.seq);
    v
}

/// One turn's timeline from any slice of events. Cannot see calls cut out
/// whole; use [`reconstruct_with`] when the turn's first seq is known.
pub fn reconstruct(events: &[Event], turn: TurnId) -> TurnTimeline {
    reconstruct_with(events, turn, None)
}

/// [`reconstruct`], also marking the timeline `partial` when the slice's
/// first event of the turn comes after `turn_first_seq` (the seq of the
/// turn's very first event).
pub fn reconstruct_with(
    events: &[Event],
    turn: TurnId,
    turn_first_seq: Option<u64>,
) -> TurnTimeline {
    let evs = sorted(events, |e| e.turn_id == turn);
    let mut t = TurnTimeline {
        turn,
        first_ms: evs.iter().map(|e| e.ts_ms).min(),
        last_ms: evs.iter().map(|e| e.ts_ms).max(),
        calls: Vec::new(),
        plans: Vec::new(),
        applies: Vec::new(),
        ok: 0,
        failed: 0,
        running: 0,
        partial: false,
    };
    let mut at: BTreeMap<CallId, usize> = BTreeMap::new();
    for e in &evs {
        let i = *at.entry(e.call_id).or_insert_with(|| {
            t.calls.push(CallSpan {
                call_id: e.call_id,
                group: None,
                tool: None,
                start_ms: None,
                end_ms: None,
                duration_ms: None,
                state: CallState::Running,
                text: String::new(),
            });
            t.calls.len() - 1
        });
        let span = &mut t.calls[i];
        match &e.kind {
            Kind::CallStarted { group, tool, .. } => {
                span.group = Some(group.clone());
                span.tool = Some(tool.clone());
                span.start_ms = Some(e.ts_ms);
            }
            Kind::CallFinished {
                duration_ms,
                summary,
                ..
            } => {
                span.end_ms = Some(e.ts_ms);
                span.duration_ms = Some(*duration_ms);
                span.state = CallState::Ok;
                span.text = summary.clone();
            }
            Kind::CallFailed {
                duration_ms,
                code,
                message,
            } => {
                span.end_ms = Some(e.ts_ms);
                span.duration_ms = Some(*duration_ms);
                span.state = CallState::Failed { code: code.clone() };
                span.text = message.clone();
            }
            Kind::PlanReady {
                plan_id,
                ops,
                more_ops,
            } => t.plans.push(PlanGhost {
                call_id: e.call_id,
                plan_id: plan_id.clone(),
                ops: ops.clone(),
                more_ops: *more_ops,
                applied_by: None,
            }),
            Kind::ApplyResult {
                plan_id,
                applied_ops,
                items_touched,
                receipt,
                replayed,
            } => {
                if let Some(pid) = plan_id
                    && let Some(g) = t
                        .plans
                        .iter_mut()
                        .rev()
                        .find(|g| &g.plan_id == pid && g.applied_by.is_none())
                {
                    g.applied_by = Some((e.call_id, receipt.clone()));
                }
                t.applies.push(ApplyMark {
                    call_id: e.call_id,
                    plan_id: plan_id.clone(),
                    applied_ops: *applied_ops,
                    items_touched: *items_touched,
                    receipt: receipt.clone(),
                    replayed: *replayed,
                });
            }
        }
    }
    if let Some(first) = turn_first_seq
        && evs.first().is_none_or(|e| e.seq > first)
    {
        t.partial = true;
    }
    for c in &t.calls {
        if c.start_ms.is_none() {
            t.partial = true;
        }
        match c.state {
            CallState::Running => t.running += 1,
            CallState::Ok => t.ok += 1,
            CallState::Failed { .. } => t.failed += 1,
        }
    }
    t
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupStats {
    pub group: String,
    /// Calls started (and still in the slice).
    pub calls: u32,
    pub ok: u32,
    pub failed: u32,
    pub running: u32,
    /// Time of the group's latest event.
    pub last_used_ms: u64,
    /// The tool of the group's latest call.
    pub last_tool: String,
}

impl GroupStats {
    /// Afterglow from 1.0 (in use now) fading linearly to 0.0 over `fade_ms`
    /// after the last event. A running call keeps it at 1.0.
    pub fn glow(&self, now_ms: u64, fade_ms: u64) -> f32 {
        if self.running > 0 {
            return 1.0;
        }
        if fade_ms == 0 {
            return 0.0;
        }
        let age = now_ms.saturating_sub(self.last_used_ms);
        if age >= fade_ms {
            0.0
        } else {
            // both fit an f64 exactly for any realistic fade
            (1.0 - age as f64 / fade_ms as f64) as f32
        }
    }
}

/// Per-group aggregates, sorted by group name (a stable layout).
pub fn aggregate(events: &[Event]) -> Vec<GroupStats> {
    let evs = sorted(events, |_| true);
    let mut group_of: BTreeMap<CallId, String> = BTreeMap::new();
    let mut state: BTreeMap<CallId, Option<bool>> = BTreeMap::new();
    let mut out: BTreeMap<String, GroupStats> = BTreeMap::new();
    for e in &evs {
        if let Kind::CallStarted { group, tool, .. } = &e.kind {
            group_of.insert(e.call_id, group.clone());
            state.insert(e.call_id, None);
            let g = out.entry(group.clone()).or_insert_with(|| GroupStats {
                group: group.clone(),
                calls: 0,
                ok: 0,
                failed: 0,
                running: 0,
                last_used_ms: 0,
                last_tool: String::new(),
            });
            g.calls += 1;
            g.last_tool = tool.clone();
        }
        let Some(group) = group_of.get(&e.call_id) else {
            continue;
        };
        if let Some(g) = out.get_mut(group) {
            g.last_used_ms = g.last_used_ms.max(e.ts_ms);
        }
        if let Some(ok) = e.ok() {
            state.insert(e.call_id, Some(ok));
        }
    }
    for (call, st) in state {
        let Some(g) = group_of.get(&call).and_then(|g| out.get_mut(g)) else {
            continue;
        };
        match st {
            None => g.running += 1,
            Some(true) => g.ok += 1,
            Some(false) => g.failed += 1,
        }
    }
    out.into_values().collect()
}

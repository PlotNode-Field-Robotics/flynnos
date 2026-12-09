//! The orientation event log (Stage 7, FT-193): one small in-memory event per
//! thing the counters count, rebuilt by replaying the day files, so a window
//! ("the last 7 days") can be answered after a restart.
//!
//! Nothing here is stored on its own. Every event is derived from a line the
//! sextant already writes (`s` mint, `b` brief, `f` fail, `x` retraction
//! step) or from the `g` line (a gate verdict, format version 1) that this
//! stage adds. Lines older than the retention window are pruned, so a window
//! never reaches back further than the files do.

use crate::model::FailWhy;
use std::collections::VecDeque;

/// The most events kept in memory (oldest dropped first).
pub const EVENT_CAP: usize = 50_000;

/// What happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvKind {
    /// A session was minted by the agent's own `brief`.
    OrientedStart,
    /// A session was minted by the briefing inside a gate refusal.
    GateMint,
    /// A gated write arrived without a usable session.
    NoHandle(FailWhy),
    /// The gate refused a write.
    GateRefused,
    /// The gate let a write through with a warning.
    GateWarned,
    /// An explicit `brief` on a session that had already been briefed.
    Rebrief,
    /// A safety or behavioural retraction was acknowledged, this long (ms)
    /// after it was delivered.
    Acked(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ev {
    pub t: i64,
    pub kind: EvKind,
}

#[derive(Clone, Debug, Default)]
pub struct EventLog {
    events: VecDeque<Ev>,
}

impl EventLog {
    pub fn push(&mut self, t: i64, kind: EvKind) {
        if self.events.len() >= EVENT_CAP {
            self.events.pop_front();
        }
        self.events.push_back(Ev { t, kind });
    }

    /// The events at or after `from_ms`.
    pub fn since(&self, from_ms: i64) -> impl Iterator<Item = &Ev> {
        self.events.iter().filter(move |e| e.t >= from_ms)
    }

    /// The oldest event time still held (the log's reach), if any.
    pub fn oldest(&self) -> Option<i64> {
        self.events.iter().map(|e| e.t).min()
    }
}

/// The counts for one window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowStats {
    pub from_ms: i64,
    /// Sessions minted by the agent's own `brief`.
    pub oriented_starts: u64,
    /// Sessions minted by a gate refusal's briefing.
    pub gate_mints: u64,
    /// Gated writes with no handle at all.
    pub unoriented_writes: u64,
    /// Gated writes with a handle the server does not know.
    pub unknown_handle_writes: u64,
    /// Gated writes with another agent's handle.
    pub foreign_handle_writes: u64,
    pub gate_refused: u64,
    pub gate_warned: u64,
    pub rebriefs: u64,
    /// Delivered-to-acknowledged times (ms) of retractions acknowledged in
    /// the window, ascending.
    pub ack_latencies_ms: Vec<i64>,
}

impl WindowStats {
    /// Oriented starts over oriented starts plus unoriented writes; `None`
    /// when both are zero (no data is not 0% and not 100%).
    pub fn orient_first_rate(&self) -> Option<f64> {
        let d = self.oriented_starts + self.unoriented_writes;
        (d > 0).then(|| self.oriented_starts as f64 / d as f64)
    }

    /// The lower median of the acknowledgement times, ms.
    pub fn ack_median_ms(&self) -> Option<i64> {
        let n = self.ack_latencies_ms.len();
        (n > 0).then(|| self.ack_latencies_ms[(n - 1) / 2])
    }

    pub fn ack_max_ms(&self) -> Option<i64> {
        self.ack_latencies_ms.last().copied()
    }
}

impl EventLog {
    pub fn window(&self, from_ms: i64) -> WindowStats {
        let mut w = WindowStats {
            from_ms,
            ..WindowStats::default()
        };
        for e in self.since(from_ms) {
            match e.kind {
                EvKind::OrientedStart => w.oriented_starts += 1,
                EvKind::GateMint => w.gate_mints += 1,
                EvKind::NoHandle(FailWhy::NoSession) => w.unoriented_writes += 1,
                EvKind::NoHandle(FailWhy::UnknownSession) => w.unknown_handle_writes += 1,
                EvKind::NoHandle(FailWhy::ForeignSession) => w.foreign_handle_writes += 1,
                EvKind::GateRefused => w.gate_refused += 1,
                EvKind::GateWarned => w.gate_warned += 1,
                EvKind::Rebrief => w.rebriefs += 1,
                EvKind::Acked(ms) => w.ack_latencies_ms.push(ms),
            }
        }
        w.ack_latencies_ms.sort_unstable();
        w
    }
}

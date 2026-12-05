//! The event schema (`LensEvent` in the M-3 research, trimmed to what the
//! server can see today).
//!
//! Masking rule: no event field holds an argument value or a result value.
//! The only free text is [`Kind::CallFinished::summary`] (built by the
//! producer from counts and ids) and [`Kind::CallFailed::message`] (the
//! tool's short error sentence, scrubbed by the producer). Both are cut to
//! [`MAX_TEXT`] bytes by [`clip`] when the feed records them, and every name
//! and target is cut to [`MAX_NAME`].

use std::fmt;

/// Longest summary or message kept, in bytes.
pub const MAX_TEXT: usize = 160;
/// Longest tool, group, session, plan or target name kept, in bytes.
pub const MAX_NAME: usize = 64;
/// Most planned ops kept in one [`Kind::PlanReady`]; the rest are counted in
/// `more_ops`. Equal to the plan tool's own limit.
pub const MAX_PLANNED_OPS: usize = 200;

/// One tool call: a counter within the feed's boot epoch, so ids from
/// before a restart never collide with new ones (`c-<epoch>.<n>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CallId {
    pub epoch: u64,
    pub n: u64,
}

/// One turn (see [`crate::turn`] for how calls are grouped): a counter
/// within the boot epoch (`t-<epoch>.<n>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TurnId {
    pub epoch: u64,
    pub n: u64,
}

impl CallId {
    pub fn new(epoch: u64, n: u64) -> Self {
        CallId { epoch, n }
    }
}
impl TurnId {
    pub fn new(epoch: u64, n: u64) -> Self {
        TurnId { epoch, n }
    }
}

impl fmt::Display for CallId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "c-{:x}.{}", self.epoch, self.n)
    }
}
impl fmt::Display for TurnId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "t-{:x}.{}", self.epoch, self.n)
    }
}

/// One planned op as the Lens draws it: which group it touches, what it
/// does and to what. Never a field value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedOp {
    /// `items`, `links`, ...
    pub group: String,
    /// The op: `create`, `update`, `close`, `link`, ...
    pub op: String,
    /// An id (`FT-12`), a batch handle (`$e1`), `new <kind>`, `where`
    /// (a filter selection, never its filter), or `?` when it was not
    /// id-shaped.
    pub target: String,
}

/// One event. `seq` is the feed's own order within its boot `epoch`
/// (starts at 1, gap-free, so a subscriber that sees a jump in `seq` knows
/// it lost events); `(epoch, seq)` is unique across restarts. `ts_ms` is
/// wall-clock milliseconds since the Unix epoch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub epoch: u64,
    pub seq: u64,
    pub ts_ms: u64,
    pub turn_id: TurnId,
    pub call_id: CallId,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A call was received and is about to run.
    CallStarted {
        /// The MCP server (`flynnos`).
        server: String,
        /// The tool group (`items`, `claims`, `system`, ...).
        group: String,
        tool: String,
        /// The session the turn was derived from (agent/session label).
        session: String,
    },
    /// The call returned a result that is not an error.
    CallFinished {
        /// Always true; kept so a consumer can read one flag from either
        /// terminal event via [`Event::ok`]. A tool-level error result is
        /// [`Kind::CallFailed`], never `CallFinished { ok: false }`.
        ok: bool,
        duration_ms: u64,
        /// Counts and ids only, like `pl-4, 3 ops` or `rows 12`.
        summary: String,
        /// Size of the result the client got, in bytes.
        result_bytes: u64,
    },
    /// The call ended in an error: a tool error result (`conflict`,
    /// `invalid_argument`, ...) or the call never produced a result
    /// (`internal_error`).
    CallFailed {
        duration_ms: u64,
        /// From the closed error-code set of the server.
        code: String,
        /// Short and scrubbed.
        message: String,
    },
    /// A plan was made: what it would do, before apply.
    PlanReady {
        plan_id: String,
        ops: Vec<PlannedOp>,
        /// Ops beyond [`MAX_PLANNED_OPS`], counted, not listed.
        more_ops: u32,
    },
    /// A plan was applied (or an earlier apply replayed under its key).
    ApplyResult {
        plan_id: Option<String>,
        applied_ops: u32,
        items_touched: u32,
        /// The ledger receipt (`rc-7`), when the result carried one.
        receipt: Option<String>,
        replayed: bool,
    },
}

impl Event {
    /// Started, finished or failed: true when this event ends a call.
    pub fn is_terminal(&self) -> bool {
        matches!(
            self.kind,
            Kind::CallFinished { .. } | Kind::CallFailed { .. }
        )
    }

    /// For a terminal event: did the call succeed.
    pub fn ok(&self) -> Option<bool> {
        match self.kind {
            Kind::CallFinished { ok, .. } => Some(ok),
            Kind::CallFailed { .. } => Some(false),
            _ => None,
        }
    }

    /// Cut every text field to its bound. The feed calls this on record.
    pub(crate) fn bounded(mut self) -> Event {
        match &mut self.kind {
            Kind::CallStarted {
                server,
                group,
                tool,
                session,
            } => {
                for s in [server, group, tool, session] {
                    clip(s, MAX_NAME);
                }
            }
            Kind::CallFinished { summary, .. } => clip(summary, MAX_TEXT),
            Kind::CallFailed { code, message, .. } => {
                clip(code, MAX_NAME);
                clip(message, MAX_TEXT);
            }
            Kind::PlanReady {
                plan_id,
                ops,
                more_ops,
            } => {
                clip(plan_id, MAX_NAME);
                if ops.len() > MAX_PLANNED_OPS {
                    let extra = ops.len() - MAX_PLANNED_OPS;
                    *more_ops = more_ops.saturating_add(u32::try_from(extra).unwrap_or(u32::MAX));
                    ops.truncate(MAX_PLANNED_OPS);
                }
                for o in ops.iter_mut() {
                    clip(&mut o.group, MAX_NAME);
                    clip(&mut o.op, MAX_NAME);
                    clip(&mut o.target, MAX_NAME);
                }
            }
            Kind::ApplyResult {
                plan_id, receipt, ..
            } => {
                for s in [plan_id, receipt].into_iter().flatten() {
                    clip(s, MAX_NAME);
                }
            }
        }
        self
    }
}

/// Cut `s` to at most `max` bytes on a char boundary, marking a cut with `…`
/// (which itself fits in the bound).
pub fn clip(s: &mut String, max: usize) {
    if s.len() <= max {
        return;
    }
    let mut end = max.saturating_sub('…'.len_utf8());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
    s.push('…');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_respects_char_boundaries_and_the_bound() {
        let mut s = "é".repeat(100);
        clip(&mut s, 11);
        assert!(s.len() <= 11, "{}", s.len());
        assert!(s.ends_with('…'));
        let mut short = "ok".to_owned();
        clip(&mut short, 11);
        assert_eq!(short, "ok");
    }

    #[test]
    fn ids_display_with_their_prefix() {
        assert_eq!(CallId::new(0xab, 3).to_string(), "c-ab.3");
        assert_eq!(TurnId::new(0xab, 9).to_string(), "t-ab.9");
    }
}

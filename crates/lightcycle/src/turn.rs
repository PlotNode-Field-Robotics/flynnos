//! Turns: which calls belong together.
//!
//! MCP has no notion of a "turn" (one model step that may make several tool
//! calls), so the server derives one. The heuristic, in order:
//!
//! 1. **Explicit key.** When the request carries a turn key (the `_meta`
//!    entry `flynnos/turn`, or the HTTP header `x-flynnos-turn`), every call
//!    with the same session and key is one turn. A client that knows its own
//!    turns (Claude Code hooks have them) should send it.
//! 2. **Otherwise, per session.** The session key is the caller's
//!    `agent/session` label (from `--agent`/`--session` on stdio, or the
//!    `x-flynnos-agent`/`x-flynnos-session` headers, or the MCP session id
//!    over HTTP). Within a session a call joins the current turn unless:
//!    - the current turn was **closed by a successful `apply`** (one plan and
//!      apply batch is one turn, matching the ledger's atomic batch); or
//!    - **nothing is running and the session has been idle** for longer than
//!      [`TurnConfig::idle_gap_ms`] ([`DEFAULT_IDLE_GAP_MS`], 20 s): a model reading results
//!      and thinking produces gaps of seconds, a new user prompt a longer one.
//!
//!    A call that starts while another of the session is still running joins
//!    its turn (parallel tool use), unless an apply closed it.
//!
//! The heuristic can split one long-thinking turn in two, or merge two quick
//! prompts into one; the explicit key is the fix for both. State is bounded:
//! at most [`TurnConfig::max_sessions`] sessions and as many explicit keys
//! are remembered (least recently used, idle ones go first).

use crate::event::TurnId;
use std::collections::HashMap;

/// The default idle gap after which a new call starts a new turn. It will
/// become a `flynnos.toml` key (`[lightcycle] idle_gap_ms`) when the server
/// reads one; until then a host passes it through [`TurnConfig::new`].
pub const DEFAULT_IDLE_GAP_MS: u64 = 20_000;
/// The default number of sessions (and explicit keys) remembered.
pub const DEFAULT_MAX_SESSIONS: usize = 1024;

#[derive(Clone, Debug)]
pub struct TurnConfig {
    /// Idle time after which a new call starts a new turn.
    pub idle_gap_ms: u64,
    /// Sessions (and explicit keys) remembered.
    pub max_sessions: usize,
}

impl Default for TurnConfig {
    fn default() -> Self {
        TurnConfig {
            idle_gap_ms: DEFAULT_IDLE_GAP_MS,
            max_sessions: DEFAULT_MAX_SESSIONS,
        }
    }
}

impl TurnConfig {
    pub fn new(idle_gap_ms: u64, max_sessions: usize) -> Self {
        TurnConfig {
            idle_gap_ms,
            max_sessions,
        }
    }
}

#[derive(Debug)]
struct Sess {
    turn: TurnId,
    last_ms: u64,
    running: u32,
    closed: bool,
}

#[derive(Debug, Default)]
pub struct TurnTracker {
    cfg: TurnConfig,
    epoch: u64,
    next: u64,
    sessions: HashMap<String, Sess>,
    /// (session, key) -> turn, with last use for eviction.
    explicit: HashMap<(String, String), (TurnId, u64)>,
}

impl TurnTracker {
    pub fn new(cfg: TurnConfig) -> Self {
        TurnTracker::with_epoch(cfg, 0)
    }

    /// Turn ids carry `epoch` (the feed's boot epoch).
    pub fn with_epoch(cfg: TurnConfig, epoch: u64) -> Self {
        TurnTracker {
            cfg,
            epoch,
            ..Default::default()
        }
    }

    fn fresh(&mut self) -> TurnId {
        self.next += 1;
        TurnId::new(self.epoch, self.next)
    }

    /// The turn of a call starting now. Pair with [`TurnTracker::end`].
    pub fn begin(&mut self, session: &str, explicit: Option<&str>, now_ms: u64) -> TurnId {
        if let Some(key) = explicit {
            let k = (session.to_owned(), key.to_owned());
            if let Some((t, last)) = self.explicit.get_mut(&k) {
                *last = (*last).max(now_ms);
                return *t;
            }
            let t = self.fresh();
            self.explicit.insert(k, (t, now_ms));
            if self.explicit.len() > self.cfg.max_sessions.max(1) {
                let oldest = self
                    .explicit
                    .iter()
                    .min_by_key(|(_, (t, last))| (*last, *t))
                    .map(|(k, _)| k.clone());
                if let Some(o) = oldest {
                    self.explicit.remove(&o);
                }
            }
            return t;
        }
        let gap = self.cfg.idle_gap_ms;
        let keep = self.sessions.get(session).and_then(|s| {
            let idle = now_ms.saturating_sub(s.last_ms) > gap;
            (!s.closed && (s.running > 0 || !idle)).then_some(s.turn)
        });
        let turn = match keep {
            Some(t) => t,
            None => self.fresh(),
        };
        let s = self.sessions.entry(session.to_owned()).or_insert(Sess {
            turn,
            last_ms: now_ms,
            running: 0,
            closed: false,
        });
        if s.turn != turn {
            s.turn = turn;
            s.closed = false;
            // calls of the old turn still running finish into the old turn;
            // they no longer hold this one open
            s.running = 0;
        }
        s.running += 1;
        s.last_ms = s.last_ms.max(now_ms);
        self.evict();
        turn
    }

    /// A call of `turn` ended. `closes_turn` is true for a successful apply.
    pub fn end(&mut self, session: &str, turn: TurnId, now_ms: u64, closes_turn: bool) {
        if let Some(s) = self.sessions.get_mut(session)
            && s.turn == turn
        {
            s.running = s.running.saturating_sub(1);
            s.last_ms = s.last_ms.max(now_ms);
            if closes_turn {
                s.closed = true;
            }
        }
    }

    /// Sessions remembered (for the bound tests).
    pub fn sessions(&self) -> usize {
        self.sessions.len()
    }

    fn evict(&mut self) {
        while self.sessions.len() > self.cfg.max_sessions.max(1) {
            let victim = self
                .sessions
                .iter()
                .min_by_key(|(_, s)| (s.running > 0, s.last_ms, s.turn))
                .map(|(k, _)| k.clone());
            match victim {
                Some(v) => {
                    self.sessions.remove(&v);
                }
                None => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr() -> TurnTracker {
        TurnTracker::new(TurnConfig {
            idle_gap_ms: 1_000,
            max_sessions: 3,
        })
    }

    #[test]
    fn calls_close_together_share_a_turn_and_an_idle_gap_starts_a_new_one() {
        let mut t = tr();
        let a = t.begin("s", None, 0);
        t.end("s", a, 10, false);
        let b = t.begin("s", None, 900);
        assert_eq!(a, b);
        t.end("s", b, 950, false);
        let c = t.begin("s", None, 2_000);
        assert_ne!(b, c);
    }

    #[test]
    fn a_running_call_holds_the_turn_open_across_a_gap() {
        let mut t = tr();
        let a = t.begin("s", None, 0);
        let b = t.begin("s", None, 5_000);
        assert_eq!(a, b);
        t.end("s", a, 5_001, false);
        t.end("s", b, 5_002, false);
    }

    #[test]
    fn a_successful_apply_closes_the_turn() {
        let mut t = tr();
        let plan = t.begin("s", None, 0);
        t.end("s", plan, 1, false);
        let apply = t.begin("s", None, 2);
        t.end("s", apply, 3, true);
        let next = t.begin("s", None, 4);
        assert_eq!(plan, apply);
        assert_ne!(apply, next);
    }

    #[test]
    fn sessions_do_not_share_turns() {
        let mut t = tr();
        assert_ne!(t.begin("a", None, 0), t.begin("b", None, 0));
    }

    #[test]
    fn an_explicit_key_wins_over_the_gap() {
        let mut t = tr();
        let a = t.begin("s", Some("turn-1"), 0);
        let b = t.begin("s", Some("turn-1"), 50_000);
        let c = t.begin("s", Some("turn-2"), 50_001);
        let d = t.begin("other", Some("turn-1"), 0);
        assert_eq!(a, b);
        assert_ne!(b, c);
        assert_ne!(a, d);
    }

    #[test]
    fn remembered_state_is_bounded() {
        let mut t = tr();
        for i in 0..50 {
            let s = format!("s{i}");
            let x = t.begin(&s, None, i);
            t.end(&s, x, i, false);
            t.begin(&s, Some("k"), i);
        }
        assert!(t.sessions() <= 3);
        assert!(t.explicit.len() <= 3);
    }
}

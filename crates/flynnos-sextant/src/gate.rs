//! The freshness gate decision (spec section 8), as a pure function.
//!
//! The caller (the MCP server) gathers the facts into a [`GateView`], names the
//! write's targets and acts on the [`GateOutcome`]: allow, allow with a
//! footer warning, or refuse with `orient_required`.

use crate::model::{Principal, RClass, Resolved, Retraction, Seq};

/// `[sextant].gate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateMode {
    Off,
    Warn,
    Enforce,
}

impl GateMode {
    pub fn as_str(self) -> &'static str {
        match self {
            GateMode::Off => "off",
            GateMode::Warn => "warn",
            GateMode::Enforce => "enforce",
        }
    }

    pub fn parse(s: &str) -> Option<GateMode> {
        match s {
            "off" => Some(GateMode::Off),
            "warn" => Some(GateMode::Warn),
            "enforce" => Some(GateMode::Enforce),
            _ => None,
        }
    }
}

impl Default for GateMode {
    /// The spec default is `warn`.
    fn default() -> Self {
        GateMode::Warn
    }
}

/// The closed list of reasons, in the order they are reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    NoSession,
    UnknownSession,
    StaleTime,
    StaleDrift,
    AckSafety,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::NoSession => "no_session",
            Reason::UnknownSession => "unknown_session",
            Reason::StaleTime => "stale_time",
            Reason::StaleDrift => "stale_drift",
            Reason::AckSafety => "ack_safety",
        }
    }
}

/// The tools that are gated (F-060.1). `apply` with only `mark_seen` or
/// read-only device ops is not a write; the caller checks that.
pub fn is_gated_tool(tool: &str) -> bool {
    matches!(tool, "plan" | "apply" | "comment" | "claim")
}

/// Humans, read-only connections and listed agents are never gated.
pub fn is_exempt(p: &Principal, exempt_agents: &[String]) -> bool {
    p.human || !p.can_write || exempt_agents.iter().any(|a| a == &p.agent)
}

/// The items a write touches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Targets<'a> {
    /// Known internal item ids.
    Items(&'a [u64]),
    /// An `apply {plan_id}` whose plan this process no longer remembers
    /// (restart): any unacked safety retraction of the session counts.
    AnySafety,
}

/// Facts the decision needs, gathered by the caller.
#[derive(Clone, Copy, Debug)]
pub struct GateView<'a> {
    /// `[sextant].stale_after_min`, default 240.
    pub stale_after_min: u32,
    /// `[sextant].stale_after_events`, default 200.
    pub stale_after_events: u64,
    /// Events by other writers since the session's cursor. For a session
    /// bound to a work order the caller counts only those inside its scope.
    pub events_by_others_since_cursor: u64,
    /// The session's retractions (any state; closed ones are ignored here).
    pub retractions: &'a [Retraction],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Proceed, nothing to say.
    Allow,
    /// Proceed; the footer shows `gate:warn(..)` and the warn counter moves.
    Warn,
    /// Refuse with `orient_required`.
    Refuse,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateOutcome {
    pub verdict: Verdict,
    /// Every reason that applies, in [`Reason`] order.
    pub reasons: Vec<Reason>,
    /// Ids of the unacked safety retractions behind `ack_safety`.
    pub ack_needed: Vec<String>,
}

impl GateOutcome {
    fn allow() -> Self {
        GateOutcome {
            verdict: Verdict::Allow,
            reasons: Vec::new(),
            ack_needed: Vec::new(),
        }
    }

    pub fn reason_names(&self) -> Vec<&'static str> {
        self.reasons.iter().map(|r| r.as_str()).collect()
    }
}

/// Decides one gated write. `now` is epoch ms.
///
/// - `no_session`: nothing was sent. `unknown_session`: an unknown or foreign
///   handle. These two end the check (there is no session to measure).
/// - `stale_time`: more than `stale_after_min` since the last brief; a session
///   that never had a brief counts as stale.
/// - `stale_drift`: more than `stale_after_events` foreign events since the
///   cursor.
/// - `ack_safety`: an open (undelivered or delivered) safety retraction on a
///   target.
///
/// Mode `off` never reports anything. `warn` allows with the reasons, `enforce`
/// refuses when there is any.
pub fn decide(
    mode: GateMode,
    session: &Resolved,
    targets: Targets<'_>,
    now: i64,
    view: &GateView<'_>,
) -> GateOutcome {
    if mode == GateMode::Off {
        return GateOutcome::allow();
    }
    let mut reasons = Vec::new();
    let mut ack_needed = Vec::new();
    match session {
        Resolved::Missing => reasons.push(Reason::NoSession),
        Resolved::Unknown(_) | Resolved::Foreign(_) => reasons.push(Reason::UnknownSession),
        Resolved::Ok(s) => {
            let limit = i64::from(view.stale_after_min) * 60_000;
            let stale = match s.last_brief_ms {
                Some(t) => now - t > limit,
                None => true,
            };
            if stale {
                reasons.push(Reason::StaleTime);
            }
            if view.events_by_others_since_cursor > view.stale_after_events {
                reasons.push(Reason::StaleDrift);
            }
            for r in view.retractions {
                let hit = r.class == RClass::Safety
                    && r.state.is_open()
                    && match targets {
                        Targets::Items(ids) => ids.contains(&r.item),
                        Targets::AnySafety => true,
                    };
                if hit {
                    ack_needed.push(r.id.clone());
                }
            }
            if !ack_needed.is_empty() {
                reasons.push(Reason::AckSafety);
            }
        }
    }
    let verdict = match (reasons.is_empty(), mode) {
        (true, _) => Verdict::Allow,
        (false, GateMode::Warn) => Verdict::Warn,
        (false, _) => Verdict::Refuse,
    };
    GateOutcome {
        verdict,
        reasons,
        ack_needed,
    }
}

/// The marker distance the footer calls drift (head minus cursor).
pub fn drift(head: Seq, cursor: Option<Seq>) -> u64 {
    cursor.map_or(0, |c| head.saturating_sub(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Door, RState, Session};

    const MIN: i64 = 60_000;
    const NOW: i64 = 1_800_000_000_000;

    fn session(last_brief_ms: Option<i64>) -> Session {
        Session {
            id: "s-1-aaaa".into(),
            agent: "desk-a".into(),
            door: Door::Ssh,
            conn: "stdio".into(),
            created_ms: NOW - 600 * MIN,
            last_call_ms: NOW,
            last_brief_ms,
            cursor: Some(100),
            focus: None,
            focus_ms: None,
            wake: None,
            key_fp: None,
            model: None,
            work: None,
            parent: None,
            client: None,
            rules_v: None,
            brief_hash: None,
            carded: false,
            briefs: 1,
            calls: 1,
            writes: 0,
        }
    }

    fn fresh() -> Resolved {
        Resolved::Ok(session(Some(NOW - 10 * MIN)))
    }

    fn view(retractions: &[Retraction]) -> GateView<'_> {
        GateView {
            stale_after_min: 240,
            stale_after_events: 200,
            events_by_others_since_cursor: 5,
            retractions,
        }
    }

    fn retr(item: u64, class: RClass, state: RState) -> Retraction {
        Retraction {
            id: format!("r:50:FT-{item}"),
            session: "s-1-aaaa".into(),
            item,
            class,
            seen_v: 1,
            seen_m: 10,
            now_v: 2,
            seq: 50,
            changed: vec!["status".into()],
            was: "status=a".into(),
            is: "status=b".into(),
            by: "desk-b".into(),
            state,
            delivered_ms: None,
            acked_ms: None,
        }
    }

    const MODES: [GateMode; 3] = [GateMode::Off, GateMode::Warn, GateMode::Enforce];

    /// Checks the mode column of the matrix for a case that has `reasons`.
    fn matrix(session: &Resolved, targets: Targets<'_>, v: &GateView<'_>, reasons: &[Reason]) {
        for mode in MODES {
            let o = decide(mode, session, targets, NOW, v);
            match mode {
                GateMode::Off => {
                    assert_eq!(o, GateOutcome::allow(), "off never reports");
                }
                GateMode::Warn => {
                    assert_eq!(o.reasons, reasons);
                    assert_eq!(
                        o.verdict,
                        if reasons.is_empty() {
                            Verdict::Allow
                        } else {
                            Verdict::Warn
                        }
                    );
                }
                GateMode::Enforce => {
                    assert_eq!(o.reasons, reasons);
                    assert_eq!(
                        o.verdict,
                        if reasons.is_empty() {
                            Verdict::Allow
                        } else {
                            Verdict::Refuse
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn clean_session_is_allowed_in_every_mode() {
        matrix(&fresh(), Targets::Items(&[1]), &view(&[]), &[]);
    }

    #[test]
    fn no_session() {
        matrix(
            &Resolved::Missing,
            Targets::Items(&[1]),
            &view(&[]),
            &[Reason::NoSession],
        );
    }

    #[test]
    fn unknown_and_foreign_sessions_share_a_reason() {
        matrix(
            &Resolved::Unknown("s-9-zzzz".into()),
            Targets::Items(&[1]),
            &view(&[]),
            &[Reason::UnknownSession],
        );
        matrix(
            &Resolved::Foreign("s-9-zzzz".into()),
            Targets::Items(&[1]),
            &view(&[]),
            &[Reason::UnknownSession],
        );
    }

    #[test]
    fn stale_time_boundary() {
        let at_limit = Resolved::Ok(session(Some(NOW - 240 * MIN)));
        matrix(&at_limit, Targets::Items(&[]), &view(&[]), &[]);
        let past = Resolved::Ok(session(Some(NOW - 240 * MIN - 1)));
        matrix(&past, Targets::Items(&[]), &view(&[]), &[Reason::StaleTime]);
    }

    #[test]
    fn never_briefed_session_is_stale() {
        let s = Resolved::Ok(session(None));
        matrix(&s, Targets::Items(&[]), &view(&[]), &[Reason::StaleTime]);
    }

    #[test]
    fn stale_drift_boundary() {
        let mut v = view(&[]);
        v.events_by_others_since_cursor = 200;
        matrix(&fresh(), Targets::Items(&[]), &v, &[]);
        v.events_by_others_since_cursor = 201;
        matrix(&fresh(), Targets::Items(&[]), &v, &[Reason::StaleDrift]);
    }

    #[test]
    fn ack_safety_only_for_targeted_open_safety_retractions() {
        let rs = [retr(7, RClass::Safety, RState::Delivered)];
        matrix(
            &fresh(),
            Targets::Items(&[7]),
            &view(&rs),
            &[Reason::AckSafety],
        );
        // an unrelated target stays writable
        matrix(&fresh(), Targets::Items(&[8]), &view(&rs), &[]);
        let o = decide(
            GateMode::Enforce,
            &fresh(),
            Targets::Items(&[7]),
            NOW,
            &view(&rs),
        );
        assert_eq!(o.ack_needed, vec!["r:50:FT-7".to_string()]);
    }

    #[test]
    fn undelivered_safety_retraction_also_blocks() {
        let rs = [retr(7, RClass::Safety, RState::Undelivered)];
        matrix(
            &fresh(),
            Targets::Items(&[7]),
            &view(&rs),
            &[Reason::AckSafety],
        );
    }

    #[test]
    fn acked_superseded_and_non_safety_retractions_do_not_block() {
        let rs = [
            retr(7, RClass::Safety, RState::Acknowledged),
            retr(7, RClass::Safety, RState::Superseded),
            retr(7, RClass::Behavioural, RState::Delivered),
            retr(7, RClass::Informational, RState::Delivered),
        ];
        matrix(&fresh(), Targets::Items(&[7]), &view(&rs), &[]);
    }

    #[test]
    fn unknown_plan_counts_any_safety_retraction() {
        let rs = [retr(7, RClass::Safety, RState::Delivered)];
        matrix(
            &fresh(),
            Targets::AnySafety,
            &view(&rs),
            &[Reason::AckSafety],
        );
        matrix(&fresh(), Targets::AnySafety, &view(&[]), &[]);
    }

    #[test]
    fn all_reasons_are_collected_in_list_order() {
        let rs = [retr(7, RClass::Safety, RState::Delivered)];
        let mut v = view(&rs);
        v.events_by_others_since_cursor = 500;
        let stale = Resolved::Ok(session(Some(NOW - 300 * MIN)));
        let o = decide(GateMode::Enforce, &stale, Targets::Items(&[7]), NOW, &v);
        assert_eq!(
            o.reason_names(),
            vec!["stale_time", "stale_drift", "ack_safety"]
        );
        assert_eq!(o.verdict, Verdict::Refuse);
    }

    #[test]
    fn warn_allows_with_reasons_and_off_is_silent() {
        let o = decide(
            GateMode::Warn,
            &Resolved::Missing,
            Targets::Items(&[]),
            NOW,
            &view(&[]),
        );
        assert_eq!(
            (o.verdict, o.reason_names()),
            (Verdict::Warn, vec!["no_session"])
        );
        let o = decide(
            GateMode::Off,
            &Resolved::Missing,
            Targets::Items(&[]),
            NOW,
            &view(&[]),
        );
        assert_eq!(o.verdict, Verdict::Allow);
        assert!(o.reasons.is_empty());
    }

    #[test]
    fn mode_text_and_default() {
        for m in MODES {
            assert_eq!(GateMode::parse(m.as_str()), Some(m));
        }
        assert_eq!(GateMode::parse("on"), None);
        assert_eq!(GateMode::default(), GateMode::Warn);
    }

    #[test]
    fn gated_tools_list() {
        for t in ["plan", "apply", "comment", "claim"] {
            assert!(is_gated_tool(t), "{t}");
        }
        for t in ["brief", "find", "get", "history", "release", "upload"] {
            assert!(!is_gated_tool(t), "{t}");
        }
    }

    #[test]
    fn exemptions() {
        let mut p = Principal {
            agent: "desk-a".into(),
            door: Door::Ssh,
            human: false,
            can_write: true,
            key_fp: None,
        };
        assert!(!is_exempt(&p, &[]));
        assert!(is_exempt(&p, &["desk-a".to_string()]));
        assert!(!is_exempt(&p, &["desk-b".to_string()]));
        p.can_write = false;
        assert!(is_exempt(&p, &[]));
        p.can_write = true;
        p.human = true;
        assert!(is_exempt(&p, &[]));
    }

    #[test]
    fn drift_distance() {
        assert_eq!(drift(1254, Some(1250)), 4);
        assert_eq!(drift(10, Some(20)), 0);
        assert_eq!(drift(10, None), 0);
    }
}

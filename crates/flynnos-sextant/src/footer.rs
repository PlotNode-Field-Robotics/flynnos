//! The drift footer (spec section 9): one short line appended to every tool
//! result. Pure string building.

use crate::gate::{GateOutcome, Verdict};
use crate::model::{RClass, Retraction, Seq};

/// Longest footer, in characters.
pub const MAX_CHARS: usize = 160;

/// `[sextant].drift_quiet` default.
pub const DRIFT_QUIET: u64 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Safe {
    Yes,
    Partial,
    No,
}

impl Safe {
    pub fn as_str(self) -> &'static str {
        match self {
            Safe::Yes => "yes",
            Safe::Partial => "partial",
            Safe::No => "no",
        }
    }
}

/// `health.safe`: `no` for an open safety retraction or a degraded store,
/// `partial` for an open ack-required (behavioural) retraction or any other
/// partial cause the caller found, else `yes`.
pub fn safe_from(open: &[Retraction], degraded: bool, other_partial: bool) -> Safe {
    if degraded || open.iter().any(|r| r.class == RClass::Safety) {
        Safe::No
    } else if other_partial || open.iter().any(|r| r.class.ack_required()) {
        Safe::Partial
    } else {
        Safe::Yes
    }
}

pub struct FooterIn<'a> {
    /// The DISC head sequence.
    pub head: Seq,
    /// False when the call carried no usable session.
    pub has_session: bool,
    /// False for a principal that never gets sessions (a human, or a
    /// read-only caller): its sessionless footer omits `call brief`.
    pub session_capable: bool,
    /// The session's cursor (marker of its last delivered brief).
    pub cursor: Option<Seq>,
    /// The session's open retractions, in display order.
    pub open: &'a [Retraction],
    pub safe: Safe,
    /// Events by others since the cursor: the same basis as the brief's
    /// `drift.changes` and the gate's stale-drift count. The caller computes
    /// it; own writes are not counted.
    pub drift: u64,
    /// `[sextant].drift_quiet`.
    pub drift_quiet: u64,
    /// The ids of items this session has read that others changed since its
    /// cursor, newest first (FT-1649). `None`: not worked out.
    pub changed_read: Option<&'a [String]>,
    /// The gate outcome of this call, if it was a gated write.
    pub gate: Option<&'a GateOutcome>,
}

/// Builds the footer text.
///
/// Compact: `DISC:1254 · session:1250 · retractions:1 · safe:partial`.
/// Then, in this order and only when relevant: at a drift of at least
/// `drift_quiet`, `changed:<up to 2 ids>[+more]` (items read that others
/// changed) or `drift:<n>(none read)`; `ack:<up to 3 ids>` (ack-required open retractions),
/// `gate:warn(<reasons>)` or `gate:refused(<reasons>)`, and `call brief` when
/// an ack or gate part appeared. Without a session: `session:none`, `retractions:0`,
/// `safe:no` and `call brief`. Capped at [`MAX_CHARS`] characters (ack ids are
/// dropped first).
pub fn footer(f: &FooterIn<'_>) -> String {
    if !f.has_session {
        // a write without a session still shows why the gate spoke
        let gate = f
            .gate
            .filter(|g| g.verdict != Verdict::Allow)
            .map(|g| {
                let word = if g.verdict == Verdict::Warn {
                    "warn"
                } else {
                    "refused"
                };
                format!(" · gate:{word}({})", g.reason_names().join(","))
            })
            .unwrap_or_default();
        let tail = if f.session_capable {
            " · call brief"
        } else {
            ""
        };
        return format!(
            "DISC:{} · session:none · retractions:0 · safe:no{gate}{tail}",
            f.head
        );
    }
    let session = f
        .cursor
        .map_or_else(|| "none".to_string(), |c| c.to_string());
    let base = format!(
        "DISC:{} · session:{} · retractions:{} · safe:{}",
        f.head,
        session,
        f.open.len(),
        f.safe.as_str()
    );
    let d = f.drift;
    // FT-1649: say what to act on (the changed ids, or that nothing read
    // changed) in place of a bare count and `call brief`
    let drift_part = (f.cursor.is_some() && d >= f.drift_quiet).then(|| match f.changed_read {
        None => format!(" · drift:{d}"),
        Some([]) => format!(" · drift:{d}(none read)"),
        Some(ids) => {
            let shown = ids.len().min(2);
            let more = match ids.len() - shown {
                0 => String::new(),
                n => format!("+{n}"),
            };
            format!(" · changed:{}{more}", ids[..shown].join(","))
        }
    });
    let drift_asks = f.changed_read.is_none();
    let mut acks: Vec<&str> = f
        .open
        .iter()
        .filter(|r| r.class.ack_required())
        .take(3)
        .map(|r| r.id.as_str())
        .collect();
    let gate_part = f.gate.and_then(|g| {
        let word = match g.verdict {
            Verdict::Allow => return None,
            Verdict::Warn => "warn",
            Verdict::Refuse => "refused",
        };
        Some(format!(" · gate:{word}({})", g.reason_names().join(",")))
    });
    let build = |acks: &[&str]| {
        let mut s = base.clone();
        let mut extra = false;
        if let Some(p) = &drift_part {
            s.push_str(p);
            extra = drift_asks;
        }
        if !acks.is_empty() {
            s.push_str(&format!(" · ack:{}", acks.join(",")));
            extra = true;
        }
        if let Some(p) = &gate_part {
            s.push_str(p);
            extra = true;
        }
        if extra {
            s.push_str(" · call brief");
        }
        s
    };
    let mut out = build(&acks);
    while out.chars().count() > MAX_CHARS && !acks.is_empty() {
        acks.pop();
        out = build(&acks);
    }
    if out.chars().count() > MAX_CHARS {
        out = out.chars().take(MAX_CHARS - 1).collect();
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::{GateMode, GateView, Targets, decide};
    use crate::model::{RState, Resolved};

    fn retr(seq: u64, item: u64, class: RClass) -> Retraction {
        Retraction {
            id: format!("r:{seq}:FT-{item}"),
            session: "s-1-aaaa".into(),
            item,
            class,
            seen_v: 1,
            seen_m: 10,
            now_v: 2,
            seq,
            changed: vec!["status".into()],
            was: "a".into(),
            is: "b".into(),
            by: "desk-b".into(),
            state: RState::Delivered,
            delivered_ms: None,
            acked_ms: None,
        }
    }

    fn base<'a>(open: &'a [Retraction]) -> FooterIn<'a> {
        FooterIn {
            session_capable: true,
            head: 1254,
            has_session: true,
            cursor: Some(1250),
            open,
            safe: Safe::Yes,
            drift: 4,
            drift_quiet: DRIFT_QUIET,
            changed_read: None,
            gate: None,
        }
    }

    fn outcome(mode: GateMode, resolved: &Resolved) -> GateOutcome {
        let v = GateView {
            stale_after_min: 240,
            stale_after_events: 200,
            events_by_others_since_cursor: 0,
            retractions: &[],
        };
        decide(mode, resolved, Targets::Items(&[]), 0, &v)
    }

    #[test]
    fn compact_form() {
        let open = [retr(1250, 12, RClass::Informational)];
        let mut f = base(&open);
        f.safe = Safe::Partial;
        assert_eq!(
            footer(&f),
            "DISC:1254 · session:1250 · retractions:1 · safe:partial"
        );
    }

    #[test]
    fn quiet_below_drift_threshold_and_expanded_at_it() {
        let mut f = base(&[]);
        f.head = 1269;
        f.drift = 19;
        assert_eq!(
            footer(&f),
            "DISC:1269 · session:1250 · retractions:0 · safe:yes"
        );
        f.head = 1270;
        f.drift = 20;
        assert_eq!(
            footer(&f),
            "DISC:1270 · session:1250 · retractions:0 · safe:yes · drift:20 · call brief"
        );
    }

    #[test]
    fn drift_names_the_read_items_that_changed_or_says_none_did() {
        let mut f = base(&[]);
        f.drift = 23;
        let head = "DISC:1254 · session:1250 · retractions:0 · safe:yes";
        f.changed_read = Some(&[]);
        assert_eq!(footer(&f), format!("{head} · drift:23(none read)"));
        let ids: Vec<String> = ["FT-9", "FT-4", "FT-2", "FT-1"].map(String::from).into();
        f.changed_read = Some(&ids[..1]);
        assert_eq!(footer(&f), format!("{head} · changed:FT-9"));
        f.changed_read = Some(&ids);
        assert_eq!(footer(&f), format!("{head} · changed:FT-9,FT-4+2"));
        // quiet below the threshold, whatever was read
        f.drift = 19;
        assert_eq!(footer(&f), head);
    }

    #[test]
    fn no_cursor_prints_none_and_no_drift() {
        let mut f = base(&[]);
        f.cursor = None;
        f.head = 5000;
        f.drift = 3750;
        assert_eq!(
            footer(&f),
            "DISC:5000 · session:none · retractions:0 · safe:yes"
        );
    }

    #[test]
    fn no_session_line_is_fixed() {
        let open = [retr(1250, 12, RClass::Safety)];
        let mut f = base(&open);
        f.has_session = false;
        assert_eq!(
            footer(&f),
            "DISC:1254 · session:none · retractions:0 · safe:no · call brief"
        );
    }

    #[test]
    fn ack_lists_up_to_three_ack_required_ids_only() {
        let open = [
            retr(1, 1, RClass::Safety),
            retr(2, 2, RClass::Informational),
            retr(3, 3, RClass::Behavioural),
            retr(4, 4, RClass::Behavioural),
            retr(5, 5, RClass::Behavioural),
        ];
        let mut f = base(&open);
        f.safe = Safe::No;
        assert_eq!(
            footer(&f),
            "DISC:1254 · session:1250 · retractions:5 · safe:no · ack:r:1:FT-1,r:3:FT-3,r:4:FT-4 · call brief"
        );
    }

    #[test]
    fn informational_only_does_not_expand() {
        let open = [retr(1, 1, RClass::Informational)];
        let f = base(&open);
        assert!(!footer(&f).contains("ack:") && !footer(&f).contains("call brief"));
    }

    #[test]
    fn gate_warn_and_refused_parts_in_order() {
        let warn = outcome(GateMode::Warn, &Resolved::Missing);
        let mut f = base(&[]);
        f.gate = Some(&warn);
        assert_eq!(
            footer(&f),
            "DISC:1254 · session:1250 · retractions:0 · safe:yes · gate:warn(no_session) · call brief"
        );
        let refused = outcome(GateMode::Enforce, &Resolved::Unknown("s-9-zzzz".into()));
        f.gate = Some(&refused);
        assert!(footer(&f).ends_with(" · gate:refused(unknown_session) · call brief"));
    }

    #[test]
    fn allowed_gate_adds_nothing() {
        let ok = outcome(
            GateMode::Warn,
            &Resolved::Ok(crate::model::Session {
                id: "s-1-aaaa".into(),
                agent: "desk-a".into(),
                door: crate::model::Door::Ssh,
                conn: "stdio".into(),
                created_ms: 0,
                last_call_ms: 0,
                last_brief_ms: Some(0),
                cursor: Some(1),
                focus: None,
                focus_ms: None,
                wake: None,
                key_fp: None,
                briefs: 1,
                calls: 1,
                writes: 0,
            }),
        );
        assert_eq!(ok.verdict, Verdict::Allow);
        let mut f = base(&[]);
        f.gate = Some(&ok);
        assert_eq!(
            footer(&f),
            "DISC:1254 · session:1250 · retractions:0 · safe:yes"
        );
    }

    #[test]
    fn order_is_drift_then_ack_then_gate_then_call_brief() {
        let open = [retr(3, 3, RClass::Behavioural)];
        let warn = outcome(GateMode::Warn, &Resolved::Missing);
        let mut f = base(&open);
        f.head = 1300;
        f.drift = 50;
        f.gate = Some(&warn);
        let s = footer(&f);
        let at = |p: &str| s.find(p).unwrap_or_else(|| panic!("{p} in {s}"));
        assert!(
            at("drift:50") < at("ack:")
                && at("ack:") < at("gate:")
                && at("gate:") < at("call brief")
        );
    }

    #[test]
    fn capped_at_160_chars_dropping_ack_ids_first() {
        let long = retr(1, 1, RClass::Behavioural);
        let mut open: Vec<Retraction> = Vec::new();
        for i in 0..3 {
            let mut r = long.clone();
            r.id = format!("r:12345678:{}-{}", "ABCDEFGHIJ".repeat(3), i);
            open.push(r);
        }
        let mut f = base(&open);
        f.head = 99_999_999;
        f.drift = 99_998_749;
        let s = footer(&f);
        assert!(
            s.chars().count() <= MAX_CHARS,
            "{} chars: {s}",
            s.chars().count()
        );
        assert!(s.starts_with("DISC:99999999 · session:1250 · retractions:3"));
        assert!(s.contains("drift:") && s.ends_with("call brief"));
    }

    #[test]
    fn hard_cap_truncates_with_an_ellipsis() {
        let warn = {
            let mut o = outcome(GateMode::Warn, &Resolved::Missing);
            o.reasons = vec![crate::gate::Reason::StaleTime; 20];
            o
        };
        let mut f = base(&[]);
        f.gate = Some(&warn);
        let s = footer(&f);
        assert_eq!(s.chars().count(), MAX_CHARS);
        assert!(s.ends_with('…'));
    }

    #[test]
    fn safe_rules() {
        let none: [Retraction; 0] = [];
        assert_eq!(safe_from(&none, false, false), Safe::Yes);
        assert_eq!(safe_from(&none, true, false), Safe::No);
        assert_eq!(safe_from(&none, false, true), Safe::Partial);
        assert_eq!(
            safe_from(&[retr(1, 1, RClass::Behavioural)], false, false),
            Safe::Partial
        );
        assert_eq!(
            safe_from(&[retr(1, 1, RClass::Informational)], false, false),
            Safe::Yes
        );
        assert_eq!(
            safe_from(&[retr(1, 1, RClass::Safety)], false, true),
            Safe::No
        );
    }
}

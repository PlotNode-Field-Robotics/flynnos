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
    /// Others wrote something since the cursor that only a `brief` sets out:
    /// a rule or a decision, or a change that retracts what was read.
    pub brief_due: bool,
    /// The gate outcome of this call, if it was a gated write.
    pub gate: Option<&'a GateOutcome>,
}

/// What only a session bound to a work order is told. The default says
/// nothing, and the footer is then exactly the plain one.
#[derive(Clone, Copy, Debug, Default)]
pub struct News<'a> {
    /// The service restarted under this session, at this local `HH:MM`. The
    /// caller passes it once.
    pub restarted: Option<&'a str>,
    /// The rules in the session's scope changed since it was served them.
    pub rules_changed: bool,
    /// The ticket whose wait has come true.
    pub wake: Option<&'a str>,
}

/// [`footer_with`] with no news.
pub fn footer(f: &FooterIn<'_>) -> String {
    footer_with(f, &News::default())
}

/// Builds the footer text.
///
/// Compact: `DISC:1254 · session:1250 · retractions:1 · safe:partial`.
/// Then, in this order and only when relevant: at a drift of at least
/// `drift_quiet`, one of: `changed:<id>[+more]` (items read that others
/// changed), `call brief:<id>[+more]` (the same, when `brief_due`),
/// `drift:<n>(none read)`, or `drift:<n>` with `call brief` (`brief_due`).
/// Beside an ack or gate part it is `changed:<id>` or `drift:<n>`; `ack:<up to 3 ids>` (ack-required open retractions),
/// `gate:warn(<reasons>)` or `gate:refused(<reasons>)`, and `call brief` when
/// an ack or gate part appeared or `brief_due`. Without a session: `session:none`, `retractions:0`,
/// `safe:no` and `call brief`. Capped at [`MAX_CHARS`] characters (ack ids are
/// dropped first).
///
/// The [`News`] parts come after the drift part and before `ack:`, so a cut
/// line keeps them: `restarted HH:MM`, `rules:changed`, `wake:<id>`. The first
/// two add `call brief`. Without a session there is no news.
pub fn footer_with(f: &FooterIn<'_>, news: &News<'_>) -> String {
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
    // FT-1649: name what changed, or say that nothing read did, without
    // growing the line; whatever only a brief shows still says call brief
    let tail = !acks.is_empty() || gate_part.is_some();
    let drift_part = (f.cursor.is_some() && d >= f.drift_quiet).then(|| {
        let Some(ids) = f.changed_read else {
            return format!(" · drift:{d}");
        };
        match ids.first() {
            None if tail || f.brief_due => format!(" · drift:{d}"),
            None => format!(" · drift:{d}(none read)"),
            Some(id) if tail => format!(" · changed:{id}"),
            Some(id) => {
                let key = if f.brief_due { "call brief" } else { "changed" };
                match ids.len() - 1 {
                    0 => format!(" · {key}:{id}"),
                    n => format!(" · {key}:{id}+{n}"),
                }
            }
        }
    });
    // the drift part asks for a brief itself unless it already says so
    let drift_asks = f
        .changed_read
        .is_none_or(|ids| ids.is_empty() && f.brief_due);
    let build = |acks: &[&str]| {
        let mut s = base.clone();
        let mut extra = tail;
        if let Some(p) = &drift_part {
            s.push_str(p);
            extra |= drift_asks;
        }
        if let Some(t) = news.restarted {
            s.push_str(&format!(" · restarted {t}"));
            extra = true;
        }
        if news.rules_changed {
            s.push_str(" · rules:changed");
            extra = true;
        }
        if let Some(id) = news.wake {
            s.push_str(&format!(" · wake:{id}"));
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
            brief_due: false,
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
        let today = format!("{head} · drift:23 · call brief");
        let ids: Vec<String> = ["FT-1654", "FT-4", "FT-2"].map(String::from).into();
        let cases = [
            (0, false, " · drift:23(none read)"),
            (0, true, " · drift:23 · call brief"),
            (1, false, " · changed:FT-1654"),
            (3, false, " · changed:FT-1654+2"),
            (3, true, " · call brief:FT-1654+2"),
        ];
        for (n, due, want) in cases {
            f.changed_read = Some(&ids[..n]);
            f.brief_due = due;
            assert_eq!(footer(&f), format!("{head}{want}"));
            assert!(footer(&f).chars().count() <= today.chars().count());
        }
        // a gate part asks for the brief itself
        let warn = outcome(GateMode::Warn, &Resolved::Missing);
        f.gate = Some(&warn);
        assert_eq!(
            footer(&f),
            format!("{head} · changed:FT-1654 · gate:warn(no_session) · call brief")
        );
        // quiet below the threshold, whatever was read
        f.gate = None;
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
    fn news_parts_say_when_to_brief() {
        let head = "DISC:1254 · session:1250 · retractions:0 · safe:yes";
        let f = base(&[]);
        let say = |n: News<'_>| footer_with(&f, &n);
        assert_eq!(say(News::default()), footer(&f));
        assert_eq!(
            say(News {
                restarted: Some("17:40"),
                ..News::default()
            }),
            format!("{head} · restarted 17:40 · call brief")
        );
        assert_eq!(
            say(News {
                rules_changed: true,
                ..News::default()
            }),
            format!("{head} · rules:changed · call brief")
        );
        // a met wait names the ticket and asks for nothing else
        assert_eq!(
            say(News {
                wake: Some("FT-2011"),
                ..News::default()
            }),
            format!("{head} · wake:FT-2011")
        );
    }

    #[test]
    fn a_cut_line_keeps_the_news() {
        let long = retr(1, 1, RClass::Behavioural);
        let open: Vec<Retraction> = (0..3)
            .map(|i| {
                let mut r = long.clone();
                r.id = format!("r:12345678:{}-{i}", "ABCDEFGHIJ".repeat(3));
                r
            })
            .collect();
        let mut f = base(&open);
        f.drift = 500;
        let s = footer_with(
            &f,
            &News {
                restarted: Some("17:40"),
                rules_changed: true,
                wake: Some("FT-2011"),
            },
        );
        assert!(s.chars().count() <= MAX_CHARS, "{s}");
        for part in ["restarted 17:40", "rules:changed", "wake:FT-2011"] {
            assert!(s.contains(part), "{part}: {s}");
        }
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

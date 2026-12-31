//! The rules `brief` serves (Stage 3 WP-C, spec section 7).
//!
//! [`RecordRules`] reads the `rule` records of a ledger view and builds the
//! sextant's [`RuleRow`]s from them. Every agent obeys what comes out of
//! here, so a record becomes a row only if **all** of these hold:
//!
//! 1. its kind is `rule`, and it is neither voided nor closed;
//! 2. its `state` is `live`;
//! 3. its `confirmed_hash` equals [`content_hash`] of its current content
//!    (so a rule edited after the owner confirmed it drops out at once);
//! 4. the owner role wrote that `confirmed_hash` (`clu::set_by_owner`, read
//!    from the ledger's own record of who wrote what, never from a field a
//!    caller could fill in);
//! 5. its `strength` is one of the three known values.
//!
//! The CLU rules (RC-001..004) already stop a non-owner from writing a hash or
//! a live state; this check does not trust them. A ledger in which they were
//! bypassed (an older build, a hand-edited store) still yields no row for an
//! agent's rule. Instruction records never become rows.
//!
//! This is the only crate that enables the sextant's `owner-mint` feature, and
//! it mints the proof token in exactly one place, after the checks above.

use crate::kinds::RULE;
use crate::rules::content_hash;
use flynnos_items::ids;
use flynnos_items::model::{Event, ItemState, View};
use flynnos_sextant::rules::{
    OwnerToken, Provenance, RuleGaps, RuleRow, RuleSource, RuleStrength, WaitingRule,
};
use flynnos_tron::clu;
use serde_json::Value;

/// The rule source backed by `rule` records.
#[derive(Debug, Clone, Copy, Default)]
pub struct RecordRules;

fn text<'a>(it: &'a ItemState, f: &str) -> Option<&'a str> {
    it.fields.get(f).and_then(Value::as_str)
}

/// The row for one record, or `None` when any condition above fails.
pub fn row_of(view: &View, it: &ItemState) -> Option<RuleRow> {
    if it.kind != RULE || it.voided || it.closed.is_some() {
        return None;
    }
    if text(it, "state") != Some("live") {
        return None;
    }
    let want = content_hash(&it.kind, &it.fields)?;
    if text(it, "confirmed_hash") != Some(want.as_str()) {
        return None;
    }
    if !clu::set_by_owner(view, it.id, "confirmed_hash") {
        return None;
    }
    let strength = RuleStrength::parse(text(it, "strength")?)?;
    let src = it
        .fields
        .get("decisions")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .unwrap_or("");
    RuleRow::from_owner(
        &Provenance::Owner(OwnerToken::mint()),
        &ids::display(it.id),
        strength,
        text(it, "scope")?,
        text(it, "text")?,
        src,
    )
    .ok()
}

/// What a rule's own history says about its time in force. In force: live,
/// under a hash the owner wrote, neither voided nor closed.
#[derive(Default)]
struct Past<'a> {
    /// The owner wrote its `confirmed_hash` at some time.
    confirmed: bool,
    /// It has been in force as a safety rule.
    held_safety: bool,
    /// Someone other than the owner took it out of force, and the owner has
    /// not acted on it since: who, and whether it was a safety rule.
    out_by: Option<(&'a str, bool)>,
}

/// One walk over the record's history. The owner acts on a rule by taking it
/// out of force, changing its state, voiding or closing it; nothing anyone
/// else does after taking it out clears that. (A kind change cannot leave the
/// `RL` prefix, so a rule stays a rule.)
fn past<'a>(view: &View, it: &'a ItemState) -> Past<'a> {
    let mut p = Past::default();
    let (mut state, mut strength) = (None::<&str>, None::<&str>);
    let (mut owners_hash, mut voided, mut closed) = (false, false, false);
    // `safety`: the strength the owner last confirmed
    let (mut force, mut safety) = (false, false);
    for h in &it.history {
        let by_owner = view
            .journal
            .get(&h.meta.rc)
            .is_some_and(|j| clu::written_by_owner(&j.blob.parse()));
        let was = state;
        let mut removed = false;
        match &h.ev {
            Event::Created { fields: set, .. } | Event::Patched { set, .. } => {
                let unset: &[String] = match &h.ev {
                    Event::Patched { unset, .. } => unset,
                    _ => &[],
                };
                for (name, value) in [("state", &mut state), ("strength", &mut strength)] {
                    if let Some(v) = set.get(name) {
                        *value = v.as_str();
                    } else if unset.iter().any(|u| u == name) {
                        *value = None;
                    }
                }
                if set.contains_key("confirmed_hash") {
                    owners_hash = by_owner;
                    if by_owner {
                        p.confirmed = true;
                        safety = strength == Some("safety");
                    }
                } else if unset.iter().any(|u| u == "confirmed_hash") {
                    owners_hash = false;
                }
            }
            Event::Voided {} => (voided, removed) = (true, true),
            Event::Unvoided {} => voided = false,
            Event::Closed { .. } => (closed, removed) = (true, true),
            Event::Reopened { .. } => closed = false,
            _ => continue,
        }
        let now = state == Some("live") && owners_hash && !voided && !closed;
        if now {
            p.held_safety |= safety;
            p.out_by = None;
        } else if by_owner && (force || removed || state != was) {
            p.out_by = None;
        } else if force {
            p.out_by = Some((h.meta.agent.as_str(), safety));
        }
        force = now;
    }
    p
}

impl RuleSource for RecordRules {
    fn rules(&self, view: &View) -> Vec<RuleRow> {
        view.items
            .values()
            .filter_map(|it| row_of(view, it))
            .collect()
    }

    fn gaps(&self, view: &View) -> RuleGaps {
        let mut gaps = RuleGaps::default();
        let (mut held, mut serving) = (false, false);
        // one pass; retired and voided rules have been in force too
        for it in view.items.values().filter(|it| it.kind == RULE) {
            let past = past(view, it);
            held |= past.held_safety;
            if let Some(row) = row_of(view, it) {
                serving |= row.strength() == RuleStrength::Safety;
                continue;
            }
            // live or unreadable, though confirmed once
            let altered = !it.voided
                && it.closed.is_none()
                && past.confirmed
                && it.fields.get("state").is_some_and(|s| {
                    !matches!(s.as_str(), Some("proposed" | "confirmed" | "retired"))
                });
            if altered {
                gaps.altered.push(ids::display(it.id));
            } else if let Some((by, safety)) = past.out_by {
                gaps.waiting.push(WaitingRule {
                    id: ids::display(it.id),
                    by: by.to_owned(),
                    safety,
                });
            }
        }
        gaps.no_safety = held && !serving;
        gaps
    }
}

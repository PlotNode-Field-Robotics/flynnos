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
use flynnos_items::model::{ItemState, View};
use flynnos_sextant::rules::{OwnerToken, Provenance, RuleGaps, RuleRow, RuleSource, RuleStrength};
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

/// Whether the owner ever wrote this record's `confirmed_hash`, whoever
/// wrote it last.
fn ever_confirmed(view: &View, it: &ItemState) -> bool {
    it.history.iter().any(|h| {
        h.ev.changed().iter().any(|p| p == "/fields/confirmed_hash")
            && view
                .journal
                .get(&h.meta.rc)
                .is_some_and(|j| clu::written_by_owner(&j.blob))
    })
}

/// A rule that should be in force and is not: confirmed once, neither
/// retired, closed nor voided, not waiting as proposed or confirmed, and yet
/// no row.
fn left_out(view: &View, it: &ItemState) -> bool {
    it.kind == RULE
        && !it.voided
        && it.closed.is_none()
        && it
            .fields
            .get("state")
            .is_some_and(|s| !matches!(s.as_str(), Some("proposed" | "confirmed" | "retired")))
        && ever_confirmed(view, it)
        && row_of(view, it).is_none()
}

impl RuleSource for RecordRules {
    fn rules(&self, view: &View) -> Vec<RuleRow> {
        view.items
            .values()
            .filter_map(|it| row_of(view, it))
            .collect()
    }

    fn gaps(&self, view: &View) -> RuleGaps {
        let altered = view
            .items
            .values()
            .filter(|it| left_out(view, it))
            .map(|it| ids::display(it.id))
            .collect();
        // retired and voided ones count here: the ledger has held them
        let held = view.items.values().any(|it| {
            it.kind == RULE && text(it, "strength") == Some("safety") && ever_confirmed(view, it)
        });
        let no_safety = held
            && !view
                .items
                .values()
                .any(|it| row_of(view, it).is_some_and(|r| r.strength() == RuleStrength::Safety));
        RuleGaps { altered, no_safety }
    }
}

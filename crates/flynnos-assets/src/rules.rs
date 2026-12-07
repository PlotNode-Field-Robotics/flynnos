//! The assets plugin's CLU rules (`AS-n`). TRON runs them at plan time and
//! again under the writer lock; a rule only ever says no, and only to a
//! batch that makes a new violation (F-015 #7), so older records never
//! block unrelated edits.

use crate::computed::{meter_defs, ref_id, text};
use crate::kinds::{
    ASSET, ASSET_PREFIX, LOCATION_METER, PLACE, PLACE_PREFIX, READING, READING_PREFIX,
};
use flynnos_items::model::ItemState;
use flynnos_tron::clu::{
    Change, Check, Hop, ItemId, Look, Mode, Role, Rule, RuleCode, RulePack, Watch, Witness,
};
use serde_json::Value;

/// The least confidence at which a non-owner may confirm an asset (F-012
/// #4; the spec's `auto_confirm_min`).
pub const AUTO_CONFIRM_MIN: f64 = 0.9;

const fn watch(kinds: &'static [&'static str], fields: &'static [&'static str]) -> Watch {
    Watch {
        kinds,
        fields,
        links: &[],
        hop: Hop::None,
    }
}

/// AS-001: an asset's handle is unique among live assets.
pub const AS_001: Rule = Rule {
    id: "AS-001",
    rev: 1,
    says: "Two live assets cannot share a handle",
    fix: "pick another handle, or void the old asset first",
    gem: "rules/AS-001",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(&[ASSET], &["handle", "voided", "kind"]),
    check: Check::State(handle_unique),
};

fn handle_unique(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided || it.kind != ASSET {
        return None;
    }
    let h = text(it, "handle")?;
    let others: Vec<ItemId> = l
        .items_with_prefix(ASSET_PREFIX)
        .into_iter()
        .filter(|o| o.id != id && !o.voided && text(o, "handle") == Some(h))
        .map(|o| o.id)
        .collect();
    (!others.is_empty()).then(|| Witness::with("handle", others))
}

/// AS-002 (F-008, F-012 #4): only the owner confirms an asset whose own
/// assessment is under [`AUTO_CONFIRM_MIN`].
pub const AS_002: Rule = Rule {
    id: "AS-002",
    rev: 1,
    says: "Only the owner confirms an asset assessed below 0.9 confidence",
    fix: "assess it first (confidence and reason); below 0.9 leave it in brief.review for the owner",
    gem: "rules/AS-002",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(&[ASSET], &["confirm", "review", "kind"]),
    check: Check::State(confirm_needs_confidence),
};

fn confirm_needs_confidence(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided || it.kind != ASSET || l.role() == Role::Owner {
        return None;
    }
    if text(it, "confirm") != Some("confirmed") {
        return None;
    }
    let c = it
        .fields
        .get("review")
        .and_then(|r| r.get("confidence"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    (c < AUTO_CONFIRM_MIN).then(|| Witness::at("confirm"))
}

/// AS-003 (§5.1): a reading is never changed after it is written. A wrong
/// one is fixed by a new reading that `corrects` it.
pub const AS_003: Rule = Rule {
    id: "AS-003",
    rev: 1,
    says: "A reading is never changed once written",
    fix: "record a new reading with \"corrects\": \"RD-n\"",
    gem: "rules/AS-003",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(&[READING], &[]),
    check: Check::Change(reading_unchanged),
};

fn reading_unchanged(c: &Change<'_>) -> Option<Witness> {
    // links (a photo attached, a reference) are their own records
    (c.created_kind.is_none() && c.field != "links").then(|| Witness::at(c.field))
}

/// AS-004 (§5.1, §5.2): a reading fits its asset and meter.
pub const AS_004: Rule = Rule {
    id: "AS-004",
    rev: 1,
    says: "A reading names a live asset and one of its meters (or @location), with a value and unit that fit the meter",
    fix: "add the meter first with add_meter; a counter or gauge takes a number, a text meter a string; a location names a live place or a gps fix",
    gem: "rules/AS-004",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(&[READING], &[]),
    check: Check::State(reading_fits),
};

fn live_of<'a>(l: &Look<'a>, s: &str, prefix: &str, kind: &str) -> Option<&'a ItemState> {
    ref_id(s, prefix)
        .and_then(|id| l.item(id))
        .filter(|x| !x.voided && x.kind == kind)
}

fn reading_fits(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let r = l.item(id)?;
    if r.voided || r.kind != READING {
        return None;
    }
    let Some(asset) = text(r, "asset").and_then(|a| live_of(l, a, ASSET_PREFIX, ASSET)) else {
        return Some(Witness::at("asset"));
    };
    if let Some(rx) = r
        .fields
        .get("source")
        .and_then(|s| s.get("receiver"))
        .and_then(Value::as_str)
        && live_of(l, rx, ASSET_PREFIX, ASSET).is_none()
    {
        return Some(Witness::at("source/receiver"));
    }
    let meter = text(r, "meter")?;
    let value = r.fields.get("value");
    if meter == LOCATION_METER {
        if value.is_some() || r.fields.contains_key("unit") {
            return Some(Witness::at("value"));
        }
        if let Some(p) = text(r, "place") {
            if live_of(l, p, PLACE_PREFIX, PLACE).is_none() {
                return Some(Witness::with("place", vec![asset.id]));
            }
        } else if !r.fields.contains_key("gps") {
            return Some(Witness::at("place"));
        }
        return None;
    }
    if r.fields.contains_key("place") || r.fields.contains_key("gps") {
        return Some(Witness::at("place"));
    }
    let Some((unit, kind)) = meter_defs(asset).get(meter).cloned() else {
        return Some(Witness::with("meter", vec![asset.id]));
    };
    let ok = matches!(
        (kind.as_str(), value),
        ("text", Some(Value::String(_))) | ("counter" | "gauge", Some(Value::Number(_)))
    );
    if !ok {
        return Some(Witness::with("value", vec![asset.id]));
    }
    if text(r, "unit").is_some_and(|u| u != unit) {
        return Some(Witness::with("unit", vec![asset.id]));
    }
    if r.fields.get("reset") == Some(&Value::Bool(true)) && kind != "counter" {
        return Some(Witness::at("reset"));
    }
    None
}

/// AS-005 (§5.1): a correction names another reading of the same asset and
/// meter.
pub const AS_005: Rule = Rule {
    id: "AS-005",
    rev: 1,
    says: "A reading corrects another reading of the same asset and meter",
    fix: "name the wrong reading (find {\"kinds\":[\"reading\"],\"filter\":{\"asset\":\"AS-n\"}})",
    gem: "rules/AS-005",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(&[READING], &[]),
    check: Check::State(corrects_same_meter),
};

fn corrects_same_meter(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let r = l.item(id)?;
    if r.voided || r.kind != READING {
        return None;
    }
    let c = text(r, "corrects")?;
    let ok = ref_id(c, READING_PREFIX)
        .filter(|o| *o != id)
        .and_then(|o| l.item(o))
        .is_some_and(|o| {
            o.kind == READING
                && text(o, "asset") == text(r, "asset")
                && text(o, "meter") == text(r, "meter")
        });
    (!ok).then(|| Witness::at("corrects"))
}

/// The pack.
pub fn pack() -> RulePack {
    RulePack {
        plugin: "assets",
        rules: vec![AS_001, AS_002, AS_003, AS_004, AS_005],
    }
}

//! The assets plugin's CLU rules (`AS-n`). TRON runs them at plan time and
//! again under the writer lock; a rule only ever says no, and only to a
//! batch that makes a new violation (F-015 #7), so older records never
//! block unrelated edits.

use crate::computed::{meter_defs, ref_id, text};
use crate::kinds::{
    ASSET, ASSET_PREFIX, LOCATION_METER, PLACE, PLACE_PREFIX, READING, READING_PREFIX,
};
use flynnos_items::model::{ItemState, View};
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

/// AS-002 (F-008, F-012 #4): only the owner confirms an asset unless its
/// assessment says at least [`AUTO_CONFIRM_MIN`] and was written by the
/// owner, an agent or a person (never a connector). Who wrote `review` is
/// the role TRON stamped on that write, not the text in `review.by`. An
/// asset Flynn adds himself in the Portal is confirmed as it is made (his
/// decision on FT-2012): a person on a Portal session, a new item, no import.
pub const AS_002: Rule = Rule {
    id: "AS-002",
    rev: 3,
    says: "Only the owner confirms an asset that an agent has not assessed at 0.9 confidence or more; one Flynn adds himself in the Portal is confirmed as it is made",
    fix: "assess it first (confidence and reason); below 0.9 leave it in brief.review for the owner",
    gem: "rules/AS-002",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(&[ASSET], &["confirm", "review", "kind"]),
    check: Check::State(confirm_needs_confidence),
};

/// The role that last wrote `field` of `item` in `view` (`owner`, `agent`,
/// `human`, `connector`), from the journal record of that write.
pub fn setter_role(view: &View, item: ItemId, field: &str) -> Option<String> {
    let ptr = format!("/fields/{field}");
    let h = view
        .items
        .get(&item)?
        .history
        .iter()
        .rev()
        .find(|h| h.ev.changed().contains(&ptr))?;
    let j = view.journal.get(&h.meta.rc)?;
    j.blob
        .get("role")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn confirm_needs_confidence(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided || it.kind != ASSET || l.role() == Role::Owner {
        return None;
    }
    if text(it, "confirm") != Some("confirmed") {
        return None;
    }
    // Flynn's own add: only the Portal's sign-in makes a `portal:` session
    if l.role() == Role::Human
        && l.session().starts_with("portal:")
        && l.before(id).is_none()
        && !it.fields.contains_key("import")
    {
        return None;
    }
    let review = it.fields.get("review");
    let c = review
        .and_then(|r| r.get("confidence"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    // written in this batch: by this batch's role; else by the last writer
    let fresh = l.before(id).and_then(|b| b.fields.get("review")) != review;
    let by = if fresh {
        Some(l.role().as_str().to_owned())
    } else {
        setter_role(l.prev(), id, "review")
    };
    let trusted = matches!(by.as_deref(), Some("owner" | "agent" | "human"));
    (c < AUTO_CONFIRM_MIN || !trusted).then(|| Witness::at("confirm"))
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

/// How far ahead of the kernel's clock a reading's `at` may be.
pub const AT_SKEW_MS: i64 = 5 * 60_000;

/// AS-004 (§5.1, §5.2): a reading fits its asset and meter.
pub const AS_004: Rule = Rule {
    id: "AS-004",
    rev: 2,
    says: "A reading names a live asset and one of its meters (or @location), with a value and unit that fit the meter, a time not in the future, and source manual only from a person or an agent",
    fix: "add the meter first with add_meter; a counter or gauge takes a number, a text meter a string; a location names a live place or a gps fix; a connector names its own source type",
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
    // a manual reading is a person's (or an agent's on their word); a
    // connector or a device reports what it measured, never "manual"
    let source = r
        .fields
        .get("source")
        .and_then(|s| s.get("type"))
        .and_then(Value::as_str);
    if source == Some("manual") && l.role() == Role::Connector {
        return Some(Witness::at("source/type"));
    }
    // FT-958: where a thing is, on an agent's word, is the agent's guess
    // (source agent), never a manual, confirmed location
    if source == Some("manual")
        && text(r, "meter") == Some(LOCATION_METER)
        && matches!(l.role(), Role::Agent | Role::FormAgent | Role::AcceptAgent)
        && l.before(id).is_none()
    {
        return Some(Witness::at("source/type"));
    }
    // not from the future (a bare date counts from the start of its day
    // anywhere on Earth, UTC+14)
    if let Some(at) = text(r, "at").and_then(crate::computed::when_ms) {
        let earliest = if text(r, "at").is_some_and(|a| a.len() == 10) {
            at - 14 * 3_600_000
        } else {
            at
        };
        if earliest > l.now() + AT_SKEW_MS {
            return Some(Witness::at("at"));
        }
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

/// AS-006: anyone but the owner ignoring an asset says why (by any op:
/// `ignore`, `update`, a create).
pub const AS_006: Rule = Rule {
    id: "AS-006",
    rev: 1,
    says: "Ignoring an asset needs a short reason unless the owner does it",
    fix: "add \"reason\": \"why\" to the op; it is recorded with the change",
    gem: "rules/AS-006",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(&[ASSET], &["confirm"]),
    check: Check::Change(ignore_needs_reason),
};

fn ignore_needs_reason(c: &Change<'_>) -> Option<Witness> {
    let blank = c.reason.is_none_or(|r| r.trim().is_empty());
    (c.role != Role::Owner
        && blank
        && c.field == "confirm"
        && c.value.and_then(Value::as_str) == Some("ignored"))
    .then(|| Witness::at("reason"))
}

/// AS-007 (F-008): a connector (an importer) cannot review or confirm: it
/// may only leave an asset unconfirmed, and may give its `import` only to
/// an asset that has none or keep the same source and id.
pub const AS_007: Rule = Rule {
    id: "AS-007",
    rev: 1,
    says: "A connector cannot assess or confirm an asset, or move an import identity to another asset",
    fix: "import with import_asset; Claude assesses and confirms, the owner decides the rest",
    gem: "rules/AS-007",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(&[ASSET], &["confirm", "review", "import"]),
    check: Check::Change(connector_cannot_review),
};

fn import_key(v: Option<&Value>) -> Option<(&str, &str)> {
    let v = v?;
    Some((v.get("source")?.as_str()?, v.get("external_id")?.as_str()?))
}

fn connector_cannot_review(c: &Change<'_>) -> Option<Witness> {
    if c.role != Role::Connector {
        return None;
    }
    let ok = match c.field {
        "confirm" => c.value.and_then(Value::as_str) == Some("unconfirmed"),
        "import" => {
            let before = c
                .before
                .items
                .get(&c.item)
                .and_then(|i| i.fields.get("import"));
            before.is_none() || import_key(before) == import_key(c.value)
        }
        _ => false,
    };
    (!ok).then(|| Witness::at(c.field))
}

/// AS-008 (F-015 #5): correcting a reading the owner made needs a reason
/// unless the owner does it.
pub const AS_008: Rule = Rule {
    id: "AS-008",
    rev: 1,
    says: "Correcting a reading the owner made needs a short reason",
    fix: "add \"reason\": \"why\" to the op; it is recorded with the reading",
    gem: "rules/AS-008",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(&[READING], &["corrects"]),
    check: Check::Change(owner_reading_correction_needs_reason),
};

fn owner_reading_correction_needs_reason(c: &Change<'_>) -> Option<Witness> {
    if c.role == Role::Owner || c.reason.is_some_and(|r| !r.trim().is_empty()) {
        return None;
    }
    let old = c
        .value
        .and_then(Value::as_str)
        .and_then(|s| ref_id(s, READING_PREFIX))?;
    flynnos_tron::clu::set_by_owner(c.before, old, "asset").then(|| Witness::at("reason"))
}

/// AS-009 (§5.3): one live asset per import identity (source and external
/// id), judged under the writer lock, so two imports at once cannot both
/// make one.
pub const AS_009: Rule = Rule {
    id: "AS-009",
    rev: 1,
    says: "Two live assets cannot come from the same import source and id",
    fix: "import again with import_asset: it updates the asset it made",
    gem: "rules/AS-009",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(&[ASSET], &["import", "voided", "kind"]),
    check: Check::State(import_unique),
};

fn import_unique(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided || it.kind != ASSET {
        return None;
    }
    let k = import_key(it.fields.get("import"))?;
    let others: Vec<ItemId> = l
        .items_with_prefix(ASSET_PREFIX)
        .into_iter()
        .filter(|o| o.id != id && !o.voided && import_key(o.fields.get("import")) == Some(k))
        .map(|o| o.id)
        .collect();
    (!others.is_empty()).then(|| Witness::with("import", others))
}

/// AS-010 (F-012): only the owner switches `show_in_ha` on. It decides what
/// of the owner's belongings is sent out of FlynnOS, so an agent or a
/// connector may not, and may not create an asset with it already on.
pub const AS_010: Rule = Rule {
    id: "AS-010",
    rev: 1,
    says: "Only the owner switches show_in_ha on",
    fix: "leave show_in_ha off; the owner decides what is shown in Home Assistant",
    gem: "rules/AS-010",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(&[ASSET], &["show_in_ha"]),
    check: Check::Change(only_owner_shows_in_ha),
};

fn only_owner_shows_in_ha(c: &Change<'_>) -> Option<Witness> {
    (c.role != Role::Owner && c.value.and_then(Value::as_bool) == Some(true))
        .then(|| Witness::at("show_in_ha"))
}

/// AS-011 (FT-958, RL-71): an agent does not vouch for an asset it suggested
/// itself. On an asset the same agent created (a `create` or its own
/// `import_asset`; a connector's import is the connector's), that agent
/// writes no `review` and confirms it only on a review the owner or a person
/// wrote. Another agent, a person or the owner may. Identity is the agent
/// name TRON stamps, or the session it stamps (FT-1023): a second name in
/// the creator's own session is still the creator. A write with no agent name
/// counts as the creator's, never as another agent's.
pub const AS_011: Rule = Rule {
    id: "AS-011",
    rev: 3,
    says: "An agent does not assess or confirm an asset it created itself",
    fix: "leave it in brief.review: Flynn or another agent assesses and confirms it",
    gem: "rules/AS-011",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(&[ASSET], &["confirm", "review", "kind"]),
    check: Check::State(no_self_vouching),
};

fn no_self_vouching(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    if !matches!(l.role(), Role::Agent | Role::FormAgent | Role::AcceptAgent) {
        return None;
    }
    let it = l.item(id)?;
    if it.voided || it.kind != ASSET {
        return None;
    }
    let b = l.before(id);
    let made = b.map_or(&it.created, |b| &b.created);
    // FT-1023: a writer with no agent name cannot show it is not the
    // creator, so it counts as the creator (it is stopped, not waved through);
    // nor can one in the creator's own session under a second name
    let same_session = !l.session().is_empty() && made.session == l.session();
    if !l.agent().is_empty() && made.agent != l.agent() && !same_session {
        return None;
    }
    let review = it.fields.get("review");
    if review.is_some() && b.and_then(|b| b.fields.get("review")) != review {
        return Some(Witness::at("review"));
    }
    let confirms = text(it, "confirm") == Some("confirmed")
        && b.and_then(|b| text(b, "confirm")) != Some("confirmed");
    let by_person = matches!(
        setter_role(l.prev(), id, "review").as_deref(),
        Some("owner" | "human")
    );
    (confirms && !by_person).then(|| Witness::at("confirm"))
}

/// AS-012 (FT-2012): `checked` is the owner's passkey confirm of the asset as
/// it was. Which serial, plate or VIN is unconfirmed is worked out from it, so
/// nobody else writes or clears it.
pub const AS_012: Rule = Rule {
    id: "AS-012",
    rev: 1,
    says: "Only the owner records that an asset was checked",
    fix: "leave checked alone; the owner confirms the asset in the Portal",
    gem: "rules/AS-012",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(&[ASSET], &["checked"]),
    check: Check::Change(only_owner_records_a_check),
};

fn only_owner_records_a_check(c: &Change<'_>) -> Option<Witness> {
    (c.role != Role::Owner).then(|| Witness::at("checked"))
}

/// The pack.
pub fn pack() -> RulePack {
    RulePack {
        plugin: "assets",
        rules: vec![
            AS_001, AS_002, AS_003, AS_004, AS_005, AS_006, AS_007, AS_008, AS_009, AS_010, AS_011,
            AS_012,
        ],
    }
}

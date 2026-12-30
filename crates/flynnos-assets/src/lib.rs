//! FlynnOS assets (WP-5, tickets-spec §5; F-008, F-010, F-012 #4).
//!
//! The plugin registers with TRON like any other ([`plugin`]):
//! - **kinds** ([`kinds`]): `asset` (`AS-n`), `place` (`PL-n`) and the
//!   append-only `reading` (`RD-n`: meter readings and location readings);
//! - **rules** ([`rules`]): CLU rules `AS-n`: handles are unique, only the
//!   owner confirms a low-confidence asset, readings never change, a reading
//!   fits its asset and meter, a correction names the same meter;
//! - **ops** ([`ops`]): `add_asset`, `add_meter`, `record_meter`, `locate`,
//!   `record_location`, `assess`, `confirm`, `ignore`, `import_asset`, each
//!   turned into one core op (`add_asset` into several);
//! - **reads**: computed `meters`, `location`, `log` on an asset and
//!   `corrected_by` on a reading ([`computed`]); registries `@places` and
//!   `@meters`; the brief's `review` section.
//!
//! Tickets link to assets and places with `about`; nesting is the `parent`
//! of the item store (an asset in an asset, a place in a place).
//! The plugin never writes: every change is a plan TRON checks and commits.
#![forbid(unsafe_code)]

pub mod computed;
pub mod gem;
pub mod kinds;
pub mod ops;
pub mod rules;

use computed::{OffsetFn, meter_defs, text};
use flynnos_items::ids::display;
use flynnos_items::model::{ItemState, View};
use flynnos_items::schema::{FieldMap, KindSpec, LinkType, Problem, Schema, Warning};
use kinds::{
    ASSET, ASSET_PREFIX, LOCATION_METER, PLACE, PLACE_PREFIX, POWER_FIELDS, READING, VEHICLE_FIELDS,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

pub use gem::REGISTRIES;

/// The assets model as the item store sees it.
pub struct AssetSchema {
    kinds: Vec<KindSpec>,
    off: OffsetFn,
}

impl Default for AssetSchema {
    fn default() -> Self {
        AssetSchema::new(computed::utc())
    }
}

impl AssetSchema {
    /// The model, with bare dates read in the home zone `off` gives (F-013).
    pub fn new(off: OffsetFn) -> Self {
        AssetSchema {
            kinds: kinds::kind_specs(),
            off,
        }
    }
}

/// The assets plugin, ready for `PluginsBuilder::add`; `off` is the home
/// zone's UTC offset (F-013).
pub fn plugin(off: OffsetFn) -> flynnos_tron::Plugin {
    flynnos_tron::Plugin {
        schema: Arc::new(AssetSchema::new(off)),
        ops: ops::specs(),
        rules: rules::pack(),
    }
}

/// Assets a plain read shows: confirmed ones (`hidden_unless`).
fn shown_assets(view: &View) -> impl Iterator<Item = &ItemState> {
    range(view, ASSET_PREFIX).filter(|a| text(a, "confirm") == Some("confirmed"))
}

fn range<'v>(view: &'v View, prefix: &str) -> impl Iterator<Item = &'v ItemState> {
    let lo = flynnos_items::ids::make_id(prefix, 1).unwrap_or(u64::MAX);
    let hi = flynnos_items::ids::make_id(prefix, flynnos_items::ids::MAX_NUM).unwrap_or(0);
    view.items
        .range(lo..=hi.max(lo))
        .map(|(_, i)| i)
        .filter(|i| !i.voided)
}

fn confidence(it: &ItemState) -> Option<f64> {
    it.fields.get("review")?.get("confidence")?.as_f64()
}

fn bad(path: String, msg: impl Into<String>) -> Problem {
    Problem::new(path, "invalid_argument", msg)
}

impl Schema for AssetSchema {
    fn name(&self) -> &str {
        "assets/1"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.kinds
    }
    /// The link types are the spec's standard table (`about`, `parent`, ...).
    fn link_types(&self) -> &[LinkType] {
        &[]
    }
    fn summary_fields(&self) -> &[&str] {
        &["name", "type", "lifecycle", "confirm"]
    }
    fn summary_fields_of(&self, kind: &str) -> Vec<String> {
        let f: &[&str] = match kind {
            READING => &["asset", "meter", "value", "unit", "at", "place"],
            PLACE => &["name", "type"],
            _ => self.summary_fields(),
        };
        f.iter().map(|s| (*s).to_owned()).collect()
    }
    fn validate(&self, kind: &KindSpec, fields: &FieldMap, path: &str) -> Vec<Problem> {
        let mut out = Vec::new();
        let s = |f: &str| fields.get(f).and_then(Value::as_str);
        match kind.name.as_str() {
            ASSET => {
                if s("name").is_some_and(|n| n.trim().is_empty()) {
                    out.push(bad(format!("{path}/name"), "name must not be blank"));
                }
                // per-type fields, judged when the type is known
                if let Some(t) = s("type") {
                    for (only, ty) in [(VEHICLE_FIELDS, "vehicle"), (POWER_FIELDS, "power")] {
                        for f in only.iter().filter(|f| fields.contains_key(**f)) {
                            if t != ty {
                                out.push(
                                    bad(
                                        format!("{path}/{f}"),
                                        format!("{f} needs type {ty}; this asset is type {t}"),
                                    )
                                    .fix(format!("unset {f}, or set type {ty}")),
                                );
                            }
                        }
                    }
                }
                // meter names are unique on one asset
                let mut seen = Vec::new();
                for (i, d) in fields
                    .get("meter_defs")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let n = d.get("name").and_then(Value::as_str).unwrap_or("");
                    let u = d.get("unit").and_then(Value::as_str).unwrap_or("");
                    let k = d.get("kind").and_then(Value::as_str).unwrap_or("");
                    if seen.contains(&n) {
                        out.push(bad(
                            format!("{path}/meter_defs/{i}/name"),
                            format!("meter {n} is listed twice"),
                        ));
                    }
                    seen.push(n);
                    if (u == "text") != (k == "text") {
                        out.push(bad(
                            format!("{path}/meter_defs/{i}/unit"),
                            "a text meter has unit text, and only a text meter does",
                        ));
                    }
                }
            }
            READING => {
                if let Some(m) = s("meter")
                    && !kinds::valid_meter(m)
                {
                    out.push(bad(
                        format!("{path}/meter"),
                        "meter is a meter name (a slug) or @location",
                    ));
                }
                if let Some(b) = s("blob")
                    && !kinds::valid_blob(b)
                {
                    out.push(bad(
                        format!("{path}/blob"),
                        "blob is blob:sha256: and 64 lower-case hex digits",
                    ));
                }
                let loc = s("meter") == Some(LOCATION_METER);
                if s("meter").is_some() && !loc && !fields.contains_key("value") {
                    out.push(bad(
                        format!("{path}/value"),
                        "a meter reading needs a value",
                    ));
                }
                if fields.contains_key("reset") && loc {
                    out.push(bad(format!("{path}/reset"), "reset is for a counter"));
                }
            }
            _ => {}
        }
        out
    }
    fn text_key(&self, kind: &KindSpec, fields: &FieldMap) -> Option<String> {
        (kind.name != READING)
            .then(|| {
                fields
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .flatten()
    }
    fn view_warnings(
        &self,
        view: &View,
        kind: &KindSpec,
        fields: &FieldMap,
        path: &str,
    ) -> Vec<Warning> {
        if kind.name != READING || fields.get("reset") == Some(&json!(true)) {
            return Vec::new();
        }
        let (Some(a), Some(m), Some(v)) = (
            fields.get("asset").and_then(Value::as_str),
            fields.get("meter").and_then(Value::as_str),
            fields.get("value").and_then(Value::as_f64),
        ) else {
            return Vec::new();
        };
        let Some(asset) = computed::ref_id(a, ASSET_PREFIX).and_then(|id| view.items.get(&id))
        else {
            return Vec::new();
        };
        if meter_defs(asset).get(m).map(|d| d.1.as_str()) != Some("counter") {
            return Vec::new();
        }
        // FT-1588: compare with the latest reading up to this one's time,
        // leaving out the one it corrects
        let at = fields
            .get("at")
            .and_then(Value::as_str)
            .and_then(|s| computed::when_ms_in(s, &self.off))
            .unwrap_or(i64::MAX);
        let skip = fields
            .get("corrects")
            .and_then(Value::as_str)
            .and_then(|c| computed::ref_id(c, kinds::READING_PREFIX));
        let rs = computed::asset_readings(view, asset.id, &self.off);
        let before = rs.list.iter().rev().find(|r| {
            text(r, "meter") == Some(m)
                && !rs.corrected.contains(&r.id)
                && Some(r.id) != skip
                && computed::reading_at(r, &self.off) <= at
        });
        match before.and_then(|r| {
            r.fields
                .get("value")
                .and_then(Value::as_f64)
                .map(|x| (r, x))
        }) {
            Some((r, last)) if v < last => vec![Warning {
                path: format!("{path}/value"),
                code: "meter_went_backwards",
                message: format!(
                    "{a} {m} goes from {last} ({}) down to {v}; if the counter was reset, send reset: true, if {} was wrong, corrects it",
                    display(r.id),
                    display(r.id)
                ),
                score: None,
                rule: None,
                gem: None,
            }],
            _ => Vec::new(),
        }
    }
    fn create_defaults(&self, kind: &KindSpec) -> FieldMap {
        let mut m = FieldMap::new();
        if kind.name == ASSET {
            m.insert("lifecycle".into(), json!(kinds::LIFECYCLES[0]));
            m.insert("confirm".into(), json!(kinds::CONFIRM[0]));
        }
        m
    }
    fn home_zone(&self, _kind: &str) -> Option<OffsetFn> {
        Some(self.off.clone())
    }
    fn computed_fields(&self) -> Vec<String> {
        computed::NAMES.iter().map(|s| (*s).to_owned()).collect()
    }
    fn computes(&self, kind: &str, field: &str) -> bool {
        match kind {
            ASSET => ["meters", "location", "log"].contains(&field),
            READING => field == "corrected_by",
            _ => false,
        }
    }
    fn computed(&self, view: &View, it: &ItemState, _now: i64) -> FieldMap {
        computed::computed(view, it, &self.off)
    }
    /// Places are read through `@places` (or `find` with kinds), readings
    /// through `get` of an asset (or `find` with kinds).
    fn listed(&self, kind: &str) -> bool {
        kind == ASSET
    }
    /// An asset that is not confirmed is left out of reads until the query
    /// filters on `confirm` (§5.3: hidden from default finds).
    fn hidden_unless(&self, it: &ItemState) -> Option<String> {
        (it.kind == ASSET && text(it, "confirm").is_some_and(|c| c != "confirmed"))
            .then(|| "confirm".to_owned())
    }
    fn create_alias(&self, kind: &str, name: &str) -> Option<(&'static str, &'static str)> {
        (kind == ASSET && name == "vin").then_some(("external_ids", "vin"))
    }
    fn append_only(&self, kind: &str) -> bool {
        kind == READING
    }
    fn registries(&self) -> Vec<String> {
        REGISTRIES.iter().map(|(n, _)| (*n).to_string()).collect()
    }
    fn registry(&self, view: &View, _now: i64, name: &str) -> Option<Value> {
        match name {
            "@places" => {
                // where each confirmed asset is now, in one pass over readings
                let by = computed::readings_by_asset(view, &self.off);
                let mut here: BTreeMap<String, usize> = BTreeMap::new();
                for a in shown_assets(view) {
                    let Some(rs) = by.get(&display(a.id)) else {
                        continue;
                    };
                    if let Some(p) = computed::location(rs, &self.off)
                        .as_ref()
                        .and_then(|l| l.get("place"))
                        .and_then(Value::as_str)
                    {
                        *here.entry(p.to_owned()).or_default() += 1;
                    }
                }
                let places: Vec<Value> = range(view, PLACE_PREFIX)
                    .map(|p| {
                        let id = display(p.id);
                        let mut j = json!({"id": id, "name": text(p, "name"), "assets": here.get(&id).copied().unwrap_or(0)});
                        if let Some(t) = text(p, "type") {
                            j["type"] = json!(t);
                        }
                        if let Some(par) = p.parent {
                            j["parent"] = json!(display(par));
                        }
                        j
                    })
                    .collect();
                Some(json!({
                    "count": places.len(),
                    "places": places,
                    "types": kinds::PLACE_TYPES,
                    "add": "{\"op\":\"create\",\"kind\":\"place\",\"fields\":{\"name\":\"Garage\",\"type\":\"building\"}}",
                    "locate": "{\"op\":\"locate\",\"asset\":\"AS-7\",\"place\":\"PL-2\"}"
                }))
            }
            "@meters" => {
                let by = computed::readings_by_asset(view, &self.off);
                let mut meters = Vec::new();
                for a in shown_assets(view) {
                    let rs = by.get(&display(a.id));
                    for (n, (unit, kind)) in meter_defs(a) {
                        let mut j =
                            json!({"asset": display(a.id), "name": n, "unit": unit, "kind": kind});
                        if let Some(r) = rs.and_then(|rs| rs.latest(&n))
                            && let Some(v) = r.fields.get("value")
                        {
                            j["latest"] = v.clone();
                        }
                        meters.push(j);
                    }
                }
                Some(json!({
                    "units": kinds::UNITS,
                    "kinds": kinds::METER_KINDS,
                    "sources": kinds::SOURCES,
                    "location": {
                        "meter": LOCATION_METER,
                        "rule": "a manual reading holds until a newer one names another place with confidence >= 0.8, or three in a row name it within 30 minutes",
                        "min_confidence": computed::LOCATION_MIN_CONFIDENCE,
                        "streak": computed::LOCATION_STREAK,
                        "window_min": computed::LOCATION_WINDOW_MS / 60_000
                    },
                    "auto_confirm_min": rules::AUTO_CONFIRM_MIN,
                    "count": meters.len(),
                    "meters": meters,
                    "record": "apply {\"ops\":[{\"op\":\"record_meter\",\"asset\":\"AS-7\",\"meter\":\"odometer\",\"value\":104230}]}",
                    "shapes": {
                        "note": "every asset op takes asset (id also works); an asset made in the same plan is its $handle",
                        "add_meter": {"asset": "AS-7", "meter": "odometer", "unit": "mi", "kind": "counter"},
                        "assess": {"asset": "AS-7", "confidence": 0.95, "reason": "serial matches the receipt"},
                        "confirm": {"asset": "AS-7"},
                        "ignore": {"asset": "AS-7", "reason": "a phone of a guest, seen once"}
                    }
                }))
            }
            _ => None,
        }
    }
    /// `review`: assets waiting for a decision (unconfirmed), highest
    /// confidence first.
    fn brief(&self, view: &View, _now: i64, limit: usize, _since: Option<u64>) -> FieldMap {
        let mut wait: Vec<&ItemState> = range(view, ASSET_PREFIX)
            .filter(|a| text(a, "confirm").is_none_or(|c| c == "unconfirmed"))
            .collect();
        let mut m = FieldMap::new();
        if wait.is_empty() {
            return m;
        }
        wait.sort_by(|a, b| {
            confidence(b)
                .unwrap_or(-1.0)
                .total_cmp(&confidence(a).unwrap_or(-1.0))
                .then(a.id.cmp(&b.id))
        });
        let top: Vec<Value> = wait
            .iter()
            .take(limit.min(5))
            .map(|a| {
                let mut j = json!({"id": display(a.id), "name": text(a, "name")});
                if let Some(c) = confidence(a) {
                    j["confidence"] = json!(c);
                }
                j
            })
            .collect();
        m.insert(
            "review".into(),
            json!({"count": wait.len(), "top": top,
                "all": "find {\"kinds\":[\"asset\"],\"filter\":{\"confirm\":\"unconfirmed\"}}"}),
        );
        m
    }
    fn describe(&self) -> String {
        format!(
            "Model {}. Assets AS-N: name*, handle, type ({}), lifecycle, make, model, notes, meter_defs; confirm unconfirmed|confirmed|ignored (unconfirmed hidden unless filter confirm). Places PL-N (get @places). Readings RD-N are append-only: apply {{\"ops\":[{{\"op\":\"record_meter\",\"asset\":\"AS-7\",\"meter\":\"odometer\",\"value\":104230}}]}}; locate {{asset, place}}; fix one with corrects. Ops take asset (id also works): add_meter {{asset, meter, unit, kind}}, record_meter, locate, record_location, assess {{asset, confidence, reason}}, confirm {{asset}}, ignore {{asset, reason}}, import_asset; more in get @meters. Computed: meters, location, log. Tickets link with about.",
            self.name(),
            kinds::TYPES.join("|")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_stays_small() {
        let d = AssetSchema::default().describe();
        assert!(d.len() < 900, "describe is {} bytes", d.len());
    }

    #[test]
    fn registries_match_the_gem_list() {
        let s = AssetSchema::default();
        let v = View::default();
        for n in s.registries() {
            assert!(s.registry(&v, 0, &n).is_some(), "{n}");
        }
    }
}

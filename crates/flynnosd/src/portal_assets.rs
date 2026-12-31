//! The asset list for the Portal's Assets screen (FT-2012).
//!
//! [`StoreAssets`] answers `GET /api/v1/assets` from the item store's read
//! model. Read only; it writes nothing.
//!
//! * Every asset that is not voided, the unconfirmed and ignored ones too,
//!   each marked with its state so the page can say so. Over the cap the
//!   newest are sent, and `total` says how many there are. Places over their
//!   cap are left out from the newest end; `places_total` counts them all.
//! * Fields are read through [`plain_str`]: serial, plate, VIN and the ids in
//!   other systems are never read here.
//! * `picture` is the first attached image the item page would show in the
//!   browser. `place` is where the location rule puts it.
//! * `types`, `lifecycles` and `place_types` come from the kind itself, so
//!   the page keeps no list.

use crate::portal_find::{clip, plain_str};
use crate::portal_item::attachments_of;
use flynnos_assets::computed::{OffsetFn, group_readings, location, readings, utc};
use flynnos_assets::kinds::{ASSET, LIFECYCLES, LOCATION_METER, PLACE, PLACE_TYPES, TYPES};
use flynnos_items::ids::display;
use flynnos_items::model::{ItemState, View};
use flynnos_items::schema::Schema;
use flynnos_items::store::ItemReader;
use flynnos_platform::HomeZone;
use flynnos_portal_api::AssetsSource;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The most assets and places sent, and the longest text of each.
const MAX_ASSETS: usize = 2000;
const MAX_PLACES: usize = 500;
const MAX_NAME: usize = 120;

/// The asset list over the store.
pub struct StoreAssets<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
    /// The home zone's offset: it orders a bare date among the readings, as
    /// on the item page.
    off: OffsetFn,
}

impl<S: disc::Store> StoreAssets<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>) -> Self {
        StoreAssets { reader, off: utc() }
    }

    pub fn with_zone(mut self, zone: HomeZone) -> Self {
        self.off = std::sync::Arc::new(move |ms| zone.offset_seconds(ms));
        self
    }
}

impl<S: disc::Store + Send + Sync + 'static> AssetsSource for StoreAssets<S>
where
    S::Error: std::fmt::Debug,
{
    fn view(&self) -> Value {
        let schema = self.reader.schema().clone();
        let (body, moves) = self
            .reader
            .read(|v, _| (build(v, &*schema, MAX_ASSETS, MAX_PLACES), moves(v)));
        with_places(body, &moves, &self.off)
    }
}

/// The first attached file the browser shows as a picture.
fn picture(v: &View, n: u64) -> Option<Value> {
    attachments_of(v, n).into_iter().find_map(|a| {
        let shown = a.get("inline").and_then(Value::as_bool) == Some(true)
            && a.get("mime")
                .and_then(Value::as_str)
                .is_some_and(|m| m.starts_with("image/"));
        shown.then(|| a.get("hash").cloned()).flatten()
    })
}

/// Copies of the location readings: all that is needed after the lock.
fn moves(v: &View) -> Vec<ItemState> {
    readings(v)
        .filter(|r| r.fields.get("meter").and_then(Value::as_str) == Some(LOCATION_METER))
        .cloned()
        .collect()
}

/// Put each asset where its location readings say (sorted here, outside the
/// store's lock). Only a place that is listed or named is given.
fn with_places(
    (mut body, names): (Value, BTreeSet<String>),
    moves: &[ItemState],
    off: &OffsetFn,
) -> Value {
    let by_asset = group_readings(moves.iter(), off);
    for a in body["assets"].as_array_mut().into_iter().flatten() {
        let place = a["id"]
            .as_str()
            .and_then(|id| by_asset.get(id))
            .and_then(|r| location(r, off))
            .and_then(|l| l.get("place").and_then(Value::as_str).map(str::to_owned))
            .filter(|p| names.contains(p));
        a["place"] = json!(place);
    }
    body
}

/// The body without the assets' places, and the places there are.
fn build(
    v: &View,
    schema: &dyn Schema,
    max_assets: usize,
    max_places: usize,
) -> (Value, BTreeSet<String>) {
    let live = |kind: &'static str| {
        v.items
            .values()
            .filter(move |i| i.kind == kind && !i.voided)
    };
    let text = |it: &ItemState, f: &str| {
        schema
            .kind(&it.kind)
            .and_then(|spec| plain_str(spec, it, f))
            .map(|s| clip(s, MAX_NAME))
    };
    let places: Vec<Value> = live(PLACE)
        .take(max_places)
        .map(|p| {
            json!({
                "id": display(p.id),
                "name": text(p, "name"),
                "type": text(p, "type"),
                "parent": p.parent.map(display),
            })
        })
        .collect();
    let names: BTreeSet<String> = live(PLACE).map(|p| display(p.id)).collect();
    let total = live(ASSET).count();
    // over the cap the oldest are left out: ids only grow, so skip from the start
    let assets: Vec<Value> = live(ASSET)
        .skip(total.saturating_sub(max_assets))
        .map(|a| {
            let tags: Vec<&str> = a
                .fields
                .get("tags")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            json!({
                "id": display(a.id),
                "name": text(a, "name"),
                "type": text(a, "type"),
                "lifecycle": text(a, "lifecycle").unwrap_or_else(|| "in_service".to_owned()),
                "confirm": text(a, "confirm").unwrap_or_else(|| "unconfirmed".to_owned()),
                "waiting": flynnos_assets::computed::waits_for_owner(v, a),
                // the names of the values not yet checked, never the values
                "unchecked": flynnos_assets::computed::unchecked(v, a),
                "v": flynnos_items::engine::version_token(a.version),
                "make": text(a, "make"),
                "model": text(a, "model"),
                "tags": tags,
                "picture": picture(v, a.id),
                "updated": a.updated.t,
            })
        })
        .collect();
    let body = json!({
        "total": total,
        "assets": assets,
        "places": places,
        "places_total": live(PLACE).count(),
        "types": TYPES,
        "lifecycles": LIFECYCLES,
        "place_types": PLACE_TYPES,
    });
    (body, names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_tron::{Principal, Tron, TronConfig};
    use std::sync::Arc;

    #[test]
    fn the_list_marks_state_names_the_place_and_never_reads_a_serial() {
        let t = Tron::boot(
            MemStore::new(),
            flynnos_mcp::default_plugins(&flynnos_platform::HomeZone::default()).unwrap(),
            TronConfig::default(),
            Arc::new(ManualClock::new(10_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        let agent = Principal::mcp("desk-a", "desk-a-s1");
        let ops = json!([
            {"op": "create", "kind": "place", "as": "$p", "fields": {"name": "Synthetic shed"}},
            {"op": "create", "kind": "asset", "as": "$a",
             "fields": {"name": "Synthetic pump", "type": "tool", "serial": "SYNTH-SERIAL-1"}},
            {"op": "create", "kind": "asset", "fields": {"name": "Synthetic lamp"}},
            {"op": "locate", "asset": "$a", "place": "$p"}
        ]);
        let plan = t
            .plan(&agent, &ops, None)
            .unwrap_or_else(|r| panic!("{r:?}"));
        t.apply(&agent, plan.n, "key-assets-0001")
            .unwrap_or_else(|e| panic!("{e:?}"));
        let out = StoreAssets::new(t.reader()).view();
        assert_eq!(out["total"], 2, "{out}");
        assert_eq!(out["assets"][0]["name"], "Synthetic pump");
        assert_eq!(out["assets"][0]["place"], "PL-1");
        assert_eq!(out["assets"][0]["confirm"], "unconfirmed");
        assert_eq!(out["assets"][1]["place"], Value::Null);
        assert_eq!(out["places"][0]["name"], "Synthetic shed");
        assert!(out["types"].as_array().unwrap().contains(&json!("tool")));
        assert!(!out.to_string().contains("SYNTH-SERIAL-1"), "{out}");
    }

    #[test]
    fn a_plate_and_a_vin_are_never_sent_and_over_the_cap_the_newest_are() {
        let t = Tron::boot(
            MemStore::new(),
            flynnos_mcp::default_plugins(&flynnos_platform::HomeZone::default()).unwrap(),
            TronConfig::default(),
            Arc::new(ManualClock::new(10_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        let agent = Principal::mcp("desk-a", "desk-a-s1");
        let ops = json!([
            {"op": "create", "kind": "asset",
             "fields": {"name": "Synthetic truck", "type": "vehicle", "plate": "SYNTH-PLATE-1",
                        "external_ids": {"vin": "SYNTH-VIN-1"}}},
            {"op": "create", "kind": "asset", "fields": {"name": "Synthetic van"}},
            {"op": "create", "kind": "asset", "fields": {"name": "Synthetic cart"}}
        ]);
        let plan = t
            .plan(&agent, &ops, None)
            .unwrap_or_else(|r| panic!("{r:?}"));
        t.apply(&agent, plan.n, "key-assets-0002")
            .unwrap_or_else(|e| panic!("{e:?}"));
        let all = StoreAssets::new(t.reader()).view().to_string();
        assert!(all.contains("Synthetic truck"), "{all}");
        assert!(
            !all.contains("SYNTH-PLATE-1") && !all.contains("SYNTH-VIN-1"),
            "{all}"
        );
        let schema = t.reader().schema().clone();
        let (body, _) = t.reader().read(|v, _| build(v, &*schema, 2, 500));
        assert_eq!(body["total"], 3);
        let ids: Vec<&Value> = body["assets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| &a["id"])
            .collect();
        assert_eq!(ids, ["AS-2", "AS-3"], "the oldest is the one left out");
    }

    #[test]
    fn places_over_the_cap_are_still_counted() {
        let t = Tron::boot(
            MemStore::new(),
            flynnos_mcp::default_plugins(&flynnos_platform::HomeZone::default()).unwrap(),
            TronConfig::default(),
            Arc::new(ManualClock::new(10_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        let agent = Principal::mcp("desk-a", "desk-a-s1");
        let ops = json!([
            {"op": "create", "kind": "place", "fields": {"name": "Synthetic shed"}},
            {"op": "create", "kind": "place", "fields": {"name": "Synthetic loft"}}
        ]);
        let plan = t
            .plan(&agent, &ops, None)
            .unwrap_or_else(|r| panic!("{r:?}"));
        t.apply(&agent, plan.n, "key-assets-0003")
            .unwrap_or_else(|e| panic!("{e:?}"));
        let schema = t.reader().schema().clone();
        let (body, _) = t.reader().read(|v, _| build(v, &*schema, 10, 1));
        assert_eq!(body["places_total"], 2);
        assert_eq!(body["places"].as_array().unwrap().len(), 1);
    }
}

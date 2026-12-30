//! The asset list for the Portal's Assets screen (FT-2012).
//!
//! [`StoreAssets`] answers `GET /api/v1/assets` from the item store's read
//! model. Read only; it writes nothing.
//!
//! * Every asset that is not voided, the unconfirmed and ignored ones too,
//!   each marked with its state so the page can say so.
//! * Fields are read through [`plain_str`]: serial, plate, VIN and the ids in
//!   other systems are never read here.
//! * `picture` is the first attached image the item page would show in the
//!   browser. `place` is where the location rule puts it.
//! * `types`, `lifecycles` and `place_types` come from the kind itself, so
//!   the page keeps no list.

use crate::portal_find::{clip, plain_str};
use crate::portal_item::attachments_of;
use flynnos_assets::computed::{location, readings_by_asset, utc};
use flynnos_assets::kinds::{ASSET, LIFECYCLES, PLACE, PLACE_TYPES, TYPES};
use flynnos_items::ids::display;
use flynnos_items::model::{ItemState, View};
use flynnos_items::schema::Schema;
use flynnos_items::store::ItemReader;
use flynnos_portal_api::AssetsSource;
use serde_json::{Value, json};
use std::collections::BTreeMap;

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
}

impl<S: disc::Store> StoreAssets<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>) -> Self {
        StoreAssets { reader }
    }
}

impl<S: disc::Store + Send + Sync + 'static> AssetsSource for StoreAssets<S>
where
    S::Error: std::fmt::Debug,
{
    fn view(&self) -> Value {
        let schema = self.reader.schema().clone();
        self.reader.read(|v, _| build(v, &*schema))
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

fn build(v: &View, schema: &dyn Schema) -> Value {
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
        .take(MAX_PLACES)
        .map(|p| {
            json!({
                "id": display(p.id),
                "name": text(p, "name"),
                "type": text(p, "type"),
                "parent": p.parent.map(display),
            })
        })
        .collect();
    let names: BTreeMap<String, Option<String>> = live(PLACE)
        .map(|p| (display(p.id), text(p, "name")))
        .collect();
    // one pass over the readings for every asset's place; only the order of
    // a bare date depends on the zone, which this list does not show
    let off = utc();
    let readings = readings_by_asset(v, &off);
    let total = live(ASSET).count();
    let assets: Vec<Value> = live(ASSET)
        .take(MAX_ASSETS)
        .map(|a| {
            let id = display(a.id);
            let place = readings
                .get(&id)
                .and_then(|r| location(r, &off))
                .and_then(|l| l.get("place").and_then(Value::as_str).map(str::to_owned))
                .filter(|p| names.contains_key(p));
            let tags: Vec<&str> = a
                .fields
                .get("tags")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            json!({
                "id": id,
                "name": text(a, "name"),
                "type": text(a, "type"),
                "lifecycle": text(a, "lifecycle"),
                "confirm": text(a, "confirm"),
                "waiting": flynnos_assets::computed::waits_for_owner(v, a),
                // the names of the values not yet checked, never the values
                "unchecked": flynnos_assets::computed::unchecked(v, a),
                "v": flynnos_items::engine::version_token(a.version),
                "make": text(a, "make"),
                "model": text(a, "model"),
                "tags": tags,
                "place": place,
                "picture": picture(v, a.id),
                "updated": a.updated.t,
            })
        })
        .collect();
    json!({
        "total": total,
        "assets": assets,
        "places": places,
        "types": TYPES,
        "lifecycles": LIFECYCLES,
        "place_types": PLACE_TYPES,
    })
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
}

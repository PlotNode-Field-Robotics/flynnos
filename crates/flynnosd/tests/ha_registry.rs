//! The registry sync end to end below the socket: a synthetic registry into a
//! real kernel (tickets and assets plugins, in-memory ledger). Synthetic data
//! only.

use disc_store_file::MemStore;
use flynnos_ha_read::registry::parse;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_platform::HomeZone;
use flynnos_tron::{Principal, Tron, TronConfig};
use flynnosd::ha_registry::{Syncer, device_links};
use serde_json::{Value, json};
use std::sync::Arc;

fn rig() -> (Arc<Tron<MemStore>>, Syncer<MemStore>) {
    let plugins = flynnos_mcp::default_plugins(&HomeZone::default()).unwrap();
    let tron = Arc::new(
        Tron::boot(
            MemStore::new(),
            plugins,
            TronConfig::default(),
            Arc::new(ManualClock::new(1_796_472_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap(),
    );
    (Arc::clone(&tron), Syncer::new(tron, "t1"))
}

fn registry() -> flynnos_ha_read::registry::Registry {
    parse(
        &json!([
            {"id": "d1", "name": "Test Inverter", "manufacturer": "Acme", "model": "X-1",
             "sw_version": "1.2.3", "area_id": "garage", "disabled_by": null},
            {"id": "d2", "name": "Test Plug", "manufacturer": "Acme", "model": "P-2",
             "disabled_by": null},
            {"id": "d3", "name": "Summary", "manufacturer": "FlynnOS", "disabled_by": null}
        ]),
        &json!([
            {"area_id": "garage", "name": "Garage", "floor_id": "ground"},
            {"area_id": "yard", "name": "Yard", "floor_id": null}
        ]),
        &json!([{"floor_id": "ground", "name": "Ground floor", "level": 0}]),
    )
}

fn items(tron: &Tron<MemStore>, kind: &str) -> Vec<(u64, Value)> {
    tron.reader().read(|v, _| {
        v.items
            .values()
            .filter(|i| i.kind == kind && !i.voided)
            .map(|i| {
                let mut f = Value::Object(i.fields.clone());
                f["_parent"] = json!(i.parent);
                (i.id, f)
            })
            .collect()
    })
}

#[test]
fn devices_arrive_as_unconfirmed_suggestions_and_never_twice() {
    let (tron, s) = rig();
    let r = s.sync(&registry(), false).unwrap();
    assert_eq!((r.suggested, r.skipped), (2, 1));
    let assets = items(&tron, "asset");
    assert_eq!(assets.len(), 2);
    let inv = assets
        .iter()
        .find(|(_, f)| f["name"] == "Test Inverter")
        .unwrap();
    assert_eq!(inv.1["confirm"], "unconfirmed");
    assert_eq!(inv.1["make"], "Acme");
    assert_eq!(inv.1["model"], "X-1");
    assert_eq!(inv.1["external_ids"]["ha_device"], "d1");
    assert!(inv.1["notes"].as_str().unwrap().contains("Garage"));
    // firmware is a text reading on the asset
    let readings = items(&tron, "reading");
    assert_eq!(readings.len(), 1);
    assert_eq!(readings[0].1["meter"], "firmware");
    assert_eq!(readings[0].1["value"], "1.2.3");
    // a second read adds nothing, even for one Flynn ignored
    let id = flynnos_items::ids::display(inv.0);
    let v = tron
        .reader()
        .read(|v, _| v.items.get(&inv.0).unwrap().version);
    let flynn = Principal::cli("test", "t");
    let p = tron
        .plan(
            &flynn,
            &json!([{"op":"update","id":id,"expected_version":format!("v:{v}"),"set":{"confirm":"ignored"},"reason":"synthetic test"}]),
            None,
        )
        .unwrap();
    tron.apply(&flynn, p.n, "k-ignore-1").unwrap();
    let r = s.sync(&registry(), false).unwrap();
    assert_eq!((r.suggested, r.skipped), (0, 3));
    assert_eq!(items(&tron, "asset").len(), 2);
}

#[test]
fn only_confirmed_assets_are_links_with_a_device_page() {
    let (tron, s) = rig();
    s.sync(&registry(), false).unwrap();
    assert!(device_links(&tron, "192.0.2.7", 80).is_empty());
    let flynn = Principal::cli("test", "t");
    let (id, v) = tron.reader().read(|v, _| {
        let i = v
            .items
            .values()
            .find(|i| i.fields.get("name") == Some(&json!("Test Inverter")))
            .unwrap();
        (flynnos_items::ids::display(i.id), i.version)
    });
    let p = tron
        .plan(
            &flynn,
            &json!([{"op":"assess","id":id,"expected_version":format!("v:{v}"),"confidence":0.95,"reason":"synthetic test"}]),
            None,
        )
        .unwrap();
    tron.apply(&flynn, p.n, "k-assess-1").unwrap();
    let v = tron.reader().read(|s, _| {
        s.items
            .values()
            .find(|i| flynnos_items::ids::display(i.id) == id)
            .unwrap()
            .version
    });
    let p = tron
        .plan(
            &flynn,
            &json!([{"op":"confirm","id":id,"expected_version":format!("v:{v}")}]),
            None,
        )
        .unwrap();
    tron.apply(&flynn, p.n, "k-confirm-1").unwrap();
    let links = device_links(&tron, "192.0.2.7", 80);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["asset"], id);
    assert_eq!(
        links[0]["ha_page"],
        "http://192.0.2.7:80/config/devices/device/d1"
    );
}

#[test]
fn floors_and_areas_become_nested_places_once() {
    let (tron, s) = rig();
    let r = s.sync(&registry(), true).unwrap();
    assert_eq!((r.places_created, r.places_adopted), (3, 0));
    let places = items(&tron, "place");
    let floor = places
        .iter()
        .find(|(_, f)| f["name"] == "Ground floor")
        .unwrap();
    let garage = places.iter().find(|(_, f)| f["name"] == "Garage").unwrap();
    let yard = places.iter().find(|(_, f)| f["name"] == "Yard").unwrap();
    assert_eq!(floor.1["ha_id"], "floor:ground");
    assert_eq!(garage.1["_parent"], json!(floor.0));
    assert_eq!(garage.1["type"], "room");
    assert_eq!(yard.1["_parent"], Value::Null);
    // once: a changed Home Assistant and a second read add nothing
    let mut reg = registry();
    reg.areas.push(flynnos_ha_read::registry::Area {
        id: "attic".into(),
        name: "Attic".into(),
        floor_id: None,
    });
    let r = s.sync(&reg, true).unwrap();
    assert_eq!((r.places_created, r.places_adopted), (0, 0));
    assert_eq!(items(&tron, "place").len(), 3);
}

#[test]
fn a_place_flynn_already_has_is_adopted_not_doubled() {
    let (tron, s) = rig();
    let flynn = Principal::cli("test", "t");
    let p = tron
        .plan(
            &flynn,
            &json!([{"op":"create","kind":"place","fields":{"name":"yard","type":"outdoor"}}]),
            None,
        )
        .unwrap();
    tron.apply(&flynn, p.n, "k-place-1").unwrap();
    let r = s.sync(&registry(), true).unwrap();
    assert_eq!((r.places_created, r.places_adopted), (2, 1));
    let places = items(&tron, "place");
    assert_eq!(places.len(), 3);
    let yard = places.iter().find(|(_, f)| f["name"] == "yard").unwrap();
    assert_eq!(yard.1["ha_id"], "area:yard");
    assert_eq!(yard.1["type"], "outdoor");
}

#[test]
fn a_half_done_places_import_is_finished_by_the_next_run() {
    let (tron, s) = rig();
    let flynn = Principal::cli("test", "t");
    let mut n = 0;
    let mut make = |fields: Value, parent: Option<&str>| {
        n += 1;
        let mut op = json!({"op":"create","kind":"place","fields":fields});
        if let Some(p) = parent {
            op["parent"] = json!(p);
        }
        let p = tron.plan(&flynn, &json!([op]), None).unwrap();
        tron.apply(&flynn, p.n, &format!("k-half-{n}")).unwrap();
    };
    // what a stopped run leaves: the first place made but not yet marked, and
    // the area under it already marked
    make(json!({"name": "Ground floor", "type": "area"}), None);
    let floor_id = items(&tron, "place")[0].0;
    make(
        json!({"name": "Garage", "type": "room", "ha_id": "area:garage"}),
        Some(&flynnos_items::ids::display(floor_id)),
    );
    let r = s.sync(&registry(), true).unwrap();
    // only the yard is new; nothing is doubled
    assert_eq!(r.places_created, 1);
    let places = items(&tron, "place");
    assert_eq!(places.len(), 3);
    let floor = places
        .iter()
        .find(|(_, f)| f["name"] == "Ground floor")
        .unwrap();
    assert_eq!(floor.1["ha_id"], "floor:ground");
    // and now it is finished: a second run adds nothing
    let r = s.sync(&registry(), true).unwrap();
    assert_eq!((r.places_created, r.places_adopted), (0, 0));
}

/// Run one op as Flynn.
fn flynn_does(tron: &Tron<MemStore>, op: Value, key: &str) {
    let flynn = Principal::cli("test", "t");
    let p = tron
        .plan(&flynn, &json!([op]), None)
        .unwrap_or_else(|r| panic!("{:?}", r.problems));
    tron.apply(&flynn, p.n, key).unwrap();
}

fn void_place(tron: &Tron<MemStore>, name: &str, key: &str) {
    let (id, v) = tron.reader().read(|v, _| {
        let i = v
            .items
            .values()
            .find(|i| !i.voided && i.fields.get("name") == Some(&json!(name)))
            .unwrap();
        (flynnos_items::ids::display(i.id), i.version)
    });
    flynn_does(
        tron,
        json!({"op":"void","id":id,"expected_version":format!("v:{v}"),"reason":"synthetic test"}),
        key,
    );
}

/// The registry with a new floor listed before the others.
fn with_a_new_first_floor() -> flynnos_ha_read::registry::Registry {
    let mut reg = registry();
    let mut floor = reg.floors[0].clone();
    floor.id = "upper".into();
    floor.name = "Upper floor".into();
    reg.floors.insert(0, floor);
    reg
}

#[test]
fn a_voided_place_stays_gone_after_the_places_import() {
    let (tron, s) = rig();
    s.sync(&registry(), true).unwrap();
    void_place(&tron, "Garage", "k-void-1");
    void_place(&tron, "Ground floor", "k-void-2");
    let r = s.sync(&registry(), true).unwrap();
    assert_eq!((r.places_created, r.places_adopted), (0, 0));
    assert_eq!(items(&tron, "place").len(), 1);
}

#[test]
fn another_floor_listed_first_does_not_run_the_places_import_again() {
    let (tron, s) = rig();
    s.sync(&registry(), true).unwrap();
    void_place(&tron, "Yard", "k-void-1");
    let r = s.sync(&with_a_new_first_floor(), true).unwrap();
    assert_eq!((r.places_created, r.places_adopted), (0, 0));
    assert_eq!(items(&tron, "place").len(), 2);
}

/// FT-1719: an import from before the finished-write, whose first place Flynn
/// had made himself, runs again when another floor is listed first. It must
/// not make a voided place again.
#[test]
fn an_import_that_runs_again_does_not_recreate_a_voided_place() {
    let (tron, s) = rig();
    // what such an import left: the adopted first place carries its mark
    // without the finished reason, the rest were made with theirs
    let place = |name: &str, kind: &str, mark: &str, key: &str| {
        flynn_does(
            &tron,
            json!({"op":"create","kind":"place",
                "fields":{"name":name,"type":kind,"ha_id":mark}}),
            key,
        );
    };
    place("Ground floor", "area", "floor:ground", "k-old-1");
    place("Garage", "room", "area:garage", "k-old-2");
    place("Yard", "room", "area:yard", "k-old-3");
    void_place(&tron, "Garage", "k-void-1");
    let r = s.sync(&with_a_new_first_floor(), true).unwrap();
    // only the new floor is made
    assert_eq!((r.places_created, r.places_adopted), (1, 0));
    assert!(
        items(&tron, "place")
            .iter()
            .all(|(_, f)| f["name"] != "Garage")
    );
}

#[test]
fn an_import_whose_first_place_was_flynns_own_is_not_run_again() {
    let (tron, s) = rig();
    flynn_does(
        &tron,
        json!({"op":"create","kind":"place","fields":{"name":"Ground floor","type":"area"}}),
        "k-own-1",
    );
    s.sync(&registry(), true).unwrap();
    void_place(&tron, "Yard", "k-void-1");
    let r = s.sync(&with_a_new_first_floor(), true).unwrap();
    assert_eq!((r.places_created, r.places_adopted), (0, 0));
    assert_eq!(items(&tron, "place").len(), 2);
}

//! FT-745: the Devices answer over the real runner, TRON and the `device`
//! tool's own records, with a fake device. Synthetic data only.

use crate::portal_devices::StoreDevices;
use disc_store_file::MemStore;
use flynnos_devices::reach::{Carry, Raw, Reach};
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_portal_api::DeviceSource;
use flynnos_sextant::Door;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

const KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEes/YKi+hfQyEN1HK0vQtAc8a8kroYoi40mxRvsWM1s";
const TOKEN: &str = "Bearer syntheticTokenValue0123456789abcdefABCDEF";

struct Fake;

impl Carry for Fake {
    fn answers(&self, _: &str, _: u16) -> bool {
        true
    }
    fn ssh(&self, _: &[String], _: &[u8], _: Duration) -> Result<Raw, String> {
        Ok(Raw {
            status: 0,
            stdout: b"hydrap0id done 0 3 3 0 0\nok\n".to_vec(),
            stderr: String::new(),
        })
    }
}

// the file is a `#[cfg(test)]` module of portal.rs, but TRON's one-writer
// scan reads each file alone, so the kernel boot is marked here too
#[cfg(test)]
fn rig(tag: &str) -> (Arc<Core<MemStore>>, Arc<Tron<MemStore>>, Arc<Reach>) {
    let zone = HomeZone::default();
    let tron = Arc::new(
        Tron::boot(
            MemStore::new(),
            flynnos_mcp::default_plugins(&zone).unwrap(),
            TronConfig::default(),
            Arc::new(ManualClock::new(1_796_472_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap(),
    );
    // the runner keeps each device's identity in a file here
    let dir = std::env::temp_dir().join(format!("fddevices-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("known")).unwrap();
    let reach = Arc::new(Reach::with_carry(&dir, Arc::new(Fake)));
    let core = Core::new(
        Arc::clone(&tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_reach(Some(Arc::clone(&reach)));
    (Arc::new(core), tron, reach)
}

fn who() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "desk-a".into(),
            session: "desk-a-conn".into(),
        }),
        door: Door::Local,
        scopes: None,
    }
}

fn call(core: &Core<MemStore>, name: &str, args: Value) -> Value {
    let r = core.call(name, args.as_object().cloned(), &who());
    assert_ne!(r.is_error, Some(true), "{name}: {r:?}");
    r.structured_content.unwrap_or(Value::Null)
}

fn write(core: &Core<MemStore>, op: Value, key: &str) {
    let p = call(core, "plan", json!({"ops": [op]}));
    call(
        core,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": key}),
    );
}

/// DV-1 says yes (Flynn's word in a real chat; here the test is that chat).
/// Written as the device tool's accept writes it (RC-042: no agent plan
/// makes a device ready); straight to TRON, so a record the accept would
/// not show in full can still be tested.
fn ready(core: &Core<MemStore>, key: &str) {
    let who = flynnos_tron::principal::Principal::mcp_accept("desk-a", "desk-a-conn");
    let ops = json!([{"op": "update", "id": "DV-1", "expected_version": "v:1", "set": {"state": "ready"}}]);
    let p = core.tron.plan(&who, &ops, None).expect("the accept's plan");
    core.tron.apply(&who, p.n, key).expect("the accept");
}

#[test]
fn up_off_waiting_and_the_last_commands_without_a_secret() {
    let (core, tron, reach) = rig("up");
    write(
        &core,
        json!({"op": "create", "kind": "device", "fields": {"name": "bench",
            "job": "test bench", "system": "Synthetic Linux",
            "addresses": ["192.0.2.10"], "host_keys": [KEY], "notes": "On the shelf."}}),
        "k-dev-bench-1",
    );
    ready(&core, "k-dev-bench-ready");
    write(
        &core,
        json!({"op": "create", "kind": "device", "fields": {"name": "newbie",
            "addresses": ["192.0.2.30"], "host_keys": [KEY], "login": "newlogin",
            "port": 2222, "tags": ["rig"], "notes": "hello"}}),
        "k-dev-newbie-1",
    );
    let src = StoreDevices::new(Arc::clone(&tron), Some(Arc::clone(&reach)));

    // not looked at yet: unknown, never a made-up up or off
    let v = src.view();
    assert_eq!(v["reach"], true);
    assert_eq!(v["devices"][0]["up"], Value::Null);

    // a command, then a look
    call(
        &core,
        "device",
        json!({"do": "run", "device": "bench", "command": format!("curl -H 'Authorization: {TOKEN}' x"),
            "why": "synthetic check"}),
    );
    reach.look(
        &[flynnos_devices::reach::Machine {
            id: "DV-1".into(),
            name: "bench".into(),
            addresses: vec!["192.0.2.10".into()],
            port: 22,
            login: "claude".into(),
            host_keys: vec![],
        }],
        1_796_472_000_000,
    );
    let v = src.view();
    let [bench, newbie] = &v["devices"].as_array().unwrap()[..] else {
        panic!("{v}")
    };
    assert_eq!(
        (bench["id"].as_str(), bench["up"].as_bool()),
        (Some("DV-1"), Some(true))
    );
    assert_eq!(bench["jobs"][0]["why"], "synthetic check");
    assert_eq!(bench["jobs"][0]["ok"], true);
    assert!(bench["last_used_ms"].is_i64());
    // a device that is waiting says things about itself; none of it is trusted
    // and none of it sits outside says_about_itself
    let mut keys: Vec<&String> = newbie.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["asked_ms", "id", "says_about_itself", "state", "v"]);
    assert_eq!(newbie["state"], "waiting");
    assert_eq!(newbie["says_about_itself"]["name"], "newbie");
    assert_eq!(newbie["says_about_itself"]["login"], "newlogin");
    assert!(
        newbie["says_about_itself"]["host_key_fingerprints"][0]
            .as_str()
            .unwrap()
            .starts_with("SHA256:")
    );
    assert_eq!(newbie["v"], "v:1");
    assert_eq!(bench["v"], "v:2");
    assert_eq!(newbie["says_about_itself"]["port"], 2222);
    assert_eq!(newbie["says_about_itself"]["tags"], json!(["rig"]));
    let outside = json!({"id": newbie["id"], "state": newbie["state"]}).to_string();
    for w in ["192.0.2.30", "newbie", "newlogin", "2222", "rig"] {
        assert!(!outside.contains(w), "{w}");
    }
    // no host key, no token, anywhere in the answer
    let all = v.to_string();
    assert!(!all.contains("AAAAC3NzaC1lZDI1NTE5"), "{all}");
    assert!(!all.contains("syntheticTokenValue"), "{all}");
    assert!(!all.contains("host_keys"), "{all}");
}

#[test]
fn without_a_way_to_reach_devices_up_stays_unknown() {
    let (core, tron, _) = rig("no-reach");
    write(
        &core,
        json!({"op": "create", "kind": "device", "fields": {"name": "bench"}}),
        "k-dev-bench-2",
    );
    ready(&core, "k-dev-bench-ready");
    let v = StoreDevices::new(tron, None).view();
    assert_eq!(v["reach"], false);
    assert_eq!(v["devices"][0]["up"], Value::Null);
}

#[test]
fn a_look_older_than_three_rounds_is_unknown_but_keeps_its_time() {
    let (core, tron, reach) = rig("old-look");
    write(
        &core,
        json!({"op": "create", "kind": "device", "fields": {"name": "bench",
            "addresses": ["192.0.2.10"]}}),
        "k-dev-bench-3",
    );
    ready(&core, "k-dev-bench-ready");
    // looked at long before the ledger's clock now
    let long_ago = 1_796_472_000_000 - 1000 * (3 * crate::devices::LOOK_EVERY_S as i64 + 1);
    reach.look(
        &[flynnos_devices::reach::Machine {
            id: "DV-1".into(),
            name: "bench".into(),
            addresses: vec!["192.0.2.10".into()],
            port: 22,
            login: "claude".into(),
            host_keys: vec![],
        }],
        long_ago,
    );
    let v = StoreDevices::new(tron, Some(reach)).view();
    assert_eq!(v["devices"][0]["up"], Value::Null);
    assert_eq!(v["devices"][0]["checked_ms"], long_ago);
}

#[test]
fn the_copied_set_is_exactly_what_was_shown() {
    let (core, tron, reach) = rig("copied");
    write(
        &core,
        json!({"op": "create", "kind": "device", "fields": {"name": "bench",
            "addresses": ["192.0.2.10"], "host_keys": [KEY]}}),
        "k-dev-copied-1",
    );
    ready(&core, "k-dev-copied-ready");
    write(
        &core,
        json!({"op": "create", "kind": "device", "fields": {"name": "Bench ",
            "job": "test bench", "system": "Synthetic Linux", "login": "newlogin", "port": 2222,
            "addresses": ["192.0.2.30", "192.0.2.31"], "host_keys": [KEY]}}),
        "k-dev-copied-2",
    );
    let v = StoreDevices::new(Arc::clone(&tron), Some(reach)).view();
    let shown = &v["devices"][1]["says_about_itself"];
    let (_, ops) = tron
        .reader()
        .read(|v, _| flynnos_tron::device_accept::accept_ops(v, "DV-2", Some("DV-1")))
        .unwrap();
    let set = &ops[0]["set"];
    for k in ["addresses", "job", "system", "login", "port"] {
        assert_eq!(set[k], shown[k], "{k}");
    }
    let prints: Vec<_> = set["host_keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| flynnos_devices::fingerprint::of(k.as_str().unwrap()).unwrap())
        .collect();
    assert_eq!(json!(prints), shown["host_key_fingerprints"]);
    assert_eq!(
        set.as_object().unwrap().len(),
        7,
        "the state and the six copied fields, nothing else: {set}"
    );
}

#[test]
fn a_ready_devices_own_words_are_cleaned_like_a_waiting_ones() {
    let (core, tron, _) = rig("clean");
    write(
        &core,
        json!({"op": "create", "kind": "device", "fields": {"name": "ben\u{202E}ch",
            "notes": "a\u{7}b"}}),
        "k-dev-clean-1",
    );
    ready(&core, "k-dev-clean-ready");
    let v = StoreDevices::new(tron, None).view();
    assert_eq!(v["devices"][0]["name"], "bench");
    assert_eq!(v["devices"][0]["notes"], "ab");
}

#[test]
fn a_ready_device_names_its_linked_codex_articles_either_way_round() {
    let (core, tron, _) = rig("codex");
    write(
        &core,
        json!({"op": "create", "kind": "device", "fields": {"name": "bench"}}),
        "k-dev-codex-1",
    );
    ready(&core, "k-dev-codex-ready");
    // CDX-1 points at the device, the device points at CDX-2; CDX-3 is not linked;
    // FT-1 is linked too, but it is a ticket, not an article
    for (n, title) in [
        (1, "Bench: device page"),
        (2, "Bench fixes"),
        (3, "Unrelated"),
    ] {
        write(
            &core,
            json!({"op": "create", "kind": "article", "fields": {"title": title}}),
            &format!("k-dev-codex-a{n}"),
        );
    }
    write(
        &core,
        json!({"op": "link", "from": "CDX-1", "type": "relates", "to": "DV-1"}),
        "k-dev-codex-l1",
    );
    write(
        &core,
        json!({"op": "link", "from": "DV-1", "type": "references", "to": "CDX-2"}),
        "k-dev-codex-l2",
    );
    write(
        &core,
        json!({"op": "create", "kind": "task", "fields": {"subject": "Fix the bench"}}),
        "k-dev-codex-t1",
    );
    write(
        &core,
        json!({"op": "link", "from": "FT-1", "type": "relates", "to": "DV-1"}),
        "k-dev-codex-l4",
    );
    let v = StoreDevices::new(tron, None).view();
    assert_eq!(
        v["devices"][0]["codex"],
        json!([{"id": "CDX-1", "title": "Bench: device page"},
               {"id": "CDX-2", "title": "Bench fixes"}])
    );
}

#[test]
fn a_device_with_no_linked_article_has_an_empty_codex_list() {
    let (core, tron, _) = rig("no-codex");
    write(
        &core,
        json!({"op": "create", "kind": "device", "fields": {"name": "bench"}}),
        "k-dev-nocodex-1",
    );
    ready(&core, "k-dev-nocodex-ready");
    let v = StoreDevices::new(tron, None).view();
    assert_eq!(v["devices"][0]["codex"], json!([]));
}

struct Silent;

impl Carry for Silent {
    fn answers(&self, _: &str, _: u16) -> bool {
        false
    }
    fn ssh(&self, _: &[String], _: &[u8], _: Duration) -> Result<Raw, String> {
        Err("silent".into())
    }
}

/// FT-1798: only a device marked always on is down, and only once it has been
/// silent for a while; a record from before the mark reads as not marked.
#[test]
fn only_a_marked_and_silent_device_is_down() {
    let (core, tron, _) = rig("down");
    write(
        &core,
        json!({"op": "create", "kind": "device", "fields": {"name": "bench",
            "addresses": ["192.0.2.10"]}}),
        "k-dev-bench-4",
    );
    ready(&core, "k-dev-bench-ready");
    let dir = std::env::temp_dir().join(format!("fddevices-silent-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("known")).unwrap();
    let reach = Arc::new(Reach::with_carry(&dir, Arc::new(Silent)));
    let src = StoreDevices::new(Arc::clone(&tron), Some(Arc::clone(&reach)));
    let machine = [flynnos_devices::reach::Machine {
        id: "DV-1".into(),
        name: "bench".into(),
        addresses: vec!["192.0.2.10".into()],
        port: 22,
        login: "claude".into(),
        host_keys: vec![],
    }];
    let now = 1_796_472_000_000;
    for ago in [360_000, 240_000, 120_000, 0] {
        reach.look(&machine, now - ago);
    }

    let bench = src.view()["devices"][0].clone();
    assert_eq!(
        (&bench["up"], &bench["always_on"], &bench["down"]),
        (&json!(false), &json!(false), &json!(false))
    );
    write(
        &core,
        json!({"op": "update", "id": "DV-1", "expected_version": "v:2",
            "set": {"always_on": true}}),
        "k-dev-bench-mark",
    );
    let bench = src.view()["devices"][0].clone();
    assert_eq!(
        (&bench["up"], &bench["always_on"], &bench["down"]),
        (&json!(false), &json!(true), &json!(true))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_ready_device_names_the_asset_it_is() {
    let (core, tron, reach) = rig("asset");
    write(
        &core,
        json!({"op": "create", "kind": "asset", "fields": {"name": "Synthetic bench box"}}),
        "k-dev-asset-1",
    );
    write(
        &core,
        json!({"op": "create", "kind": "device", "fields": {"name": "bench",
            "addresses": ["192.0.2.10"], "host_keys": [KEY], "asset": "AS-1"}}),
        "k-dev-asset-2",
    );
    write(
        &core,
        json!({"op": "create", "kind": "device", "fields": {"name": "spare",
            "addresses": ["192.0.2.11"], "host_keys": [KEY]}}),
        "k-dev-asset-3",
    );
    ready(&core, "k-dev-asset-ready");
    let src = StoreDevices::new(Arc::clone(&tron), Some(reach));
    let v = src.view();
    assert_eq!(
        v["devices"][0]["asset"],
        json!({"id": "AS-1", "title": "Synthetic bench box", "closed": false})
    );

    // a closed asset says so
    write(
        &core,
        json!({"op": "close", "id": "AS-1", "expected_version": "v:1"}),
        "k-dev-asset-4",
    );
    assert_eq!(src.view()["devices"][0]["asset"]["closed"], true);

    // none, one that is not there, and a voided one are all null
    let reader = tron.reader();
    let (mut device, spare) = reader.read(|v, _| {
        let mut ds = v.items.values().filter(|i| i.kind == "device");
        (ds.next().unwrap().clone(), ds.next().unwrap().clone())
    });
    reader.read(|v, _| {
        assert_eq!(crate::portal_devices::asset_of(v, &spare), Value::Null);
        device.fields.insert("asset".into(), json!("AS-99"));
        assert_eq!(crate::portal_devices::asset_of(v, &device), Value::Null);
        device.fields.insert("asset".into(), json!("AS-1"));
        let mut gone = v.clone();
        for it in gone.items.values_mut().filter(|i| i.kind == "asset") {
            it.voided = true;
        }
        assert_eq!(crate::portal_devices::asset_of(&gone, &device), Value::Null);
    });
}

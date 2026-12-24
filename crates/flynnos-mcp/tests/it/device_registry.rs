//! `get @health`, `@system`'s `up` and `get @devices` / `@device/<id>` built
//! from the device list (FT-882, FT-884). Synthetic data only.

use crate::common;
use disc_store_file::MemStore;
use flynnos_devices::health::{Board, Monitor, TargetConfig, UpConfig};
use flynnos_devices::reach::{Carry, Raw, Reach};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Devices that answer when their address is in `up`.
#[derive(Default)]
struct Fake {
    up: Mutex<Vec<String>>,
}

impl Carry for Fake {
    fn answers(&self, address: &str, _: u16) -> bool {
        self.up.lock().unwrap().iter().any(|a| a == address)
    }
    fn ssh(&self, _: &[String], _: &[u8], _: Duration) -> Result<Raw, String> {
        Err("no ssh in this test".into())
    }
}

/// The shipped example targets, all switched off (as on a box whose
/// flynnos.toml switches none on).
fn seeds_board() -> Board {
    let t: Vec<TargetConfig> = flynnos_devices::health::seed_targets();
    let m = Monitor::new(UpConfig::default(), t, 0);
    let b = Board::new();
    b.publish(m.status());
    b
}

struct Rig {
    core: Core<MemStore>,
    fake: Arc<Fake>,
}

fn rig(reach: bool) -> Rig {
    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let fake = Arc::new(Fake::default());
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_up(seeds_board());
    let core = if reach {
        core.with_reach(Some(Arc::new(Reach::with_carry(
            std::path::Path::new("/nowhere"),
            fake.clone(),
        ))))
    } else {
        core
    };
    Rig { core, fake }
}

impl Rig {
    fn ok(&self, name: &str, args: Value) -> Value {
        let who = common::agent("desk-a");
        let r = self.core.call(name, args.as_object().cloned(), &who);
        let v = r.structured_content.clone().unwrap_or(Value::Null);
        assert!(!r.is_error.unwrap_or(false), "{name}: {v}");
        v
    }
    fn write(&self, op: Value, key: &str) {
        let p = self.ok("plan", json!({"ops": [op]}));
        self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": key}),
        );
    }
    /// A ready SSH device `name` at `address`, as `DV-n`.
    fn device(&self, n: u32, name: &str, address: &str) {
        self.write(
            json!({"op": "create", "kind": "device", "fields": {"name": name,
                "job": "synthetic", "system": "Synthetic Linux", "addresses": [address]}}),
            &format!("k-create-{name}"),
        );
        // Flynn's yes, as the device tool's accept writes it (RC-042: no
        // plan makes it ready); a rig without reach has no device tool
        let id = format!("DV-{n}");
        let ops = self
            .core
            .tron
            .reader()
            .read(|v, _| flynnos_tron::device_accept::accept_ops(v, &id, None))
            .expect("an accept");
        let me = flynnos_tron::principal::Principal::mcp_accept("desk-a", "s-accept");
        let plan = self
            .core
            .tron
            .plan(&me, &ops.1, None)
            .expect("the accept's plan");
        self.core
            .tron
            .apply(&me, plan.n, &format!("k-accept-{id}"))
            .expect("the accept");
    }
    /// The service's look at the ready devices (the daemon does it now and then).
    fn look(&self) {
        let list = self
            .core
            .tron
            .reader()
            .read(|v, _| flynnos_mcp::reach::ready_machines(v));
        let now = self.core.tron.reader().now_ms();
        self.core.reach.as_ref().unwrap().look(&list, now);
    }
    fn fields(&self, id: &str) -> Value {
        self.ok("get", json!({"ids": [id]}))["items"][0]["fields"].clone()
    }
}

#[test]
fn health_says_what_the_device_list_says_and_no_seed_is_called_off() {
    let r = rig(true);
    r.device(1, "lab-a", "a.example");
    r.device(2, "lab-b", "b.example");
    r.device(3, "lab-c", "c.example");
    *r.fake.up.lock().unwrap() = vec!["a.example".into()];
    r.look();
    // lab-c was added after the look: nobody looked at it yet
    *r.fake.up.lock().unwrap() = vec!["a.example".into(), "c.example".into()];

    let f = r.fields("@health");
    // the shipped examples are switched off: counted, never listed as Off
    assert_eq!(f["targets"], json!([]), "{f}");
    assert_eq!(f["not_watched"], 7, "{f}");
    assert!(f.get("off").is_none(), "{f}");
    let devs = f["devices"].as_array().unwrap();
    let state = |id: &str| {
        devs.iter()
            .find(|d| d["id"] == id)
            .map(|d| d["state"].as_str().unwrap().to_owned())
    };
    assert_eq!(state("DV-1").as_deref(), Some("up"), "{f}");
    assert_eq!(state("DV-2").as_deref(), Some("off"), "{f}");
    assert_eq!(devs.len(), 2 + 1, "{f}");
    assert_eq!(devs[0]["checked_s_ago"], 0, "{f}");

    // one device by its id or name
    let one = r.fields("@health/dv-1");
    assert_eq!(
        (&one["name"], &one["state"]),
        (&json!("lab-a"), &json!("up"))
    );
    assert_eq!(r.fields("@health/LAB-B")["word"], "Off");

    // @system's up is the same block
    let s = r.fields("@system");
    assert_eq!(s["up"]["devices"], f["devices"], "{s}");
    assert_eq!(s["devices"]["listed"], 3, "{s}");
}

#[test]
fn a_device_nobody_looked_at_is_not_checked_yet() {
    let r = rig(true);
    r.device(1, "lab-a", "a.example");
    let f = r.fields("@health");
    assert_eq!(f["devices"][0]["state"], "unknown", "{f}");
    assert_eq!(f["devices"][0]["word"], "Not checked yet", "{f}");
    assert!(f["devices"][0].get("checked_s_ago").is_none(), "{f}");
}

#[test]
fn devices_lists_the_device_records_and_one_resolves_by_id_or_name() {
    let r = rig(true);
    r.device(1, "lab-a", "a.example");
    r.device(2, "lab-b", "b.example");
    *r.fake.up.lock().unwrap() = vec!["b.example".into()];
    r.look();

    let f = r.fields("@devices");
    assert_eq!(f["count"], 2, "{f}");
    assert_eq!(f["devices"][0]["id"], "DV-1", "{f}");
    assert_eq!(f["devices"][0]["now"], "off", "{f}");
    assert_eq!(f["devices"][1]["now"], "up", "{f}");
    assert_eq!(f["devices"][1]["reach"], "ssh", "{f}");
    // compact: no addresses or notes in the list
    assert!(f["devices"][0].get("addresses").is_none(), "{f}");

    for id in ["@device/DV-2", "@device/dv-2", "@device/LAB-B"] {
        let one = r.fields(id);
        assert_eq!(one["id"], "DV-2", "{id}: {one}");
        assert_eq!(one["addresses"], json!(["b.example"]), "{id}: {one}");
        assert!(one["next"].as_str().unwrap().contains("device"), "{one}");
    }
    let miss = r
        .core
        .call(
            "get",
            json!({"ids": ["@device/DV-9"]}).as_object().cloned(),
            &common::agent("desk-a"),
        )
        .structured_content
        .unwrap();
    assert_eq!(miss["error"]["not_found"][0], "@device/DV-9", "{miss}");
}

#[test]
fn without_reach_the_records_still_list_and_health_has_no_device_block() {
    let r = rig(false);
    r.device(1, "lab-a", "a.example");
    let f = r.fields("@devices");
    assert_eq!(f["count"], 1, "{f}");
    assert_eq!(f["devices"][0]["now"], "unknown", "{f}");
    // FT-1052: listed devices never come with "not configured"
    assert!(f.get("configured").is_none(), "{f}");
    assert!(f.get("why").is_none(), "{f}");
    assert!(f["source"].as_str().unwrap().contains("device list"), "{f}");
    let h = r.fields("@health");
    assert!(h.get("devices").is_none(), "{h}");
}

/// FT-993: a device record read with get or find says whether the machine
/// answered at the last look, next to its join state.
#[test]
fn get_and_find_say_whether_a_ready_device_answers_now() {
    let r = rig(true);
    r.device(1, "lab-a", "a.example");
    r.device(2, "lab-b", "b.example");
    r.device(3, "lab-c", "c.example");
    *r.fake.up.lock().unwrap() = vec!["a.example".into()];
    r.look();
    let g = r.ok("get", json!({"ids": ["DV-1", "DV-2"]}));
    let items = g["items"].as_array().unwrap();
    assert_eq!(items[0]["now"], "up", "{g}");
    assert_eq!(items[1]["now"], "off", "{g}");
    // the full view keeps the join state beside it
    let full = r.ok("get", json!({"ids": ["DV-2"], "view": "full"}));
    assert_eq!(full["items"][0]["fields"]["state"], "ready", "{full}");
    assert_eq!(full["items"][0]["now"], "off", "{full}");
    assert!(g["device_now_note"].is_string(), "{g}");

    let f = r.ok("find", json!({"queries": [{"kinds": ["device"]}]}));
    let rows = f["results"][0]["rows"].as_array().unwrap();
    let now = |id: &str| {
        rows.iter()
            .find(|x| x["id"] == id)
            .map(|x| x["now"].clone())
    };
    assert_eq!(now("DV-1"), Some(json!("up")), "{f}");
    assert_eq!(now("DV-2"), Some(json!("off")), "{f}");
    assert_eq!(now("DV-3"), Some(json!("off")), "{f}");
    // FT-992: a device row says its job and system as well as up or off
    assert_eq!(rows[0]["job"], "synthetic", "{f}");
    assert_eq!(rows[0]["system"], "Synthetic Linux", "{f}");
}

#[test]
fn a_box_without_reach_adds_nothing_to_device_records() {
    let r = rig(false);
    r.device(1, "lab-a", "a.example");
    let g = r.ok("get", json!({"ids": ["DV-1"]}));
    assert!(g["items"][0].get("now").is_none(), "{g}");
    assert!(g.get("device_now_note").is_none(), "{g}");
}

/// FT-1798: `@health` says Down only for a silent always-on device, and
/// unknown once the last look is old.
#[test]
fn health_says_down_for_a_marked_silent_device_only() {
    let r = rig(true);
    r.device(1, "lab-a", "a.example");
    r.device(2, "lab-b", "b.example");
    let p = r.ok(
        "plan",
        json!({"ops": [{"op": "update", "id": "DV-1", "expected_version": "v:2",
            "set": {"always_on": true}}]}),
    );
    r.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-mark-lab-a"}),
    );
    let list = r
        .core
        .tron
        .reader()
        .read(|v, _| flynnos_mcp::reach::ready_machines(v));
    let now = r.core.tron.reader().now_ms();
    let reach = r.core.reach.as_ref().unwrap();
    for ago in [360_000, 240_000, 120_000, 0] {
        reach.look(&list, now - ago);
    }
    let f = r.fields("@health");
    let row = |f: &Value, n: usize| {
        let d = &f["devices"][n];
        (d["state"].clone(), d["word"].clone())
    };
    assert_eq!(row(&f, 0), (json!("down"), json!("Down")), "{f}");
    assert_eq!(row(&f, 1), (json!("off"), json!("Off")), "{f}");
    assert_eq!(f["worst"], "down", "{f}");

    reach.look(&list, now - 3_600_000);
    let f = r.fields("@health");
    assert_eq!(row(&f, 0), (json!("unknown"), json!("Unknown")), "{f}");
    assert_ne!(f["worst"], "down", "{f}");
}

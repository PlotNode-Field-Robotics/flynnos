use flynnos_devices::fake::FakeDevice;
use flynnos_devices::hub::Call;
use flynnos_devices::{Credentials, Grant, Hub, HubError, NoCredentials, Secret, parse_devices};
use serde_json::{Value, json};
use std::sync::Arc;

const CFG: &str = r#"
[[device]]
id = "lab"
plugin = "fake"
[device.native]
url = "http://lab.example:8080"
credential = "fake.token"
[device.ssh]
host = "lab.example"

[[device]]
id = "bare"
plugin = "fake"
[device.native]
"#;

fn hub_with(fake: Arc<FakeDevice>, cfg: &str) -> Hub {
    Hub::new(
        vec![fake],
        parse_devices(cfg).unwrap(),
        Arc::new(NoCredentials),
    )
    .unwrap()
}

fn setup() -> (Arc<FakeDevice>, Hub) {
    let fake = Arc::new(FakeDevice::new());
    let hub = hub_with(fake.clone(), CFG);
    (fake, hub)
}

fn call<'a>(device: &'a str, action: &'a str, args: &'a Value) -> Call<'a> {
    Call {
        device,
        action,
        args,
    }
}

#[test]
fn devices_list_and_summary_read() {
    let (_, hub) = setup();
    let l = hub.read("@devices").unwrap();
    assert_eq!(l["count"], 2);
    assert_eq!(l["devices"][0]["id"], "bare");
    assert_eq!(l["devices"][0]["doors"], json!(["native"]));
    assert_eq!(l["devices"][1]["doors"], json!(["native", "ssh"]));
    let s = hub.read("@device/lab").unwrap();
    assert_eq!(s["plugin"], "fake");
    assert_eq!(s["credentials"][0]["name"], "fake.token");
    assert!(
        s["groups"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["group"] == "fake.config")
    );
    // never a credential value: only the name
    assert!(!s.to_string().contains("secret"));
    assert!(hub.read("@device/nope").is_none());
    assert!(hub.read("@device/lab/zzz").is_none());
    assert!(hub.read("@thing").is_none());
}

#[test]
fn ops_catalogue_and_one_op_in_full() {
    let (_, hub) = setup();
    let ops = hub.read("@device/lab/ops").unwrap();
    assert!(ops["count"].as_u64().unwrap() >= 9);
    let set = hub.read("@device/lab/ops/fake.config.set").unwrap();
    assert_eq!(set["risk"], "R1");
    assert_eq!(set["scope"], "devices:write");
    assert_eq!(set["undoable"], true);
    assert_eq!(set["args"]["required"], json!(["key", "value"]));
    assert_eq!(
        hub.read("@device/lab/ops/fake.preview.flow").unwrap()["scope"],
        "devices:write"
    );
    assert!(hub.read("@device/lab/ops/nope").is_none());
}

#[test]
fn scope_is_checked_per_op_type_before_any_preview() {
    let (fake, hub) = setup();
    let read = Grant {
        read: true,
        ..Grant::none()
    };
    let args = json!({"key": "a", "value": "b"});
    // a read-only grant can read but not write, and a writing preview needs write
    assert!(
        hub.check(&read, &call("lab", "fake.status.get", &json!({})), 0)
            .is_ok()
    );
    let e = hub
        .check(&read, &call("lab", "fake.config.set", &args), 0)
        .unwrap_err();
    assert_eq!(e.code, "not_permitted");
    assert!(e.message.contains("devices:write"));
    assert_eq!(
        hub.check(&read, &call("lab", "fake.preview.flow", &json!({})), 0)
            .unwrap_err()
            .code,
        "not_permitted"
    );
    // no grant: even a read is refused
    assert_eq!(
        hub.check(
            &Grant::none(),
            &call("lab", "fake.status.get", &json!({})),
            0
        )
        .unwrap_err()
        .code,
        "not_permitted"
    );
    // run checks the scope again
    assert_eq!(
        hub.run(&read, &call("lab", "fake.config.set", &args), 0)
            .unwrap_err()
            .code,
        "not_permitted"
    );
    assert!(fake.ran().is_empty());
}

#[test]
fn arguments_door_and_unknown_names_are_refused() {
    let (_, hub) = setup();
    let g = Grant::all();
    let e = hub
        .check(&g, &call("lab", "fake.config.set", &json!({"key": "a"})), 0)
        .unwrap_err();
    assert_eq!(e.code, "invalid_argument");
    assert!(e.message.contains("/value is required"));
    let e = hub
        .check(
            &g,
            &call("lab", "fake.config.get", &json!({"key": "a", "x": 1})),
            0,
        )
        .unwrap_err();
    assert!(e.message.contains("/x"));
    // `bare` has no ssh door
    let e = hub
        .check(&g, &call("bare", "fake.os.update", &json!({})), 0)
        .unwrap_err();
    assert_eq!(e.code, "not_supported");
    assert_eq!(
        hub.check(&g, &call("zzz", "fake.status.get", &json!({})), 0)
            .unwrap_err()
            .code,
        "not_found"
    );
    assert_eq!(
        hub.check(&g, &call("lab", "fake.zzz", &json!({})), 0)
            .unwrap_err()
            .code,
        "not_found"
    );
}

#[test]
fn shell_and_eg4_classes_stay_closed_until_their_steps() {
    let (fake, hub) = setup();
    let g = Grant::all();
    for op in ["fake.shell.run", "fake.eg4.set"] {
        let e = hub.check(&g, &call("lab", op, &json!({})), 0).unwrap_err();
        assert_eq!(e.code, "not_supported", "{op}");
        let e = hub.run(&g, &call("lab", op, &json!({})), 0).unwrap_err();
        assert_eq!(e.code, "not_supported", "{op}");
    }
    assert!(fake.ran().is_empty());
}

#[test]
fn a_write_saves_a_snapshot_and_undo_compares_before_restoring() {
    let (fake, hub) = setup();
    let g = Grant::all();
    let a1 = json!({"key": "mode", "value": "eco"});
    let c = hub
        .check(&g, &call("lab", "fake.config.set", &a1), 0)
        .unwrap();
    assert_eq!(c.preview.details["to"], "eco");
    let out = hub
        .run(&g, &call("lab", "fake.config.set", &a1), 0)
        .unwrap();
    assert_eq!(fake.value("lab", "mode").as_deref(), Some("eco"));
    let snap1 = out.snapshot.unwrap();
    assert_eq!(snap1["old"], Value::Null);
    let a2 = json!({"key": "mode", "value": "fast"});
    let out2 = hub
        .run(&g, &call("lab", "fake.config.set", &a2), 0)
        .unwrap();
    let snap2 = out2.snapshot.unwrap();
    assert_eq!(snap2["old"], "eco");
    // the first change can't be undone over the second: a conflict
    let e = hub
        .undo(&g, &call("lab", "fake.config.set", &a1), &snap1, 0)
        .unwrap_err();
    assert_eq!(e.code, "conflict");
    assert_eq!(fake.value("lab", "mode").as_deref(), Some("fast"));
    // the latest one can
    hub.undo(&g, &call("lab", "fake.config.set", &a2), &snap2, 0)
        .unwrap();
    assert_eq!(fake.value("lab", "mode").as_deref(), Some("eco"));
    // an op that is not undoable says so
    let e = hub
        .undo(
            &g,
            &call("lab", "fake.service.restart", &json!({})),
            &json!({}),
            0,
        )
        .unwrap_err();
    assert_eq!(e.code, "not_supported");
}

#[test]
fn an_r2_op_is_rate_limited_per_device() {
    let (fake, hub) = setup();
    let g = Grant::all();
    let none = json!({});
    let c = call("lab", "fake.service.restart", &none);
    hub.run(&g, &c, 1_000).unwrap();
    let e = hub.run(&g, &c, 1_000 + 599_000).unwrap_err();
    assert_eq!(e.code, "too_many");
    assert!(e.fix.unwrap().contains("try again"));
    // another device has its own limit; after the interval it runs again
    hub.run(&g, &call("bare", "fake.service.restart", &json!({})), 2_000)
        .unwrap();
    hub.run(&g, &c, 1_000 + 600_000).unwrap();
    assert_eq!(fake.ran().len(), 3);
}

#[test]
fn a_bad_registry_is_refused_at_start() {
    let fake: Arc<FakeDevice> = Arc::new(FakeDevice::new());
    let cfg = parse_devices("[[device]]\nid=\"a\"\nplugin=\"nope\"").unwrap();
    let e = Hub::new(vec![fake.clone()], cfg, Arc::new(NoCredentials))
        .err()
        .unwrap();
    assert!(matches!(e, HubError::UnknownPlugin { .. }));
    // the plugin's own section check
    let cfg = parse_devices("[[device]]\nid=\"a\"\nplugin=\"fake\"\n[device.zzz]\nx=1").unwrap();
    let e = Hub::new(vec![fake.clone()], cfg, Arc::new(NoCredentials))
        .err()
        .unwrap();
    assert!(matches!(e, HubError::Settings { .. }));
    // a credential the plugin does not use
    let cfg = parse_devices(
        "[[device]]\nid=\"a\"\nplugin=\"fake\"\n[device.native]\ncredential=\"other\"",
    )
    .unwrap();
    assert!(Hub::new(vec![fake.clone()], cfg, Arc::new(NoCredentials)).is_err());
    // two plugins with one name
    let e = Hub::new(vec![fake.clone(), fake], vec![], Arc::new(NoCredentials))
        .err()
        .unwrap();
    assert!(matches!(e, HubError::Plugin { .. }));
}

#[test]
fn a_hundred_op_device_reads_stay_small() {
    let fake = Arc::new(FakeDevice::new().with_bulk_ops(100));
    let hub = hub_with(fake, CFG);
    let list = hub.read("@devices").unwrap().to_string();
    let summary = hub.read("@device/lab").unwrap().to_string();
    let ops = hub.read("@device/lab/ops").unwrap().to_string();
    // the registry stays a few lines; only the ops catalogue grows with ops
    assert!(list.len() < 600, "{}", list.len());
    assert!(summary.len() < 1500, "{}", summary.len());
    assert_eq!(hub.read("@device/lab/ops").unwrap()["count"], 109);
    assert!(ops.len() < 16_000, "{}", ops.len());
}

#[test]
fn rate_limits_survive_a_restart() {
    let dir = std::env::temp_dir().join(format!("flynnos-rates-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("rates.json");
    let g = Grant::all();
    let none = json!({});
    let c = call("lab", "fake.service.restart", &none);
    {
        let fake = Arc::new(FakeDevice::new());
        let hub = hub_with(fake, CFG).persist_rates(file.clone());
        hub.run(&g, &c, 5_000).unwrap();
    }
    let fake = Arc::new(FakeDevice::new());
    let hub = hub_with(fake.clone(), CFG).persist_rates(file.clone());
    assert_eq!(hub.run(&g, &c, 6_000).unwrap_err().code, "too_many");
    hub.run(&g, &c, 5_000 + 600_000).unwrap();
    // a damaged file means empty limits, not a refusal to start
    std::fs::write(&file, "{{{").unwrap();
    let hub = hub_with(fake, CFG).persist_rates(file);
    hub.run(&g, &c, 1).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_secret_op_is_refused_before_any_preview() {
    let (fake, hub) = setup();
    let args = json!({});
    let c = call("lab", "fake.token.rotate", &args);
    for e in [
        hub.check(&Grant::all(), &c, 0).unwrap_err(),
        hub.run(&Grant::all(), &c, 0).unwrap_err(),
        hub.authorize(&Grant::all(), &c).unwrap_err(),
    ] {
        assert_eq!(e.code, "not_supported");
    }
    assert!(fake.ran().is_empty());
}

/// One stored value the masker must hide.
struct OneSecret;

impl Credentials for OneSecret {
    fn has(&self, _: &str) -> bool {
        false
    }
    fn get(&self, _: &str) -> Option<Secret> {
        None
    }
    fn secret_values(&self) -> Vec<String> {
        vec!["swordfish-0123456789".into()]
    }
}

#[test]
fn a_secret_in_device_output_or_in_a_typed_name_never_comes_back() {
    let fake = Arc::new(FakeDevice::new());
    let hub = Hub::new(vec![fake], parse_devices(CFG).unwrap(), Arc::new(OneSecret)).unwrap();
    let g = Grant::all();
    let set = json!({"key": "k", "value": "swordfish-0123456789"});
    hub.run(&g, &call("lab", "fake.config.set", &set), 0)
        .unwrap();
    let get = json!({"key": "k"});
    let o = hub
        .run(&g, &call("lab", "fake.config.get", &get), 0)
        .unwrap();
    assert_eq!(o.data["value"], "[masked]");
    assert!(!format!("{o:?}").contains("swordfish"), "{o:?}");
    // nor when it was typed as a device or an op name
    let none = json!({});
    for c in [
        call("lab", "swordfish-0123456789", &none),
        call("swordfish-0123456789", "fake.status.get", &none),
    ] {
        let e = hub.run(&g, &c, 0).unwrap_err();
        assert!(!format!("{e:?}").contains("swordfish"), "{e:?}");
    }
}

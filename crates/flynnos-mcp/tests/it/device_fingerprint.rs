//! The chat's yes to a device is not given blind (FT-1598): `device list` and
//! `accept` show the SSH fingerprint, as the Portal does. Synthetic data only.

use crate::common;
use disc_store_file::MemStore;
use flynnos_devices::reach::{Carry, Raw, Reach};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

/// Two throwaway keys made for tests, the first with its `ssh-keygen -lf` line.
const OLD_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIHh4FdYLnFU9rehFPAs+6lyM05rHyHdUaINUECcoPHJi";
const OLD_PRINT: &str = "SHA256:y+bzC/T50YDWlkjIUhWqk9sk+VbWseqKv+gCvZkz+hs";
const NEW_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINz+OM1EG/9vz8eeaDVf2WEmVEWQ2Ts4vcmuwQ0XO5Pl";

/// Nothing answers: these tests never reach a device.
struct Off;

impl Carry for Off {
    fn answers(&self, _: &str, _: u16) -> bool {
        false
    }
    fn ssh(&self, _: &[String], _: &[u8], _: Duration) -> Result<Raw, String> {
        Err("off".to_owned())
    }
}

fn core() -> Core<MemStore> {
    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let reach = Reach::with_carry(std::path::Path::new("/nowhere"), Arc::new(Off));
    Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_reach(Some(Arc::new(reach)))
}

fn ok(core: &Core<MemStore>, name: &str, args: Value) -> Value {
    let r = core.call(name, args.as_object().cloned(), &common::agent("desk-a"));
    let v = r.structured_content.clone().unwrap_or(Value::Null);
    assert!(!r.is_error.unwrap_or(false), "{name}: {v}");
    v
}

/// A new device asks to join as `bench`.
fn join(core: &Core<MemStore>, address: &str, host_key: &str, key: &str) {
    let p = ok(
        core,
        "plan",
        json!({"ops": [{"op": "create", "kind": "device", "fields": {"name": "bench",
            "addresses": [address], "host_keys": [host_key]}}]}),
    );
    ok(
        core,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": key}),
    );
}

#[test]
fn a_waiting_device_and_the_yes_show_the_fingerprints_to_compare() {
    let core = core();
    let new_print = flynnos_devices::fingerprint::of(NEW_KEY).expect("a key");

    join(&core, "bench.example", OLD_KEY, "k-join-first");
    let list = ok(&core, "device", json!({"do": "list"}));
    let row = &list["devices"][0];
    assert_eq!(
        row["untrusted_device_data"]["host_key_fingerprints"],
        json!([OLD_PRINT]),
        "{list}"
    );
    assert_eq!(row.get("same_name_as"), None, "{list}");
    let yes = ok(&core, "device", json!({"do": "accept", "device": "DV-1"}));
    assert_eq!(yes["host_key_fingerprints"], json!([OLD_PRINT]), "{yes}");
    assert_eq!(yes.get("replaced"), None, "{yes}");

    // another identity joins under the same name: both are shown side by side
    join(&core, "bench2.example", NEW_KEY, "k-join-again");
    let list = ok(&core, "device", json!({"do": "list"}));
    let row = list["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == "DV-2")
        .expect("the waiting one");
    assert_eq!(
        row["untrusted_device_data"]["host_key_fingerprints"],
        json!([new_print]),
        "{list}"
    );
    assert_eq!(row["same_name_as"]["id"], "DV-1", "{list}");
    assert_eq!(
        row["same_name_as"]["host_key_fingerprints"],
        json!([OLD_PRINT]),
        "{list}"
    );

    let yes = ok(
        &core,
        "device",
        json!({"do": "accept", "device": "DV-2", "replaces": "DV-1"}),
    );
    assert_eq!(yes["host_key_fingerprints"], json!([new_print]), "{yes}");
    assert_eq!(
        yes["replaced"]["host_key_fingerprints"],
        json!([OLD_PRINT]),
        "{yes}"
    );
}

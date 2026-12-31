//! Which device gets Home Assistant's key, and which requests count as
//! reads (FT-1537, FT-1603), over made-up Home Assistants on this machine.
//! Synthetic data only.

use crate::common;
use disc_store_file::MemStore;
use flynnos_devices::reach::{Carry, Raw, Reach};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const KEY: &str = "synthetic-home-assistant-key";

/// Nothing here goes over SSH.
struct NoSsh;

impl Carry for NoSsh {
    fn answers(&self, _: &str, _: u16) -> bool {
        true
    }
    fn ssh(&self, _: &[String], _: &[u8], _: Duration) -> Result<Raw, String> {
        Err("no ssh in this test".into())
    }
}

struct Rig {
    core: Core<MemStore>,
    /// Every request the made-up Home Assistant got.
    asked: Arc<Mutex<Vec<String>>>,
    key: PathBuf,
}

/// A FlynnOS with the key, and somebody who answers `[]` to everything on
/// 127.0.0.1, where every device of these tests lives.
fn rig() -> Rig {
    use std::os::unix::fs::PermissionsExt;
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "fm-ha-door-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let key = dir.join("ha-token");
    std::fs::write(&key, KEY).unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();

    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            let mut got = Vec::new();
            let mut b = [0u8; 4096];
            while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut b) {
                    Ok(n) if n > 0 => got.extend_from_slice(&b[..n]),
                    _ => break,
                }
            }
            // opening only looks whether somebody answers
            if !got.is_empty() {
                seen.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&got).into_owned());
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\n\r\n[]");
            }
        }
    });

    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_reach(Some(Arc::new(Reach::with_carry(
        std::path::Path::new("/nowhere"),
        Arc::new(NoSsh),
    ))))
    .with_ha_on(key.clone(), &[port]);
    Rig { core, asked, key }
}

impl Rig {
    fn call_as(&self, who: &flynnos_mcp::Ident, name: &str, args: Value) -> (Value, bool) {
        let r = self.core.call(name, args.as_object().cloned(), who);
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            r.is_error.unwrap_or(false),
        )
    }
    fn call(&self, name: &str, args: Value) -> (Value, bool) {
        self.call_as(&common::agent("desk-a"), name, args)
    }
    fn ok(&self, name: &str, args: Value) -> Value {
        let (v, err) = self.call(name, args);
        assert!(!err, "{name}: {v}");
        v
    }
    fn write(&self, op: Value, key: &str) -> Value {
        let p = self.ok("plan", json!({"ops": [op]}));
        self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": key}),
        )
    }
    /// A ready device that says it runs `system`; its id.
    fn device(&self, name: &str, system: &str) -> String {
        let made = self.write(
            json!({"op": "create", "kind": "device", "fields": {"name": name,
                "system": system, "addresses": ["127.0.0.1"]}}),
            &format!("k-create-{name}"),
        );
        self.ok("device", json!({"do": "accept", "device": name}));
        made["data"]["created_ids"][0].as_str().unwrap().to_owned()
    }
    fn system(&self, id: &str, system: &str) {
        let v = self.ok("get", json!({"ids": [id]}))["items"][0]["v"].clone();
        self.write(
            json!({"op": "update", "id": id, "expected_version": v, "set": {"system": system}}),
            &format!("k-system-{id}"),
        );
    }
    fn states(&self) -> (Value, bool) {
        self.call(
            "home_assistant",
            json!({"do": "rest", "name": "GET /api/states"}),
        )
    }
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
    fn kept(&self) -> Option<String> {
        std::fs::read_to_string(self.key.with_file_name("ha-token.device")).ok()
    }
}

#[test]
fn with_two_devices_that_say_home_assistant_the_key_is_sent_to_neither() {
    let r = rig();
    let a = r.device("bench", "Home Assistant test bench");
    let b = r.device("hass", "Home Assistant OS (synthetic)");
    let (v, err) = r.states();
    assert!(err && v["error"]["code"] == "illegal_state", "{v}");
    let said = v.to_string();
    assert!(said.contains(&a) && said.contains(&b), "{v}");
    assert!(r.asked().is_empty(), "nothing is sent: {:?}", r.asked());
    assert_eq!(r.kept(), None);
}

#[test]
fn the_key_stays_with_its_device_when_another_one_takes_its_name() {
    let r = rig();
    // the lower id, which the first match used to take
    let bench = r.device("bench", "Synthetic Linux");
    let hass = r.device("hass", "Home Assistant OS (synthetic)");
    let (v, err) = r.states();
    assert!(!err && v["device"] == json!(hass), "{v}");
    assert_eq!(r.kept().as_deref(), Some(hass.as_str()));
    // any writer may change a system: the only match is now the wrong one
    r.system(&bench, "Home Assistant OS");
    r.system(&hass, "something else");
    let (v, err) = r.states();
    assert!(!err && v["device"] == json!(hass), "{v}");
}

#[test]
fn when_the_devices_id_is_unreadable_or_not_ready_the_key_is_not_sent() {
    use std::os::unix::fs::PermissionsExt;
    let r = rig();
    r.device("hass", "Home Assistant OS (synthetic)");
    let file = r.key.with_file_name("ha-token.device");
    std::fs::write(&file, "DV-999").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let (v, err) = r.states();
    assert!(err && v["error"]["code"] == "not_found", "{v}");
    std::fs::write(&file, "").unwrap();
    let (v, err) = r.states();
    assert!(err && v["error"]["code"] == "illegal_state", "{v}");
    assert!(r.asked().is_empty(), "nothing is sent: {:?}", r.asked());
}

#[test]
fn a_key_put_in_the_id_file_by_mistake_is_never_said() {
    use std::os::unix::fs::PermissionsExt;
    const PASTED: &str = "synthetic-key-SYNTHETIC0000.not-a-real-one";
    let r = rig();
    r.device("hass", "Home Assistant OS (synthetic)");
    let file = r.key.with_file_name("ha-token.device");
    std::fs::write(&file, PASTED).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let (v, err) = r.states();
    assert!(err && v["error"]["code"] == "illegal_state", "{v}");
    assert!(v.to_string().contains("DV- and a number"), "{v}");
    // the whole answer, its text too, and what was recorded
    let answer = r.core.call(
        "home_assistant",
        json!({"do": "rest", "name": "GET /api/states"})
            .as_object()
            .cloned(),
        &common::agent("desk-a"),
    );
    let records = r.core.store.read_chain(|v, l| {
        v.device_actions
            .values()
            .map(|d| {
                serde_json::to_value(d.full_rec(l).unwrap())
                    .unwrap()
                    .to_string()
            })
            .collect::<String>()
    });
    for said in [serde_json::to_string(&answer).unwrap(), records] {
        assert!(!said.contains("SYNTHETIC0000"), "{said}");
    }
    assert!(r.asked().is_empty(), "nothing is sent: {:?}", r.asked());
}

#[test]
fn a_read_only_agent_cannot_fire_a_webhook_however_its_path_is_written() {
    let r = rig();
    r.device("hass", "Home Assistant OS (synthetic)");
    let reader = flynnos_mcp::Ident {
        scopes: Some(
            flynnos_auth::ScopeSet::parse("flynnos:read flynnos:write devices:read").unwrap(),
        ),
        ..common::agent("desk-r")
    };
    for (path, clean) in [
        ("/api/webhook/synthetic", true),
        ("/api/%77ebhook/synthetic", true),
        ("/api/WebHook/synthetic", true),
        ("/api/./webhook/synthetic", false),
        ("/api//webhook/synthetic", false),
        ("/api/%2577ebhook/synthetic", false),
        ("/api/states/../webhook/synthetic", false),
        ("/api/%5cwebhook/synthetic", false),
    ] {
        let (v, err) = r.call_as(
            &reader,
            "home_assistant",
            json!({"do": "rest", "name": format!("GET {path}"), "why": "synthetic"}),
        );
        assert!(err, "{path}: {v}");
        if clean {
            assert_eq!(v["error"]["needs_scope"], "devices:write", "{path}: {v}");
        } else {
            assert_eq!(v["error"]["code"], "invalid_argument", "{path}: {v}");
        }
    }
    assert!(r.asked().is_empty(), "nothing is sent: {:?}", r.asked());
    // the same agent still reads
    let (v, err) = r.call_as(
        &reader,
        "home_assistant",
        json!({"do": "rest", "name": "GET /api/states"}),
    );
    assert!(!err, "{v}");
}

//! The `tv` tool (FT-756): which screen, what is sent to the program on
//! ARCADE, what is recorded and what is not, over a made-up ARCADE. The
//! program's own checks are in `flynnos-devices`. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_devices::reach::{Carry, Raw, Reach};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod common;

/// ARCADE: says the next answer, keeps the requests and the hosts it got.
#[derive(Default)]
struct Fake {
    says: Mutex<String>,
    got: Mutex<Vec<(String, Value)>>,
}

impl Carry for Fake {
    fn answers(&self, _: &str, _: u16) -> bool {
        true
    }
    fn ssh(&self, args: &[String], stdin: &[u8], _: Duration) -> Result<Raw, String> {
        let (run, n) = args.last().unwrap().rsplit_once(' ').unwrap();
        assert!(run.starts_with("sudo -n python3 -I -c "), "{run}");
        let n: usize = n.parse().unwrap();
        let program = String::from_utf8_lossy(&stdin[..n]).into_owned();
        assert!(
            program.contains("X-FlynnOS-Key"),
            "the tv program went along"
        );
        self.got
            .lock()
            .unwrap()
            .push((args.join(" "), serde_json::from_slice(&stdin[n..]).unwrap()));
        Ok(Raw {
            status: 0,
            stdout: format!("{}\n", self.says.lock().unwrap()).into_bytes(),
            stderr: String::new(),
        })
    }
}

struct Rig {
    core: Core<MemStore>,
    fake: Arc<Fake>,
}

const PIN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn rig() -> Rig {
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
    let reach = Reach::with_carry(std::path::Path::new("/nowhere"), fake.clone());
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_reach(Some(Arc::new(reach)));
    let r = Rig { core, fake };
    // ARCADE itself, ready
    r.write(
        json!({"op": "create", "kind": "device", "fields": {"name": "arcade",
            "system": "Synthetic Linux", "addresses": ["localhost"]}}),
        "k-create-arcade",
    );
    r.ok("device", json!({"do": "accept", "device": "arcade"}));
    r
}

impl Rig {
    fn call(&self, name: &str, args: Value) -> (Value, bool) {
        let r = self
            .core
            .call(name, args.as_object().cloned(), &common::agent("desk-a"));
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            r.is_error.unwrap_or(false),
        )
    }
    fn ok(&self, name: &str, args: Value) -> Value {
        let (v, err) = self.call(name, args);
        assert!(!err, "{name}: {v}");
        v
    }
    fn write(&self, op: Value, key: &str) {
        let p = self.ok("plan", json!({"ops": [op]}));
        self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": key}),
        );
    }
    /// A screen called `name`, waiting; `ready` has Flynn approve it on the Portal.
    fn screen(&self, name: &str, ready: bool) -> String {
        let p = self.ok(
            "plan",
            json!({"ops": [{"op": "create", "kind": "device", "fields": {"name": name,
                "reach": "screen", "addresses": ["192.0.2.60"], "screen_pin": PIN,
                "ha_entity": "media_player.synthetic_tv"}}]}),
        );
        let made = self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": format!("k-create-{name}")}),
        );
        let id = made["data"]["created_ids"][0].as_str().unwrap().to_owned();
        if ready {
            let ops = self
                .core
                .tron
                .reader()
                .read(|v, _| flynnos_tron::device_accept::accept_ops(v, &id, None))
                .unwrap()
                .1;
            let me =
                flynnos_tron::principal::Principal::web_owner("flynn", "portal:1", "pk-synthetic");
            let plan = self.core.tron.plan(&me, &ops, None).unwrap();
            self.core
                .tron
                .apply(&me, plan.n, &format!("k-flynn-{id}"))
                .unwrap();
        }
        id
    }
    fn says(&self, s: Value) {
        *self.fake.says.lock().unwrap() = s.to_string();
    }
    fn sent(&self) -> Vec<Value> {
        self.fake
            .got
            .lock()
            .unwrap()
            .iter()
            .map(|g| g.1.clone())
            .collect()
    }
    fn records(&self) -> String {
        self.core.store.read(|v, _| {
            v.device_actions
                .values()
                .map(|d| serde_json::to_value(&d.rec).unwrap().to_string())
                .collect::<Vec<_>>()
                .join("\n")
        })
    }
}

#[test]
fn a_show_goes_to_the_one_ready_screen_through_arcade_and_is_recorded_without_its_words() {
    let r = rig();
    let id = r.screen("hall tv", true);
    r.says(json!({"ok": true, "status": 200, "drawn_ms": 40, "total_ms": 90}));
    let v = r.ok(
        "tv",
        json!({"do": "show", "text": "a private grocery list", "why": "synthetic try"}),
    );
    assert_eq!(
        (&v["screen"], &v["drawn_ms"]),
        (&json!(id), &json!(40)),
        "{v}"
    );
    let sent = r.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (
            &sent[0]["do"],
            &sent[0]["host"],
            &sent[0]["pin"],
            &sent[0]["port"]
        ),
        (
            &json!("text"),
            &json!("192.0.2.60"),
            &json!(PIN),
            &json!(8765)
        )
    );
    // to ARCADE, never to the screen's own address over SSH
    assert!(r.fake.got.lock().unwrap()[0].0.contains("localhost"));
    let rec = r.records();
    assert!(
        rec.contains("tv.text") && rec.contains("synthetic try"),
        "{rec}"
    );
    assert!(!rec.contains("grocery"), "the words are not kept: {rec}");
}

#[test]
fn an_item_is_shown_by_its_title_and_body_and_a_page_by_its_address() {
    let r = rig();
    r.screen("hall tv", true);
    let p = r.ok(
        "plan",
        json!({"ops": [{"op": "create", "kind": "task", "fields": {"subject": "Fix the shed light", "body": "Use the 5 m cable."}}]}),
    );
    let made = r.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-create-task"}),
    );
    let task = made["data"]["created_ids"][0].as_str().unwrap().to_owned();
    r.says(json!({"ok": true, "status": 200}));
    r.ok(
        "tv",
        json!({"do": "show", "screen": "Hall TV", "item": task, "why": "synthetic"}),
    );
    let body = r.sent()[0]["body"].as_str().unwrap().to_owned();
    assert!(
        body.starts_with(&task)
            && body.contains("Fix the shed light")
            && body.contains("5 m cable"),
        "{body}"
    );

    r.ok(
        "tv",
        json!({"do": "show", "url": "http://192.0.2.5:8123/power?x=1", "width": 1920, "bare": true, "fit": true, "why": "synthetic"}),
    );
    let s = &r.sent()[1];
    assert_eq!(
        (&s["do"], &s["width"], &s["bare"], &s["fit"]),
        (&json!("web"), &json!(1920), &json!(true), &json!(true))
    );
    let rec = r.records();
    assert!(
        rec.contains("a page from 192.0.2.5") && !rec.contains("power?x"),
        "{rec}"
    );
}

#[test]
fn nothing_is_sent_without_why_one_thing_and_a_ready_screen() {
    let r = rig();
    let (v, err) = r.call("tv", json!({"do": "show", "text": "hi", "why": "x"}));
    assert!(err && v["error"]["code"] == "not_found", "{v}");
    r.screen("hall tv", false);
    let (v, err) = r.call("tv", json!({"do": "show", "text": "hi", "why": "x"}));
    assert!(err && v.to_string().contains("waits for Flynn"), "{v}");
    let l = r.ok("tv", json!({"do": "list"}));
    assert_eq!(l["screens"], json!([]), "{l}");
    r.screen("den tv", true);
    for bad in [
        json!({"do": "show", "text": "hi"}),
        json!({"do": "show", "text": "hi", "url": "https://a.example/", "why": "x"}),
        json!({"do": "show", "url": "javascript:alert(1)", "why": "x"}),
        json!({"do": "show", "url": "https://a.example/", "width": 50, "why": "x"}),
        json!({"do": "shout", "why": "x"}),
    ] {
        let (v, err) = r.call("tv", bad.clone());
        assert!(
            err && v["error"]["code"] == "invalid_argument",
            "{bad}: {v}"
        );
    }
    assert!(r.sent().is_empty(), "nothing went to ARCADE");
    assert!(r.records().is_empty(), "nothing was recorded");
}

#[test]
fn a_screen_that_does_not_answer_is_said_in_plain_words() {
    let r = rig();
    r.screen("hall tv", true);
    r.says(
        json!({"ok": false, "error": "the screen did not answer (OSError)", "unreachable": true}),
    );
    let (v, err) = r.call(
        "tv",
        json!({"do": "show", "text": "hi", "why": "synthetic"}),
    );
    assert!(err && v["error"]["code"] == "unavailable", "{v}");
    let m = v["error"]["message"].as_str().unwrap();
    // this FlynnOS has no Home Assistant key, so it could not be woken
    assert!(m.contains("did not answer") && m.contains("woken"), "{m}");
    let rec = r.records();
    assert!(
        rec.contains("did not answer"),
        "the outcome is recorded: {rec}"
    );
}

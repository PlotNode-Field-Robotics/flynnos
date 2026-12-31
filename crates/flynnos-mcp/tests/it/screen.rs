//! The `screen` tool (FT-751): which PiKVM, pictures as MCP images, points,
//! the record and one chat at a time, over a made-up PiKVM. The program that
//! runs there has its own tests in `flynnos-devices`. Synthetic data only.

use crate::common;
use disc_store_file::MemStore;
use flynnos_auth::ScopeSet;
use flynnos_devices::reach::{Carry, Raw, Reach};
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PICTURE: &str = r#"{"frame": [1920, 1080], "screen": [128, 0, 1792, 1080], "shown": [128, 0, 1792, 1080], "size": [832, 540]}"#;

/// A PiKVM that says the next answer, and keeps the requests it got.
#[derive(Default)]
struct Fake {
    says: Mutex<Vec<u8>>,
    breaks: Mutex<bool>,
    got: Mutex<Vec<Value>>,
}

impl Carry for Fake {
    fn answers(&self, _: &str, _: u16) -> bool {
        true
    }
    fn ssh(&self, args: &[String], stdin: &[u8], _: Duration) -> Result<Raw, String> {
        let (run, n) = args.last().unwrap().rsplit_once(' ').unwrap();
        assert!(run.starts_with("sudo -n python3 -I -c "), "{run}");
        let req = &stdin[n.parse::<usize>().unwrap()..];
        self.got
            .lock()
            .unwrap()
            .push(serde_json::from_slice(req).unwrap());
        if *self.breaks.lock().unwrap() {
            return Err("the device stopped answering".into());
        }
        Ok(Raw {
            status: 0,
            stdout: self.says.lock().unwrap().clone(),
            stderr: String::new(),
        })
    }
}

struct Rig {
    core: Core<MemStore>,
    fake: Arc<Fake>,
}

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
    Rig { core, fake }
}

impl Rig {
    fn call(&self, who: &str, args: Value) -> CallToolResult {
        self.core
            .call("screen", args.as_object().cloned(), &common::agent(who))
    }
    /// The answer's JSON (the last text) and its pictures.
    fn ok(&self, who: &str, args: Value) -> (Value, Vec<String>) {
        let r = self.call(who, args);
        assert_ne!(r.is_error, Some(true), "{r:?}");
        let (mut text, mut pics) = (Value::Null, Vec::new());
        for c in serde_json::to_value(&r.content)
            .unwrap()
            .as_array()
            .unwrap()
        {
            match c["type"].as_str() {
                Some("image") => {
                    assert_eq!(c["mimeType"], "image/jpeg");
                    pics.push(c["data"].as_str().unwrap().to_owned());
                }
                _ => {
                    if let Ok(v) = serde_json::from_str(c["text"].as_str().unwrap()) {
                        text = v;
                    }
                }
            }
        }
        (text, pics)
    }
    fn no(&self, who: &str, args: Value) -> (String, String) {
        let r = self.call(who, args);
        assert_eq!(r.is_error, Some(true), "{r:?}");
        let e = &r.structured_content.unwrap()["error"];
        (
            e["code"].as_str().unwrap().to_owned(),
            e["message"].as_str().unwrap().to_owned(),
        )
    }
    fn says(&self, head: &str, pictures: &[u8]) {
        *self.fake.says.lock().unwrap() = [head.as_bytes(), b"\n", pictures].concat();
    }
    fn sent(&self) -> usize {
        self.fake.got.lock().unwrap().len()
    }
    fn last(&self) -> Value {
        self.fake.got.lock().unwrap().last().unwrap().clone()
    }
    fn add(&self, name: &str, notes: &str) {
        let who = common::agent("desk-a");
        let write = |op: Value, key: String| {
            let call = |n: &str, a: Value| {
                let r = self.core.call(n, a.as_object().cloned(), &who);
                assert_ne!(r.is_error, Some(true), "{r:?}");
                r.structured_content.unwrap()
            };
            let p = call("plan", json!({"ops": [op]}));
            call(
                "apply",
                json!({"plan_id": p["plan_id"], "idempotency_key": key}),
            );
        };
        write(
            json!({"op": "create", "kind": "device", "fields": {"name": name, "notes": notes,
                "state": "waiting", "system": "Synthetic Linux", "addresses": ["kvm.example"]}}),
            format!("k-create-{name}"),
        );
        // only Flynn's yes makes it ready (RC-042): the accept, as a chat says it
        let r = self.core.call(
            "device",
            json!({"do": "accept", "device": name}).as_object().cloned(),
            &who,
        );
        assert_ne!(r.is_error, Some(true), "{r:?}");
    }
    /// What the ledger holds about screens, as text.
    fn records(&self) -> Vec<Value> {
        self.core.store.read_chain(|v, l| {
            v.device_actions
                .values()
                .map(|d| serde_json::to_value(d.full_rec(l).unwrap()).unwrap())
                .collect()
        })
    }
}

fn act(steps: &[&str]) -> Value {
    json!({"do": "act", "steps": steps, "why": "synthetic try"})
}

#[test]
fn a_picture_comes_as_an_image_and_its_points_find_the_computer() {
    let r = rig();
    r.add("TestMac", "");
    r.add("PiKVM 9", "screen of the laptop (DV-1)");
    r.says(PICTURE, b"JPEG");
    assert_eq!(
        r.no("desk-a", act(&["click 416 135"])).0,
        "invalid_argument"
    );
    assert_eq!(r.sent(), 0);
    // the computer's own name finds its PiKVM
    let (o, pics) = r.ok("desk-a", json!({"do": "look", "device": "testmac"}));
    assert_eq!(
        (o["device"].as_str(), o["size"].clone()),
        (Some("DV-2"), json!([832, 540]))
    );
    assert_eq!(pics, ["SlBFRw=="]);
    assert!(r.records().is_empty(), "looking is not recorded");

    let (o, _) = r.ok(
        "desk-a",
        json!({"do": "look", "picture": o["picture"], "part": [0, 0, 416, 270], "text": true}),
    );
    assert_eq!(o["device"], "DV-2");
    assert_eq!(r.last()["part"], json!([128.0, 0.0, 960.0, 540.0]));

    r.says(&PICTURE.replacen('{', r#"{"done": 2, "#, 1), b"JPEG");
    let (o, pics) = r.ok("desk-a", act(&["click 416 135", "type private words"]));
    assert_eq!((o["steps_done"].as_str(), pics.len()), (Some("2 of 2"), 1));
    let q = r.last();
    assert_eq!(
        q["steps"],
        json!([["click", 16384, 8192, 1, 1], ["type", "private words"]])
    );
    assert_eq!(
        (&q["exact"], &q["known"]["frame"]),
        (&json!(true), &json!([1920, 1080]))
    );
    let rec = r.records();
    assert_eq!(rec.len(), 2);
    assert_eq!(rec[0]["action"], "screen.act");
    assert_eq!(
        rec[0]["args"]["command"],
        "click 416 135; type 13 characters"
    );
    assert_eq!(rec[1]["ok"], true);
    assert!(!json!(rec).to_string().contains("private"));
}

#[test]
fn a_stopped_act_gives_its_pictures_and_says_how_far_it_came() {
    let r = rig();
    r.add("PiKVM 9", "");
    r.says(
        r#"{"done": 1, "stopped": "the text is not on the screen", "proof": [[1, 2]], "no_picture": "dark"}"#,
        b"AA",
    );
    let (o, pics) = r.ok(
        "desk-a",
        json!({"do": "act", "steps": ["keys esc", "expect Sign in", "type x"], "step_pictures": true, "why": "qa"}),
    );
    assert_eq!(pics, ["QUE="]);
    assert_eq!(o["steps_done"], "1 of 3");
    assert!(
        o["stopped"]
            .as_str()
            .unwrap()
            .contains("is not on the screen")
    );
    assert_eq!(o["no_picture"], "dark");
    assert_eq!(r.records()[1]["ok"], false);
}

#[test]
fn one_chat_works_a_screen_and_a_second_is_told() {
    let r = rig();
    r.add("PiKVM 9", "");
    r.says(&PICTURE.replacen('{', r#"{"done": 1, "#, 1), b"J");
    r.ok("desk-a", act(&["keys esc"]));
    let (code, says) = r.no("desk-b", act(&["keys esc"]));
    assert_eq!(code, "locked");
    assert!(
        says.contains("desk-a") && says.contains("synthetic try"),
        "{says}"
    );
    assert_eq!(r.sent(), 1);
    r.ok("desk-b", json!({"do": "look"}));
}

#[test]
fn what_changes_needs_a_reason_and_an_unsure_end_is_recorded_as_one() {
    let r = rig();
    r.add("PiKVM 9", "");
    for a in [
        json!({"do": "act", "steps": ["keys esc"]}),
        json!({"do": "drive", "as": "stick", "image": "a.img"}),
        json!({"do": "power", "press": "power"}),
        json!({"do": "drive", "as": "stick", "why": "x"}),
        json!({"do": "drive", "as": "out", "image": "a.img", "why": "x"}),
        json!({"do": "power", "why": "x"}),
        json!({"do": "act", "why": "x"}),
        json!({"do": "look", "picture": 5}),
    ] {
        assert_eq!(r.no("desk-a", a.clone()).0, "invalid_argument", "{a}");
    }
    assert_eq!((r.sent(), r.records().len()), (0, 0));

    r.says(
        r#"{"error": "send this again with replug true", "sent": false}"#,
        b"",
    );
    let put = json!({"do": "drive", "as": "stick", "image": "a.img", "why": "x"});
    assert!(r.no("desk-a", put.clone()).1.contains("replug true"));
    r.says(
        r#"{"drive": {"image": "/x/a.img", "as": "stick"}, "usb": "configured"}"#,
        b"",
    );
    let (o, _) = r.ok("desk-a", put);
    assert_eq!(o["now"]["drive"]["as"], "stick");
    // only a name from the folder goes to the PiKVM at all
    let n = (r.sent(), r.records().len());
    for path in ["/etc/kvmd/htpasswd", "../../x", "sub/../../x"] {
        let (code, says) = r.no(
            "desk-a",
            json!({"do": "drive", "as": "stick", "image": path, "writable": true, "why": "x"}),
        );
        assert_eq!(code, "invalid_argument");
        assert!(
            says.contains("not a path") && !says.contains(path),
            "{says}"
        );
    }
    assert_eq!((r.sent(), r.records().len()), n);
    *r.fake.breaks.lock().unwrap() = true;
    let (_, says) = r.no(
        "desk-a",
        json!({"do": "power", "press": "hold", "why": "x"}),
    );
    assert!(says.contains("look before you send it again"), "{says}");
    let ends: Vec<Value> = r
        .records()
        .iter()
        .filter(|x| x["phase"] == "outcome")
        .map(|x| x["ok"].clone())
        .collect();
    assert_eq!(ends, [json!(false), json!(true), Value::Null]);
}

#[test]
fn it_says_which_pikvms_there_are_and_who_may_use_them() {
    let r = rig();
    assert_eq!(r.no("desk-a", json!({"do": "look"})).0, "not_found");
    r.add("bench", "");
    r.add("PiKVM 8", "");
    r.add("PiKVM 9", "next to DV-10");
    assert!(r.no("desk-a", json!({"do": "look"})).1.contains("several"));
    // DV-1 is not DV-10
    assert_eq!(
        r.no("desk-a", json!({"do": "look", "device": "bench"})).0,
        "not_found"
    );
    let who = Ident {
        actor: Some(Actor {
            agent: "remote-claude".into(),
            session: "g0123456789ab.s1".into(),
        }),
        door: flynnos_sextant::Door::Remote,
        scopes: Some(ScopeSet::parse("flynnos:read flynnos:write devices:read").unwrap()),
    };
    let look = json!({"do": "look", "device": "PiKVM 8"});
    let x = self::json!(
        r.core
            .call("screen", look.as_object().cloned(), &who)
            .structured_content
    );
    assert_eq!(x["error"]["needs_scope"], "devices:shell");
    assert_eq!(r.sent(), 0);
}

#[test]
fn the_ledger_gets_no_character_and_the_chat_hears_what_is_stuck() {
    let r = rig();
    r.add("PiKVM 9", "");
    r.says(
        r#"{"error": "the keyboard has no key for \u00e9", "record": "the keyboard has no key for 1 of the characters", "sent": false}"#,
        b"",
    );
    let (_, says) = r.no("desk-a", act(&["type \u{e9}"]));
    assert!(says.contains('\u{e9}'), "{says}");
    let all = json!(r.records()).to_string();
    assert!(
        all.contains("1 of the characters") && !all.contains('\u{e9}'),
        "{all}"
    );

    r.says(r#"{"done": 1, "stuck": "a key", "dropped": 3}"#, b"");
    let (o, _) = r.ok("desk-a", act(&["keys esc"]));
    assert!(
        o["careful"]
            .as_str()
            .unwrap()
            .contains("a key may still be held down")
    );
    assert!(
        o["step_pictures"]
            .as_str()
            .unwrap()
            .contains("3 of them were left out")
    );
    r.says(
        r#"{"error": "letting it go failed", "record": "letting it go failed", "stuck": "the power button of the computer", "sent": true}"#,
        b"",
    );
    let (_, says) = r.no(
        "desk-a",
        json!({"do": "power", "press": "power", "why": "x"}),
    );
    assert!(
        says.contains("the power button of the computer may still be held down"),
        "{says}"
    );
}

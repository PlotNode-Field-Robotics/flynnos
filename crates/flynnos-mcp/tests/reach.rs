//! The `device` tool (HydraP0id, F-084): the list, running a command, jobs,
//! the scopes and the brief's line, over a fake device. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_auth::ScopeSet;
use flynnos_devices::reach::{Carry, Raw, Reach};
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod common;

/// A device that says the next answer, and keeps what it was sent.
#[derive(Default)]
struct Fake {
    up: Mutex<bool>,
    says: Mutex<String>,
    got: Mutex<Vec<(String, String)>>,
}

impl Carry for Fake {
    fn answers(&self, _: &str, _: u16) -> bool {
        *self.up.lock().unwrap()
    }
    fn ssh(&self, args: &[String], stdin: &[u8], _: Duration) -> Result<Raw, String> {
        let verb = args.last().unwrap().rsplit("hydrap0id ").next().unwrap();
        self.got
            .lock()
            .unwrap()
            .push((verb.to_owned(), String::from_utf8_lossy(stdin).into_owned()));
        Ok(Raw {
            status: 0,
            stdout: self.says.lock().unwrap().clone().into_bytes(),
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
    fn call(&self, who: &Ident, name: &str, args: Value) -> (Value, bool) {
        let r = self.core.call(name, args.as_object().cloned(), who);
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            r.is_error.unwrap_or(false),
        )
    }
    fn ok(&self, name: &str, args: Value) -> Value {
        let (v, err) = self.call(&common::agent("desk-a"), name, args);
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
    fn says(&self, s: &str) {
        *self.fake.says.lock().unwrap() = s.to_owned();
    }
    /// `bench`, on the list and ready, switched on.
    fn bench(&self) {
        self.write(
            json!({"op": "create", "kind": "device", "fields": {"name": "bench",
                "job": "test bench", "system": "Synthetic Linux", "addresses": ["bench.example"]}}),
            "k-create-bench",
        );
        *self.fake.up.lock().unwrap() = true;
    }
    /// A waiting screen called `name`, its pin made of `pin` repeated.
    fn screen(&self, name: &str, pin: &str, key: &str) {
        self.write(
            json!({"op": "create", "kind": "device", "fields": {"name": name,
                "reach": "screen", "job": "a TV", "system": "Synthetic Fire OS",
                "addresses": ["192.0.2.60"], "port": 8000, "screen_pin": pin.repeat(64 / pin.len()),
                "ha_entity": "media_player.synthetic_tv"}}),
            key,
        );
    }
    fn ready(&self) {
        self.bench();
        self.write(
            json!({"op": "update", "id": "DV-1", "expected_version": "v:1", "set": {"state": "ready"}}),
            "k-ready-bench",
        );
    }
}

fn remote(scopes: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "remote-claude".into(),
            session: "g0123456789ab.s1".into(),
        }),
        door: flynnos_sextant::Door::Remote,
        scopes: Some(ScopeSet::parse(scopes).unwrap()),
    }
}

fn run(device: &str) -> Value {
    json!({"do": "run", "device": device, "command": "uptime", "why": "synthetic check"})
}

#[test]
fn a_device_waits_for_the_yes_and_then_runs_a_command() {
    let r = rig();
    r.bench();
    let desk = common::agent("desk-a");
    let (v, err) = r.call(&desk, "device", run("bench"));
    assert!(err && v["error"]["code"] == "illegal_state", "{v}");
    assert!(r.fake.got.lock().unwrap().is_empty(), "nothing was sent");
    r.write(
        json!({"op": "update", "id": "DV-1", "expected_version": "v:1", "set": {"state": "ready"}}),
        "k-ready-bench",
    );

    r.says("a login banner\nhydrap0id done 0 6 6 0 0\nup 1d\n");
    let v = r.ok("device", run("BENCH"));
    assert_eq!(
        (&v["state"], &v["exit"], &v["ok"], &v["job"]),
        (&json!("done"), &json!(0), &json!(true), &json!("J-1"))
    );
    assert_eq!(v["output"]["stdout"], "up 1d\n");
    assert_eq!(v["output"]["untrusted_device_data"], true);
    let got = r.fake.got.lock().unwrap().clone();
    assert_eq!(
        got,
        [("start J-1 30 3600 12000".into(), "uptime".to_owned())]
    );

    // what, where and why are in the record, and how it ended
    let j = r.core.tron.device_job(1).unwrap();
    assert_eq!(
        (
            j.device.as_str(),
            j.command.as_str(),
            j.why.as_str(),
            j.state.as_str()
        ),
        ("DV-1", "uptime", "synthetic check", "done")
    );
}

#[test]
fn a_slow_command_is_a_job_any_chat_can_check_and_stop() {
    let r = rig();
    r.ready();
    r.says("hydrap0id running - 3 3 0 0\nhi\n");
    let v = r.ok("device", run("DV-1"));
    assert_eq!(v["state"], "running");
    assert_eq!(v["next_call"]["arguments"]["job"], "J-1");
    let l = r.ok("device", json!({"do": "list"}));
    assert_eq!(l["running_jobs"][0]["job"], "J-1", "{l}");

    r.says("hydrap0id done 2 3 3 4 4\nhi\nbad\n");
    let other = common::agent("desk-b");
    let (v, err) = r.call(&other, "device", json!({"do": "check", "job": "J-1"}));
    assert!(!err, "{v}");
    assert_eq!((&v["exit"], &v["ok"]), (&json!(2), &json!(false)));
    assert_eq!(v["output"]["stderr"], "bad\n");
    let l = r.ok("device", json!({"do": "list"}));
    assert_eq!(l["running_jobs"], json!([]), "its end was recorded: {l}");

    r.says("hydrap0id stopped - 0 0 0 0\n");
    assert_eq!(
        r.ok("device", json!({"do": "stop", "job": "J-1"}))["state"],
        "stopped"
    );
    let (v, err) = r.call(&other, "device", json!({"do": "check", "job": "J-99"}));
    assert!(err && v["error"]["code"] == "not_found", "{v}");
}

#[test]
fn a_device_that_is_off_is_said_in_plain_words_and_retiring_ends_access() {
    let r = rig();
    r.ready();
    *r.fake.up.lock().unwrap() = false;
    let desk = common::agent("desk-a");
    let (v, err) = r.call(&desk, "device", run("bench"));
    assert!(err && v["error"]["trouble"] == "device_off", "{v}");
    assert_eq!(r.core.tron.device_job(1).unwrap().state, "not_started");

    r.write(
        json!({"op": "update", "id": "DV-1", "expected_version": "v:2", "set": {"state": "retired"}}),
        "k-retire-bench",
    );
    let (v, err) = r.call(&desk, "device", run("bench"));
    assert!(err && v["error"]["code"] == "not_found", "{v}");
}

#[test]
fn a_connection_without_the_device_scopes_is_told_what_to_do() {
    let r = rig();
    r.ready();
    let plain = remote("flynnos:read flynnos:write");
    let (v, err) = r.call(&plain, "device", run("bench"));
    assert!(err && v["error"]["needs_scope"] == "devices:shell", "{v}");
    let (v, err) = r.call(&plain, "device", json!({"do": "list"}));
    assert!(err && v["error"]["needs_scope"] == "devices:read", "{v}");
    let (b, _) = r.call(&plain, "brief", json!({}));
    assert!(b["devices"].get("list").is_none(), "{b}");

    let full = remote("flynnos:read flynnos:write devices:read devices:shell");
    r.says("hydrap0id done 0 0 0 0 0\n");
    let (v, err) = r.call(&full, "device", run("bench"));
    assert!(!err && v["ok"] == true, "{v}");
    let (b, _) = r.call(&full, "brief", json!({}));
    assert_eq!(
        b["devices"]["list"],
        json!(["DV-1 bench (test bench; Synthetic Linux): up"])
    );
    assert!(
        b["devices"]["use"]
            .as_str()
            .unwrap()
            .contains("`device` tool")
    );
}

#[test]
fn an_address_or_login_that_is_more_than_a_name_is_refused() {
    let r = rig();
    for f in [
        json!({"name": "x", "addresses": ["-oProxyCommand=true"]}),
        json!({"name": "x", "addresses": ["a b"]}),
        json!({"name": "x", "login": "a;b"}),
    ] {
        let (v, err) = r.call(
            &common::agent("desk-a"),
            "plan",
            json!({"ops": [{"op": "create", "kind": "device", "fields": f}]}),
        );
        assert!(err, "{v}");
    }
}

#[test]
fn a_yes_makes_a_device_ready_and_a_wiped_one_keeps_its_record() {
    let r = rig();
    r.bench();
    let v = r.ok("device", json!({"do": "accept", "device": "bench"}));
    assert_eq!(
        (&v["device"], &v["state"]),
        (&json!("DV-1"), &json!("ready"))
    );

    // set up again after a wipe: the same name, a new identity
    r.write(
        json!({"op": "create", "kind": "device", "fields": {"name": "bench",
            "addresses": ["bench2.example"], "host_keys": ["ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINz+OM1EG/9vz8eeaDVf2WEmVEWQ2Ts4vcmuwQ0XO5Pl"]}}),
        "k-create-again",
    );
    let desk = common::agent("desk-a");
    let (v, err) = r.call(&desk, "device", json!({"do": "accept", "device": "DV-2"}));
    assert!(err, "it must say which one it is: {v}");
    assert!(v.to_string().contains("replaces DV-1"), "{v}");
    let v = r.ok(
        "device",
        json!({"do": "accept", "device": "DV-2", "replaces": "DV-1"}),
    );
    assert_eq!(v["device"], "DV-1");
    let l = r.ok("device", json!({"do": "list"}));
    assert_eq!(l["count"], 1, "{l}");
    let v = r.ok("get", json!({"ids": ["DV-1"], "view": "full"}));
    let f = &v["items"][0]["fields"];
    assert_eq!(f["addresses"], json!(["bench2.example"]));
    assert_eq!(
        f["host_keys"],
        json!(["ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINz+OM1EG/9vz8eeaDVf2WEmVEWQ2Ts4vcmuwQ0XO5Pl"])
    );
    assert_eq!(
        (&f["job"], &f["state"]),
        (&json!("test bench"), &json!("ready"))
    );

    // a permission to look is not a permission to say yes
    let (v, err) = r.call(
        &remote("flynnos:read flynnos:write devices:read"),
        "device",
        json!({"do": "accept", "device": "DV-1"}),
    );
    assert!(err && v["error"]["code"] == "not_permitted", "{v}");
}

#[test]
fn a_screen_is_on_the_list_but_runs_no_commands_and_takes_no_files() {
    let r = rig();
    let pin = "0123456789abcdef".repeat(4);
    r.write(
        json!({"op": "create", "kind": "device", "fields": {"name": "hall tv",
            "reach": "screen", "job": "TV in the hall", "system": "Synthetic Fire OS",
            "addresses": ["192.0.2.60"], "port": 8765, "screen_pin": pin,
            "ha_entity": "media_player.synthetic_tv"}}),
        "k-create-tv",
    );
    r.write(
        json!({"op": "update", "id": "DV-1", "expected_version": "v:1", "set": {"state": "ready"}}),
        "k-ready-tv",
    );
    *r.fake.up.lock().unwrap() = true;
    let l = r.ok("device", json!({"do": "list"}));
    let row = &l["devices"][0];
    assert_eq!(
        (&row["reach"], &row["ha_entity"], &row["state"]),
        (
            &json!("screen"),
            &json!("media_player.synthetic_tv"),
            &json!("ready")
        ),
        "{l}"
    );
    assert!(row.get("login").is_none(), "a screen has no login: {row}");

    let desk = common::agent("desk-a");
    let (v, err) = r.call(&desk, "device", run("hall tv"));
    assert!(err && v["error"]["code"] == "illegal_state", "{v}");
    assert_eq!(v["error"]["reach"], "screen", "{v}");
    assert!(r.fake.got.lock().unwrap().is_empty(), "nothing was sent");
    assert!(r.core.tron.device_job(1).is_none(), "no job was recorded");

    // a malformed pin or entity never reaches the record
    let p = r.call(
        &desk,
        "plan",
        json!({"ops": [{"op": "update", "id": "DV-1", "expected_version": "v:2",
            "set": {"screen_pin": "not-a-pin"}}]}),
    );
    assert!(p.1, "{}", p.0);
}

#[test]
fn a_screen_takes_no_copy_and_its_yes_offers_no_command() {
    let r = rig();
    r.screen("hall tv", "ab", "k-create-tv-a");
    let v = r.ok("device", json!({"do": "accept", "device": "hall tv"}));
    assert_eq!(
        (&v["reach"], &v["state"]),
        (&json!("screen"), &json!("ready")),
        "{v}"
    );
    assert!(v.get("next_call").is_none(), "no uptime for a screen: {v}");
    let desk = common::agent("desk-a");
    let (v, err) = r.call(
        &desk,
        "device_copy",
        json!({"device": "hall tv", "to": "arcade", "path": "/x", "why": "synthetic"}),
    );
    assert!(err && v["error"]["code"] == "illegal_state", "{v}");
    assert_eq!(v["error"]["reach"], "screen", "{v}");
    assert!(r.fake.got.lock().unwrap().is_empty(), "nothing was sent");
}

#[test]
fn a_screen_set_up_again_replaces_a_screen_but_never_an_ssh_device() {
    let r = rig();
    r.screen("hall tv", "ab", "k-create-tv-a");
    r.ok("device", json!({"do": "accept", "device": "DV-1"}));
    r.screen("hall tv", "cd", "k-tv-again");
    let v = r.ok(
        "device",
        json!({"do": "accept", "device": "DV-2", "replaces": "DV-1"}),
    );
    assert_eq!(v["device"], "DV-1");
    let v = r.ok("get", json!({"ids": ["DV-1"], "view": "full"}));
    assert_eq!(v["items"][0]["fields"]["screen_pin"], "cd".repeat(32));

    // a screen called like an SSH device is not that device set up again
    r.write(
        json!({"op": "create", "kind": "device", "fields": {"name": "bench",
            "addresses": ["bench.example"]}}),
        "k-create-bench-b",
    );
    r.ok("device", json!({"do": "accept", "device": "bench"}));
    r.screen("bench", "ef", "k-bench-tv");
    let desk = common::agent("desk-a");
    // bench is DV-3 and the screen called bench DV-4
    let (v, err) = r.call(
        &desk,
        "device",
        json!({"do": "accept", "device": "DV-4", "replaces": "DV-3"}),
    );
    assert!(err && v["error"]["code"] == "conflict", "{v}");
    assert!(v.to_string().contains("not the same device"), "{v}");
}

#[test]
fn a_ready_screen_changed_by_an_agent_waits_for_a_new_yes() {
    let r = rig();
    r.screen("hall tv", "ab", "k-create-tv-a");
    r.ok("device", json!({"do": "accept", "device": "DV-1"}));
    let desk = common::agent("desk-a");
    let v = r.ok("get", json!({"ids": ["DV-1"]}));
    let ver = v["items"][0]["v"].clone();
    for set in [
        json!({"screen_pin": "cd".repeat(32)}),
        json!({"ha_entity": "media_player.other_tv"}),
        json!({"addresses": ["192.0.2.61"]}),
        json!({"port": 8001}),
        json!({"reach": "ssh", "screen_pin": null, "ha_entity": null}),
    ] {
        let (v, err) = r.call(
            &desk,
            "plan",
            json!({"ops": [{"op": "update", "id": "DV-1", "expected_version": ver, "set": set}]}),
        );
        assert!(err && v.to_string().contains("RC-040"), "{set}: {v}");
    }
    // the same edit that also sets it waiting goes through
    r.write(
        json!({"op": "update", "id": "DV-1", "expected_version": ver,
            "set": {"screen_pin": "cd".repeat(32), "state": "waiting"}}),
        "k-pin-waits",
    );
    // a name or a note is not what Flynn approved
    r.ok("device", json!({"do": "accept", "device": "DV-1"}));
    let v = r.ok("get", json!({"ids": ["DV-1"]}));
    r.write(
        json!({"op": "update", "id": "DV-1", "expected_version": v["items"][0]["v"],
            "set": {"notes": "on the wall"}}),
        "k-note-on-wall",
    );

    // an SSH device does not quietly become a screen
    r.write(
        json!({"op": "create", "kind": "device", "fields": {"name": "bench",
            "addresses": ["bench.example"]}}),
        "k-create-bench-b",
    );
    r.ok("device", json!({"do": "accept", "device": "bench"}));
    let v = r.ok("get", json!({"ids": ["DV-2"]}));
    let (v, err) = r.call(
        &desk,
        "plan",
        json!({"ops": [{"op": "update", "id": "DV-2", "expected_version": v["items"][0]["v"],
            "set": {"reach": "screen", "screen_pin": "ab".repeat(32),
                "ha_entity": "media_player.synthetic_tv"}}]}),
    );
    assert!(err && v.to_string().contains("RC-040"), "{v}");
}

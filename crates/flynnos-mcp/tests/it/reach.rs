//! The `device` tool (HydraP0id, F-084): the list, running a command, jobs,
//! the scopes and the brief's line, over a fake device. Synthetic data only.

use crate::common;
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

/// A device that says the next answer, and keeps what it was sent.
#[derive(Default)]
struct Fake {
    up: Mutex<bool>,
    says: Mutex<String>,
    got: Mutex<Vec<(String, String)>>,
    lines: Mutex<Vec<String>>,
}

impl Carry for Fake {
    fn answers(&self, _: &str, _: u16) -> bool {
        *self.up.lock().unwrap()
    }
    fn ssh(&self, args: &[String], stdin: &[u8], _: Duration) -> Result<Raw, String> {
        self.lines
            .lock()
            .unwrap()
            .push(args.last().unwrap().clone());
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
    clock: Arc<ManualClock>,
}

fn rig() -> Rig {
    let zone = HomeZone::default();
    let clock = Arc::new(ManualClock::new(1_796_472_000_000));
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
        TronConfig::default(),
        clock.clone(),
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
    Rig { core, fake, clock }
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
        let p = self.ok("plan", json!({"ops": [reasoned(op)]}));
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
    /// Flynn approves with his passkey on the Portal: the accept's ops, as
    /// the owner (`replaces` for the same screen set up again).
    fn flynn_accepts(&self, id: &str, replaces: Option<&str>) {
        let ops = self
            .core
            .tron
            .reader()
            .read(|v, _| flynnos_tron::device_accept::accept_ops(v, id, replaces))
            .expect("an accept");
        let me = flynnos_tron::principal::Principal::web_owner("flynn", "portal:1", "pk-synthetic");
        let plan = self
            .core
            .tron
            .plan(&me, &ops.1, None)
            .expect("Flynn's plan");
        self.core
            .tron
            .apply(&me, plan.n, &format!("k-flynn-accepts-{id}-{}", plan.n))
            .expect("Flynn's apply");
    }
    fn v(&self, id: &str) -> Value {
        self.ok("get", json!({"ids": [id]}))["items"][0]["v"].clone()
    }
    /// An agent's plan of `ops`: refused by RC-040.
    fn refused_by_rc040(&self, ops: Value) {
        let ops: Vec<Value> = ops
            .as_array()
            .unwrap()
            .iter()
            .cloned()
            .map(reasoned)
            .collect();
        let (v, err) = self.call(&common::agent("desk-a"), "plan", json!({"ops": ops}));
        assert!(err && v.to_string().contains("RC-040"), "{ops:?}: {v}");
    }
    /// An agent's plan of `ops`: refused, naming `rule`.
    fn refused_by(&self, rule: &str, ops: Value) {
        let ops: Vec<Value> = ops
            .as_array()
            .unwrap()
            .iter()
            .cloned()
            .map(reasoned)
            .collect();
        let (v, err) = self.call(&common::agent("desk-a"), "plan", json!({"ops": ops}));
        assert!(err && v.to_string().contains(rule), "{ops:?}: {v}");
    }
    fn ready(&self) {
        self.bench();
        self.ok("device", json!({"do": "accept", "device": "DV-1"}));
    }
}

/// An agent's change of something Flynn set needs a reason (KR-001): every
/// update, close, reopen and void of these tests gives one.
fn reasoned(mut op: Value) -> Value {
    let kind = op["op"].as_str().unwrap_or("").to_owned();
    if ["update", "close", "reopen", "void"].contains(&kind.as_str()) && op.get("reason").is_none()
    {
        op["reason"] = json!("synthetic check");
    }
    op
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
    r.ok("device", json!({"do": "accept", "device": "bench"}));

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
        [(
            "start J-1 30 3600 28384 200000000".into(),
            "uptime".to_owned()
        )]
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
fn a_command_too_long_to_keep_is_marked_cut_with_its_length_and_hash() {
    let r = rig();
    r.ready();
    r.says("hydrap0id done 0 0 0 0 0\n");
    let command = format!("{}uptime", "#".repeat(4_994));
    r.ok(
        "device",
        json!({"do": "run", "device": "DV-1", "command": command, "why": "synthetic check"}),
    );
    let args = r.core.tron.reader().read_chain(|v, l| {
        v.device_actions
            .values()
            .find(|d| d.rec.phase == "intent")
            .and_then(|d| d.full_rec(l).unwrap().args)
            .unwrap()
    });
    assert_eq!(
        (&args["cut"], &args["chars"]),
        (&json!(true), &json!(5_000)),
        "{args}"
    );
    assert_eq!(
        args["sha256"],
        flynnos_items::canon::sha256_hex(command.as_bytes())
    );
    let kept = args["command"].as_str().unwrap();
    assert!(kept.ends_with("[cut: 5000 characters in all]"), "{kept}");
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
    // FT-1052: off is not a server fault; no "send it again"
    let next = v["error"]["legal_next"].to_string();
    assert!(next.contains("@device/DV-1"), "{v}");
    assert!(next.contains("only Flynn can turn it on"), "{v}");
    assert!(!next.contains("send the same call again"), "{v}");
    assert!(!next.contains("fix the server"), "{v}");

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
    // the next call is the accept with replaces, never a new idempotency_key (FT-739)
    let next = &v["error"]["legal_next"];
    assert_eq!(
        next[0]["args"],
        json!({"do": "accept", "device": "DV-2", "replaces": "DV-1"}),
        "{v}"
    );
    assert!(!next.to_string().contains("idempotency_key\":"), "{v}");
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
    r.screen("hall tv", "01", "k-create-tv-a");
    r.flynn_accepts("DV-1", None);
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
    let (v, err) = r.call(
        &desk,
        "device_copy",
        json!({"device": "hall tv", "to": "arcade", "path": "/x", "why": "synthetic"}),
    );
    assert!(err && v["error"]["code"] == "illegal_state", "{v}");
    assert_eq!(v["error"]["reach"], "screen", "{v}");
    assert!(r.fake.got.lock().unwrap().is_empty(), "nothing was sent");
    assert!(r.core.tron.device_job(1).is_none(), "no job was recorded");

    // a malformed pin never reaches the record
    let (v, err) = r.call(
        &desk,
        "plan",
        json!({"ops": [{"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
            "set": {"screen_pin": "not-a-pin", "state": "waiting"}}]}),
    );
    assert!(err, "{v}");
}

#[test]
fn only_flynn_makes_a_screen_ready() {
    let r = rig();
    // created ready by an agent
    r.refused_by_rc040(
        json!([{"op": "create", "kind": "device", "fields": {"name": "tv",
        "reach": "screen", "state": "ready", "addresses": ["192.0.2.60"],
        "screen_pin": "ab".repeat(32), "ha_entity": "media_player.synthetic_tv"}}]),
    );
    // created waiting, then set ready by an agent
    r.screen("hall tv", "ab", "k-create-tv-a");
    r.refused_by_rc040(
        json!([{"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
        "set": {"state": "ready"}}]),
    );
    // or through the device tool
    let (v, err) = r.call(
        &common::agent("desk-a"),
        "device",
        json!({"do": "accept", "device": "hall tv"}),
    );
    assert!(err && v["error"]["code"] == "not_permitted", "{v}");
    assert!(v.to_string().contains("Portal"), "{v}");
    let v = r.ok("get", json!({"ids": ["DV-1"], "view": "full"}));
    assert_eq!(v["items"][0]["fields"]["state"], "waiting");
    r.flynn_accepts("DV-1", None);
    let v = r.ok("get", json!({"ids": ["DV-1"], "view": "full"}));
    assert_eq!(v["items"][0]["fields"]["state"], "ready");
}

#[test]
fn a_ready_screen_changed_by_an_agent_leaves_ready_and_waits_for_flynn() {
    let r = rig();
    r.screen("hall tv", "ab", "k-create-tv-a");
    r.flynn_accepts("DV-1", None);
    let ver = r.v("DV-1");
    for set in [
        json!({"screen_pin": "cd".repeat(32)}),
        json!({"ha_entity": "media_player.other_tv"}),
        json!({"addresses": ["192.0.2.61"]}),
        json!({"port": 8001}),
        json!({"reach": "ssh", "screen_pin": null, "ha_entity": null}),
    ] {
        r.refused_by_rc040(
            json!([{"op": "update", "id": "DV-1", "expected_version": ver, "set": set}]),
        );
    }
    // a name or a note is not what Flynn approved
    r.write(
        json!({"op": "update", "id": "DV-1", "expected_version": ver, "set": {"notes": "on the wall"}}),
        "k-note-on-wall",
    );
    // taking it out of ready with the change goes through; ready again is Flynn's
    r.write(
        json!({"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
            "set": {"screen_pin": "cd".repeat(32), "state": "waiting"}}),
        "k-pin-waits-again",
    );
    r.refused_by_rc040(
        json!([{"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
        "set": {"state": "ready"}}]),
    );

    // a throwaway waiting device voided beside the edit buys nothing
    r.flynn_accepts("DV-1", None);
    r.write(
        json!({"op": "create", "kind": "device", "fields": {"name": "throwaway"}}),
        "k-create-throwaway",
    );
    r.refused_by_rc040(json!([
        {"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"), "set": {"screen_pin": "ef".repeat(32)}},
        {"op": "void", "id": "DV-2", "expected_version": r.v("DV-2"), "reason": "the same device"}
    ]));
}

#[test]
fn a_ready_device_is_not_turned_into_a_screen_by_an_agent() {
    let r = rig();
    r.write(
        json!({"op": "create", "kind": "device", "fields": {"name": "bench", "addresses": ["bench.example"]}}),
        "k-create-bench-b",
    );
    r.ok("device", json!({"do": "accept", "device": "bench"}));
    r.refused_by_rc040(
        json!([{"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
        "set": {"reach": "screen", "screen_pin": "ab".repeat(32),
            "ha_entity": "media_player.synthetic_tv"}}]),
    );
}

/// FT-1075: only Flynn's yes makes an SSH device ready. An agent cannot
/// create one ready, repoint a ready one (address, login, host key, port),
/// or void it; the device join (waiting, then accept) is the way.
#[test]
fn only_flynns_yes_makes_or_repoints_a_ready_ssh_device() {
    let r = rig();
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINz+OM1EG/9vz8eeaDVf2WEmVEWQ2Ts4vcmuwQ0XO5Pl";
    // created ready, with or without a login and a host key
    r.refused_by(
        "RC-042",
        json!([{"op": "create", "kind": "device", "fields": {"name": "synthetic dev",
            "addresses": ["dev.example"], "login": "root", "state": "ready", "job": "qa"}}]),
    );
    r.refused_by(
        "RC-042",
        json!([{"op": "create", "kind": "device", "fields": {"name": "synthetic dev",
            "addresses": ["dev.example"], "host_keys": [key], "state": "ready"}}]),
    );
    // a waiting device made ready together with another change
    r.bench();
    r.refused_by(
        "RC-042",
        json!([{"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
            "set": {"state": "ready", "addresses": ["other.example"]}}]),
    );
    // the accept's own ops, planned by an agent instead of the accept
    r.refused_by(
        "RC-042",
        json!([{"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
            "set": {"state": "ready"}}]),
    );
    // the accept itself goes through
    r.ok("device", json!({"do": "accept", "device": "bench"}));
    // a ready device repointed, field by field and all at once
    for set in [
        json!({"addresses": ["other.example"]}),
        json!({"login": "root"}),
        json!({"host_keys": [key]}),
        json!({"port": 2222}),
        json!({"login": "root", "addresses": ["other.example"], "host_keys": [key]}),
    ] {
        r.refused_by(
            "RC-042",
            json!([{"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"), "set": set}]),
        );
    }
    r.refused_by(
        "RC-042",
        json!([{"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
            "unset": ["addresses"]}]),
    );
    // voided
    r.refused_by(
        "RC-042",
        json!([{"op": "void", "id": "DV-1", "expected_version": r.v("DV-1"), "reason": "x"}]),
    );
    // a throwaway device voided beside the edit is no replace: it was not waiting
    r.write(
        json!({"op": "create", "kind": "device", "fields": {"name": "other",
            "addresses": ["other.example"], "state": "retired"}}),
        "k-create-retired",
    );
    r.refused_by(
        "RC-042",
        json!([
            {"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
                "set": {"addresses": ["other.example"]}},
            {"op": "void", "id": "DV-2", "expected_version": r.v("DV-2"), "reason": "x"}
        ]),
    );
    // the replaces shape planned by hand: a waiting device with other
    // details, its identity copied onto the ready one and itself voided
    r.write(
        json!({"op": "create", "kind": "device", "fields": {"name": "imposter",
            "addresses": ["imposter.example"], "login": "root", "host_keys": [key],
            "state": "waiting"}}),
        "k-create-imposter",
    );
    r.refused_by(
        "RC-042",
        json!([
            {"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
                "set": {"addresses": ["imposter.example"], "login": "root", "host_keys": [key]}},
            {"op": "void", "id": "DV-3", "expected_version": r.v("DV-3"), "reason": "x"}
        ]),
    );
    // the harmless fields stay anyone's, and so do closing and retiring
    r.write(
        json!({"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
            "set": {"name": "bench a", "job": "another job", "notes": "synthetic", "tags": ["qa"]}}),
        "k-harmless",
    );
    let v = r.ok("get", json!({"ids": ["DV-1"], "view": "full"}));
    let f = &v["items"][0]["fields"];
    assert_eq!(
        (&f["state"], &f["addresses"]),
        (&json!("ready"), &json!(["bench.example"]))
    );
    // taken out of ready with a new address: it waits for Flynn again
    r.write(
        json!({"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
            "set": {"state": "waiting", "addresses": ["other.example"]}}),
        "k-waits-again",
    );
    r.refused_by(
        "RC-042",
        json!([{"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
            "set": {"state": "ready"}}]),
    );
    r.ok("device", json!({"do": "accept", "device": "DV-1"}));
    r.write(
        json!({"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
            "set": {"state": "retired"}}),
        "k-retire",
    );
}

#[test]
fn a_screen_set_up_again_replaces_a_screen_by_flynn_and_never_an_ssh_device() {
    let r = rig();
    r.screen("hall tv", "ab", "k-create-tv-a");
    r.flynn_accepts("DV-1", None);
    r.screen("hall tv", "cd", "k-create-tv-again");
    let (v, err) = r.call(
        &common::agent("desk-a"),
        "device",
        json!({"do": "accept", "device": "DV-2", "replaces": "DV-1"}),
    );
    assert!(err && v["error"]["code"] == "not_permitted", "{v}");
    r.flynn_accepts("DV-2", Some("DV-1"));
    let v = r.ok("get", json!({"ids": ["DV-1"], "view": "full"}));
    assert_eq!(v["items"][0]["fields"]["screen_pin"], "cd".repeat(32));

    // a screen called like an SSH device is not that device set up again
    r.write(
        json!({"op": "create", "kind": "device", "fields": {"name": "bench", "addresses": ["bench.example"]}}),
        "k-create-bench-b",
    );
    r.ok("device", json!({"do": "accept", "device": "bench"}));
    r.screen("bench", "ef", "k-create-bench-tv");
    // bench is DV-3 and the screen called bench DV-4
    let e = r
        .core
        .tron
        .reader()
        .read(|v, _| flynnos_tron::device_accept::accept_ops(v, "DV-4", Some("DV-3")))
        .unwrap_err();
    assert_eq!(e.0, "conflict");
    assert!(e.1.contains("not the same device"), "{e:?}");
}

#[test]
fn a_closed_voided_or_retyped_record_is_no_way_around_flynns_yes() {
    let r = rig();
    let tv = |extra: Value| {
        let mut f = json!({"name": "tv", "reach": "screen", "state": "ready",
            "addresses": ["192.0.2.60"], "screen_pin": "ab".repeat(32),
            "ha_entity": "media_player.synthetic_tv"});
        for (k, v) in extra.as_object().unwrap() {
            f[k] = v.clone();
        }
        f
    };
    // created ready and closed in one batch
    r.refused_by_rc040(json!([
        {"op": "create", "kind": "device", "as": "$s", "fields": tv(json!({}))},
        {"op": "close", "id": "$s", "resolution": "done"}
    ]));
    // many at once
    r.refused_by_rc040(json!([{"op": "for_each", "values": ["a", "b"],
        "template": {"op": "create", "kind": "device", "fields": tv(json!({"name": "tv {value}"}))}}]));
    // closed first, then set ready while closed (a reopen would bring it back)
    r.screen("hall tv", "ab", "k-create-tv-a");
    r.write(
        json!({"op": "close", "id": "DV-1", "expected_version": r.v("DV-1"), "resolution": "done"}),
        "k-close-waiting-tv",
    );
    // a closed record cannot be changed at all: reopen it first
    r.refused_by(
        "is closed",
        json!([{"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
        "set": {"state": "ready"}}]),
    );
    r.write(
        json!({"op": "reopen", "id": "DV-1", "expected_version": r.v("DV-1")}),
        "k-reopen-waiting-tv",
    );
    // another kind turned into a ready screen
    let p = r.ok(
        "plan",
        json!({"ops": [{"op": "create", "kind": "service", "fields": {"name": "not a tv"}}]}),
    );
    let made = r.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-create-service"}),
    );
    let id = made["data"]["created_ids"][0]
        .as_str()
        .expect("an id")
        .to_owned();
    // a kind change stays within one id prefix, so no service becomes a device
    let mut set = tv(json!({}));
    set["kind"] = json!("device");
    r.refused_by(
        "id prefix",
        json!([{"op": "update", "id": id, "expected_version": r.v(&id), "set": set}]),
    );

    // Flynn's yes, then an agent takes it out of ready with a new pin;
    // undoing that would bring back a ready screen, so it is Flynn's too
    r.flynn_accepts("DV-1", None);
    let p = r.ok(
        "plan",
        json!({"ops": [{"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
            "set": {"state": "waiting", "screen_pin": "cd".repeat(32)}, "reason": "synthetic check"}]}),
    );
    let done = r.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-waits-new-pin"}),
    );
    let receipt = done["data"]["undo"]["receipt"].clone();
    assert!(receipt.is_string(), "{done}");
    let undo = json!({"op": "undo", "receipt": receipt, "reason": "synthetic check"});
    r.refused_by_rc040(json!([undo]));
    let v = r.ok("get", json!({"ids": ["DV-1"], "view": "full"}));
    assert_eq!(v["items"][0]["fields"]["state"], "waiting");
}

#[test]
fn a_devices_fields_fit_how_it_is_reached() {
    let r = rig();
    let pin = "ab".repeat(32);
    // a pin or a player on a device that is not a screen
    r.refused_by(
        "RC-041",
        json!([{"op": "create", "kind": "device", "fields": {"name": "bench", "screen_pin": pin}}]),
    );
    r.refused_by("RC-041", json!([{"op": "create", "kind": "device", "fields": {"name": "bench", "ha_entity": "media_player.synthetic_tv"}}]));
    // a login or host keys on a screen
    r.refused_by("RC-041", json!([{"op": "create", "kind": "device", "fields": {"name": "tv", "reach": "screen", "login": "claude"}}]));
    r.refused_by("RC-041", json!([{"op": "create", "kind": "device", "fields": {"name": "tv", "reach": "screen",
        "host_keys": ["ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINz+OM1EG/9vz8eeaDVf2WEmVEWQ2Ts4vcmuwQ0XO5Pl"]}}]));
    // turned into a screen with its login still set
    r.write(
        json!({"op": "create", "kind": "device", "fields": {"name": "bench", "login": "claude"}}),
        "k-create-bench-login",
    );
    r.refused_by(
        "RC-041",
        json!([{"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
        "set": {"reach": "screen", "screen_pin": pin, "ha_entity": "media_player.synthetic_tv"}}]),
    );
    // a ready screen without its pin or its player
    r.screen("hall tv", "ab", "k-create-tv-a");
    r.flynn_accepts("DV-2", None);
    r.refused_by(
        "RC-041",
        json!([{"op": "update", "id": "DV-2", "expected_version": r.v("DV-2"),
        "unset": ["ha_entity"]}]),
    );
    // out of ready, the same is fine
    r.write(
        json!({"op": "update", "id": "DV-2", "expected_version": r.v("DV-2"),
            "set": {"state": "waiting"}, "unset": ["ha_entity"]}),
        "k-tv-out-of-ready",
    );
}

#[test]
fn closing_reopening_voiding_and_undoing_leave_flynns_screen_as_it_was() {
    let r = rig();
    r.screen("hall tv", "ab", "k-create-tv-a");
    r.flynn_accepts("DV-1", None);
    // closed and reopened by an agent: the same ready screen
    r.write(
        json!({"op": "close", "id": "DV-1", "expected_version": r.v("DV-1"), "resolution": "done"}),
        "k-close-ready-tv",
    );
    // but not changed while closed (nothing closed is)
    r.refused_by(
        "is closed",
        json!([{"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
        "set": {"screen_pin": "cd".repeat(32)}}]),
    );
    r.write(
        json!({"op": "reopen", "id": "DV-1", "expected_version": r.v("DV-1")}),
        "k-reopen-ready-tv",
    );
    // a close undone
    let p = r.ok(
        "plan",
        json!({"ops": [{"op": "close", "id": "DV-1", "expected_version": r.v("DV-1"), "resolution": "done", "reason": "synthetic check"}]}),
    );
    let done = r.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-close-again-tv"}),
    );
    let receipt = done["data"]["undo"]["receipt"].clone();
    assert!(receipt.is_string(), "{done}");
    let undo = json!({"op": "undo", "receipt": receipt, "reason": "synthetic check"});
    let p = r.ok("plan", json!({"ops": [undo]}));
    r.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-undo-close-tv"}),
    );
    let l = r.ok("device", json!({"do": "list"}));
    assert_eq!(
        (&l["count"], &l["devices"][0]["state"]),
        (&json!(1), &json!("ready")),
        "open and ready again: {l}"
    );
    // turned into another kind: refused (a kind change stays within one id prefix)
    r.refused_by(
        "id prefix",
        json!([{"op": "update", "id": "DV-1", "expected_version": r.v("DV-1"),
            "set": {"kind": "service"}}]),
    );
    // voided: allowed, it leaves the list
    r.write(
        json!({"op": "void", "id": "DV-1", "expected_version": r.v("DV-1"), "reason": "gone"}),
        "k-void-ready-tv",
    );
    let l = r.ok("device", json!({"do": "list"}));
    assert_eq!(l["count"], 0, "{l}");
}

/// FT-802: a check waits for the end as a run does (wait_s 0 only looks),
/// and the brief names the caller's own jobs, running and recently ended.
#[test]
fn a_check_waits_and_the_brief_names_your_own_jobs() {
    let r = rig();
    r.ready();
    r.says("hydrap0id running - 0 0 0 0\n");
    assert_eq!(r.ok("device", run("bench"))["state"], "running");
    r.fake.got.lock().unwrap().clear();
    for (args, want) in [
        (json!({"do": "check", "job": "J-1"}), "check J-1 30 0 28384"),
        (
            json!({"do": "check", "job": "J-1", "wait_s": 0}),
            "check J-1 0 0 28384",
        ),
        (
            json!({"do": "check", "job": "J-1", "wait_s": 45}),
            "check J-1 45 0 28384",
        ),
    ] {
        assert_eq!(r.ok("device", args)["state"], "running");
        let got = r.fake.got.lock().unwrap().pop().unwrap().0;
        assert_eq!(got, want);
    }
    // a second job by desk-a ends with code 3; one by desk-b is not desk-a's
    r.says("hydrap0id done 3 0 0 0 0\n");
    assert_eq!(r.ok("device", run("bench"))["exit"], 3);
    let (v, err) = r.call(&common::agent("desk-b"), "device", run("bench"));
    assert!(!err, "{v}");

    let (b, _) = r.call(&common::agent("desk-a"), "brief", json!({}));
    let mine = &b["devices"]["your_jobs"];
    assert_eq!(mine.as_array().map(Vec::len), Some(2), "{b}");
    assert_eq!(
        (&mine[0]["device"], &mine[0]["state"], &mine[0]["exit"]),
        (&json!("DV-1"), &json!("done"), &json!(3)),
        "{mine}"
    );
    assert_eq!(
        (&mine[1]["job"], &mine[1]["device"], &mine[1]["state"]),
        (&json!("J-1"), &json!("DV-1"), &json!("running")),
        "{mine}"
    );
    assert_eq!(mine[1]["exit"], Value::Null);
    assert!(mine[1]["age"].as_str().unwrap().ends_with('s'), "{mine}");
    assert!(
        b["devices"]["your_jobs_use"]
            .as_str()
            .unwrap()
            .contains("wait_s")
    );
    // a day on, the ended job is gone and the running one stays; after the
    // device dropped it (14 days), that one is gone too
    r.clock.advance(25 * 3600 * 1000);
    let (b, _) = r.call(&common::agent("desk-a"), "brief", json!({}));
    let mine = &b["devices"]["your_jobs"];
    assert_eq!(mine.as_array().map(Vec::len), Some(1), "{b}");
    // FT-883: a day is past its hour's limit: the device ended it by now
    assert_eq!(mine[0]["state"], "past_limit", "{mine}");
    assert!(mine[0]["age"].as_str().unwrap().ends_with('d'), "{mine}");
    r.clock.advance(14 * 24 * 3600 * 1000);
    let (b, _) = r.call(&common::agent("desk-a"), "brief", json!({}));
    assert!(b["devices"].get("your_jobs").is_none(), "{b}");
}

/// FT-1613: job numbers repeat after a ledger restore, so the device is also
/// told when the job was written down, the same on every call about it.
#[test]
fn every_call_about_a_job_says_when_it_was_written_down() {
    let r = rig();
    r.ready();
    r.says("hydrap0id running - 0 0 0 0\n");
    r.ok("device", run("bench"));
    r.ok("device", json!({"do": "check", "job": "J-1"}));
    r.ok("device", json!({"do": "stop", "job": "J-1"}));
    let lines = r.fake.lines.lock().unwrap().clone();
    let stamps: Vec<&str> = lines
        .iter()
        .map(|l| l.strip_prefix("sh -c 'T=").unwrap().lines().next().unwrap())
        .collect();
    assert_eq!(stamps.len(), 3);
    assert!(stamps[0].parse::<u64>().unwrap() >= 1_796_472_000_000);
    assert!(stamps.iter().all(|s| *s == stamps[0]), "{stamps:?}");
}

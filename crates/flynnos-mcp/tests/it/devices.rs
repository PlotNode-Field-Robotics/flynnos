//! The device hub through MCP: `get @devices`, `get @device/<id>` (devices.md
//! §5.1) and the `devices:read` scope on them.

use disc_store_file::MemStore;
use flynnos_auth::ScopeSet;
use flynnos_devices::fake::FakeDevice;
use flynnos_devices::{Hub, NoCredentials, parse_devices};
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

const CFG: &str = r#"
[[device]]
id = "lab"
plugin = "fake"
[device.native]
credential = "fake.token"
[device.ssh]
host = "lab.example"
"#;

fn hub_of(fake: FakeDevice) -> Arc<Hub> {
    Arc::new(
        Hub::new(
            vec![Arc::new(fake)],
            parse_devices(CFG).unwrap(),
            Arc::new(NoCredentials),
        )
        .unwrap(),
    )
}

fn core(with_devices: bool) -> Core<MemStore> {
    let hub = hub_of(FakeDevice::new());
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig {
            devices: with_devices.then(|| hub.clone()),
            ..TronConfig::default()
        },
        Arc::new(ManualClock::new(10_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let c = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    );
    if !with_devices {
        return c;
    }
    c.with_devices(hub)
}

fn core_with(hub: Arc<Hub>) -> Core<MemStore> {
    core_on(MemStore::new(), hub)
}

fn core_on<S: disc::Store + Send + 'static>(store: S, hub: Arc<Hub>) -> Core<S>
where
    S::Error: std::fmt::Debug,
{
    let tron = Tron::boot(
        store,
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig {
            devices: Some(hub.clone()),
            ..TronConfig::default()
        },
        Arc::new(ManualClock::new(10_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
    .with_devices(hub)
}

fn get(c: &Core<MemStore>, ids: Value, who: &Ident) -> (Value, bool) {
    let r = c.call("get", json!({"ids": ids}).as_object().cloned(), who);
    (
        r.structured_content.unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
    )
}

fn remote(scopes: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "remote-claude".into(),
            session: "g0123456789ab.s1".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: Some(ScopeSet::parse(scopes).unwrap()),
    }
}

#[test]
fn the_registries_are_read_with_get() {
    let c = core(true);
    let local = Ident::default();
    let (sc, err) = get(
        &c,
        json!(["@devices", "@device/lab", "@device/lab/ops/fake.config.set"]),
        &local,
    );
    assert!(!err, "{sc}");
    assert_eq!(sc["items"][0]["id"], "@devices");
    assert_eq!(sc["items"][0]["kind"], "registry");
    assert_eq!(sc["items"][0]["fields"]["devices"][0]["id"], "lab");
    assert_eq!(sc["items"][1]["fields"]["plugin"], "fake");
    assert_eq!(sc["items"][2]["fields"]["risk"], "R1");
    // fields picks top-level keys, as for @system
    let r = c.call(
        "get",
        json!({"ids": ["@devices"], "fields": ["count"]})
            .as_object()
            .cloned(),
        &local,
    );
    let f = &r.structured_content.unwrap()["items"][0]["fields"];
    assert_eq!(f.as_object().unwrap().len(), 1);
}

#[test]
fn a_box_with_no_hub_lists_none_and_an_unknown_device_says_missing() {
    // FT-606: no hub is an empty list that says why, never not_found
    let (sc, err) = get(&core(false), json!(["@devices"]), &Ident::default());
    assert!(!err, "{sc}");
    let f = &sc["items"][0]["fields"];
    assert_eq!(f["count"], 0, "{sc}");
    assert_eq!(f["devices"], json!([]), "{sc}");
    assert_eq!(f["configured"], false, "{sc}");
    assert!(f["why"].is_string(), "{sc}");
    assert!(sc.get("not_found").is_none(), "{sc}");
    let (sc, _) = get(&core(true), json!(["@device/zzz"]), &Ident::default());
    assert_eq!(sc["error"]["not_found"][0], "@device/zzz");
}

#[test]
fn a_remote_caller_needs_devices_read_to_read_the_registry() {
    let c = core(true);
    let (sc, err) = get(&c, json!(["@devices"]), &remote("flynnos:read"));
    assert!(err);
    assert_eq!(sc["error"]["code"], "not_permitted");
    assert_eq!(sc["error"]["needs_scope"], "devices:read");
    let next = sc["error"]["legal_next"].to_string();
    assert!(next.contains("devices:read"), "{next}");
    assert!(next.contains("grants approve"), "{next}");
    assert_eq!(sc["error"]["legal_next"][0]["owner_only"], true);
    assert!(!next.contains("\"brief\""), "{next}");
    let (sc, err) = get(
        &c,
        json!(["@device/lab"]),
        &remote("flynnos:read devices:read"),
    );
    assert!(!err, "{sc}");
    // ordinary reads are unaffected
    let (_, err) = get(&c, json!(["@logs"]), &remote("flynnos:read"));
    assert!(!err);
}

fn local() -> Ident {
    Ident::local(Some(Actor {
        agent: "claude".into(),
        session: "s1".into(),
    }))
}

fn call(c: &Core<MemStore>, tool: &str, args: Value, who: &Ident) -> (Value, bool) {
    let r = c.call(tool, args.as_object().cloned(), who);
    (
        r.structured_content.unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
    )
}

fn set_op(v: &str) -> Value {
    json!({"op": "device", "device": "lab", "action": "fake.config.set",
        "args": {"key": "mode", "value": v}, "why": "test"})
}

#[test]
fn a_device_plan_is_previewed_then_applied() {
    let c = core(true);
    let who = local();
    let (p, err) = call(&c, "plan", json!({"ops": [set_op("eco")]}), &who);
    assert!(!err, "{p}");
    assert_eq!(p["guarantee"], "in_order_stop_on_error");
    assert_eq!(p["steps"][0]["risk"], "R1");
    assert_eq!(p["steps"][0]["details"]["to"], "eco");
    let next = &p["next_call"]["arguments"];
    let (a, err) = call(&c, "apply", next.clone(), &who);
    assert!(!err, "{a}");
    assert_eq!(a["mws"]["outcome"], "applied");
    assert_eq!(a["mws"]["steps"][0]["outcome"], "applied");
    assert!(
        a["mws"]["steps"][0]["receipt"]
            .as_str()
            .unwrap()
            .starts_with("rc-")
    );
    // the same key again replays, with no second run
    let (r, err) = call(&c, "apply", next.clone(), &who);
    assert!(!err, "{r}");
    assert_eq!(r["mws"]["replayed"], true);
}

#[test]
fn a_failed_device_op_is_an_error_result_that_says_where_it_stopped() {
    let c = core(true);
    let who = local();
    let r = json!({"op": "device", "device": "lab", "action": "fake.service.restart", "args": {}, "why": "t"});
    let (p, _) = call(&c, "plan", json!({"ops": [r.clone(), r]}), &who);
    let (a, err) = call(&c, "apply", p["next_call"]["arguments"].clone(), &who);
    assert!(err, "{a}");
    assert_eq!(a["mws"]["outcome"], "partially_applied");
    assert_eq!(a["mws"]["steps"][1]["code"], "too_many");
}

/// A device whose writes end with the code named in `args.fail`.
struct FailingDevice(Vec<flynnos_devices::OpSpec>);

impl flynnos_devices::DevicePlugin for FailingDevice {
    fn kind(&self) -> &'static str {
        "failing"
    }
    fn doors(&self) -> &[flynnos_devices::DoorSpec] {
        &[flynnos_devices::DoorSpec {
            door: flynnos_devices::Door::Native,
            via: "http",
        }]
    }
    fn ops(&self) -> &[flynnos_devices::OpSpec] {
        &self.0
    }
    fn preview(
        &self,
        _: &flynnos_devices::Ctx<'_>,
        _: &flynnos_devices::OpSpec,
        _: &Value,
    ) -> Result<flynnos_devices::Preview, flynnos_devices::Problem> {
        Ok(flynnos_devices::Preview {
            summary: "set".into(),
            details: json!({}),
        })
    }
    fn run(
        &self,
        _: &flynnos_devices::Ctx<'_>,
        _: &flynnos_devices::OpSpec,
        args: &Value,
    ) -> Result<flynnos_devices::Outcome, flynnos_devices::Problem> {
        match args["fail"].as_str() {
            Some("timeout") => Err(flynnos_devices::Problem::new(
                "timeout",
                "no answer in time",
            )),
            Some("server stops") => panic!("the server stops here"),
            Some(_) => Err(flynnos_devices::Problem::new("unavailable", "it said no")),
            None => Ok(flynnos_devices::Outcome {
                summary: "set".into(),
                data: Value::Null,
                snapshot: None,
            }),
        }
    }
}

fn failing_op(fail: Value) -> Value {
    json!({"op": "device", "device": "lab", "action": "failing.config.set",
        "args": {"fail": fail}, "why": "test"})
}

fn failing_hub() -> Arc<Hub> {
    let spec = flynnos_devices::OpSpec::new(
        "failing.config.set",
        flynnos_devices::Door::Native,
        flynnos_devices::Risk::R1Config,
        "Set, or fail",
    )
    .args(json!({"type": "object", "properties": {"fail": {}}}));
    let cfg = "[[device]]\nid = \"lab\"\nplugin = \"failing\"\n[device.native]\n";
    let hub = Hub::new(
        vec![Arc::new(FailingDevice(vec![spec]))],
        parse_devices(cfg).unwrap(),
        Arc::new(NoCredentials),
    );
    Arc::new(hub.unwrap())
}

/// `apply`: the structured answer, whether it is an error, and its words.
fn apply<S: disc::Store + Send + 'static>(
    c: &Core<S>,
    args: &Value,
    who: &Ident,
) -> (Value, bool, String)
where
    S::Error: std::fmt::Debug,
{
    let r = c.call("apply", args.as_object().cloned(), who);
    let said = serde_json::to_string(&r.content).unwrap();
    (
        r.structured_content.unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
        said,
    )
}

/// FT-1502: a retry with the same key gives the first outcome, so a change
/// that failed or timed out is never called applied.
#[test]
fn a_retry_of_a_failed_change_says_it_failed_again() {
    let who = local();
    let op = failing_op;
    for (ops, outcome, code) in [
        (json!([op(json!("error"))]), "not_applied", "unavailable"),
        (json!([op(json!("timeout"))]), "unknown", "timeout"),
        (
            json!([op(json!(null)), op(json!("timeout"))]),
            "unknown",
            "timeout",
        ),
        (
            json!([op(json!(null)), op(json!("error"))]),
            "partially_applied",
            "unavailable",
        ),
    ] {
        let c = core_with(failing_hub());
        let (p, err) = call(&c, "plan", json!({"ops": ops}), &who);
        assert!(!err, "{p}");
        let next = p["next_call"]["arguments"].clone();
        let (first, err, said) = apply(&c, &next, &who);
        assert!(err, "{first}");
        assert_eq!(first["mws"]["outcome"], outcome, "{first}");
        let (again, err, said_again) = apply(&c, &next, &who);
        assert!(err, "{again}");
        assert_eq!(again["mws"]["replayed"], true, "{again}");
        for k in ["outcome", "applied_count", "total", "steps", "repeat"] {
            assert_eq!(again["mws"][k], first["mws"][k], "{k}: {again}");
        }
        let last = again["mws"]["steps"].as_array().unwrap().last().unwrap();
        let timed_out = code == "timeout";
        let how = if timed_out { "unknown" } else { "failed" };
        assert_eq!(last["outcome"], how, "{again}");
        // a change that may have run is never offered for a new plan
        for text in [said, said_again] {
            assert_eq!(
                text.contains("check the device before trying again"),
                timed_out,
                "{text}"
            );
            assert_eq!(
                text.contains("plan again with a new key"),
                !timed_out,
                "{text}"
            );
        }
        assert_eq!(last["code"], code, "{again}");
    }
}

/// The server stops while a change runs: its intent is in the ledger, its
/// outcome and the key are not. After the restart a retry, with any key, must
/// not hear that nothing was done.
#[test]
fn a_retry_after_a_restart_in_the_middle_of_a_change_says_it_may_have_run() {
    use disc_store_file::{FileStore, Recovery, SyncPolicy};
    let dir = std::env::temp_dir().join(format!("flynnos-mcp-devstop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ledger.disc");
    let file = || FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap();
    let who = local();
    let mut next = {
        let c = core_on(file(), failing_hub());
        let ops = json!([
            failing_op(json!(null)),
            failing_op(json!("server stops")),
            failing_op(json!(null))
        ]);
        let args = json!({"ops": ops});
        let p = c.call("plan", args.as_object().cloned(), &who);
        let next = p.structured_content.unwrap()["next_call"]["arguments"].clone();
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| apply(&c, &next, &who)));
        assert!(run.is_err());
        next
    };
    let c = core_on(file(), failing_hub());
    for key in [None, Some("another-key-1")] {
        if let Some(k) = key {
            next["idempotency_key"] = json!(k);
        }
        let (a, err, said) = apply(&c, &next, &who);
        assert!(err, "{a}");
        assert_eq!(a["mws"]["outcome"], "unknown", "{a}");
        assert_eq!(a["mws"]["applied_count"], 1, "{a}");
        assert_eq!(a["mws"]["total"], 3, "{a}");
        assert_eq!(a["mws"]["steps"][0]["outcome"], "applied", "{a}");
        assert_eq!(a["mws"]["steps"][1]["outcome"], "unknown", "{a}");
        assert!(
            said.contains("check the device before trying again"),
            "{said}"
        );
        assert!(!said.contains("nothing was"), "{said}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// FT-1502: a call refused before any record was written has no receipt; its
/// retry still hears why.
#[test]
fn a_retry_of_a_change_on_a_held_device_says_locked_again() {
    let hub = hub_of(FakeDevice::new());
    let c = core_with(hub.clone());
    let who = local();
    let (p, _) = call(&c, "plan", json!({"ops": [set_op("eco")]}), &who);
    let next = p["next_call"]["arguments"].clone();
    let held = hub
        .holds()
        .acquire("lab", "someone-else", 10_000_000, 600_000)
        .unwrap();
    let (first, _) = call(&c, "apply", next.clone(), &who);
    assert_eq!(first["mws"]["steps"][0]["code"], "locked", "{first}");
    drop(held);
    let (again, err) = call(&c, "apply", next, &who);
    assert!(err, "{again}");
    assert_eq!(again["mws"]["outcome"], "not_applied", "{again}");
    assert_eq!(again["mws"]["steps"], first["mws"]["steps"], "{again}");
}

#[test]
fn reads_apply_without_a_plan_and_writes_do_not() {
    let c = core(true);
    let who = local();
    let read = json!({"op": "device", "device": "lab", "action": "fake.status.get", "why": "look"});
    let (a, err) = call(
        &c,
        "apply",
        json!({"ops": [read], "idempotency_key": "k-read-1"}),
        &who,
    );
    assert!(!err, "{a}");
    assert_eq!(
        a["mws"]["steps"][0]["data"]["status"]["untrusted_device_data"],
        true
    );
    let (a, err) = call(
        &c,
        "apply",
        json!({"ops": [set_op("x")], "idempotency_key": "k-write-1"}),
        &who,
    );
    assert!(err);
    assert_eq!(a["mws"]["code"], "not_supported");
}

#[test]
fn device_scopes_are_checked_per_op_type_for_remote_callers() {
    let c = core(true);
    // flynnos scopes alone do not reach devices
    let (p, err) = call(
        &c,
        "plan",
        json!({"ops": [set_op("a")]}),
        &remote("flynnos:read flynnos:write"),
    );
    assert!(err);
    assert_eq!(p["error"]["problems"][0]["code"], "not_permitted");
    // devices:read plans reads, not writes
    let ro = remote("flynnos:read flynnos:write devices:read");
    let read = json!({"op": "device", "device": "lab", "action": "fake.status.get", "why": "look"});
    assert!(!call(&c, "plan", json!({"ops": [read]}), &ro).1);
    let (p, err) = call(&c, "plan", json!({"ops": [set_op("a")]}), &ro);
    assert!(err);
    assert!(
        p["error"]["problems"][0]["message"]
            .as_str()
            .unwrap()
            .contains("devices:write")
    );
    // with devices:write it plans and applies
    let rw = remote("flynnos:read flynnos:write devices:read devices:write");
    let (p, err) = call(&c, "plan", json!({"ops": [set_op("a")]}), &rw);
    assert!(!err, "{p}");
    let (a, err) = call(&c, "apply", p["next_call"]["arguments"].clone(), &rw);
    assert!(!err, "{a}");
}

#[test]
fn item_plans_and_device_plans_do_not_mix() {
    let c = core(true);
    let who = local();
    let mixed = json!({"ops": [set_op("a"), {"op": "tag", "id": "FT-1", "add": ["x"]}]});
    let (p, err) = call(&c, "plan", mixed, &who);
    assert!(err);
    assert_eq!(p["error"]["problems"][0]["path"], "/ops/1/op");
    // an item plan still works on the same box
    let (p, err) = call(
        &c,
        "plan",
        json!({"ops": [{"op":"create","kind":"epic","as":"$e","fields":{"title":"x"}}]}),
        &who,
    );
    assert!(!err, "{p}");
}

#[test]
fn the_registry_reads_of_a_hundred_op_device_fit_the_token_budget() {
    use flynnos_mcp::budget::estimate_tokens;
    let hub = hub_of(FakeDevice::new().with_bulk_ops(100));
    let tokens = |id: &str| estimate_tokens(&hub.read(id).unwrap().to_string());
    let (list, one, ops, full) = (
        tokens("@devices"),
        tokens("@device/lab"),
        tokens("@device/lab/ops"),
        tokens("@device/lab/ops/fake.config.set"),
    );
    eprintln!("@devices {list}, @device/lab {one}, ops {ops}, one op {full}");
    assert!(list <= 250, "@devices {list}");
    assert!(one <= 450, "@device/<id> {one}");
    assert!(ops <= 6_000, "ops catalogue {ops}");
    assert!(full <= 400, "one op {full}");
}

#[test]
fn ft1913_a_device_write_record_carries_the_model() {
    use flynnos_sextant::{MemOpStore, Sextant, SextantConfig};
    let clock = Arc::new(ManualClock::new(10_000_000));
    let sx = Arc::new(
        Sextant::open(
            Box::new(MemOpStore::new(clock.clone())),
            clock,
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap(),
    );
    let c = core(true).with_sextant(sx);
    let who = local();
    let (b, err) = call(
        &c,
        "brief",
        json!({"mode": "session", "model": "test-model-1"}),
        &who,
    );
    assert!(!err, "{b}");
    let s = b["session"].clone();
    let (p, err) = call(
        &c,
        "plan",
        json!({"ops": [set_op("eco")], "session": s}),
        &who,
    );
    assert!(!err, "{p}");
    let mut next = p["next_call"]["arguments"].clone();
    next["session"] = s.clone();
    let (a, err) = call(&c, "apply", next, &who);
    assert!(!err, "{a}");
    let rc = a["mws"]["steps"][0]["receipt"].clone();
    let (got, err) = call(&c, "get", json!({"ids": [rc], "session": s}), &who);
    assert!(!err, "{got}");
    assert_eq!(got["items"][0]["model"], "test-model-1", "{got}");
}

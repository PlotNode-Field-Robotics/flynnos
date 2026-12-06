//! `device` ops in plan and apply (docs/design/devices.md §5.2): scopes per
//! op type, intent and outcome records in DISC, holds and fences, stop at
//! the first failure, keys and fences across a restart.

use disc_store_file::{FileStore, MemStore, Recovery, SyncPolicy};
use flynnos_devices::fake::FakeDevice;
use flynnos_devices::{Grant, Hub, NoCredentials, parse_devices};
use flynnos_items::store::CounterRng;
use flynnos_items::{ManualClock, TestSchema};
use flynnos_tron::{DeviceApplyErr, Done, Plugins, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

const CFG: &str = r#"
[[device]]
id = "lab"
plugin = "fake"
[device.native]
[device.ssh]
host = "lab.example"

[[device]]
id = "two"
plugin = "fake"
[device.native]
"#;

fn hub() -> (Arc<FakeDevice>, Arc<Hub>) {
    let fake = Arc::new(FakeDevice::new());
    let hub = Hub::new(
        vec![fake.clone()],
        parse_devices(CFG).unwrap(),
        Arc::new(NoCredentials),
    )
    .unwrap();
    (fake, Arc::new(hub))
}

fn boot<S: disc::Store>(s: S, hub: Option<Arc<Hub>>) -> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    Tron::boot(
        s,
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig {
            owner_verifier: None,
            exporter: None,
            devices: hub,
        },
        Arc::new(ManualClock::new(1_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
}

fn me() -> Principal {
    Principal::mcp("claude", "s1")
}

fn dev(device: &str, action: &str, args: Value) -> Value {
    json!({"op": "device", "device": device, "action": action, "args": args, "why": "test"})
}

fn set(key: &str, value: &str) -> Value {
    dev(
        "lab",
        "fake.config.set",
        json!({"key": key, "value": value}),
    )
}

fn applied<T: std::fmt::Debug>(d: Done<T>) -> T {
    match d {
        Done::Applied(t) => t,
        other => panic!("{other:?}"),
    }
}

fn actions<S: disc::Store>(t: &Tron<S>) -> Vec<(String, String, String, Option<bool>, u64)>
where
    S::Error: std::fmt::Debug,
{
    t.reader().read(|v, _| {
        v.device_actions
            .values()
            .map(|a| {
                (
                    a.rec.phase.clone(),
                    a.rec.device.clone(),
                    a.rec.action.clone(),
                    a.rec.ok,
                    a.rec.fence,
                )
            })
            .collect()
    })
}

#[test]
fn a_write_records_intent_then_outcome_with_the_snapshot_and_a_fence() {
    let (fake, h) = hub();
    let t = boot(MemStore::new(), Some(h));
    let p = t
        .plan_devices(&me(), &Grant::all(), &json!([set("mode", "eco")]))
        .unwrap();
    assert_eq!(p.steps[0]["risk"], "R1");
    assert_eq!(p.steps[0]["scope"], "devices:write");
    assert_eq!(p.steps[0]["details"]["to"], "eco");
    assert!(t.is_device_plan(p.n));
    // nothing ran at plan time
    assert!(fake.ran().is_empty() && actions(&t).is_empty());
    let a = applied(t.apply_devices(&me(), &Grant::all(), p.n, "k1").unwrap());
    assert!(a.ok());
    assert!(!t.is_device_plan(p.n));
    assert_eq!(fake.value("lab", "mode").as_deref(), Some("eco"));
    let acts = actions(&t);
    assert_eq!(acts.len(), 2);
    assert_eq!((acts[0].0.as_str(), acts[0].3), ("intent", None));
    assert_eq!((acts[1].0.as_str(), acts[1].3), ("outcome", Some(true)));
    assert_eq!(acts[0].4, 1);
    t.reader().read(|v, _| {
        let o = &v.device_actions[&2].rec;
        assert_eq!(o.intent, Some(1));
        assert_eq!(o.snapshot.as_ref().unwrap()["wrote"], "eco");
        assert_eq!(o.args.as_ref().unwrap()["value"], "eco");
        assert_eq!(o.why, "test");
        assert_eq!(o.hold, "dh-lab-1");
    });
    // the result is the last record's receipt, and the hold is free again
    assert!(a.last_receipt.is_some());
    assert!(a.results[0].data.is_null() || a.results[0].data.is_object());
    // the next write on the device gets the next fence
    let p = t
        .plan_devices(&me(), &Grant::all(), &json!([set("mode", "fast")]))
        .unwrap();
    applied(t.apply_devices(&me(), &Grant::all(), p.n, "k2").unwrap());
    assert_eq!(actions(&t).last().unwrap().4, 2);
}

#[test]
fn scopes_are_judged_per_op_type_at_plan_and_again_at_apply() {
    let (fake, h) = hub();
    let t = boot(MemStore::new(), Some(h));
    let read = Grant {
        read: true,
        ..Grant::none()
    };
    // a read-only grant plans a read but not a write
    assert!(
        t.plan_devices(
            &me(),
            &read,
            &json!([dev("lab", "fake.status.get", json!({}))])
        )
        .is_ok()
    );
    let e = t
        .plan_devices(&me(), &read, &json!([set("a", "b")]))
        .unwrap_err();
    assert_eq!(e.problems[0].code, "not_permitted");
    assert_eq!(e.problems[0].path, "/ops/0/action");
    // a plan made with the write scope, applied with a narrower grant: nothing runs
    let p = t
        .plan_devices(&me(), &Grant::all(), &json!([set("a", "b")]))
        .unwrap();
    match t.apply_devices(&me(), &read, p.n, "k").unwrap_err() {
        DeviceApplyErr::Refused(r) => assert_eq!(r.problems[0].code, "not_permitted"),
        other => panic!("{other:?}"),
    }
    assert!(fake.ran().is_empty() && actions(&t).is_empty());
    // the plan was not used up by the refusal
    assert!(t.is_device_plan(p.n));
    applied(t.apply_devices(&me(), &Grant::all(), p.n, "k").unwrap());
}

#[test]
fn a_plan_is_all_device_ops_and_needs_a_hub_and_a_reason() {
    let (_, h) = hub();
    let t = boot(MemStore::new(), Some(h));
    let mixed = json!([set("a", "b"), {"op": "tag", "id": "FT-1", "add": ["x"]}]);
    let e = t.plan_devices(&me(), &Grant::all(), &mixed).unwrap_err();
    assert_eq!(e.problems[0].path, "/ops/1/op");
    assert_eq!(e.problems[0].code, "not_supported");
    let mut no_why = set("a", "b");
    no_why.as_object_mut().unwrap().remove("why");
    let e = t
        .plan_devices(&me(), &Grant::all(), &json!([no_why]))
        .unwrap_err();
    assert_eq!(e.problems[0].path, "/ops/0/why");
    let mut extra = set("a", "b");
    extra["surprise"] = json!(1);
    let e = t
        .plan_devices(&me(), &Grant::all(), &json!([extra]))
        .unwrap_err();
    assert_eq!(e.problems[0].path, "/ops/0/surprise");
    // all problems at once
    let e = t
        .plan_devices(
            &me(),
            &Grant::all(),
            &json!([
                dev("zzz", "x.y", json!({})),
                set("k", "v"),
                dev("lab", "fake.nope", json!({}))
            ]),
        )
        .unwrap_err();
    assert_eq!(e.problems.len(), 2);
    // no hub: refused
    let bare = boot(MemStore::new(), None);
    let e = bare
        .plan_devices(&me(), &Grant::all(), &json!([set("a", "b")]))
        .unwrap_err();
    assert_eq!(e.problems[0].code, "not_supported");
    assert!(Tron::<MemStore>::is_device_batch(&mixed));
    assert!(!Tron::<MemStore>::is_device_batch(&json!([{"op": "tag"}])));
}

#[test]
fn a_plan_is_single_use_and_yours() {
    let (_, h) = hub();
    let t = boot(MemStore::new(), Some(h));
    let p = t
        .plan_devices(&me(), &Grant::all(), &json!([set("a", "b")]))
        .unwrap();
    let other = Principal::mcp("grok", "s9");
    assert!(matches!(
        t.apply_devices(&other, &Grant::all(), p.n, "k")
            .unwrap_err(),
        DeviceApplyErr::NotFound
    ));
    applied(t.apply_devices(&me(), &Grant::all(), p.n, "k").unwrap());
    assert!(matches!(
        t.apply_devices(&me(), &Grant::all(), p.n, "k2")
            .unwrap_err(),
        DeviceApplyErr::NotFound
    ));
}

#[test]
fn ops_run_in_order_and_stop_at_the_first_failure() {
    let (fake, h) = hub();
    let t = boot(MemStore::new(), Some(h));
    let restart = dev("lab", "fake.service.restart", json!({}));
    let p = t
        .plan_devices(
            &me(),
            &Grant::all(),
            &json!([set("a", "1"), restart.clone(), restart, set("a", "2")]),
        )
        .unwrap();
    assert!(p.flags[0].starts_with("R2"));
    assert_eq!(p.steps[1]["rate_limit_s"], 600);
    let a = applied(t.apply_devices(&me(), &Grant::all(), p.n, "k").unwrap());
    // the second restart is rate-limited: stop; the last set never runs
    assert!(!a.ok());
    assert_eq!(a.results.len(), 3);
    assert_eq!(a.results[2].code, Some("too_many"));
    assert_eq!(fake.value("lab", "a").as_deref(), Some("1"));
    // the failed op has an outcome record too
    let acts = actions(&t);
    assert_eq!(acts.last().unwrap().3, Some(false));
    assert_eq!(acts.len(), 6);
}

#[test]
fn a_held_device_refuses_the_write_and_logs_no_intent() {
    let (fake, h) = hub();
    let t = boot(MemStore::new(), Some(h.clone()));
    let p = t
        .plan_devices(&me(), &Grant::all(), &json!([set("a", "b")]))
        .unwrap();
    let held = h.holds().acquire("lab", "someone-else", 1_000).unwrap();
    let a = applied(t.apply_devices(&me(), &Grant::all(), p.n, "k").unwrap());
    assert_eq!(a.results[0].code, Some("locked"));
    assert!(fake.ran().is_empty() && actions(&t).is_empty());
    drop(held);
}

#[test]
fn a_secret_ops_arguments_are_never_recorded_and_device_text_is_marked() {
    let (_, h) = hub();
    let t = boot(MemStore::new(), Some(h));
    let p = t
        .plan_devices(
            &me(),
            &Grant::all(),
            &json!([dev("lab", "fake.token.rotate", json!({}))]),
        )
        .unwrap();
    assert!(p.flags.iter().any(|f| f.starts_with("R3")));
    applied(t.apply_devices(&me(), &Grant::all(), p.n, "k").unwrap());
    t.reader().read(|v, _| {
        for a in v.device_actions.values() {
            assert!(a.rec.args.is_none());
            assert_eq!(a.rec.args_hash.len(), 64);
        }
    });
    // a read applies inline, and the device's words come back marked
    let a = applied(
        t.apply_devices_inline(
            &me(),
            &Grant::all(),
            &json!([dev("lab", "fake.status.get", json!({}))]),
            "r1",
        )
        .unwrap(),
    );
    assert_eq!(a.results[0].data["status"]["untrusted_device_data"], true);
    // a write does not
    let e = t
        .apply_devices_inline(&me(), &Grant::all(), &json!([set("a", "b")]), "r2")
        .unwrap_err();
    match e {
        DeviceApplyErr::Refused(r) => assert_eq!(r.problems[0].code, "not_supported"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_key_replays_and_a_reused_key_is_refused() {
    let (fake, h) = hub();
    let t = boot(MemStore::new(), Some(h));
    let p = t
        .plan_devices(&me(), &Grant::all(), &json!([set("a", "b")]))
        .unwrap();
    let a = applied(t.apply_devices(&me(), &Grant::all(), p.n, "same").unwrap());
    let rc = a.last_receipt.unwrap();
    match t.apply_devices(&me(), &Grant::all(), p.n, "same").unwrap() {
        Done::Replay { rc: r, .. } => assert_eq!(r, rc),
        other => panic!("{other:?}"),
    }
    let p2 = t
        .plan_devices(&me(), &Grant::all(), &json!([set("a", "c")]))
        .unwrap();
    assert!(matches!(
        t.apply_devices(&me(), &Grant::all(), p2.n, "same").unwrap(),
        Done::Reused { .. }
    ));
    assert_eq!(fake.ran().len(), 1);
}

#[test]
fn keys_and_fences_survive_a_restart() {
    let dir = std::env::temp_dir().join(format!("flynnos-tron-dev-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ledger.disc");
    let _ = std::fs::remove_file(&path);
    let file = || FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap();
    let rc = {
        let (_, h) = hub();
        let t = boot(file(), Some(h));
        let p = t
            .plan_devices(&me(), &Grant::all(), &json!([set("a", "b")]))
            .unwrap();
        let a = applied(t.apply_devices(&me(), &Grant::all(), p.n, "once").unwrap());
        t.sync().unwrap();
        a.last_receipt.unwrap()
    };
    // a new process: a new hub whose fences start at zero, lifted from the ledger
    let (_, h) = hub();
    let t = boot(file(), Some(h));
    assert!(t.key_known_after_restart("claude", "once"));
    let before = actions(&t);
    assert_eq!(before.len(), 2);
    let p = t
        .plan_devices(&me(), &Grant::all(), &json!([set("a", "c")]))
        .unwrap();
    applied(t.apply_devices(&me(), &Grant::all(), p.n, "twice").unwrap());
    let after = actions(&t);
    assert_eq!(
        after.last().unwrap().4,
        2,
        "the fence went on from 1, not back to 1"
    );
    assert!(rc > 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_stored_secret_in_arguments_or_why_never_reaches_disc_or_the_plan() {
    use flynnos_devices::secrets::SecretStore;
    let dir = std::env::temp_dir().join(format!("flynnos-tron-mask-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = SecretStore::open(dir.join("v")).unwrap();
    store
        .add("lab.token", "token", "swordfish-0123456789")
        .unwrap();
    let fake = Arc::new(FakeDevice::new());
    let hub = Arc::new(
        Hub::new(
            vec![fake.clone()],
            parse_devices(CFG).unwrap(),
            Arc::new(store),
        )
        .unwrap(),
    );
    let t = boot(MemStore::new(), Some(hub));
    let mut op = set("k", "pw=swordfish-0123456789");
    op["why"] = json!("because swordfish-0123456789 said so");
    let p = t.plan_devices(&me(), &Grant::all(), &json!([op])).unwrap();
    assert!(!format!("{:?}", p.steps).contains("swordfish"));
    applied(t.apply_devices(&me(), &Grant::all(), p.n, "k1").unwrap());
    t.reader().read(|v, _| {
        assert!(!v.device_actions.is_empty());
        for a in v.device_actions.values() {
            let all = format!("{:?}", a.rec);
            assert!(!all.contains("swordfish"), "{all}");
        }
        let masked = v
            .device_actions
            .values()
            .any(|a| format!("{:?}", a.rec).contains("[masked]"));
        assert!(
            masked,
            "the masked text is recorded, so the record is not empty of it"
        );
    });
    let _ = std::fs::remove_dir_all(&dir);
}

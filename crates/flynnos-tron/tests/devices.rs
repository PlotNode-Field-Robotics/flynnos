//! `device` ops in plan and apply (docs/design/devices.md §5.2): scopes per
//! op type, intent and outcome records in DISC, holds and fences, stop at
//! the first failure, keys and fences across a restart.

use disc_store_file::{FileStore, MemStore, Recovery, SyncPolicy};
use flynnos_devices::fake::FakeDevice;
use flynnos_devices::{Grant, Hub, NoCredentials, parse_devices};
use flynnos_items::store::{CounterRng, Rng};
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
    t.reader().read_chain(|v, l| {
        let o = v.device_actions[&2].full_rec(l).unwrap();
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
    let held = h
        .holds()
        .acquire("lab", "someone-else", 1_000, 600_000)
        .unwrap();
    let a = applied(t.apply_devices(&me(), &Grant::all(), p.n, "k").unwrap());
    assert_eq!(a.results[0].code, Some("locked"));
    assert!(fake.ran().is_empty() && actions(&t).is_empty());
    drop(held);
}

#[test]
fn a_secret_op_is_refused_in_plan_and_device_text_is_marked() {
    let (fake, h) = hub();
    let t = boot(MemStore::new(), Some(h));
    let e = t
        .plan_devices(
            &me(),
            &Grant::all(),
            &json!([dev("lab", "fake.token.rotate", json!({}))]),
        )
        .unwrap_err();
    assert_eq!(e.problems[0].code, "not_supported");
    assert!(fake.ran().is_empty() && actions(&t).is_empty());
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
    // ... and a read leaves no hold and no record
    assert!(a.results[0].hold.is_none() && actions(&t).is_empty());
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
    t.reader().read_chain(|v, l| {
        assert!(!v.device_actions.is_empty());
        for a in v.device_actions.values() {
            let rec = a.full_rec(l).unwrap();
            let all = format!("{rec:?}");
            assert!(!all.contains("swordfish"), "{all}");
            // FT-1510: the hash is of what is written, so the ledger holds no
            // digest of a secret to guess against
            let written = rec.args.as_ref().expect("arguments are recorded");
            assert_eq!(rec.args_hash, flynnos_items::canon::hash_value(written));
        }
        let masked = v
            .device_actions
            .values()
            .any(|a| format!("{:?}", a.full_rec(l).unwrap()).contains("[masked]"));
        assert!(
            masked,
            "the masked text is recorded, so the record is not empty of it"
        );
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// A device whose one write waits until the test lets it end.
struct SlowDevice {
    ops: Vec<flynnos_devices::OpSpec>,
    started: std::sync::Mutex<std::sync::mpsc::Sender<()>>,
    end: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl flynnos_devices::DevicePlugin for SlowDevice {
    fn kind(&self) -> &'static str {
        "slow"
    }
    fn doors(&self) -> &[flynnos_devices::DoorSpec] {
        &[flynnos_devices::DoorSpec {
            door: flynnos_devices::Door::Native,
            via: "http",
        }]
    }
    fn ops(&self) -> &[flynnos_devices::OpSpec] {
        &self.ops
    }
    fn preview(
        &self,
        _: &flynnos_devices::Ctx<'_>,
        _: &flynnos_devices::OpSpec,
        _: &Value,
    ) -> Result<flynnos_devices::Preview, flynnos_devices::Problem> {
        Ok(flynnos_devices::Preview {
            summary: "wait".into(),
            details: json!({}),
        })
    }
    fn run(
        &self,
        _: &flynnos_devices::Ctx<'_>,
        _: &flynnos_devices::OpSpec,
        _: &Value,
    ) -> Result<flynnos_devices::Outcome, flynnos_devices::Problem> {
        self.started.lock().unwrap().send(()).unwrap();
        self.end.lock().unwrap().recv().unwrap();
        Ok(flynnos_devices::Outcome {
            summary: "waited".into(),
            data: json!({}),
            snapshot: None,
        })
    }
}

/// FT-1507: the plan is gone and the key not yet bound while the ops run; a
/// retry then must hear "in progress", never "no such plan".
#[test]
fn a_retry_while_the_change_runs_says_in_progress() {
    let (started_tx, started) = std::sync::mpsc::channel();
    let (end, end_rx) = std::sync::mpsc::channel();
    let slow = Arc::new(SlowDevice {
        ops: vec![flynnos_devices::OpSpec::new(
            "slow.config.set",
            flynnos_devices::Door::Native,
            flynnos_devices::Risk::R1Config,
            "Wait",
        )],
        started: std::sync::Mutex::new(started_tx),
        end: std::sync::Mutex::new(end_rx),
    });
    let cfg = "[[device]]\nid = \"lab\"\nplugin = \"slow\"\n[device.native]\n";
    let hub = Hub::new(
        vec![slow],
        parse_devices(cfg).unwrap(),
        Arc::new(NoCredentials),
    )
    .unwrap();
    let t = boot(MemStore::new(), Some(Arc::new(hub)));
    let op = json!([dev("lab", "slow.config.set", json!({}))]);
    let p = t.plan_devices(&me(), &Grant::all(), &op).unwrap();
    let p2 = t.plan_devices(&me(), &Grant::all(), &op).unwrap();
    let (retry, other_plan, first) = std::thread::scope(|s| {
        let run = s.spawn(|| t.apply_devices(&me(), &Grant::all(), p.n, "once"));
        started.recv().unwrap();
        assert!(t.is_device_apply(p.n));
        let retry = t.apply_devices(&me(), &Grant::all(), p.n, "once");
        // the same key on another plan does not start a second run
        let other_plan = t.apply_devices(&me(), &Grant::all(), p2.n, "once");
        end.send(()).unwrap();
        (retry, other_plan, run.join().unwrap())
    });
    match retry.unwrap_err() {
        DeviceApplyErr::InProgress { intents } => assert_eq!(intents, [1]),
        other => panic!("{other:?}"),
    }
    match other_plan.unwrap_err() {
        DeviceApplyErr::Refused(r) => {
            assert_eq!(r.problems[0].code, "idempotency_key_reused")
        }
        other => panic!("{other:?}"),
    }
    let rc = applied(first.unwrap()).last_receipt.unwrap();
    // once it is over, the same key replays it
    match t.apply_devices(&me(), &Grant::all(), p.n, "once").unwrap() {
        Done::Replay { rc: r, .. } => assert_eq!(r, rc),
        other => panic!("{other:?}"),
    }
}

/// A run cut short by a panic is neither "in progress" for ever nor "nothing
/// was done": the retry hears that the outcome is not known.
#[test]
fn a_retry_of_a_run_cut_short_says_the_outcome_is_not_known() {
    let (started_tx, _started) = std::sync::mpsc::channel();
    let (end, end_rx) = std::sync::mpsc::channel::<()>();
    drop(end); // the op's wait fails, so the plugin panics
    let slow = Arc::new(SlowDevice {
        ops: vec![flynnos_devices::OpSpec::new(
            "slow.config.set",
            flynnos_devices::Door::Native,
            flynnos_devices::Risk::R1Config,
            "Wait",
        )],
        started: std::sync::Mutex::new(started_tx),
        end: std::sync::Mutex::new(end_rx),
    });
    let cfg = "[[device]]\nid = \"lab\"\nplugin = \"slow\"\n[device.native]\n";
    let hub = Hub::new(
        vec![slow],
        parse_devices(cfg).unwrap(),
        Arc::new(NoCredentials),
    )
    .unwrap();
    let t = boot(MemStore::new(), Some(Arc::new(hub)));
    let op = json!([dev("lab", "slow.config.set", json!({}))]);
    let p = t.plan_devices(&me(), &Grant::all(), &op).unwrap();
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        t.apply_devices(&me(), &Grant::all(), p.n, "once")
    }));
    assert!(run.is_err());
    match t
        .apply_devices(&me(), &Grant::all(), p.n, "once")
        .unwrap_err()
    {
        DeviceApplyErr::Started(o) => {
            assert!(!o.known);
            assert_eq!((o.steps.len(), o.total), (1, 1));
            assert_eq!(o.steps[0]["outcome"], "unknown");
        }
        other => panic!("{other:?}"),
    }
}

/// FT-1502: the outcome of a failed call is also read from the ledger alone.
#[test]
fn a_failed_call_keeps_its_outcome_across_a_restart() {
    let dir = std::env::temp_dir().join(format!("flynnos-tron-devfail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ledger.disc");
    let file = || FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap();
    let restart = dev("lab", "fake.service.restart", json!({}));
    let (n, rc) = {
        let (_, h) = hub();
        let t = boot(file(), Some(h));
        let ops = json!([restart.clone(), restart, set("a", "b")]);
        let p = t.plan_devices(&me(), &Grant::all(), &ops).unwrap();
        let a = applied(t.apply_devices(&me(), &Grant::all(), p.n, "once").unwrap());
        assert!(!a.ok());
        t.sync().unwrap();
        (p.n, a.last_receipt.unwrap())
    };
    let (fake, h) = hub();
    let t = boot(file(), Some(h));
    match t.apply_devices(&me(), &Grant::all(), n, "once").unwrap() {
        Done::Replay { rc: r, .. } => assert_eq!(r, rc),
        other => panic!("{other:?}"),
    }
    let o = t.device_outcome(rc).unwrap();
    assert!(o.known);
    assert_eq!((o.steps.len(), o.total), (2, 3));
    assert_eq!(o.steps[0]["outcome"], "applied");
    assert_eq!(o.steps[1]["outcome"], "failed");
    assert_eq!(o.steps[1]["code"], "too_many");
    assert_eq!(o.steps[1]["index"], 1);
    assert!(fake.ran().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Plan numbers that count down, so the newest plan has the lowest one.
struct Falling(std::sync::atomic::AtomicU64);
impl Rng for Falling {
    fn fill(&self, buf: &mut [u8]) {
        let n = self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        for (b, x) in buf.iter_mut().rev().zip(n.to_be_bytes().iter().rev()) {
            *b = *x;
        }
    }
}

fn falling(clock: &Arc<ManualClock>, hub: Arc<Hub>) -> Tron<MemStore> {
    Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig {
            owner_verifier: None,
            exporter: None,
            devices: Some(hub),
        },
        clock.clone(),
        Arc::new(Falling(std::sync::atomic::AtomicU64::new(1_000_000))),
    )
    .unwrap()
}

/// A plan that writes `key`, made a millisecond after the last.
fn next_plan(t: &Tron<MemStore>, clock: &ManualClock, key: &str) -> u64 {
    clock.advance(1);
    t.plan_devices(&me(), &Grant::all(), &json!([set(key, "1")]))
        .unwrap()
        .n
}

#[test]
fn an_evicted_device_plan_is_the_oldest_and_its_apply_runs_nothing() {
    let (fake, h) = hub();
    let clock = Arc::new(ManualClock::new(1_000));
    let t = falling(&clock, h);
    // 32 are held: the 33rd makes room
    let n: Vec<u64> = (0..33)
        .map(|i| next_plan(&t, &clock, &format!("k{i}")))
        .collect();
    assert!(n.windows(2).all(|w| w[1] < w[0]), "newer numbers are lower");
    assert!(matches!(
        t.apply_devices(&me(), &Grant::all(), n[0], "evicted")
            .unwrap_err(),
        DeviceApplyErr::NotFound
    ));
    assert!(actions(&t).is_empty(), "nothing ran");
    assert_eq!(fake.value("lab", "k0"), None);
    for i in [1, 31, 32] {
        let key = format!("k{i}");
        applied(t.apply_devices(&me(), &Grant::all(), n[i], &key).unwrap());
        assert_eq!(fake.value("lab", &key).as_deref(), Some("1"));
    }
}

#[test]
fn an_expired_device_plan_makes_room_before_any_live_one() {
    let (fake, h) = hub();
    let clock = Arc::new(ManualClock::new(1_000));
    let t = falling(&clock, h);
    let first = next_plan(&t, &clock, "old");
    clock.advance(flynnos_tron::PLAN_TTL_MS / 2);
    let live: Vec<u64> = (0..31)
        .map(|i| next_plan(&t, &clock, &format!("k{i}")))
        .collect();
    clock.advance(flynnos_tron::PLAN_TTL_MS / 2);
    next_plan(&t, &clock, "new");
    assert!(matches!(
        t.apply_devices(&me(), &Grant::all(), first, "expired")
            .unwrap_err(),
        DeviceApplyErr::NotFound
    ));
    assert_eq!(fake.value("lab", "old"), None);
    applied(
        t.apply_devices(&me(), &Grant::all(), live[0], "oldest-live")
            .unwrap(),
    );
}

#[test]
fn a_full_device_plan_table_drops_by_creation_order_after_the_clock_steps_back() {
    let (fake, h) = hub();
    let clock = Arc::new(ManualClock::new(1_000_000));
    let t = falling(&clock, h);
    let mut n: Vec<u64> = (0..16)
        .map(|i| next_plan(&t, &clock, &format!("k{i}")))
        .collect();
    // the newer plans now expire before the older ones
    clock.advance(-60_000);
    n.extend((16..33).map(|i| next_plan(&t, &clock, &format!("k{i}"))));
    assert!(matches!(
        t.apply_devices(&me(), &Grant::all(), n[0], "evicted")
            .unwrap_err(),
        DeviceApplyErr::NotFound
    ));
    assert_eq!(fake.value("lab", "k0"), None);
    applied(
        t.apply_devices(&me(), &Grant::all(), n[16], "first-after-step")
            .unwrap(),
    );
}

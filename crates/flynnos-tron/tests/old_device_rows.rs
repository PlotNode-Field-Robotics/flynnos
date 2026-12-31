//! The read model keeps only the newest device actions whole (FT-1913): what
//! is asked about an older one, and what is written from it, is read back
//! from the ledger and is the same.

use disc_store_file::{FileStore, MemStore, Recovery, SyncPolicy};
use flynnos_devices::fake::FakeDevice;
use flynnos_devices::reach::{Carry, Machine, Raw, Reach};
use flynnos_devices::{Grant, Hub, NoCredentials, parse_devices};
use flynnos_items::TestSchema;
use flynnos_items::model::{DEVICE_FULL, DeviceActionRec};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_tron::interim::reach::Command;
use flynnos_tron::{DeviceApplyErr, Done, Plugins, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
        Arc::new(ManualClock::new(10_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
}

fn me() -> Principal {
    Principal::mcp("claude", "s1")
}

/// Enough newer device actions that every earlier one is trimmed. Returns the
/// newest one's number.
fn age<S: disc::Store>(t: &Tron<S>) -> u64
where
    S::Error: std::fmt::Debug,
{
    let mut newest = 0;
    for n in 0..DEVICE_FULL {
        newest = t
            .sent_intent(&me(), "DV-9", "shell.run", &format!("echo {n}"), "filler")
            .unwrap();
    }
    newest
}

fn is_trimmed<S: disc::Store>(t: &Tron<S>, no: u64) -> bool
where
    S::Error: std::fmt::Debug,
{
    t.reader().read(|v, _| v.device_actions[&no].trimmed())
}

/// The newest outcome the ledger holds for job `no`.
fn outcome_of<S: disc::Store>(t: &Tron<S>, no: u64) -> DeviceActionRec
where
    S::Error: std::fmt::Debug,
{
    t.reader().read_chain(|v, l| {
        v.device_actions
            .values()
            .rev()
            .find(|d| d.rec.phase == "outcome" && d.rec.intent == Some(no))
            .expect("an outcome")
            .full_rec(l)
            .unwrap()
    })
}

#[test]
fn regression_ft_1913_an_old_job_reads_the_same_after_it_is_trimmed() {
    let tron = boot(MemStore::new(), None);
    let no = tron
        .sent_intent(&me(), "DV-1", "shell.run", "echo synthetic", "a first look")
        .unwrap();
    tron.sent_outcome(&me(), no, Some(true), "it said synthetic");
    let before = tron.device_job(no).expect("a job");
    assert_eq!(before.command, "echo synthetic");
    assert_eq!(before.why, "a first look");
    assert_eq!(before.summary.as_deref(), Some("it said synthetic"));

    let newest = age(&tron);
    assert!(is_trimmed(&tron, no));
    assert!(!is_trimmed(&tron, newest));
    assert_eq!(tron.device_job(no), Some(before));
}

#[test]
fn regression_ft_1913_an_outcome_written_on_a_trimmed_intent_keeps_why() {
    let tron = boot(MemStore::new(), None);
    let no = tron
        .sent_intent(
            &me(),
            "DV-1",
            "shell.run",
            "echo synthetic",
            "a late answer",
        )
        .unwrap();
    age(&tron);
    assert!(is_trimmed(&tron, no));
    tron.sent_outcome(&me(), no, Some(true), "it said synthetic");
    let out = outcome_of(&tron, no);
    assert_eq!(out.why, "a late answer");
    assert_eq!(out.summary.as_deref(), Some("it said synthetic"));
    let job = tron.device_job(no).expect("a job");
    assert_eq!(job.command, "echo synthetic");
    assert_eq!(job.why, "a late answer");
}

/// A device that says the next answer.
struct Says(Mutex<&'static str>);

impl Carry for Says {
    fn answers(&self, _: &str, _: u16) -> bool {
        true
    }
    fn ssh(&self, _: &[String], _: &[u8], _: Duration) -> Result<Raw, String> {
        Ok(Raw {
            status: 0,
            stdout: self.0.lock().unwrap().as_bytes().to_vec(),
            stderr: String::new(),
        })
    }
}

#[test]
fn regression_ft_1913_a_check_and_a_restart_of_a_trimmed_job_keep_why() {
    let tron = boot(MemStore::new(), None);
    let says = Arc::new(Says(Mutex::new("hydrap0id running - 0 0 0 0\n")));
    let reach = Reach::with_carry(std::path::Path::new("/nowhere"), says.clone());
    let m = Machine {
        id: "DV-1".into(),
        name: "TestBox".into(),
        addresses: vec!["box.example".into()],
        port: 22,
        login: "tester".into(),
        host_keys: Vec::new(),
    };
    let run = |text: &'static str, why: &'static str| {
        let c = Command {
            text,
            label: None,
            why,
            wait_s: 0,
            limit_s: 600,
            bytes: 1_000,
        };
        tron.device_run(&me(), &reach, &m, c).unwrap().0
    };
    let checked = run("make synthetic", "a long build");
    let restarted = run("reboot synthetic", "a kernel update");
    let started = tron.device_job(checked).expect("a job").started_ms;
    age(&tron);
    assert!(is_trimmed(&tron, checked));
    assert!(is_trimmed(&tron, restarted));

    // the time limit of a trimmed job is still known
    let running = |now: i64| -> Vec<u64> {
        tron.device_jobs_running(usize::MAX, now)
            .into_iter()
            .map(|(no, _)| no)
            .filter(|no| [checked, restarted].contains(no))
            .collect()
    };
    assert_eq!(running(started), [restarted, checked]);
    assert!(running(started + 1_000_000_000).is_empty());

    *says.0.lock().unwrap() = "hydrap0id done 0 0 0 0 0\n";
    tron.device_check(&me(), &reach, &m, checked, 0, 1_000)
        .unwrap();
    let out = outcome_of(&tron, checked);
    assert_eq!(out.code.as_deref(), Some("done"));
    assert_eq!(out.why, "a long build");
    let job = tron.device_job(checked).expect("a job");
    assert_eq!(job.command, "make synthetic");
    assert_eq!(job.why, "a long build");

    tron.device_restarting(&me(), &reach, restarted).unwrap();
    let out = outcome_of(&tron, restarted);
    assert_eq!(out.code.as_deref(), Some("restarting"));
    assert_eq!(out.why, "a kernel update");
    let job = tron.device_job(restarted).expect("a job");
    assert_eq!(job.command, "reboot synthetic");
    assert_eq!(job.why, "a kernel update");
}

fn op(device: &str, action: &str, args: Value) -> Value {
    json!({"op": "device", "device": device, "action": action, "args": args, "why": "synthetic"})
}

#[test]
fn regression_ft_1913_a_failed_calls_outcome_is_the_same_after_the_trim() {
    let dir = std::env::temp_dir().join(format!("flynnos-tron-oldrows-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ledger.disc");
    let file = || {
        let sync = SyncPolicy::Batched {
            max_batches: 10_000,
            max_delay: Duration::from_secs(60),
        };
        FileStore::open(&path, sync, Recovery::Refuse).unwrap()
    };
    let hub = || {
        let cfg = "[[device]]\nid = \"lab\"\nplugin = \"fake\"\n[device.native]\n";
        let fake = Arc::new(FakeDevice::new());
        let hub = Hub::new(
            vec![fake],
            parse_devices(cfg).unwrap(),
            Arc::new(NoCredentials),
        );
        Arc::new(hub.unwrap())
    };
    let rc = {
        let t = boot(file(), Some(hub()));
        let restart = op("lab", "fake.service.restart", json!({}));
        let ops = json!([restart.clone(), restart]);
        let p = t.plan_devices(&me(), &Grant::all(), &ops).unwrap();
        let Done::Applied(a) = t.apply_devices(&me(), &Grant::all(), p.n, "once").unwrap() else {
            panic!("not applied");
        };
        assert!(!a.ok());
        t.sync().unwrap();
        a.last_receipt.unwrap()
    };
    // after a restart only the ledger can say
    let t = boot(file(), Some(hub()));
    let before = t.device_outcome(rc).expect("an outcome");
    assert!(before.steps[0]["summary"].is_string(), "{before:?}");
    assert!(before.steps[1]["message"].is_string(), "{before:?}");
    age(&t);
    assert!(is_trimmed(&t, 1));
    let after = t.device_outcome(rc).expect("an outcome");
    assert_eq!(format!("{after:?}"), format!("{before:?}"));
    drop(t);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A device whose one write panics.
struct Broken {
    ops: Vec<flynnos_devices::OpSpec>,
}

impl flynnos_devices::DevicePlugin for Broken {
    fn kind(&self) -> &'static str {
        "broken"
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
            summary: "break".into(),
            details: json!({}),
        })
    }
    fn run(
        &self,
        _: &flynnos_devices::Ctx<'_>,
        _: &flynnos_devices::OpSpec,
        _: &Value,
    ) -> Result<flynnos_devices::Outcome, flynnos_devices::Problem> {
        panic!("synthetic: the run is cut short")
    }
}

#[test]
fn regression_ft_1913_a_run_cut_short_reads_the_same_after_the_trim() {
    let broken = Arc::new(Broken {
        ops: vec![flynnos_devices::OpSpec::new(
            "broken.config.set",
            flynnos_devices::Door::Native,
            flynnos_devices::Risk::R1Config,
            "Break",
        )],
    });
    let cfg = "[[device]]\nid = \"lab\"\nplugin = \"fake\"\n[device.native]\n\
               [[device]]\nid = \"bad\"\nplugin = \"broken\"\n[device.native]\n";
    let hub = Hub::new(
        vec![Arc::new(FakeDevice::new()), broken],
        parse_devices(cfg).unwrap(),
        Arc::new(NoCredentials),
    )
    .unwrap();
    let t = boot(MemStore::new(), Some(Arc::new(hub)));
    let ops = json!([
        op(
            "lab",
            "fake.config.set",
            json!({"key": "mode", "value": "eco"})
        ),
        op("bad", "broken.config.set", json!({})),
    ]);
    let p = t.plan_devices(&me(), &Grant::all(), &ops).unwrap();
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        t.apply_devices(&me(), &Grant::all(), p.n, "once")
    }));
    assert!(run.is_err());
    let retry = || match t.apply_devices(&me(), &Grant::all(), p.n, "once") {
        Err(DeviceApplyErr::Started(o)) => o,
        other => panic!("{other:?}"),
    };
    let before = retry();
    assert!(before.steps[0]["summary"].is_string(), "{before:?}");
    assert_eq!(before.steps[1]["outcome"], "unknown");
    age(&t);
    assert!(is_trimmed(&t, 1));
    assert!(is_trimmed(&t, 2));
    assert_eq!(format!("{:?}", retry()), format!("{before:?}"));
}

/// A trimmed row whose record cannot be read back gives no record at all,
/// never one with blanks in it.
#[test]
fn regression_ft_1913_a_record_that_cannot_be_read_is_refused() {
    let tron = boot(MemStore::new(), None);
    let no = tron
        .sent_intent(&me(), "DV-1", "shell.run", "echo synthetic", "a first look")
        .unwrap();
    let newest = age(&tron);
    tron.reader().read_chain(|v, l| {
        let row = v.device_actions[&no].clone();
        assert!(row.full_rec(l).is_ok());

        let mut nowhere = row.clone();
        nowhere.seq = u64::MAX;
        assert_eq!(nowhere.full_rec(l).map_err(|e| e.no), Err(no));

        let mut another = row;
        another.seq = v.device_actions[&newest].seq;
        assert_eq!(another.full_rec(l).map_err(|e| e.no), Err(no));
    });
    // the first failure is kept for `/health`, in plain words
    let why = tron.reader().ledger_health().read_fault().unwrap();
    assert!(why.contains("could not be read back from disk"), "{why}");
    assert!(why.contains(&format!("device action DA-{no}")), "{why}");
}

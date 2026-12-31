//! The waiting line for device commands (FT-2016): a burst from many
//! callers is sent a few at a time. Synthetic data only.

use crate::common;
use disc_store_file::MemStore;
use flynnos_devices::reach::{Carry, Raw, Reach};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, hub};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const LONG: Duration = Duration::from_secs(30);

#[derive(Default)]
struct State {
    /// `ssh` calls running now, and the most at once.
    running: usize,
    most: usize,
    /// The commands started, in order.
    started: Vec<String>,
    /// Looks and stops sent.
    others: usize,
    /// Starts that may end, counted from the first: the oldest end first.
    let_go: usize,
    /// The device knows of no job.
    forgot: bool,
    /// The connection fails under a start: the job is there all the same.
    cut: bool,
    /// A start ends with this status and these words, and no answer.
    fails: Option<(i32, &'static str)>,
}

type Hook = Box<dyn FnOnce() + Send>;

/// A device whose commands end only when the test says.
#[derive(Default)]
struct Slow {
    state: Mutex<State>,
    changed: Condvar,
    /// Run once, as the next look or stop reaches the device.
    asked: Mutex<Option<Hook>>,
}

impl Slow {
    fn until(&self, what: &str, done: impl Fn(&State) -> bool) {
        let s = self.state.lock().unwrap();
        let (s, wait) = self
            .changed
            .wait_timeout_while(s, LONG, |s| !done(s))
            .unwrap();
        drop(s);
        assert!(!wait.timed_out(), "{what}");
    }
    fn release(&self, n: usize) {
        self.state.lock().unwrap().let_go += n;
        self.changed.notify_all();
    }
    fn started(&self) -> Vec<String> {
        self.state.lock().unwrap().started.clone()
    }
}

impl Carry for Slow {
    fn answers(&self, _: &str, _: u16) -> bool {
        true
    }
    fn ssh(&self, args: &[String], stdin: &[u8], _: Duration) -> Result<Raw, String> {
        let verb = args.last().unwrap().rsplit("hydrap0id ").next().unwrap();
        if !verb.starts_with("start ") {
            let hook = self.asked.lock().unwrap().take();
            if let Some(hook) = hook {
                hook();
            }
        }
        assert!(stdin != b"boom", "synthetic: the send dies");
        let mut s = self.state.lock().unwrap();
        if s.cut && verb.starts_with("start ") {
            return Ok(Raw {
                status: 255,
                stdout: Vec::new(),
                stderr: "Read from remote host: Connection timed out".into(),
            });
        }
        if let (Some((status, words)), true) = (s.fails, verb.starts_with("start ")) {
            return Ok(Raw {
                status,
                stdout: Vec::new(),
                stderr: words.into(),
            });
        }
        let says = if verb.starts_with("start ") {
            s.running += 1;
            s.most = s.most.max(s.running);
            // this start's own turn to end: a later start, sent as an
            // earlier one ends, cannot take it first
            let mine = s.started.len();
            s.started.push(String::from_utf8_lossy(stdin).into_owned());
            self.changed.notify_all();
            while mine >= s.let_go {
                let (next, wait) = self.changed.wait_timeout(s, LONG).unwrap();
                s = next;
                if wait.timed_out() {
                    break;
                }
            }
            s.running -= 1;
            "hydrap0id done 0 0 0 0 0\n"
        } else {
            s.others += 1;
            if s.forgot {
                "hydrap0id gone\n"
            } else {
                "hydrap0id running - 0 0 0 0\n"
            }
        };
        self.changed.notify_all();
        Ok(Raw {
            status: 0,
            stdout: says.as_bytes().to_vec(),
            stderr: String::new(),
        })
    }
}

struct Rig {
    core: Core<MemStore>,
    fake: Arc<Slow>,
}

fn rig(at_once: usize) -> Rig {
    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let fake = Arc::new(Slow::default());
    let reach =
        Reach::with_carry(std::path::Path::new("/nowhere"), fake.clone()).with_at_once(at_once);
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
    let p = r.ok(
        "plan",
        json!({"ops": [{"op": "create", "kind": "device", "fields": {"name": "bench",
            "job": "test bench", "system": "Synthetic Linux", "addresses": ["bench.example"]}}]}),
    );
    r.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-create-bench"}),
    );
    r.ok("device", json!({"do": "accept", "device": "DV-1"}));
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
    /// A `run` that does not wait for its turn.
    fn send(&self, command: &str) -> Value {
        self.ok(
            "device",
            json!({"do": "run", "device": "bench", "command": command,
                "why": "synthetic check", "wait_s": 0}),
        )
    }
    /// Two commands on the device and `waiting` behind them, at once 2.
    fn busy<'s, 'e>(&'e self, s: &'s std::thread::Scope<'s, 'e>, waiting: usize) {
        for n in 0..2 {
            s.spawn(move || self.send(&format!("held {n}")));
            self.fake
                .until("a held command starts", |st| st.running == n + 1);
        }
        for n in 0..waiting {
            let v = self.send(&format!("echo {n}"));
            assert_eq!(
                (&v["state"], &v["place"]),
                (&json!("queued"), &json!(n + 1)),
                "{v}"
            );
        }
    }
    fn state_of(&self, job: u64) -> String {
        self.core.tron.device_job(job).unwrap().state
    }
    fn wait_for(&self, job: u64, state: &str) {
        let end = Instant::now() + LONG;
        while self.state_of(job) != state {
            assert!(Instant::now() < end, "J-{job}: {}", self.state_of(job));
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
fn ft2016_a_burst_of_50_is_sent_two_at_a_time_and_all_finish() {
    let r = rig(2);
    std::thread::scope(|s| {
        r.busy(s, 46);
        assert_eq!(r.fake.started().len(), 2, "the rest wait");
        r.fake.release(48);
    });
    // the last two found two places or a short line
    for job in 1..=48 {
        r.wait_for(job, "done");
    }
    for n in 48..50 {
        r.fake.release(1);
        let v = r.send(&format!("echo {n}"));
        assert_eq!(v["state"], "done", "{v}");
    }
    assert_eq!(r.fake.state.lock().unwrap().most, 2);
    assert_eq!(r.fake.started().len(), 50);
}

#[test]
fn ft2016_the_line_is_first_come_first_sent() {
    let r = rig(1);
    std::thread::scope(|s| {
        s.spawn(|| r.send("held"));
        r.fake.until("it starts", |st| st.running == 1);
        for n in 0..20 {
            assert_eq!(r.send(&format!("echo {n}"))["place"], n + 1);
        }
        r.fake.release(21);
    });
    r.wait_for(21, "done");
    let got = r.fake.started();
    let want: Vec<String> = (0..20).map(|n| format!("echo {n}")).collect();
    assert_eq!(got[1..], want);
}

#[test]
fn ft2016_check_and_stop_do_not_wait_in_line() {
    let r = rig(2);
    std::thread::scope(|s| {
        r.busy(s, 2);
        let v = r.ok("device", json!({"do": "check", "job": "J-4", "wait_s": 30}));
        assert_eq!(
            (&v["state"], &v["place"]),
            (&json!("queued"), &json!(2)),
            "{v}"
        );
        let l = r.ok("device", json!({"do": "list"}));
        assert!(l["running_jobs"].to_string().contains("queued"), "{l}");
        let v = r.ok("device", json!({"do": "stop", "job": "J-3"}));
        assert_eq!(v["state"], "not_started", "{v}");
        // and it stays said, with the device never asked
        let v = r.ok("device", json!({"do": "check", "job": "J-3"}));
        assert_eq!(v["state"], "not_started", "{v}");
        assert_eq!(r.fake.state.lock().unwrap().others, 0);
        // a look at a job that runs goes past the line
        let v = r.ok("device", json!({"do": "check", "job": "J-1", "wait_s": 0}));
        assert_eq!(v["state"], "running", "{v}");
        assert_eq!(r.fake.state.lock().unwrap().others, 1);
        r.fake.release(3);
    });
    r.wait_for(4, "done");
    assert!(!r.fake.started().contains(&"echo 0".to_owned()));
}

#[test]
fn ft2016_a_stopping_service_records_what_it_never_sent() {
    let r = rig(2);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    std::thread::scope(|s| {
        r.busy(s, 3);
        r.fake.release(2);
        r.wait_for(1, "done");
        r.wait_for(2, "done");
        // whatever of the three still waits is recorded, not dropped
        runtime.block_on(hub::close_line(&r.core));
        runtime.block_on(hub::drain(&r.core, Duration::ZERO));
        r.fake.release(3);
    });
    for job in 3..=5 {
        let end = Instant::now() + LONG;
        while !["done", "not_started"].contains(&r.state_of(job).as_str()) {
            assert!(Instant::now() < end, "J-{job} was lost");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let (v, err) = r.call(
        "device",
        json!({"do": "run", "device": "bench", "command": "uptime", "why": "synthetic check"}),
    );
    assert!(err && v["error"]["trouble"] == "not_now", "{v}");
}

#[test]
fn ft2016_a_full_line_says_when_to_try_again_and_records_nothing() {
    let r = rig(2);
    std::thread::scope(|s| {
        r.busy(s, 48);
        let (v, err) = r.call(
            "device",
            json!({"do": "run", "device": "bench", "command": "uptime", "why": "synthetic check"}),
        );
        assert!(err && v["error"]["code"] == "unavailable", "{v}");
        assert_eq!(v["error"]["retry_after_s"], 30, "{v}");
        assert!(r.core.tron.device_job(51).is_none(), "nothing was recorded");
        runtime_close(&r);
        r.fake.release(2);
    });
}

fn runtime_close(r: &Rig) {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(hub::close_line(&r.core));
}

#[test]
fn ft2016_a_job_a_crash_left_with_no_trace_is_said_to_maybe_have_run() {
    let r = rig(2);
    // recorded, and then nothing: what a crash leaves behind
    let m = flynnos_devices::reach::Machine {
        id: "DV-1".into(),
        name: "bench".into(),
        addresses: vec!["bench.example".into()],
        port: 22,
        login: "claude".into(),
        host_keys: vec![],
    };
    let who = flynnos_tron::principal::Principal::mcp_accept("desk-a", "s-1");
    let no = r
        .core
        .tron
        .device_record_run(
            &who,
            r.core.reach.as_deref().unwrap(),
            &m,
            &flynnos_tron::interim::reach::Command {
                text: "uptime",
                label: None,
                why: "synthetic check",
                wait_s: 0,
                limit_s: 60,
                bytes: 1000,
            },
        )
        .unwrap();
    r.fake.state.lock().unwrap().forgot = true;
    let v = r.ok("device", json!({"do": "check", "job": format!("J-{no}")}));
    assert_eq!(v["state"], "unknown", "{v}");
    assert!(
        v["summary"].as_str().unwrap().contains("may have run"),
        "{v}"
    );
    assert!(!v.to_string().contains("never started"), "{v}");
    assert_eq!(r.state_of(no), "unknown");
    // asked again it says the same, and a device that has it corrects it
    let v = r.ok("device", json!({"do": "check", "job": format!("J-{no}")}));
    assert_eq!(v["state"], "unknown", "{v}");
    r.fake.state.lock().unwrap().forgot = false;
    let v = r.ok(
        "device",
        json!({"do": "check", "job": format!("J-{no}"), "wait_s": 0}),
    );
    assert_eq!(v["state"], "running", "{v}");
    assert_eq!(r.state_of(no), "running");
}

/// The race: the device is asked before the start arrives, and the send is
/// over before the line is asked. The hook runs exactly in between.
#[test]
fn ft2016_a_check_that_overtakes_the_send_does_not_say_never_started() {
    for what in ["check", "stop"] {
        let r = rig(2);
        r.fake.state.lock().unwrap().forgot = true;
        std::thread::scope(|s| {
            s.spawn(|| r.send("held"));
            r.fake.until("it starts", |st| st.running == 1);
            let (fake, tron) = (r.fake.clone(), Arc::clone(&r.core.tron));
            let line = Arc::clone(&r.core.reach.as_deref().unwrap().line);
            *r.fake.asked.lock().unwrap() = Some(Box::new(move || {
                fake.release(1);
                let end = Instant::now() + LONG;
                while line.sending(1) || tron.device_job(1).unwrap().state != "done" {
                    assert!(Instant::now() < end, "the send does not end");
                    std::thread::sleep(Duration::from_millis(5));
                }
            }));
            let v = r.ok("device", json!({"do": what, "job": "J-1"}));
            assert_eq!(v["state"], "done", "{what}: {v}");
            assert!(!v.to_string().contains("never started"), "{v}");
        });
        assert_eq!(r.state_of(1), "done", "{what}");
    }
}

#[test]
fn ft2016_a_send_that_dies_is_not_said_to_have_sent_nothing() {
    let r = rig(1);
    std::thread::scope(|s| {
        s.spawn(|| r.send("held"));
        r.fake.until("it starts", |st| st.running == 1);
        let queued = s.spawn(|| {
            r.call(
                "device",
                json!({"do": "run", "device": "bench", "command": "boom",
                    "why": "synthetic check", "wait_s": 30}),
            )
        });
        let line = &r.core.reach.as_deref().unwrap().line;
        let end = Instant::now() + LONG;
        while line.place(2).is_none() {
            assert!(Instant::now() < end, "it does not wait");
            std::thread::sleep(Duration::from_millis(5));
        }
        r.fake.release(2);
        let (v, err) = queued.join().unwrap();
        assert!(err && v.to_string().contains("may have run"), "{v}");
        assert!(!v.to_string().contains("nothing was sent"), "{v}");
    });
}

#[test]
fn ft2016_no_job_is_ever_sent_twice() {
    let r = rig(2);
    r.fake.release(1000);
    let line = &r.core.reach.as_deref().unwrap().line;
    std::thread::scope(|s| {
        let senders: Vec<_> = (0..4)
            .map(|t| {
                let r = &r;
                s.spawn(move || {
                    (0..10)
                        .map(|n| {
                            let v = r.send(&format!("echo {t}-{n}"));
                            v["job"].as_str().unwrap()[2..].parse::<u64>().unwrap()
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        // every way the line is moved along, at once with the sends
        while !senders.iter().all(|h| h.is_finished()) {
            line.pump();
            r.call("device", json!({"do": "check", "job": "J-1", "wait_s": 0}));
        }
        for job in senders.into_iter().flat_map(|h| h.join().unwrap()) {
            r.wait_for(job, "done");
        }
    });
    let mut got = r.fake.started();
    assert_eq!(got.len(), 40);
    got.sort();
    got.dedup();
    assert_eq!(got.len(), 40, "a command was sent twice");
}

#[test]
fn ft2016_a_connection_cut_mid_run_is_not_taken_as_never_started() {
    let r = rig(2);
    r.fake.state.lock().unwrap().cut = true;
    let (v, err) = r.call(
        "device",
        json!({"do": "run", "device": "bench", "command": "uptime", "why": "synthetic check"}),
    );
    assert!(err, "{v}");
    assert!(v.to_string().contains("may be running"), "{v}");
    // it had arrived: the record must not say it never started
    assert_eq!(r.state_of(1), "running");
    // a stop reaches the device
    let v = r.ok("device", json!({"do": "stop", "job": "J-1"}));
    assert_eq!(r.fake.state.lock().unwrap().others, 1, "{v}");
    // and a check of such a record asks too, and corrects it
    let (v, err) = r.call(
        "device",
        json!({"do": "run", "device": "bench", "command": "uptime", "why": "synthetic check"}),
    );
    assert!(err, "{v}");
    let job = v["error"]["job"].as_str().unwrap().to_owned();
    let v = r.ok("device", json!({"do": "check", "job": job, "wait_s": 0}));
    assert_eq!(v["state"], "running", "{v}");
    assert_eq!(r.fake.state.lock().unwrap().others, 2);
    let l = r.ok("device", json!({"do": "list"}));
    assert!(l["running_jobs"].to_string().contains(&job), "{l}");
}

#[test]
fn ft2016_a_server_that_ends_leaves_the_line_open() {
    let r = rig(2);
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(hub::drain(&r.core, Duration::ZERO));
    r.fake.release(1);
    let v = r.send("uptime");
    assert_eq!(v["state"], "done", "{v}");
}

#[test]
fn ft2016_a_stopping_service_waits_for_a_command_the_line_just_picked() {
    let r = rig(2);
    let line = &r.core.reach.as_deref().unwrap().line;
    // a place taken for a job, with no call counted yet: what a command is
    // between leaving the line and its thread running
    let Ok(flynnos_devices::line::Entrance::Now(mut place)) = line.enter("DV-1", "s") else {
        panic!("no place");
    };
    place.job(1);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(hub::close_line(&r.core));
    assert!(!runtime.block_on(hub::drain(&r.core, Duration::ZERO)));
    drop(place);
    assert!(runtime.block_on(hub::drain(&r.core, Duration::ZERO)));
}

fn run(command: &str) -> Value {
    json!({"do": "run", "device": "bench", "command": command, "why": "synthetic check"})
}

#[test]
fn ft2016_a_cut_start_the_device_has_no_trace_of_ends_as_unknown() {
    for what in ["check", "stop"] {
        let r = rig(2);
        r.fake.state.lock().unwrap().cut = true;
        r.fake.state.lock().unwrap().forgot = true;
        assert!(r.call("device", run("uptime")).1);
        assert_eq!(r.state_of(1), "running");
        let v = r.ok("device", json!({"do": what, "job": "J-1"}));
        assert_eq!(v["state"], "unknown", "{what}: {v}");
        assert_eq!(r.state_of(1), "unknown", "{what}");
        let said = v["hint"].as_str().unwrap();
        assert_eq!(said.contains("nothing was stopped"), what == "stop", "{v}");
    }
}

#[test]
fn ft2016_only_a_send_that_never_connected_is_not_started() {
    let r = rig(2);
    r.fake.state.lock().unwrap().forgot = true;
    let reboot = "sudo reboot";
    for (command, status, words, state) in [
        (
            reboot,
            255,
            "ssh: connect to host bench port 22: Connection refused",
            "not_started",
        ),
        (
            reboot,
            255,
            "claude@bench: Permission denied (publickey).",
            "not_started",
        ),
        (
            reboot,
            255,
            "kex_exchange_identification: Connection closed by remote host",
            "not_started",
        ),
        (
            reboot,
            255,
            "Connection timed out during banner exchange",
            "not_started",
        ),
        // ssh does not say how far it got: it may have run
        ("uptime", 255, "Connection to bench timed out", "running"),
        (reboot, 1, "sh: Permission denied", "running"),
    ] {
        r.fake.state.lock().unwrap().fails = Some((status, words));
        let (v, err) = r.call("device", run(command));
        // never a restart that worked
        assert!(err, "{words}: {v}");
        let job = v["error"]["job"].as_str().unwrap().to_owned();
        assert_eq!(r.state_of(job[2..].parse().unwrap()), state, "{words}");
        if state == "not_started" {
            let v = r.ok("device", json!({"do": "check", "job": job}));
            assert_eq!(v["state"], "not_started", "{words}: {v}");
        }
    }
    assert_eq!(r.fake.state.lock().unwrap().others, 0);
}

#[test]
fn ft2016_unknown_never_replaces_a_verdict_or_a_job_seen_running() {
    let r = rig(2);
    r.fake.release(1);
    assert_eq!(r.send("uptime")["state"], "done");
    let reach = r.core.reach.as_deref().unwrap();
    let who = flynnos_tron::principal::Principal::mcp_accept("desk-a", "s-1");
    // what a check that read the record before the send ended would write
    r.core
        .tron
        .device_outcome_unknown(&who, reach, 1, "synthetic")
        .unwrap();
    assert_eq!(r.state_of(1), "done");
    // a cut start, then seen running: the record says so
    r.fake.state.lock().unwrap().cut = true;
    let (v, _) = r.call("device", run("uptime"));
    let job = v["error"]["job"].as_str().unwrap().to_owned();
    let no = job[2..].parse().unwrap();
    r.ok("device", json!({"do": "check", "job": job, "wait_s": 0}));
    r.core
        .tron
        .device_outcome_unknown(&who, reach, no, "synthetic")
        .unwrap();
    assert_eq!(r.state_of(no), "running");
}

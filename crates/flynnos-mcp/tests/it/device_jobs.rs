//! Device jobs that ended out of sight (FT-883) and commands that restart
//! the device (FT-782). Synthetic data only.

use crate::common;
use disc_store_file::MemStore;
use flynnos_devices::reach::{Carry, Raw, Reach};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A device that answers `says`, or drops the connection when `drops`.
#[derive(Default)]
struct Fake {
    up: Mutex<bool>,
    drops: Mutex<bool>,
    says: Mutex<String>,
}

impl Carry for Fake {
    fn answers(&self, _: &str, _: u16) -> bool {
        *self.up.lock().unwrap()
    }
    fn ssh(&self, _: &[String], _: &[u8], _: Duration) -> Result<Raw, String> {
        if *self.drops.lock().unwrap() {
            return Err("Connection closed by remote host".into());
        }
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
    let r = Rig { core, fake, clock };
    r.write(
        json!({"op": "create", "kind": "device", "fields": {"name": "bench",
            "job": "test bench", "system": "Synthetic Linux", "addresses": ["bench.example"]}}),
        "k-create-bench",
    );
    // Flynn's yes, relayed by the chat (RC-042: no plan makes it ready)
    let (v, err) = r.call("device", json!({"do": "accept", "device": "DV-1"}));
    assert!(!err, "{v}");
    *r.fake.up.lock().unwrap() = true;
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
}

fn run(command: &str) -> Value {
    json!({"do": "run", "device": "bench", "command": command, "why": "synthetic check",
        "limit_min": 10})
}

#[test]
fn a_job_past_its_limit_leaves_the_running_list_and_an_off_device_ends_it() {
    let r = rig();
    *r.fake.says.lock().unwrap() = "hydrap0id running - 0 0 0 0\n".into();
    assert_eq!(r.ok("device", run("sleep 900"))["state"], "running");
    let l = r.ok("device", json!({"do": "list"}));
    let row = &l["running_jobs"][0];
    assert_eq!(row["job"], "J-1", "{l}");
    // short rows: no command text
    assert!(row.get("command").is_none(), "{l}");
    assert!(row["age"].is_string(), "{l}");

    // ten minutes and the grace later, the device has ended it
    r.clock.advance(16 * 60 * 1000);
    let l = r.ok("device", json!({"do": "list"}));
    assert_eq!(l["running_jobs"], json!([]), "{l}");

    // the device is off: check says it is over, not device_off forever
    *r.fake.up.lock().unwrap() = false;
    let v = r.ok("device", json!({"do": "check", "job": "J-1"}));
    assert_eq!(
        (&v["state"], &v["ok"]),
        (&json!("lost"), &json!(false)),
        "{v}"
    );
}

#[test]
fn a_job_inside_its_limit_on_an_off_device_is_still_an_error() {
    let r = rig();
    *r.fake.says.lock().unwrap() = "hydrap0id running - 0 0 0 0\n".into();
    r.ok("device", run("sleep 300"));
    *r.fake.up.lock().unwrap() = false;
    let (v, err) = r.call("device", json!({"do": "check", "job": "J-1"}));
    assert!(err && v["error"]["trouble"] == "device_off", "{v}");
}

#[test]
fn a_reboot_that_drops_the_connection_is_restarting_not_an_error() {
    let r = rig();
    *r.fake.drops.lock().unwrap() = true;
    let v = r.ok("device", run("sudo systemctl reboot"));
    assert_eq!(
        (&v["state"], &v["ok"]),
        (&json!("restarting"), &json!(true)),
        "{v}"
    );
    assert_eq!(v["job"], "J-1");
    // recorded as ended, so it is not left running
    let l = r.ok("device", json!({"do": "list"}));
    assert_eq!(l["running_jobs"], json!([]), "{l}");
    assert_eq!(r.core.tron.device_job(1).unwrap().state, "restarting");

    // another command whose connection breaks is still the error it was
    let (v, err) = r.call("device", run("uptime"));
    assert!(err && v["error"]["trouble"] == "connection_broke", "{v}");
}

#[test]
fn a_reboot_the_device_had_no_room_for_is_not_started_and_not_restarting() {
    let r = rig();
    *r.fake.says.lock().unwrap() = "hydrap0id nohome\n".into();
    let (v, err) = r.call("device", run("sudo reboot"));
    assert!(err, "{v}");
    let said = v.to_string();
    assert!(said.contains("nothing was started"), "{v}");
    assert!(!said.contains("may be running"), "{v}");
    let l = r.ok("device", json!({"do": "list"}));
    assert_eq!(l["running_jobs"], json!([]), "{l}");
    let b = r.ok("brief", json!({}));
    let job = &b["devices"]["your_jobs"][0];
    assert_eq!(
        (&job["job"], &job["state"]),
        (&json!("J-1"), &json!("not_started")),
        "{job}"
    );
}

#[test]
fn a_job_ended_for_printing_too_much_says_so() {
    let r = rig();
    *r.fake.says.lock().unwrap() = "hydrap0id output_limit - 300000000 4 0 0\nend\n".into();
    let v = r.ok("device", run("yes"));
    assert_eq!(
        (&v["state"], &v["ok"]),
        (&json!("output_limit"), &json!(false)),
        "{v}"
    );
    assert!(v["output"]["stdout_cut"].is_string(), "{v}");
    let l = r.ok("device", json!({"do": "list"}));
    assert_eq!(l["running_jobs"], json!([]), "{l}");
}

/// FT-1717: a job that ended at a prompt says why its last line is missing.
#[test]
fn an_ended_job_says_when_an_unfinished_line_was_held_back() {
    let r = rig();
    *r.fake.says.lock().unwrap() = "hydrap0id timeout - 9 9 0 0\nPassword:".into();
    let v = r.ok("device", run("yes"));
    assert_eq!(v["output"]["stdout"], "", "{v}");
    let note = v["output"]["held_back"].as_str().unwrap_or_default();
    assert!(note.contains("unfinished last line was held back"), "{v}");
    assert!(!v.to_string().contains("Password"), "{v}");
    *r.fake.says.lock().unwrap() = "hydrap0id stopped - 5 5 0 0\ndone\n".into();
    let v = r.ok("device", run("yes"));
    assert_eq!(v["output"]["stdout"], "done\n", "{v}");
    assert!(v["output"]["held_back"].is_null(), "{v}");
}

#[test]
fn a_reboot_is_planned_work_for_kora_and_other_commands_are_not() {
    let r = rig();
    let dir = std::env::temp_dir().join(format!("planned-reboot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let r = Rig {
        core: r.core.with_planned_dir(Some(dir.clone())),
        ..r
    };
    *r.fake.says.lock().unwrap() = "hydrap0id running - 0 0 0 0\n".into();
    // an ordinary command registers nothing
    r.ok("device", run("uptime"));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    // a reboot says so before it is sent, with an end
    *r.fake.drops.lock().unwrap() = true;
    r.ok("device", run("sudo reboot"));
    let text = std::fs::read_to_string(dir.join("DV-1-device_job.window")).unwrap();
    let w = kora_core::planned::Window::parse(&text).unwrap();
    assert_eq!(
        (w.what.as_str(), w.who.as_str()),
        ("device_job", "device-tool")
    );
    assert_eq!(w.device, "DV-1");
    assert!(w.units.is_empty());
    assert_eq!(w.end_ms - w.start_ms, 10 * 60_000);
    // nothing else was left in the folder
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// FT-1403: what a job works on is noted for Kora, never the command.
#[test]
fn a_job_on_units_or_packages_leaves_a_note_without_the_command() {
    let r = rig();
    let kora = std::env::temp_dir().join(format!("job-notes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&kora);
    std::fs::create_dir_all(&kora).unwrap();
    kora::jobs::ensure(&kora).unwrap();
    let r = Rig {
        core: r.core.with_planned_dir(Some(kora.join("planned"))),
        ..r
    };
    let dir = kora::jobs::dir_of(&kora);
    let count = || std::fs::read_dir(&dir).unwrap().count();
    *r.fake.says.lock().unwrap() = "hydrap0id running - 0 0 0 0\n".into();
    r.ok("device", run("uptime"));
    assert_eq!(count(), 0);
    let command = "TOKEN=synthetic-secret true; echo hello-there; \
        sudo systemctl restart alpha beta.service && apt-get install -y thing";
    r.ok("device", run(command));
    assert_eq!(count(), 1);
    let file = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap();
    let text = std::fs::read_to_string(file.path()).unwrap();
    for word in [
        "synthetic-secret",
        "hello-there",
        "systemctl",
        "apt-get",
        "thing",
    ] {
        assert!(!text.contains(word), "{word}: {text}");
    }
    let n: kora::jobs::JobNote = serde_json::from_str(&text).unwrap();
    let name = format!("{}.job", n.job);
    assert_eq!(file.file_name().to_str(), Some(name.as_str()));
    assert_eq!(n.device, "DV-1");
    assert_eq!(n.units, ["alpha", "beta.service"]);
    assert!(n.package);
    // while it runs: the job's ten minutes and five more
    assert_eq!(n.end_ms - n.start_ms, 15 * 60_000);
    assert!(kora::jobs::plain_session(&n.session), "{}", n.session);
    assert_eq!(kora::jobs::read_all(&kora, n.start_ms), vec![n]);
    // one that was never sent leaves none
    *r.fake.says.lock().unwrap() = "hydrap0id nohome\n".into();
    let (v, err) = r.call("device", run("sudo systemctl restart gamma"));
    assert!(err, "{v}");
    assert_eq!(count(), 1);
    // a run that sees the job end shortens its note to two minutes more;
    // a check or a stop does the same for one still running
    let note_of = |job: &str| -> kora::jobs::JobNote {
        let text = std::fs::read_to_string(dir.join(format!("{job}.job"))).unwrap();
        serde_json::from_str(&text).unwrap()
    };
    let short = |job: &str| {
        let n = note_of(job);
        let len = n.end_ms - n.start_ms;
        assert!((2 * 60_000..3 * 60_000).contains(&len), "{job}: {len}");
    };
    *r.fake.says.lock().unwrap() = "hydrap0id done 0 0 0 0 0\n".into();
    let v = r.ok("device", run("sudo systemctl restart alpha"));
    short(v["job"].as_str().unwrap());
    for (what, says) in [
        ("check", "hydrap0id done 0 0 0 0 0\n"),
        ("stop", "hydrap0id stopped - 0 0 0 0\n"),
    ] {
        *r.fake.says.lock().unwrap() = "hydrap0id running - 0 0 0 0\n".into();
        let v = r.ok("device", run("sudo systemctl restart alpha"));
        let job = v["job"].as_str().unwrap().to_string();
        assert_eq!(note_of(&job).end_ms - note_of(&job).start_ms, 15 * 60_000);
        *r.fake.says.lock().unwrap() = says.into();
        r.ok("device", json!({"do": what, "job": job}));
        short(&job);
    }
    // and no folder is no error
    std::fs::remove_dir_all(&dir).unwrap();
    *r.fake.says.lock().unwrap() = "hydrap0id running - 0 0 0 0\n".into();
    r.ok("device", run("sudo systemctl restart alpha"));
    let _ = std::fs::remove_dir_all(&kora);
}

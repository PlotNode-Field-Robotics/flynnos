//! The `arcade` narrow tools (FT-190) through plan and apply: reads apply
//! without a plan and leave no record, `backup.now` needs a plan and leaves
//! an intent and an outcome record with who, when and why; units come only
//! from the allowlist; the programs get fixed argument lists. The programs
//! themselves are a fake here (no systemd in the test).

use disc_store_file::MemStore;
use flynnos_devices::arcade::{Arcade, LocalRunner, RunOut};
use flynnos_devices::{Grant, Hub, NoCredentials, Problem, parse_devices};
use flynnos_items::store::CounterRng;
use flynnos_items::{ManualClock, TestSchema};
use flynnos_tron::{DeviceApplyErr, Done, Plugins, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

type Reply = Box<dyn Fn(&str, &[String]) -> Result<RunOut, Problem> + Send + Sync>;

/// Records every program call and answers with `reply`.
struct FakeRunner {
    calls: Mutex<Vec<(String, Vec<String>)>>,
    reply: Reply,
}

impl FakeRunner {
    fn new(reply: Reply) -> Arc<FakeRunner> {
        Arc::new(FakeRunner {
            calls: Mutex::new(Vec::new()),
            reply,
        })
    }

    fn calls(&self) -> Vec<(String, Vec<String>)> {
        self.calls.lock().unwrap().clone()
    }
}

impl LocalRunner for FakeRunner {
    fn run(&self, program: &str, args: &[String], _timeout_s: u32) -> Result<RunOut, Problem> {
        self.calls
            .lock()
            .unwrap()
            .push((program.to_owned(), args.to_vec()));
        (self.reply)(program, args)
    }
}

fn ok(stdout: &str) -> Result<RunOut, Problem> {
    Ok(RunOut {
        status: 0,
        stdout: stdout.to_owned(),
        ..RunOut::default()
    })
}

const SHOW_BACKUP: &str = "Id=sea-backup.service\nLoadState=loaded\nActiveState=inactive\nSubState=dead\nResult=success\nNRestarts=0\nMemoryCurrent=[not set]\nActiveEnterTimestamp=\nStateChangeTimestamp=@1733700000\n";

/// A box that answers like a healthy one: journal lines with secrets in
/// them, the backup unit idle, starts allowed.
fn healthy(program: &str, args: &[String]) -> Result<RunOut, Problem> {
    match (program, args.first().map(String::as_str)) {
        ("journalctl", _) => ok(
            "2026-12-09T10:00:00-0700 flynnosd[1]: start\n2026-12-09T10:00:01-0700 flynnosd[1]: login password=hunter2 token ghp_abcdefghijklmnopqrstuvwxyz0123456789\n",
        ),
        ("systemctl", Some("show")) => ok(SHOW_BACKUP),
        ("systemctl", Some("start")) => ok(""),
        _ => panic!("unexpected {program} {args:?}"),
    }
}

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("tron-arcade-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn cfg(dir: &Path) -> String {
    format!(
        "[[device]]\nid = \"arcade\"\nplugin = \"arcade\"\n[device.arcade]\nunits = [\"flynnosd.service\", \"sea-backup.service\"]\nmax_lines = 100\nbackup_dir = \"{0}/backups\"\nbin_dir = \"{0}/bin\"\ndeploy_state = \"{0}/arcade-build\"\n",
        dir.display()
    )
}

fn boot(runner: Arc<FakeRunner>, dir: &Path) -> Tron<MemStore> {
    let health = Arc::new(|| json!({"status": "ok", "version": "0.1.0", "uptime_s": 5}));
    let plugin = Arc::new(Arcade::new(runner, health, Some(dir.join("bin/flynnosd"))));
    let hub = Hub::new(
        vec![plugin],
        parse_devices(&cfg(dir)).unwrap(),
        Arc::new(NoCredentials),
    )
    .unwrap();
    Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig {
            owner_verifier: None,
            exporter: None,
            devices: Some(Arc::new(hub)),
        },
        Arc::new(ManualClock::new(1_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
}

fn me() -> Principal {
    Principal::mcp("claude", "s1")
}

fn op(action: &str, args: Value) -> Value {
    json!([{"op": "device", "device": "arcade", "action": action, "args": args,
            "why": "check the box after the update"}])
}

fn applied<T: std::fmt::Debug>(d: Done<T>) -> T {
    match d {
        Done::Applied(t) => t,
        other => panic!("{other:?}"),
    }
}

fn records(t: &Tron<MemStore>) -> usize {
    t.reader().read(|v, _| v.device_actions.len())
}

/// The text of an untrusted block in a result.
fn text(v: &Value) -> String {
    v["text"].as_str().unwrap_or_default().to_owned()
}

#[test]
fn a_unit_off_the_allowlist_is_refused_before_anything_runs() {
    let d = tmpdir("allow");
    let r = FakeRunner::new(Box::new(healthy));
    let t = boot(r.clone(), &d);
    for (action, args) in [
        ("arcade.logs.tail", json!({"unit": "ssh.service"})),
        ("arcade.service.status", json!({"unit": "ssh.service"})),
        // a name that is not a unit at all
        ("arcade.logs.tail", json!({"unit": "x; rm -rf /"})),
    ] {
        let e = t.plan_devices(&me(), &Grant::all(), &op(action, args.clone()));
        let e = e.unwrap_err();
        assert!(
            matches!(e.problems[0].code, "not_permitted" | "invalid_argument"),
            "{action} {args}: {e:?}"
        );
        // and the same through apply without a plan
        assert!(
            t.apply_devices_inline(&me(), &Grant::all(), &op(action, args), "k-allow")
                .is_err()
        );
    }
    let e = t
        .plan_devices(
            &me(),
            &Grant::all(),
            &op("arcade.logs.tail", json!({"unit": "ssh.service"})),
        )
        .unwrap_err();
    assert!(e.problems[0].message.contains("allowlist"));
    assert!(e.problems[0].fix.as_deref().unwrap().contains("units"));
    // arguments the op does not take are refused by its schema
    assert!(
        t.plan_devices(
            &me(),
            &Grant::all(),
            &op("arcade.backup.now", json!({"unit": "x.service"}))
        )
        .is_err()
    );
    assert!(r.calls().is_empty(), "{:?}", r.calls());
    assert_eq!(records(&t), 0);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn logs_apply_without_a_plan_capped_masked_and_unrecorded() {
    let d = tmpdir("logs");
    let r = FakeRunner::new(Box::new(healthy));
    let t = boot(r.clone(), &d);
    let a = applied(
        t.apply_devices_inline(
            &me(),
            &Grant::all(),
            &op(
                "arcade.logs.tail",
                json!({"unit": "flynnosd.service", "lines": 400}),
            ),
            "k-logs",
        )
        .unwrap(),
    );
    assert!(a.ok(), "{a:?}");
    let data = &a.results[0].data;
    // asked for 400, the box allows 100
    assert_eq!(data["asked"], 100);
    assert_eq!(data["capped"], true);
    let body = text(&data["text"]);
    assert!(body.contains("password=[masked]"), "{body}");
    assert!(
        !body.contains("hunter2") && !body.contains("ghp_"),
        "{body}"
    );
    // device text is marked untrusted
    assert_eq!(data["text"]["untrusted_device_data"], true);
    // a fixed argument list: no shell, the unit as one word
    let calls = r.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "journalctl");
    assert_eq!(
        calls[0].1,
        [
            "--no-pager",
            "--namespace=flynnos",
            "--no-hostname",
            "--output=short-iso",
            "--lines=100",
            "--unit=flynnosd.service"
        ]
    );
    // a log read leaves one record: who, why, the unit and the count asked,
    // the summary; never the text
    t.reader().read_chain(|v, l| {
        let recs: Vec<_> = v.device_actions.values().collect();
        assert_eq!(recs.len(), 1);
        let r = &recs[0];
        let full = r.full_rec(l).unwrap();
        assert_eq!(r.rec.phase, "read");
        assert_eq!(r.rec.action, "arcade.logs.tail");
        assert_eq!(r.meta.agent, "claude");
        assert_eq!(full.why, "check the box after the update");
        assert_eq!(
            full.args,
            Some(json!({"unit": "flynnosd.service", "lines": 400}))
        );
        assert_eq!(r.rec.ok, Some(true));
        assert_eq!(r.rec.fence, 0);
        let all = serde_json::to_string(&full).unwrap();
        assert!(!all.contains("login") && !all.contains("hunter2"), "{all}");
    });
    assert!(a.results[0].receipt.is_some());
    // a retry with the same key reads again (a read's record binds no key)
    let again = applied(
        t.apply_devices_inline(
            &me(),
            &Grant::all(),
            &op("arcade.logs.tail", json!({"unit": "flynnosd.service"})),
            "k-logs",
        )
        .unwrap(),
    );
    assert!(again.ok());
    assert_eq!(r.calls().len(), 2);
    assert_eq!(records(&t), 2);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn the_remote_connector_cannot_read_logs_but_can_read_status() {
    let d = tmpdir("remote");
    let r = FakeRunner::new(Box::new(healthy));
    let t = boot(r.clone(), &d);
    let remote = Grant::from_scopes(["devices:read", "devices:write"]);
    let e = t
        .plan_devices(
            &me(),
            &remote,
            &op("arcade.logs.tail", json!({"unit": "flynnosd.service"})),
        )
        .unwrap_err();
    assert_eq!(e.problems[0].code, "not_permitted");
    assert!(e.problems[0].message.contains("local callers"));
    assert!(r.calls().is_empty());
    // a plan made locally, applied through the remote door: nothing runs
    let p = t
        .plan_devices(
            &me(),
            &Grant::all(),
            &op("arcade.logs.tail", json!({"unit": "flynnosd.service"})),
        )
        .unwrap();
    assert!(t.apply_devices(&me(), &remote, p.n, "k-r").is_err());
    assert!(r.calls().is_empty());
    // status and deploy reads are open to devices:read
    let a = applied(
        t.apply_devices_inline(
            &me(),
            &remote,
            &op("arcade.deploy.status", json!({})),
            "k-r2",
        )
        .unwrap(),
    );
    assert!(a.ok());
    assert_eq!(records(&t), 0);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_journal_flynnos_cannot_read_says_which_ops_step_fixes_it() {
    let d = tmpdir("journal");
    let r = FakeRunner::new(Box::new(|_, _| {
        Ok(RunOut {
            status: 0,
            stdout: "-- No entries --\n".into(),
            stderr:
                "Hint: You are currently not seeing messages from other users and the system.\n"
                    .into(),
            truncated: false,
        })
    }));
    let t = boot(r, &d);
    let a = applied(
        t.apply_devices_inline(
            &me(),
            &Grant::all(),
            &op("arcade.logs.tail", json!({"unit": "flynnosd.service"})),
            "k-j",
        )
        .unwrap(),
    );
    assert!(!a.ok());
    assert_eq!(a.results[0].code, Some("not_permitted"));
    assert!(a.results[0].message.as_deref().unwrap().contains("journal"));
    // the refused read is recorded too
    t.reader().read(|v, _| {
        let r = v.device_actions.values().next().unwrap();
        assert_eq!(r.rec.phase, "read");
        assert_eq!(r.rec.ok, Some(false));
        assert_eq!(r.rec.code.as_deref(), Some("not_permitted"));
    });
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn service_status_reads_all_allowlisted_units_in_one_call() {
    let d = tmpdir("status");
    let r = FakeRunner::new(Box::new(|_, _| {
        ok(
            "Id=flynnosd.service\nLoadState=loaded\nActiveState=active\nSubState=running\nResult=success\nNRestarts=1\nMemoryCurrent=1048576\nActiveEnterTimestamp=@1733700000\nStateChangeTimestamp=@1733700000\n\n",
        )
    }));
    let t = boot(r.clone(), &d);
    let a = applied(
        t.apply_devices_inline(
            &me(),
            &Grant::all(),
            &op("arcade.service.status", json!({})),
            "k-st",
        )
        .unwrap(),
    );
    assert!(a.ok(), "{a:?}");
    assert_eq!(a.results[0].data["units"][0]["restarts"], 1);
    let calls = r.calls();
    assert_eq!(calls[0].0, "systemctl");
    assert_eq!(&calls[0].1[..2], ["show", "--no-pager"]);
    // after `--`, exactly the allowlist
    let dash = calls[0].1.iter().position(|w| w == "--").unwrap();
    assert_eq!(
        &calls[0].1[dash + 1..],
        ["flynnosd.service", "sea-backup.service"]
    );
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn deploy_status_reads_the_build_prev_and_health() {
    let d = tmpdir("deploy");
    std::fs::create_dir_all(d.join("bin")).unwrap();
    std::fs::write(d.join("bin/flynnosd"), "new").unwrap();
    std::fs::write(d.join("bin/flynnosd.prev"), "old").unwrap();
    std::fs::write(d.join("bin/flynnos-mcp.prev"), "old").unwrap();
    std::fs::write(
        d.join("arcade-build"),
        "3f786850e387550fdab836ed7e6dc881de23001b 1765000000\n",
    )
    .unwrap();
    let r = FakeRunner::new(Box::new(healthy));
    let t = boot(r.clone(), &d);
    let a = applied(
        t.apply_devices_inline(
            &me(),
            &Grant::all(),
            &op("arcade.deploy.status", json!({})),
            "k-dep",
        )
        .unwrap(),
    );
    assert!(a.ok(), "{a:?}");
    let v = &a.results[0].data;
    assert_eq!(
        text(&v["deploy"]["build_sha"]),
        "3f786850e387550fdab836ed7e6dc881de23001b"
    );
    assert_eq!(v["deploy"]["build_time_ms"], 1_765_000_000_000i64);
    assert!(v["deploy"]["deployed_ms"].is_i64());
    assert_eq!(v["prev"]["present"], true);
    assert_eq!(v["prev"]["rollback_ready"], true);
    assert_eq!(text(&v["running_binary"]), "installed");
    assert_eq!(text(&v["health"]["status"]), "ok");
    // it runs no program at all
    assert!(r.calls().is_empty());
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn backup_now_needs_a_plan_shows_what_will_run_and_is_recorded() {
    let d = tmpdir("backup");
    std::fs::create_dir_all(d.join("backups")).unwrap();
    std::fs::write(d.join("backups/sea-2026-12-08.flynnosx"), "x").unwrap();
    std::fs::write(d.join("backups/sea-2026-12-09.flynnosx"), "x").unwrap();
    let r = FakeRunner::new(Box::new(healthy));
    let t = boot(r.clone(), &d);
    // a write never applies without a plan
    match t
        .apply_devices_inline(
            &me(),
            &Grant::all(),
            &op("arcade.backup.now", json!({})),
            "k0",
        )
        .unwrap_err()
    {
        DeviceApplyErr::Refused(e) => assert!(e.problems[0].message.contains("read ops")),
        other => panic!("{other:?}"),
    }
    // the plan shows the exact command, the effect and the newest backup
    let p = t
        .plan_devices(&me(), &Grant::all(), &op("arcade.backup.now", json!({})))
        .unwrap();
    let s = &p.steps[0];
    assert_eq!(s["risk"], "R2");
    assert_eq!(s["scope"], "devices:write");
    assert_eq!(s["rate_limit_s"], 600);
    assert!(s["summary"].as_str().unwrap().contains("flynnosd stops"));
    assert_eq!(
        s["details"]["args"],
        json!([
            "start",
            "--no-block",
            "--no-ask-password",
            "--",
            "sea-backup.service"
        ])
    );
    assert_eq!(
        s["details"]["newest_backup"]["file"],
        "sea-2026-12-09.flynnosx"
    );
    assert_eq!(s["why"], "check the box after the update");
    // planning only read the unit's state
    assert!(r.calls().iter().all(|(_, a)| a[0] == "show"));
    assert_eq!(records(&t), 0);
    let a = applied(t.apply_devices(&me(), &Grant::all(), p.n, "k1").unwrap());
    assert!(a.ok(), "{a:?}");
    assert!(a.last_receipt.is_some());
    let start: Vec<_> = r
        .calls()
        .into_iter()
        .filter(|(_, a)| a[0] == "start")
        .collect();
    assert_eq!(start.len(), 1);
    assert_eq!(
        start[0].1,
        [
            "start",
            "--no-block",
            "--no-ask-password",
            "--",
            "sea-backup.service"
        ]
    );
    // the ledger has the intent and the outcome: who, when, why
    t.reader().read_chain(|v, l| {
        let recs: Vec<_> = v.device_actions.values().collect();
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].rec.phase, "intent");
        assert_eq!(recs[1].rec.phase, "outcome");
        for r in &recs {
            assert_eq!(r.rec.action, "arcade.backup.now");
            assert_eq!(r.rec.device, "arcade");
            assert_eq!(r.rec.risk, "R2");
            assert_eq!(r.full_rec(l).unwrap().why, "check the box after the update");
            assert_eq!(r.meta.agent, "claude");
            assert!(r.meta.t > 0);
        }
        assert_eq!(recs[1].rec.ok, Some(true));
        assert_eq!(recs[1].full_rec(l).unwrap().args, Some(json!({})));
    });
    // once per 10 minutes
    let p = t
        .plan_devices(&me(), &Grant::all(), &op("arcade.backup.now", json!({})))
        .unwrap();
    let a = applied(t.apply_devices(&me(), &Grant::all(), p.n, "k2").unwrap());
    assert_eq!(a.results[0].code, Some("too_many"));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn backup_now_without_the_polkit_rule_fails_recorded_and_names_the_fix() {
    let d = tmpdir("polkit");
    let r = FakeRunner::new(Box::new(|program, args| {
        if program == "systemctl" && args[0] == "start" {
            Ok(RunOut {
                status: 4,
                stderr: "Failed to start sea-backup.service: Access denied\n".into(),
                ..RunOut::default()
            })
        } else {
            healthy(program, args)
        }
    }));
    let t = boot(r, &d);
    let p = t
        .plan_devices(&me(), &Grant::all(), &op("arcade.backup.now", json!({})))
        .unwrap();
    let a = applied(t.apply_devices(&me(), &Grant::all(), p.n, "k1").unwrap());
    assert!(!a.ok());
    assert_eq!(a.results[0].code, Some("not_permitted"));
    t.reader().read(|v, _| {
        let o = v.device_actions.values().last().unwrap();
        assert_eq!(o.rec.phase, "outcome");
        assert_eq!(o.rec.ok, Some(false));
        assert_eq!(o.rec.code.as_deref(), Some("not_permitted"));
    });
    // a refused start does not use up the 10-minute window: once the rule
    // is in place, the next try runs (here it is still refused, not limited)
    let p = t
        .plan_devices(&me(), &Grant::all(), &op("arcade.backup.now", json!({})))
        .unwrap();
    let a = applied(t.apply_devices(&me(), &Grant::all(), p.n, "k2").unwrap());
    assert_eq!(a.results[0].code, Some("not_permitted"));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn backup_now_is_refused_while_a_backup_runs_or_when_the_unit_is_missing() {
    let d = tmpdir("busy");
    let r = FakeRunner::new(Box::new(|_, _| {
        ok("Id=sea-backup.service\nLoadState=loaded\nActiveState=activating\nSubState=start\n")
    }));
    let t = boot(r.clone(), &d);
    let e = t
        .plan_devices(&me(), &Grant::all(), &op("arcade.backup.now", json!({})))
        .unwrap_err();
    assert_eq!(e.problems[0].code, "illegal_state");
    let r = FakeRunner::new(Box::new(|_, _| {
        ok("Id=sea-backup.service\nLoadState=not-found\nActiveState=inactive\n")
    }));
    let t = boot(r.clone(), &d);
    let e = t
        .plan_devices(&me(), &Grant::all(), &op("arcade.backup.now", json!({})))
        .unwrap_err();
    assert_eq!(e.problems[0].code, "not_found");
    assert!(r.calls().iter().all(|(_, a)| a[0] == "show"));
    std::fs::remove_dir_all(&d).unwrap();
}

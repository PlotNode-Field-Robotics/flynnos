//! `device_copy` with `text` (FT-2027): what is refused before anything is
//! sent, the record around a put, and a dropped connection. The program on the
//! device is tested in flynnos-devices. Synthetic data only.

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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A ledger that can stop taking records.
struct Ledger {
    inner: MemStore,
    full: Arc<AtomicBool>,
}

impl disc::Store for Ledger {
    type Error = String;
    fn len(&self) -> Result<u64, String> {
        self.inner.len().map_err(|e| format!("{e:?}"))
    }
    fn read(&self, seq: u64) -> Result<Option<Vec<u8>>, String> {
        self.inner.read(seq).map_err(|e| format!("{e:?}"))
    }
    fn append_batch(&mut self, batch: &[Vec<u8>]) -> Result<(), String> {
        if self.full.load(Ordering::SeqCst) {
            return Err("the synthetic disk is full".into());
        }
        self.inner.append_batch(batch).map_err(|e| format!("{e:?}"))
    }
    fn sync(&mut self) -> Result<(), String> {
        self.inner.sync().map_err(|e| format!("{e:?}"))
    }
}

/// How the device answers a put.
#[derive(Clone, Copy, Default)]
enum Answer {
    /// As the program does, with the right hash.
    #[default]
    Wrote,
    WrongHash,
    Refuses,
    /// Ends with no word.
    Silent,
    /// ssh fails with this on stderr.
    Ssh(&'static str),
    /// No answer in time, or the pipe broke.
    Drops,
}

#[derive(Default)]
struct Fake {
    answer: Mutex<Answer>,
    /// (command, stdin)
    got: Mutex<Vec<(String, Vec<u8>)>>,
}

impl Carry for Fake {
    fn answers(&self, _: &str, _: u16) -> bool {
        true
    }
    fn ssh(&self, args: &[String], stdin: &[u8], _: Duration) -> Result<Raw, String> {
        let command = args.last().unwrap().clone();
        self.got
            .lock()
            .unwrap()
            .push((command.clone(), stdin.to_vec()));
        let hash = flynnos_items::canon::sha256_hex(stdin);
        let out = |status, stdout: String, stderr: &str| Raw {
            status,
            stdout: stdout.into_bytes(),
            stderr: stderr.into(),
        };
        let path = "/home/claude/FlynnOS-inbox/notes.md";
        Ok(match *self.answer.lock().unwrap() {
            Answer::Wrote => out(0, format!("flynnos-inbox ok {hash} {path}\n"), ""),
            Answer::WrongHash => out(
                0,
                format!("flynnos-inbox ok {} {path}\n", "0".repeat(64)),
                "",
            ),
            Answer::Refuses => out(6, "flynnos-inbox no FlynnOS-inbox is a link\n".into(), ""),
            Answer::Silent => out(0, String::new(), ""),
            Answer::Ssh(e) => out(255, String::new(), e),
            Answer::Drops => return Err("the device stopped answering".into()),
        })
    }
}

struct Rig {
    core: Core<Ledger>,
    fake: Arc<Fake>,
    full: Arc<AtomicBool>,
}

fn rig() -> Rig {
    let zone = HomeZone::default();
    let full = Arc::new(AtomicBool::new(false));
    let tron = Tron::boot(
        Ledger {
            inner: MemStore::new(),
            full: full.clone(),
        },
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
    Rig { core, fake, full }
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
    /// A device on the list and ready; its id.
    fn device(&self, name: &str, system: &str, job: &str, address: &str) -> String {
        let p = self.ok(
            "plan",
            json!({"ops": [{"op": "create", "kind": "device", "fields": {"name": name,
                "job": job, "system": system, "addresses": [address]}}]}),
        );
        self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": format!("k-create-{name}")}),
        );
        self.ok("device", json!({"do": "accept", "device": name}))["device"]
            .as_str()
            .map_or_else(|| name.to_owned(), str::to_owned)
    }
    fn bench(&self) {
        self.device("bench", "Synthetic Linux", "test bench", "bench.example");
    }
    fn put(&self, args: Value) -> (Value, bool) {
        self.call(&common::agent("desk-a"), "device_copy", args)
    }
    fn sent(&self) -> usize {
        self.fake.got.lock().unwrap().len()
    }
    /// Refused with `code`, `words` in the message, nothing sent or recorded.
    fn refused(&self, args: Value, code: &str, words: &str) {
        let (v, err) = self.put(args.clone());
        assert!(err && v["error"]["code"] == code, "{args}: {v}");
        assert!(
            v["error"]["message"].as_str().unwrap().contains(words),
            "{words}: {v}"
        );
        assert_eq!(self.sent(), 0, "nothing was sent");
        assert!(self.core.tron.device_job(1).is_none(), "nothing recorded");
    }
}

fn put(device: &str) -> Value {
    json!({"device": device, "to": "device", "filename": "notes.md",
        "text": "# synthetic\n$(echo no)\n", "why": "synthetic check"})
}

fn with(mut v: Value, k: &str, x: Value) -> Value {
    v[k] = x;
    v
}

#[test]
fn a_put_is_recorded_sends_the_text_on_stdin_and_says_how_to_undo() {
    let r = rig();
    r.bench();
    let (v, err) = r.put(put("bench"));
    assert!(!err && v["ok"] == true && v["state"] == "done", "{v}");
    assert_eq!(v["path"], "/home/claude/FlynnOS-inbox/notes.md", "{v}");
    let job = v["job"].as_str().unwrap().to_owned();
    assert!(v["hint"].as_str().unwrap().contains(&job), "{v}");
    let undo = v["next_call"]["arguments"]["command"].as_str().unwrap();
    assert!(undo.contains(v["sha256"].as_str().unwrap()), "{undo}");

    let got = r.fake.got.lock().unwrap().clone();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1, b"# synthetic\n$(echo no)\n");
    assert!(
        !got[0].0.contains("$(echo no)"),
        "the text is on no command line"
    );

    let j = r.core.tron.device_job(1).unwrap();
    assert_eq!(
        (j.put, j.state.as_str(), j.ok, j.why.as_str()),
        (true, "done", Some(true), "synthetic check")
    );
    assert!(j.command.contains("notes.md") && j.command.contains(v["sha256"].as_str().unwrap()));
    assert!(!format!("{j:?}").contains("echo no"), "{j:?}");

    let c = r.ok("device", json!({"do": "check", "job": job}));
    assert_eq!(
        (&c["state"], &c["ok"]),
        (&json!("done"), &json!(true)),
        "{c}"
    );
    assert_eq!(r.sent(), 1, "check asks no device about a put");
}

#[test]
fn a_dropped_connection_is_unknown_and_never_done() {
    for answer in [
        Answer::Drops,
        Answer::Silent,
        Answer::Ssh("client_loop: send disconnect: Broken pipe"),
    ] {
        let r = rig();
        r.bench();
        *r.fake.answer.lock().unwrap() = answer;
        let (v, err) = r.put(put("bench"));
        assert!(err && v["error"]["state"] == "unknown", "{v}");
        assert!(
            v["error"]["message"]
                .as_str()
                .unwrap()
                .starts_with("outcome unknown"),
            "{v}"
        );
        let j = r.core.tron.device_job(1).unwrap();
        assert_eq!((j.state.as_str(), j.ok), ("unknown", None));
        let c = r.ok("device", json!({"do": "check", "job": "J-1"}));
        assert_eq!((&c["state"], &c["ok"]), (&json!("unknown"), &Value::Null));
    }
}

#[test]
fn a_device_that_refuses_or_differs_or_never_got_it_is_not_done() {
    for (answer, code, state) in [
        (Answer::Refuses, "illegal_state", "done"),
        (Answer::WrongHash, "conflict", "done"),
        (
            Answer::Ssh("Permission denied (publickey)."),
            "unavailable",
            "not_started",
        ),
    ] {
        let r = rig();
        r.bench();
        *r.fake.answer.lock().unwrap() = answer;
        let (v, err) = r.put(put("bench"));
        assert!(err && v["error"]["code"] == code, "{v}");
        let j = r.core.tron.device_job(1).unwrap();
        assert_eq!((j.state.as_str(), j.ok), (state, Some(false)), "{v}");
    }
}

#[test]
fn no_record_no_write() {
    let r = rig();
    r.bench();
    r.full.store(true, Ordering::SeqCst);
    let (v, err) = r.put(put("bench"));
    assert!(err && v["error"]["code"] == "unavailable", "{v}");
    assert_eq!(r.sent(), 0, "nothing was sent");
}

#[test]
fn bad_names_texts_and_arguments_are_refused_before_anything() {
    let r = rig();
    r.bench();
    for name in ["../x.md", "a/b.md", ".x.md", "-x.md", "a\nb.md", "run.sh"] {
        r.refused(
            with(put("bench"), "filename", json!(name)),
            "invalid_argument",
            "filename",
        );
    }
    for text in ["#!/bin/sh\n", "a\u{0}b", "PK\u{3}\u{4}"] {
        r.refused(
            with(put("bench"), "text", json!(text)),
            "invalid_argument",
            "refused",
        );
    }
    let token = format!("token ghp_{}", "abcdefghij0123456789");
    r.refused(
        with(put("bench"), "text", json!(token)),
        "invalid_argument",
        "key or token",
    );
    let (v, _) = r.put(with(put("bench"), "text", json!(token)));
    assert!(!v.to_string().contains("ghp_"), "not repeated: {v}");
    // 256 KiB in characters, more in bytes
    r.refused(
        with(put("bench"), "text", json!("é".repeat(131_073))),
        "invalid_argument",
        "256 KiB",
    );
    for (k, x) in [
        ("to", json!("arcade")),
        ("path", json!("/tmp/x.md")),
        ("arcade_path", json!("/home/claude/x")),
        ("store_blob", json!(true)),
        ("attach", json!("FT-1")),
    ] {
        r.refused(with(put("bench"), k, x), "invalid_argument", "to: device");
    }
}

#[test]
fn only_a_mac_a_pi_or_linux_may_take_a_file() {
    for (system, job, address, words) in [
        (
            "Home Assistant OS 13",
            "home",
            "ha.example",
            "Home Assistant",
        ),
        (
            "Arch Linux ARM",
            "PiKVM for the desk",
            "kvm.example",
            "PiKVM",
        ),
        (
            "Debian GNU/Linux 12",
            "drives the solar charger",
            "s.example",
            "solar",
        ),
        (
            "Debian GNU/Linux 12",
            "battery monitor",
            "b.example",
            "solar or battery",
        ),
        ("", "mystery box", "m.example", "does not say"),
        ("Windows 11", "desk", "w.example", "does not say"),
        ("Debian GNU/Linux 12", "the server", "127.0.0.1", "ARCADE"),
    ] {
        let r = rig();
        r.device("odd", system, job, address);
        r.refused(put("odd"), "not_permitted", words);
    }
}

#[test]
fn waiting_and_unknown_devices_and_weak_connections_are_refused() {
    let r = rig();
    let p = r.ok(
        "plan",
        json!({"ops": [{"op": "create", "kind": "device", "fields": {"name": "new",
            "job": "bench", "system": "Synthetic Linux", "addresses": ["n.example"]}}]}),
    );
    r.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-create-new"}),
    );
    r.refused(put("new"), "illegal_state", "waiting");
    r.refused(put("nothing"), "not_found", "no device");

    let weak = Ident {
        actor: Some(Actor {
            agent: "remote-claude".into(),
            session: "g0123456789ab.s1".into(),
        }),
        door: flynnos_sextant::Door::Remote,
        scopes: Some(ScopeSet::parse("flynnos:read flynnos:write devices:read").unwrap()),
    };
    let (v, err) = r.call(&weak, "device_copy", put("new"));
    assert!(err && v["error"]["needs_scope"] == "devices:shell", "{v}");
    assert_eq!(r.sent(), 0);
}

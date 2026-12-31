//! `device_copy` with `text` (FT-2027): only machines on the server's list
//! get a file, what is refused before anything is sent, the record around a put, and a dropped connection. The program on the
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
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Synthetic host keys: the key type and 32 equal bytes.
const BENCH: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB";
const OTHER: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgIC";

fn print_of(key: &str) -> String {
    flynnos_devices::fingerprint::of(key).expect("a key line")
}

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
    /// Names a file that is not in the inbox.
    Elsewhere,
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
    /// The known_hosts file of each call, as it was then.
    pins: Mutex<Vec<String>>,
}

impl Carry for Fake {
    fn answers(&self, _: &str, _: u16) -> bool {
        true
    }
    fn ssh(&self, args: &[String], stdin: &[u8], _: Duration) -> Result<Raw, String> {
        let command = args.last().unwrap().clone();
        assert!(
            args.iter().any(|a| a == "StrictHostKeyChecking=yes"),
            "{args:?}"
        );
        let file = args
            .iter()
            .find_map(|a| a.strip_prefix("UserKnownHostsFile="))
            .unwrap();
        self.pins
            .lock()
            .unwrap()
            .push(std::fs::read_to_string(file).unwrap());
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
            Answer::Elsewhere => out(0, format!("flynnos-inbox ok {hash} /etc/notes.md\n"), ""),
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

/// A server that lists the bench's key only.
fn rig() -> Rig {
    rig_listing(vec![print_of(BENCH)])
}

fn rig_listing(inbox: Vec<String>) -> Rig {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "inbox-it-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(dir.join("known")).unwrap();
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
    let reach = Reach::with_carry(&dir, fake.clone());
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_reach(Some(Arc::new(reach)))
    .with_inbox(inbox);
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
    /// A device on the list and ready, showing `key`.
    fn device(&self, name: &str, system: &str, address: &str, keys: &[&str]) {
        let p = self.ok(
            "plan",
            json!({"ops": [{"op": "create", "kind": "device", "fields": {"name": name,
                "job": "synthetic", "system": system, "addresses": [address],
                "host_keys": keys}}]}),
        );
        self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": format!("k-create-{name}")}),
        );
        self.ok("device", json!({"do": "accept", "device": name}));
    }
    fn bench(&self) {
        self.device("bench", "Synthetic Linux", "bench.example", &[BENCH]);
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
fn only_a_listed_host_key_gets_a_file_and_only_that_key_is_trusted() {
    let r = rig();
    r.device("other", "Synthetic Linux", "o.example", &[OTHER]);
    r.refused(put("other"), "not_permitted", "inbox list");

    // a record with a listed and an unlisted key: the call trusts the listed one
    let r = rig();
    r.device("bench", "Synthetic Linux", "bench.example", &[OTHER, BENCH]);
    let (v, err) = r.put(put("bench"));
    assert!(!err, "{v}");
    let pins = r.fake.pins.lock().unwrap().clone();
    assert_eq!(pins, [format!("DV-1-inbox {BENCH}\n")]);
    assert!(r.fake.got.lock().unwrap()[0].0.starts_with("sh -c "));

    // a record with no host key at all is never contacted
    let r = rig();
    r.device("bare", "Synthetic Linux", "bare.example", &[]);
    r.refused(put("bare"), "not_permitted", "inbox list");
}

#[test]
fn home_assistant_relabelled_or_listed_twice_is_still_refused() {
    let r = rig();
    // the box says it is a Pi: its record decides nothing
    r.device("pi", "Debian GNU/Linux 12", "ha.example", &[OTHER]);
    r.refused(put("pi"), "not_permitted", "inbox list");
    // a second record for the same box, under another address
    r.device("pi two", "Raspbian", "192.0.2.6", &[OTHER]);
    r.refused(put("pi two"), "not_permitted", "inbox list");
}

#[test]
fn an_empty_list_turns_it_off_and_arcade_is_refused_even_when_listed() {
    let r = rig_listing(Vec::new());
    r.bench();
    r.refused(put("bench"), "not_supported", "[devices] inbox");

    let r = rig();
    r.device("arcade", "Synthetic Linux", "localhost", &[BENCH]);
    r.refused(put("arcade"), "not_permitted", "ARCADE");
}

#[test]
fn a_path_outside_the_inbox_is_unknown_and_gets_no_undo() {
    let r = rig();
    r.bench();
    *r.fake.answer.lock().unwrap() = Answer::Elsewhere;
    let (v, err) = r.put(put("bench"));
    assert!(err && v["error"]["state"] == "unknown", "{v}");
    assert!(!v.to_string().contains("rm "), "{v}");
}

#[test]
fn a_put_with_no_outcome_is_among_the_callers_recent_jobs() {
    let r = rig();
    r.bench();
    let who = common::agent("desk-a");
    let actor = who.actor.clone().unwrap();
    let p = flynnos_tron::principal::Principal::mcp_accept(actor.agent, actor.session);
    let reach = Reach::with_carry(std::path::Path::new("/nowhere"), r.fake.clone());
    let m = flynnos_devices::reach::Machine {
        id: "DV-1".into(),
        name: "bench".into(),
        addresses: vec![],
        port: 22,
        login: "claude".into(),
        host_keys: vec![],
    };
    r.core
        .tron
        .device_record_put(&p, &reach, &m, "notes.md", 1, &"0".repeat(64), "synthetic")
        .unwrap();
    assert_eq!(r.core.tron.device_job(1).unwrap().state, "unknown");
    let b = r.ok("brief", json!({}));
    let jobs = &b["devices"]["your_jobs"];
    assert_eq!(
        (&jobs[0]["job"], &jobs[0]["state"]),
        (&json!("J-1"), &json!("unknown")),
        "{b}"
    );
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

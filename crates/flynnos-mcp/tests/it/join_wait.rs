//! `--join --join-wait SECS` (FT-1630): a long job's client outlives the
//! ledger service being away, at the start and in the middle, and repeats
//! only what cannot be written twice.
//!
//! The middle cases use a [`Relay`]: the client joins the relay's socket,
//! the relay passes every line to the real service, and for one chosen call
//! it keeps the answer back, kills the service (SIGKILL), starts a new one on
//! the same ledger and hangs up. So the call was carried out, its answer is
//! lost, and that happens every time, not by luck.

use crate::hub::{BIN, Client, dir, socket, spawn_alone};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A ledger service this test starts and stops itself.
struct Service(Child);

impl Service {
    fn start(ledger: &Path) -> Service {
        Service(spawn_alone(
            Command::new(BIN)
                .args(["--hub", "--hub-idle", "120", "--data"])
                .arg(ledger)
                .env_remove("FLYNNOS_READ_ONLY")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        ))
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Listen where the service of `ledger` would.
fn listen(ledger: &Path) -> UnixListener {
    let sock = socket(ledger);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(sock.parent().unwrap())
        .unwrap();
    UnixListener::bind(sock).unwrap()
}

#[derive(Default)]
struct Seen {
    /// The id whose answer is lost with the service, once.
    lose: Option<u64>,
    /// The id of every request that reached the service.
    ids: Vec<u64>,
}

struct Relay {
    dir: PathBuf,
    /// The ledger the client is told to join.
    door: PathBuf,
    seen: Arc<Mutex<Seen>>,
    service: Arc<Mutex<Option<Service>>>,
}

impl Relay {
    fn start(tag: &str) -> Relay {
        let dir = dir(tag);
        let (real, door) = (dir.join("r.seg"), dir.join("d.seg"));
        let listener = listen(&door);
        let seen = Arc::new(Mutex::new(Seen::default()));
        let service = Arc::new(Mutex::new(Some(Service::start(&real))));
        let (s, sv) = (seen.clone(), service.clone());
        std::thread::spawn(move || {
            for c in listener.incoming().map_while(Result::ok) {
                let (s, sv, real) = (s.clone(), sv.clone(), real.clone());
                std::thread::spawn(move || pass(c, &real, &s, &sv));
            }
        });
        Relay {
            dir,
            door,
            seen,
            service,
        }
    }

    fn client(&self, extra: &[&str]) -> Client {
        let mut a = vec!["--agent", "job", "--session", "s-job"];
        a.extend(["--join", "--join-wait", "60"]);
        a.extend(extra);
        Client::spawn(&self.door, &a, 30, &[])
    }

    /// Lose the answer of `c`'s next request; how often a request came is
    /// [`Relay::times`].
    fn lose_next(&self, c: &Client) -> u64 {
        self.seen.lock().unwrap().lose = Some(c.next);
        c.next
    }

    fn times(&self, id: u64) -> usize {
        let s = self.seen.lock().unwrap();
        assert_eq!(s.lose, None, "the answer was never lost");
        s.ids.iter().filter(|i| **i == id).count()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        drop(
            self.service
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take(),
        );
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// One client of the relay, until either side hangs up.
fn pass(
    client: UnixStream,
    real: &Path,
    seen: &Arc<Mutex<Seen>>,
    service: &Mutex<Option<Service>>,
) {
    let start = Instant::now();
    let up = loop {
        match UnixStream::connect(socket(real)) {
            Ok(u) => break u,
            Err(_) if start.elapsed() < Duration::from_secs(30) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return,
        }
    };
    let (from, mut to) = (client.try_clone().unwrap(), up.try_clone().unwrap());
    let s = seen.clone();
    std::thread::spawn(move || {
        for l in BufReader::new(from).lines().map_while(Result::ok) {
            let v: Value = serde_json::from_str(&l).unwrap();
            if let Some(id) = v["id"].as_u64() {
                s.lock().unwrap().ids.push(id);
            }
            if writeln!(to, "{l}").is_err() {
                return;
            }
        }
        let _ = to.shutdown(std::net::Shutdown::Both);
    });
    let mut back = client.try_clone().unwrap();
    for l in BufReader::new(up).lines().map_while(Result::ok) {
        let v: Value = serde_json::from_str(&l).unwrap();
        let lost = {
            let mut s = seen.lock().unwrap();
            let hit = s.lose.is_some() && v["id"].as_u64() == s.lose;
            if hit {
                s.lose = None;
            }
            hit
        };
        if lost {
            let mut g = service.lock().unwrap();
            if g.take().is_some() {
                *g = Some(Service::start(real));
            }
            break;
        }
        if writeln!(back, "{l}").is_err() {
            break;
        }
    }
    let _ = client.shutdown(std::net::Shutdown::Both);
}

fn plan(c: &mut Client, subject: &str) -> Value {
    let p = c.tool(
        "plan",
        json!({"ops":[{"op":"create","kind":"epic","fields":{"subject": subject}}]}),
    );
    p["plan_id"].clone()
}

#[test]
fn a_read_and_a_keyed_write_carry_on_over_a_restart_and_write_once() {
    let r = Relay::start("jwkey");
    let mut c = r.client(&[]);
    let id = plan(&mut c, "one");
    // the write is made, then its answer is lost
    let n = r.lose_next(&c);
    let a = c.request(
        "tools/call",
        json!({"name":"apply","arguments":{"plan_id": id, "idempotency_key":"key-join-0001"}}),
    );
    assert!(a.get("error").is_none(), "{a}");
    assert_ne!(a["result"]["isError"], json!(true), "{a}");
    assert!(a.to_string().contains("Replayed"), "{a}");
    assert_eq!(r.times(n), 2, "sent again once");
    // a lost read is simply read again; and there is one item, not two
    let n = r.lose_next(&c);
    assert_eq!(c.total(), 1);
    assert_eq!(r.times(n), 2);
    c.close();
}

#[test]
fn a_write_with_no_key_is_not_repeated_and_the_job_stays_connected() {
    let r = Relay::start("jwrun");
    let mut c = r.client(&[]);
    let n = r.lose_next(&c);
    let a = c.request(
        "tools/call",
        json!({"name":"device","arguments":{"do":"run","device":"none","command":"true","why":"test"}}),
    );
    let m = a["error"]["message"].as_str().unwrap_or_default();
    assert!(m.contains("not known if it was written"), "{a}");
    // the same connection answers the next call
    assert_eq!(c.total(), 0);
    assert_eq!(r.times(n), 1, "never sent twice");
    c.close();
}

/// A narrow door would refuse the plan of its last connection as "nothing
/// was done", which is not true of an apply that landed: not sent again.
#[test]
fn a_narrow_doors_lost_apply_is_not_known_and_its_key_still_guards_it() {
    let r = Relay::start("jwnar");
    let mut c = r.client(&["--allow-tools", "find,plan,apply", "--allow-ops", "create"]);
    let id = plan(&mut c, "one");
    let n = r.lose_next(&c);
    let a = c.request(
        "tools/call",
        json!({"name":"apply","arguments":{"plan_id": id, "idempotency_key":"key-join-0002"}}),
    );
    let m = a["error"]["message"].as_str().unwrap_or_default();
    assert!(m.contains("not known if it was written"), "{a}");
    assert_eq!(c.total(), 1);
    assert_eq!(r.times(n), 1);
    // planned again under the same key: refused, not written twice
    let id = plan(&mut c, "one");
    let a = c.request(
        "tools/call",
        json!({"name":"apply","arguments":{"plan_id": id, "idempotency_key":"key-join-0002"}}),
    );
    assert!(a.to_string().contains("idempotency_key_reused"), "{a}");
    assert_eq!(c.total(), 1);
    c.close();
}

const HELLO: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#;

/// A joining client with its stderr kept, its first request already sent.
fn joining(ledger: &Path, wait: &str) -> Child {
    let mut c = spawn_alone(
        Command::new(BIN)
            .arg("--data")
            .arg(ledger)
            .args(["--agent", "job", "--join", "--join-wait", wait])
            .env_remove("FLYNNOS_AGENT")
            .env_remove("FLYNNOS_SESSION")
            .env_remove("FLYNNOS_READ_ONLY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    );
    writeln!(c.stdin.as_mut().unwrap(), "{HELLO}").unwrap();
    c
}

/// Reads its stderr until it says that it waits (its start-up line comes
/// first), and gives what was read.
fn until_waiting(err: &mut impl BufRead) -> String {
    let mut said = String::new();
    while !said.contains("waiting up to") && err.read_line(&mut said).unwrap() > 0 {}
    said
}

/// Its exit code, stdout and stderr, with its input open to the end.
fn ended(mut c: Child) -> (Option<i32>, String, String) {
    let input = c.stdin.take();
    let start = Instant::now();
    while c.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(40) {
            let _ = c.kill();
            panic!("the client did not stop");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(input);
    let o = c.wait_with_output().unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (o.status.code(), text(&o.stdout), text(&o.stderr))
}

#[test]
fn a_service_that_comes_up_within_the_limit_is_joined() {
    let d = dir("jwlate");
    let ledger = d.join("l.seg");
    let mut c = joining(&ledger, "60");
    // it says that it waits, then the service starts
    let mut err = BufReader::new(c.stderr.take().unwrap());
    let mut said = until_waiting(&mut err);
    assert!(said.contains("waiting up to 60 s"), "{said}");
    let _s = Service::start(&ledger);
    let mut line = String::new();
    BufReader::new(c.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["result"]["serverInfo"]["name"], "flynnos-mcp", "{v}");
    drop(c.stdin.take());
    assert!(c.wait().unwrap().success());
    err.read_to_string(&mut said).unwrap();
    assert_eq!(said.matches("waiting up to").count(), 1, "{said}");
    assert_eq!(said.matches("is back").count(), 1, "{said}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_call_cancelled_while_the_service_is_away_is_never_sent() {
    let mut c = joining(&dir("jwcan").join("d.seg"), "60");
    // one write, before there is any service: a run, its cancel, a read
    let ahead = [
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"device",
            "arguments":{"do":"run","device":"none","command":"true","why":"test"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"find",
            "arguments":{"queries":[{"count_only":true}]}}}),
    ]
    .map(|v| format!("{v}\n"))
    .concat();
    let input = c.stdin.as_mut().unwrap();
    input.write_all(ahead.as_bytes()).unwrap();
    let said = until_waiting(&mut BufReader::new(c.stderr.as_mut().unwrap()));
    assert!(said.contains("waiting up to 60 s"), "{said}");
    let r = Relay::start("jwcan");
    let ids: Vec<Value> = BufReader::new(c.stdout.take().unwrap())
        .lines()
        .take(2)
        .map(|l| serde_json::from_str::<Value>(&l.unwrap()).unwrap()["id"].clone())
        .collect();
    assert_eq!(ids, [1, 3]);
    assert_eq!(r.seen.lock().unwrap().ids, [1, 3], "the run was sent");
    drop(c.stdin.take());
    assert!(c.wait().unwrap().success());
}

#[test]
fn a_service_that_never_comes_ends_the_job_at_the_limit_with_a_plain_message() {
    let d = dir("jwnone");
    let start = Instant::now();
    let (code, out, err) = ended(joining(&d.join("l.seg"), "1"));
    assert!(start.elapsed() >= Duration::from_secs(1));
    assert_eq!(code, Some(2), "{err}");
    assert!(err.contains("for 1 s (--join-wait)"), "{err}");
    assert!(err.contains("systemctl status flynnosd"), "{err}");
    // no answer is made up for the open call: a caller sees the door close
    assert_eq!(out, "");
    // like --join, it creates nothing
    assert!(std::fs::read_dir(&d).unwrap().next().is_none());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_service_that_greets_and_hangs_up_ends_the_job_at_the_limit_with_no_busy_loop() {
    let d = dir("jwhang");
    let ledger = d.join("l.seg");
    let listener = listen(&ledger);
    let asked = Arc::new(Mutex::new(0));
    let n = asked.clone();
    std::thread::spawn(move || {
        for c in listener.incoming().map_while(Result::ok) {
            *n.lock().unwrap() += 1;
            let mut from = BufReader::new(&c);
            for answer in [
                r#"{"ok":true,"pid":1}"#,
                r#"{"jsonrpc":"2.0","id":1,"result":{}}"#,
            ] {
                let _ = from.read_line(&mut String::new());
                let _ = writeln!(&c, "{answer}");
            }
        }
    });
    let start = Instant::now();
    let (code, _, err) = ended(joining(&ledger, "3"));
    assert!(start.elapsed() >= Duration::from_secs(3));
    assert_eq!(code, Some(2), "{err}");
    assert!(err.contains("for 3 s (--join-wait)"), "{err}");
    // pauses of 0.1, 0.2, 0.4, 0.8 and 1.6 s: a handful, not thousands
    let n = *asked.lock().unwrap();
    assert!((2..=10).contains(&n), "asked {n} times in 3 s");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_refusal_is_not_waited_out() {
    let d = dir("jwno");
    let ledger = d.join("l.seg");
    let listener = listen(&ledger);
    let asked = Arc::new(Mutex::new(0));
    let n = asked.clone();
    std::thread::spawn(move || {
        for c in listener.incoming().map_while(Result::ok) {
            *n.lock().unwrap() += 1;
            let mut l = String::new();
            let _ = BufReader::new(&c).read_line(&mut l);
            let _ = writeln!(&c, r#"{{"ok":false,"error":"this key is not listed"}}"#);
        }
    });
    // the limit is far beyond what `ended` allows
    let (code, _, err) = ended(joining(&ledger, "3600"));
    assert_eq!(code, Some(2), "{err}");
    assert!(err.contains("this key is not listed"), "{err}");
    assert_eq!(*asked.lock().unwrap(), 1);
    let _ = std::fs::remove_dir_all(&d);
}

/// FT-1394: a service that takes a door's allow list but not its limits
/// answers `allow: true` alone. The limited door must not open on it.
#[test]
fn regression_1394_a_limited_door_refuses_a_service_that_drops_its_limits() {
    let d = dir("jwlim");
    let ledger = d.join("l.seg");
    let listener = listen(&ledger);
    std::thread::spawn(move || {
        for c in listener.incoming().map_while(Result::ok) {
            let _ = BufReader::new(&c).read_line(&mut String::new());
            let _ = writeln!(&c, r#"{{"ok":true,"pid":1,"allow":true}}"#);
        }
    });
    let c = spawn_alone(
        Command::new(BIN)
            .arg("--data")
            .arg(&ledger)
            .args(["--agent", "job", "--join", "--join-wait", "5"])
            .args(["--allow-tools", "get,plan,apply", "--allow-ops", "update"])
            .args(["--limit", "update:fields=status"])
            .env_remove("FLYNNOS_AGENT")
            .env_remove("FLYNNOS_SESSION")
            .env_remove("FLYNNOS_READ_ONLY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    );
    // an open input: only a refusal ends the client
    let (code, _, err) = ended(c);
    assert_eq!(code, Some(2), "{err}");
    assert!(
        err.contains("does not enforce this door's --limit"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

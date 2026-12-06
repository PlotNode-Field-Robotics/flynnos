//! Many stdio `flynnos-mcp --data FILE` processes at once over one ledger:
//! they share the one ledger service (`--hub`) that the first of them starts,
//! write through it with their own identities, survive the service dying
//! (even by SIGKILL, which leaves a dead socket behind), and the service goes
//! away on its own once no client is left.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_flynnos-mcp");

/// A fresh, short directory (Unix socket paths are limited to ~100 bytes).
fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fmh-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next: u64,
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Client {
    fn start(ledger: &Path, agent: &str, idle: u64) -> Client {
        let mut child = Command::new(BIN)
            .args([
                "--data",
                ledger.to_str().unwrap(),
                "--agent",
                agent,
                "--session",
                &format!("s-{agent}"),
                "--hub-idle",
                &idle.to_string(),
            ])
            .env_remove("FLYNNOS_AGENT")
            .env_remove("FLYNNOS_SESSION")
            .env_remove("FLYNNOS_READ_ONLY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut c = Client {
            child,
            stdin,
            stdout,
            next: 1,
        };
        let r = c.request(
            "initialize",
            json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}),
        );
        assert_eq!(r["result"]["serverInfo"]["name"], "flynnos-mcp", "{r}");
        c.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        c
    }

    fn send(&mut self, v: Value) {
        let s = self.stdin.as_mut().unwrap();
        writeln!(s, "{v}").unwrap();
        s.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        loop {
            let mut line = String::new();
            assert!(
                self.stdout.read_line(&mut line).unwrap() > 0,
                "client closed stdout waiting for {method}"
            );
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == json!(id) {
                return v;
            }
        }
    }

    /// A tool call's structured result; panics on a protocol error.
    fn tool(&mut self, name: &str, args: Value) -> Value {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}));
        assert!(r.get("error").is_none(), "{name}: {r}");
        r["result"]["structuredContent"].clone()
    }

    fn create(&mut self, subject: &str, key: &str) -> Value {
        let p = self.tool(
            "plan",
            json!({"ops":[{"op":"create","kind":"epic","fields":{"subject": subject}}]}),
        );
        assert!(p["plan_id"].is_string(), "{p}");
        self.tool(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": key}),
        )
    }

    fn total(&mut self) -> u64 {
        let r = self.tool("find", json!({"queries":[{"count_only": true}]}));
        r["results"][0]["counts"]["total"].as_u64().unwrap()
    }

    /// Close stdin, as an app does when it stops the server.
    fn close(mut self) {
        drop(self.stdin.take());
        let start = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "client did not exit"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn hub_log(ledger: &Path) -> String {
    let mut p = ledger.as_os_str().to_owned();
    p.push(".mcp/hub.log");
    std::fs::read_to_string(PathBuf::from(p)).unwrap_or_default()
}

fn socket(ledger: &Path) -> PathBuf {
    let mut p = ledger.as_os_str().to_owned();
    p.push(".mcp/sock");
    PathBuf::from(p)
}

/// The pids of the hubs that served this ledger, in order.
fn hub_pids(ledger: &Path) -> Vec<i32> {
    hub_log(ledger)
        .lines()
        .filter_map(|l| l.split("hub: pid ").nth(1))
        .filter_map(|r| r.split_whitespace().next()?.parse().ok())
        .collect()
}

fn wait_until(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "timed out: {what}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn many_clients_at_once_write_through_one_ledger_owner() {
    let d = dir("many");
    let ledger = d.join("l.seg");
    const N: usize = 6;
    // all start at the same instant, with no service running yet
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(N));
    let handles: Vec<_> = (0..N)
        .map(|i| {
            let ledger = ledger.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                let mut c = Client::start(&ledger, &format!("agent-{i}"), 30);
                let done = c.create(&format!("from agent {i}"), &format!("key-agent-{i}-0001"));
                assert!(done.get("error").is_none(), "{done}");
                c
            })
        })
        .collect();
    let mut clients: Vec<Client> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    // every client sees every write
    for c in &mut clients {
        assert_eq!(c.total(), N as u64);
    }
    // each write carries its own client's identity
    let r = clients[0].tool("find", json!({"queries":[{}]}));
    let text = r.to_string();
    for i in 0..N {
        assert!(text.contains(&format!("from agent {i}")), "{text}");
    }
    let h = clients[2].tool("history", json!({})).to_string();
    for i in 0..N {
        assert!(h.contains(&format!("agent-{i}")), "{h}");
    }
    // exactly one process owned the ledger
    assert_eq!(hub_pids(&ledger).len(), 1, "{}", hub_log(&ledger));
    // the socket is private
    use std::os::unix::fs::MetadataExt;
    assert_eq!(
        std::fs::metadata(socket(&ledger)).unwrap().mode() & 0o777,
        0o600
    );
    let mut rd = ledger.as_os_str().to_owned();
    rd.push(".mcp");
    assert_eq!(
        std::fs::metadata(PathBuf::from(rd)).unwrap().mode() & 0o777,
        0o700
    );
    for c in clients {
        c.close();
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn clients_reconnect_when_the_owner_dies_and_a_dead_socket_is_replaced() {
    let d = dir("crash");
    let ledger = d.join("l.seg");
    let mut a = Client::start(&ledger, "alpha", 30);
    let mut b = Client::start(&ledger, "beta", 30);
    a.create("before", "key-alpha-0001");
    let first = hub_pids(&ledger);
    assert_eq!(first.len(), 1);
    // the owner dies hard: its socket file stays behind
    // SAFETY: kill(2) on a pid this test's clients started.
    assert_eq!(unsafe { libc::kill(first[0], libc::SIGKILL) }, 0);
    wait_until("the old owner is gone", || unsafe {
        libc::kill(first[0], 0) != 0
    });
    assert!(socket(&ledger).exists(), "a crash leaves the socket file");
    // both clients carry on: a new owner is started, the data is all there
    assert_eq!(b.total(), 1);
    a.create("after", "key-alpha-0002");
    assert_eq!(b.total(), 2);
    // a brand new client joins the new owner
    let mut c = Client::start(&ledger, "gamma", 30);
    assert_eq!(c.total(), 2);
    let pids = hub_pids(&ledger);
    assert_eq!(pids.len(), 2, "{}", hub_log(&ledger));
    assert_ne!(pids[0], pids[1]);
    // a clean stop (SIGTERM) removes the socket; clients still recover
    assert_eq!(unsafe { libc::kill(pids[1], libc::SIGTERM) }, 0);
    wait_until("the second owner is gone", || unsafe {
        libc::kill(pids[1], 0) != 0
    });
    assert_eq!(c.total(), 2);
    assert_eq!(hub_pids(&ledger).len(), 3);
    for x in [a, b, c] {
        x.close();
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_owner_outlives_its_first_client_and_leaves_when_idle() {
    let d = dir("idle");
    let ledger = d.join("l.seg");
    let mut a = Client::start(&ledger, "alpha", 2);
    a.create("one", "key-alpha-0001");
    a.close();
    // the first app session is gone; the owner is still serving
    let mut b = Client::start(&ledger, "beta", 2);
    assert_eq!(b.total(), 1);
    assert_eq!(hub_pids(&ledger).len(), 1);
    b.close();
    // nobody left: after the idle time it exits and removes its socket
    let pid = hub_pids(&ledger)[0];
    wait_until("the idle owner exits", || unsafe {
        libc::kill(pid, 0) != 0
    });
    assert!(!socket(&ledger).exists());
    assert!(hub_log(&ledger).contains("idle, exiting"));
    // and the ledger opens again with everything in it
    let mut c = Client::start(&ledger, "gamma", 1);
    assert_eq!(c.total(), 1);
    c.close();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_ledger_held_by_a_non_sharing_process_is_a_clear_error() {
    let d = dir("held");
    let ledger = d.join("l.seg");
    // an --http server owns the ledger directly and does not share it
    let mut http = Command::new(BIN)
        .args(["--data", ledger.to_str().unwrap(), "--http", "127.0.0.1:0"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(http.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert!(line.contains("/mcp"), "{line}");
    let start = Instant::now();
    let out = Command::new(BIN)
        .args(["--data", ledger.to_str().unwrap(), "--agent", "a"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let _ = http.kill();
    let _ = http.wait();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("does not share it"), "{err}");
    assert!(start.elapsed() < Duration::from_secs(60));
    let _ = std::fs::remove_dir_all(&d);
}

/// What the desktop app does: one server for the main chat, then a pool of
/// four more within about a second, then it kills the first and starts
/// another. Every one answers initialize, none dies on the ledger lock, and
/// all of them, old and new, still write.
#[test]
fn an_app_starting_one_then_four_then_killing_the_first_still_writes_everywhere() {
    let d = dir("app");
    let ledger = d.join("l.seg");
    let mut main = Client::start(&ledger, "main", 30);
    let pool: Vec<_> = (0..4)
        .map(|i| {
            let ledger = ledger.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20 * i));
                Client::start(&ledger, &format!("pool-{i}"), 30)
            })
        })
        .collect();
    // the first is killed while the pool is still starting
    main.create("main before", "key-main-0001");
    let _ = main.child.kill();
    let _ = main.child.wait();
    drop(main);
    let mut pool: Vec<Client> = pool.into_iter().map(|h| h.join().unwrap()).collect();
    for (i, c) in pool.iter_mut().enumerate() {
        let r = c.create(&format!("pool {i}"), &format!("key-pool-{i}-0001"));
        assert!(r.get("error").is_none(), "{r}");
    }
    // the app restarts its main server
    let mut again = Client::start(&ledger, "main", 30);
    again.create("main after", "key-main-0002");
    assert_eq!(again.total(), 6);
    for c in &mut pool {
        assert_eq!(c.total(), 6);
    }
    // one owner the whole time, untouched by the killed first client
    assert_eq!(hub_pids(&ledger).len(), 1, "{}", hub_log(&ledger));
    again.close();
    for c in pool {
        c.close();
    }
    let _ = std::fs::remove_dir_all(&d);
}

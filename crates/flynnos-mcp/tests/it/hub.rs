//! Many stdio `flynnos-mcp --data FILE` processes at once over one ledger:
//! they share the one ledger service (`--hub`) that the first of them starts,
//! write through it with their own identities, survive the service dying
//! (even by SIGKILL, which leaves a dead socket behind), and the service goes
//! away on its own once no client is left.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) const BIN: &str = env!("CARGO_BIN_EXE_flynnos-mcp");

/// A fresh, short directory (Unix socket paths are limited to ~100 bytes).
pub(crate) fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fmh-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Spawn one process at a time: where pipes are not created close-on-exec
/// atomically (macOS), a process forked while another thread makes its pipes
/// inherits that pipe's write end, and then its owner never sees end-of-file
/// when it closes it (the "client did not exit" flake).
pub(crate) fn spawn_alone(cmd: &mut Command) -> Child {
    static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
    cmd.spawn().unwrap()
}

pub(crate) struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<Box<dyn Read + Send>>,
    pub(crate) next: u64,
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Client {
    fn start(ledger: &Path, agent: &str, idle: u64) -> Client {
        let session = format!("s-{agent}");
        Client::spawn(
            ledger,
            &["--agent", agent, "--session", &session],
            idle,
            &[],
        )
    }

    /// Any extra arguments and environment (the FLYNNOS_* ones are cleared
    /// first, then `env` is set).
    pub(crate) fn spawn(ledger: &Path, extra: &[&str], idle: u64, env: &[(&str, &str)]) -> Client {
        let idle = idle.to_string();
        let mut cmd = Command::new(BIN);
        cmd.args(["--data", ledger.to_str().unwrap(), "--hub-idle", &idle])
            .args(extra)
            .env_remove("FLYNNOS_AGENT")
            .env_remove("FLYNNOS_SESSION")
            .env_remove("FLYNNOS_READ_ONLY")
            .env_remove("FLYNNOS_TIME_ZONE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in env {
            cmd.env(k, v);
        }
        // Spawn one process at a time: where pipes are not created
        // close-on-exec atomically (macOS), a client forked while another
        // thread makes its pipes inherits that client's stdin write end, and
        // then neither sees end-of-file when its app closes it.
        let mut child = spawn_alone(&mut cmd);
        let stdin = child.stdin.take();
        let stdout = BufReader::new(Box::new(child.stdout.take().unwrap()) as Box<dyn Read + Send>);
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
        let sent = writeln!(s, "{v}").and_then(|()| s.flush());
        if let Err(e) = sent {
            // the client process is gone: say how it ended (a client must
            // survive its hub dying, so this is a real failure, not noise)
            let st = self.child.try_wait();
            panic!("write to the client failed ({e}); client status {st:?}");
        }
    }

    pub(crate) fn request(&mut self, method: &str, params: Value) -> Value {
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
    pub(crate) fn tool(&mut self, name: &str, args: Value) -> Value {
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

    /// After the owner died: a call sent before the client noticed gets the
    /// documented "restarted while this call was in flight" error (the
    /// contract is to check and retry). Ping until the service answers again.
    fn settle(&mut self) {
        let start = Instant::now();
        loop {
            let r = self.request(
                "tools/call",
                json!({"name":"find","arguments":{"queries":[{"count_only": true}]}}),
            );
            if r.get("error").is_none() {
                return;
            }
            let msg = r["error"]["message"].as_str().unwrap_or_default();
            assert!(
                msg.contains("restarted"),
                "unexpected error while settling: {r}"
            );
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "service did not come back: {r}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub(crate) fn total(&mut self) -> u64 {
        let r = self.tool("find", json!({"queries":[{"count_only": true}]}));
        r["results"][0]["counts"]["total"].as_u64().unwrap()
    }

    /// Close stdin, as an app does when it stops the server. Waits for the
    /// event (the client's stdout reaching end of file as it exits), not a
    /// short poll; the bound is generous for loaded CI runners.
    pub(crate) fn close(mut self) {
        drop(self.stdin.take());
        let (tx, rx) = std::sync::mpsc::channel();
        // read the rest of its output on a helper thread, so the bound below
        // holds even if the client never closes its end
        let empty: Box<dyn Read + Send> = Box::new(std::io::empty());
        let mut out = std::mem::replace(&mut self.stdout, BufReader::new(empty));
        std::thread::spawn(move || {
            let mut sink = String::new();
            while out.read_line(&mut sink).is_ok_and(|n| n > 0) {
                sink.clear();
            }
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(90))
            .expect("client did not exit");
        let start = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(90),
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

pub(crate) fn socket(ledger: &Path) -> PathBuf {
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

/// Whether `pid` is now a `flynnos-mcp --hub` for this ledger, by its command
/// line (the order of the arguments a client starts its hub with).
fn is_hub_of(pid: i32, ledger: &Path) -> bool {
    let out = Command::new("ps")
        .args(["-ww", "-o", "args=", "-p", &pid.to_string()])
        .output();
    let want = format!("flynnos-mcp --hub --data {} ", ledger.display());
    out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&want))
}

/// Stops every hub of a ledger when a test ends, pass or fail, and then
/// removes the ledger's folder. A test must not remove that folder itself:
/// the hubs' pids are read from the log in it, and with the log gone nothing
/// was stopped. Each hub left that way stayed up for its idle time, and one
/// that has redacted text holds the scrubber (about 50 MB), so together they
/// did not fit beside the memory hog of the virtual ARCADE (FT-46).
pub(crate) struct Hubs(pub(crate) PathBuf);

impl Drop for Hubs {
    fn drop(&mut self) {
        for pid in hub_pids(&self.0) {
            // the log also names hubs that have ended, and their pids may
            // since belong to anyone's process
            if is_hub_of(pid, &self.0) {
                // SAFETY: kill(2) on a hub serving this test's own ledger.
                unsafe { libc::kill(pid, libc::SIGTERM) };
            }
        }
        if let Some(dir) = self.0.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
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
    let _hubs = Hubs(ledger.clone());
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
}

#[test]
fn clients_reconnect_when_the_owner_dies_and_a_dead_socket_is_replaced() {
    let d = dir("crash");
    let ledger = d.join("l.seg");
    let _hubs = Hubs(ledger.clone());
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
    // No check that the socket file is still there: the connected clients
    // notice the dead owner at once and a new owner replaces the stale file,
    // so whether it exists at this instant is a race (FT-336). That the
    // replacement works is what the rest of the test shows.
    // both clients carry on: a new owner is started, the data is all there
    a.settle();
    b.settle();
    assert_eq!(b.total(), 1);
    a.create("after", "key-alpha-0002");
    assert_eq!(b.total(), 2);
    // a brand new client joins the new owner
    let mut c = Client::start(&ledger, "gamma", 30);
    assert_eq!(c.total(), 2);
    // the log line follows the bind, so a client can be served a moment first
    wait_until("the second owner is logged", || {
        hub_pids(&ledger).len() == 2
    });
    let pids = hub_pids(&ledger);
    assert_eq!(pids.len(), 2, "{}", hub_log(&ledger));
    assert_ne!(pids[0], pids[1]);
    // a clean stop (SIGTERM) removes the socket; clients still recover
    assert_eq!(unsafe { libc::kill(pids[1], libc::SIGTERM) }, 0);
    wait_until("the second owner is gone", || unsafe {
        libc::kill(pids[1], 0) != 0
    });
    c.settle();
    assert_eq!(c.total(), 2);
    wait_until("the third owner is logged", || hub_pids(&ledger).len() == 3);
    for x in [a, b, c] {
        x.close();
    }
}

/// R7 guard for FT-376: a client must outlive its hub dying, every time.
/// The scenario runs 20 times over fresh ledgers; a client that exits on the
/// hub's death shows up as a failed write or a closed stdout.
#[test]
fn a_client_survives_its_owner_dying_repeatedly() {
    // 20 rounds, each with its own ledger, four at a time: a round spends its
    // time waiting for the next service to start.
    std::thread::scope(|s| {
        for first in 0..4 {
            s.spawn(move || (first..20).step_by(4).for_each(survives_one_death));
        }
    });
}

fn survives_one_death(round: usize) {
    let d = dir(&format!("rep{round}"));
    let ledger = d.join("l.seg");
    let _hubs = Hubs(ledger.clone());
    let mut a = Client::start(&ledger, "alpha", 30);
    a.create("before", "key-alpha-0001");
    let first = hub_pids(&ledger);
    assert_eq!(first.len(), 1);
    // SAFETY: kill(2) on a pid this test's clients started.
    assert_eq!(unsafe { libc::kill(first[0], libc::SIGKILL) }, 0);
    // write at once, while the client may be mid-connect to the dead hub
    a.settle();
    assert_eq!(a.total(), 1);
    assert!(
        a.child.try_wait().unwrap().is_none(),
        "client exited in round {round}"
    );
    a.close();
}

#[test]
fn the_owner_outlives_its_first_client_and_leaves_when_idle() {
    let d = dir("idle");
    let ledger = d.join("l.seg");
    let _hubs = Hubs(ledger.clone());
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
}

#[test]
fn a_ledger_held_by_a_non_sharing_process_is_a_clear_error() {
    let d = dir("held");
    let ledger = d.join("l.seg");
    let _hubs = Hubs(ledger.clone());
    // an --http server owns the ledger directly and does not share it
    let mut http = spawn_alone(
        Command::new(BIN)
            .args(["--data", ledger.to_str().unwrap(), "--http", "127.0.0.1:0"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    );
    let mut line = String::new();
    BufReader::new(http.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert!(line.contains("/mcp"), "{line}");
    let start = Instant::now();
    let out = Command::new(BIN)
        .args(["--data", ledger.to_str().unwrap(), "--agent", "a"])
        .env("FLYNNOS_TEST_BUSY_PATIENCE_MS", "1000")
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
}

/// What the desktop app does: one server for the main chat, then a pool of
/// four more within about a second, then it kills the first and starts
/// another. Every one answers initialize, none dies on the ledger lock, and
/// all of them, old and new, still write.
#[test]
fn an_app_starting_one_then_four_then_killing_the_first_still_writes_everywhere() {
    let d = dir("app");
    let ledger = d.join("l.seg");
    let _hubs = Hubs(ledger.clone());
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
}

/// The shared service is configured by its own arguments only: a read-only
/// client that happens to start it does not make it read-only for the rest.
#[test]
fn a_read_only_client_that_starts_the_service_does_not_make_it_read_only() {
    let d = dir("ro");
    let ledger = d.join("l.seg");
    let _hubs = Hubs(ledger.clone());
    let mut ro = Client::spawn(
        &ledger,
        &["--agent", "reader"],
        30,
        &[("FLYNNOS_READ_ONLY", "true"), ("FLYNNOS_SESSION", "x")],
    );
    // planning is a read; applying is refused for this client
    let p = ro.tool(
        "plan",
        json!({"ops":[{"op":"create","kind":"epic","fields":{"subject":"no"}}]}),
    );
    let r = ro.request(
        "tools/call",
        json!({"name":"apply","arguments":{"plan_id": p["plan_id"], "idempotency_key": "key-reader-0001"}}),
    );
    assert_eq!(r["result"]["isError"], true, "{r}");
    assert!(r.to_string().contains("read_only"), "{r}");
    let mut rw = Client::start(&ledger, "writer", 30);
    let a = rw.create("yes", "key-writer-0001");
    assert!(a.get("error").is_none(), "{a}");
    assert_eq!(ro.total(), 1);
    assert_eq!(hub_pids(&ledger).len(), 1);
    ro.close();
    rw.close();
}

/// Two windows with the same --agent and no --session are two sessions.
#[test]
fn the_same_agent_in_two_windows_gets_two_sessions() {
    let d = dir("sess");
    let ledger = d.join("l.seg");
    let _hubs = Hubs(ledger.clone());
    let mut a = Client::spawn(&ledger, &["--agent", "claude"], 30, &[]);
    let mut b = Client::spawn(&ledger, &["--agent", "claude"], 30, &[]);
    a.create("from a", "key-claude-0001");
    b.create("from b", "key-claude-0002");
    let h = a.tool("history", json!({})).to_string();
    let pa = format!("stdio-{}", a.child.id());
    let pb = format!("stdio-{}", b.child.id());
    assert!(h.contains(&pa) && h.contains(&pb), "{h}");
    a.close();
    b.close();
}

/// #255: a client started a hub on flynnosd's data dir while flynnosd was
/// restarting. flynnosd takes the dir over (the hub is asked to stop and
/// hands it over), no new hub takes it while flynnosd is starting, and the
/// client's session survives and is served again afterwards.
#[cfg(target_os = "linux")]
#[test]
fn flynnosd_takes_its_data_dir_over_from_a_hub_and_sessions_survive() {
    use flynnos_platform::DataLock;
    use flynnos_platform::lock::STARTING_FILE;
    let d = dir("takeover");
    // a flynnosd data dir: the ledger is disc.seg in it
    let ledger = d.join("disc.seg");
    let _hubs = Hubs(ledger.clone());
    let mut a = Client::start(&ledger, "alpha", 30);
    a.create("before", "key-take-0001");
    let hub = hub_pids(&ledger)[0];
    // flynnosd starts: the hub is asked to stop and the dir is handed over
    let mut told = None;
    let t = Instant::now();
    let lock = DataLock::acquire_taking_over(&d, Duration::from_secs(20), |p, r| {
        assert!(r.is_ok(), "{r:?}");
        told = Some(p)
    })
    .expect("flynnosd gets the data dir");
    assert_eq!(told, Some(hub as u32));
    assert!(t.elapsed() < Duration::from_secs(15));
    assert!(d.join(STARTING_FILE).exists());
    // while flynnosd is starting, a new hub stays off the dir (exit 4)
    let st = Command::new(BIN)
        .args([
            "--hub",
            "--data",
            ledger.to_str().unwrap(),
            "--hub-idle",
            "5",
        ])
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(st.code(), Some(flynnos_mcp::hub::EXIT_FLYNNOSD));
    // "flynnosd" is up and gone again (here: it lets go); the client's
    // session was waiting for it and is served again, data intact
    std::thread::sleep(Duration::from_secs(1));
    let _ = std::fs::remove_file(d.join(STARTING_FILE));
    drop(lock);
    a.settle();
    assert_eq!(a.total(), 1);
    a.close();
}

/// A synthetic SSH key line's base64 blob (ed25519 shape, fixed bytes).
fn ssh_blob(n: u8) -> String {
    let mut b = Vec::new();
    b.extend_from_slice(&11u32.to_be_bytes());
    b.extend_from_slice(b"ssh-ed25519");
    b.extend_from_slice(&32u32.to_be_bytes());
    b.extend_from_slice(&[n; 32]);
    flynnos_sextant::b64::encode(&b)
}

/// The service's `brief.json` beside the ledger, with these key settings, and
/// an sshd auth-info file for key `n`. Returns the auth file's path.
fn key_setup(d: &Path, mode: &str, listed: &[(&str, u8)], n: u8) -> PathBuf {
    let keys: serde_json::Map<String, Value> = listed
        .iter()
        .map(|(a, k)| {
            let fp = flynnos_mcp::keyid::fingerprint_of_blob(&ssh_blob(*k)).unwrap();
            ((*a).to_string(), json!(fp))
        })
        .collect();
    std::fs::create_dir_all(d.join("sextant")).unwrap();
    std::fs::write(
        d.join("sextant/brief.json"),
        json!({"v": 1, "ssh_identity": mode, "ssh_keys": keys}).to_string(),
    )
    .unwrap();
    let auth = d.join("auth");
    std::fs::write(&auth, format!("publickey ssh-ed25519 {}\n", ssh_blob(n))).unwrap();
    auth
}

/// Stage 6 (FT-187): on the SSH door the key decides who the client is. In
/// warn mode a key listed for desk-a in a client that says `--agent code` is
/// served as desk-a and flagged in `brief`.
#[test]
fn warn_mode_serves_the_listed_keys_agent_and_flags_the_mismatch() {
    let d = dir("keyw");
    let ledger = d.join("l.seg");
    let _hubs = Hubs(ledger.clone());
    let auth = key_setup(&d, "warn", &[("desk-a", 1), ("code", 2)], 1);
    let ssh = [
        ("SSH_CONNECTION", "192.0.2.1 50000 192.0.2.2 22"),
        ("SSH_USER_AUTH", auth.to_str().unwrap()),
    ];
    let mut c = Client::spawn(&ledger, &["--agent", "code"], 30, &ssh);
    let b = c.tool("brief", json!({}));
    assert_eq!(b["actor"]["agent"], "desk-a", "{}", b["actor"]);
    assert_eq!(b["actor"]["door"], "ssh");
    assert_eq!(b["actor"]["key"]["check"], "mismatch", "{}", b["actor"]);
    assert_eq!(b["actor"]["key"]["mode"], "warn");
    c.close();
    // the matching surface is a clean match (the running hub read
    // brief.json at its start; the table is the same, only the key differs)
    let auth = key_setup(&d, "warn", &[("desk-a", 1), ("code", 2)], 2);
    let ssh = [
        ("SSH_CONNECTION", "192.0.2.1 50000 192.0.2.2 22"),
        ("SSH_USER_AUTH", auth.to_str().unwrap()),
    ];
    let mut c = Client::spawn(&ledger, &["--agent", "code"], 30, &ssh);
    let b = c.tool("brief", json!({}));
    assert_eq!(b["actor"]["agent"], "code");
    assert_eq!(b["actor"]["key"]["check"], "match", "{}", b["actor"]);
    // a local client (no SSH) carries no key block
    let mut l = Client::spawn(&ledger, &["--agent", "code"], 30, &[]);
    let b = l.tool("brief", json!({}));
    assert!(b["actor"].get("key").is_none(), "{}", b["actor"]);
    c.close();
    l.close();
}

/// Enforce mode refuses an unlisted key at the hello, and the client says why.
#[test]
fn enforce_mode_refuses_an_unlisted_key_with_a_clear_message() {
    let d = dir("keye");
    let ledger = d.join("l.seg");
    let _hubs = Hubs(ledger.clone());
    let auth = key_setup(&d, "enforce", &[("code", 2)], 9);
    let out = Command::new(BIN)
        .args(["--data", ledger.to_str().unwrap(), "--hub-idle", "5"])
        .args(["--agent", "code"])
        .env_remove("FLYNNOS_AGENT")
        .env("SSH_CONNECTION", "192.0.2.1 50000 192.0.2.2 22")
        .env("SSH_USER_AUTH", &auth)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        err.contains("refused this client") && err.contains("not listed"),
        "{err}"
    );
}

/// Enforce refuses an SSH client that brings no key (no ExposeAuthInfo).
#[test]
fn enforce_mode_refuses_an_ssh_client_without_a_key() {
    let d = dir("keym");
    let ledger = d.join("l.seg");
    let _hubs = Hubs(ledger.clone());
    let _ = key_setup(&d, "enforce", &[("code", 2)], 2);
    let out = Command::new(BIN)
        .args(["--data", ledger.to_str().unwrap(), "--hub-idle", "5"])
        .args(["--agent", "code"])
        .env_remove("FLYNNOS_AGENT")
        .env_remove("SSH_USER_AUTH")
        .env("SSH_CONNECTION", "192.0.2.1 50000 192.0.2.2 22")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("ExposeAuthInfo"), "{err}");
}

/// `--join` only joins a running service: with none running it fails fast and
/// leaves nothing behind (no hub, no run directory, no lock, no log).
#[test]
fn join_with_no_service_fails_fast_and_creates_nothing() {
    let d = dir("join");
    let ledger = d.join("l.seg");
    let before: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().collect();
    assert!(before.is_empty());
    let started = Instant::now();
    let out = Command::new(BIN)
        .args(["--data"])
        .arg(&ledger)
        .args(["--read-only", "true", "--allow-tools", "get", "--join"])
        .env_remove("FLYNNOS_AGENT")
        .env_remove("FLYNNOS_SESSION")
        .env_remove("FLYNNOS_READ_ONLY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("no ledger service answered"), "{err}");
    // nothing appeared in the data folder
    let after: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().collect();
    assert!(after.is_empty(), "{after:?}");
    // and no hub is left running for this ledger
    std::thread::sleep(Duration::from_millis(300));
    assert!(std::fs::read_dir(&d).unwrap().next().is_none());
    let _ = std::fs::remove_dir_all(&d);
}

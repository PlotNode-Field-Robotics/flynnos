//! The ledger service a client starts is detached from it: it holds none of
//! the client's inherited descriptors open (an app waits for its pipes to
//! close), runs in its own session, and lives on after the client dies.
//!
//! Its own test binary: the pipe made here is inheritable on purpose, and
//! any other test spawning a process at the same time would inherit it too.
//! That is why it is not a module of the one program in `tests/it` (FT-1680).

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

const BIN: &str = env!("CARGO_BIN_EXE_flynnos-mcp");

fn hub_pid(log: &std::path::Path) -> Option<i32> {
    std::fs::read_to_string(log)
        .ok()?
        .lines()
        .filter_map(|l| l.split("hub: pid ").nth(1))
        .filter_map(|r| r.split_whitespace().next()?.parse().ok())
        .next()
}

#[test]
fn the_started_service_keeps_no_inherited_pipe_open_and_outlives_its_client() {
    let d = std::env::temp_dir().join(format!("fmd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let ledger = d.join("l.seg");
    let log = d.join("l.seg.mcp/hub.log");

    // a pipe without close-on-exec, as an app might leave one
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: pipe(2) into a two-element array.
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    let (rd, wr) = (fds[0], fds[1]);

    let mut client = Command::new(BIN)
        .args([
            "--data",
            ledger.to_str().unwrap(),
            "--agent",
            "a",
            "--hub-idle",
            "30",
        ])
        .env_remove("FLYNNOS_READ_ONLY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // only the client (and whatever it starts) holds the write end now
    // SAFETY: closing our own copies of descriptors we created.
    unsafe {
        libc::close(wr);
    }
    let mut stdin = client.stdin.take().unwrap();
    let mut stdout = BufReader::new(client.stdout.take().unwrap());
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}})
    )
    .unwrap();
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["id"], 1, "{line}");
    let hub = hub_pid(&log).expect("a hub was started");

    // its own session, not the client's
    // SAFETY: getsid(2) on live pids.
    let (hub_sid, client_sid) = unsafe { (libc::getsid(hub), libc::getsid(client.id() as i32)) };
    assert!(hub_sid > 0 && client_sid > 0);
    assert_ne!(hub_sid, client_sid);
    assert_eq!(hub_sid, hub, "the hub leads its own session");

    // the client dies: the pipe must close although the hub lives on
    client.kill().unwrap();
    client.wait().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut b = [0u8; 1];
        // SAFETY: read(2) into a one-byte buffer from our read end.
        let n = unsafe { libc::read(rd, b.as_mut_ptr().cast(), 1) };
        let _ = tx.send(n);
    });
    let n = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the started service still holds the client's inherited pipe");
    assert_eq!(n, 0, "end of file once the client is gone");
    // SAFETY: kill(2) with signal 0 only checks the pid.
    assert_eq!(
        unsafe { libc::kill(hub, 0) },
        0,
        "the service outlives its client"
    );

    // SAFETY: stop the hub this test started.
    unsafe { libc::kill(hub, libc::SIGTERM) };
    let _ = std::fs::remove_dir_all(&d);
}

//! `flynnos-channel run --config FILE`: the Claude Code channel adapter.
//!
//! Claude Code starts this as an MCP server over stdio (see `.mcp.json` in
//! the GEM page). The config (JSON, on the Mac, never in a repo):
//!
//! ```json
//! {"door": ["/usr/bin/ssh", "-T", "...", "flynnos@arcade.local"],
//!  "interval_s": 30}
//! ```
//!
//! `door` is a read-only FlynnOS door (its own key). It is the whole config.

use flynnos_channel::{ReadOnly, Tracker, poll, respond};
use flynnos_copy::door::LineRpc;
use serde_json::Value;
use std::io::{BufRead, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const USAGE: &str = "usage: flynnos-channel run --config FILE";
const DOOR_TIMEOUT: Duration = Duration::from_secs(60);

fn die(msg: &str) -> ! {
    eprintln!("flynnos-channel: {msg}");
    std::process::exit(2);
}

fn send(out: &Mutex<std::io::Stdout>, v: &Value) {
    if let Ok(mut o) = out.lock() {
        let _ = writeln!(o, "{v}");
        let _ = o.flush();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 3 || args[0] != "run" || args[1] != "--config" {
        die(USAGE);
    }
    let cfg: Value = std::fs::read_to_string(&args[2])
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| die(&format!("{}: not a readable JSON config", args[2])));
    let door_cmd: Vec<String> = cfg["door"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    if door_cmd.is_empty() {
        die("config: door (the read-only door command) is required");
    }
    let interval = Duration::from_secs(cfg["interval_s"].as_u64().unwrap_or(30).clamp(5, 3600));

    let out = Arc::new(Mutex::new(std::io::stdout()));
    // Claude Code ends the session by closing our stdin.
    // no notice goes out before the `initialize` answer has been written
    let ready = Arc::new((Mutex::new(false), Condvar::new()));
    let (out2, ready2) = (Arc::clone(&out), Arc::clone(&ready));
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Some(r) = respond(&line) {
                send(&out2, &r);
                if r["result"]["capabilities"].is_object()
                    && let Ok(mut up) = ready2.0.lock()
                {
                    *up = true;
                    ready2.1.notify_all();
                }
            }
        }
        std::process::exit(0);
    });

    let (mut session, mut tracker) = (None, Tracker::default());
    let mut door: Option<ReadOnly<LineRpc>> = None;
    if let Ok(mut up) = ready.0.lock() {
        while !*up {
            match ready.1.wait(up) {
                Ok(g) => up = g,
                Err(_) => break,
            }
        }
    }
    loop {
        // a door that dropped (sleep, network) is opened again next round;
        // the chain is the source, so nothing is lost by waiting
        if door.is_none() {
            door = LineRpc::spawn(&door_cmd, DOOR_TIMEOUT).ok().map(ReadOnly);
        }
        if let Some(d) = door.as_mut() {
            match poll(d, &mut session, &mut tracker) {
                Ok(notices) => {
                    for n in notices {
                        send(&out, &n.notification());
                    }
                }
                Err(_) => {
                    // a fixed word only: no text from the door or its reply
                    eprintln!("flynnos-channel: door-error");
                    door = None;
                }
            }
        }
        std::thread::sleep(interval);
    }
}

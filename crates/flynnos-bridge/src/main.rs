//! `flynnos-bridge [--] COMMAND [ARGS…]`: run COMMAND (the app's ssh line)
//! and keep it running for the app. See the library docs.

use flynnos_bridge::{Action, Bridge, Event};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const USAGE: &str =
    "usage: flynnos-bridge [--] COMMAND [ARGS...]   (COMMAND is the app's ssh line)";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Read lines from `r` into events until end of file, then send `end`.
fn pump<R: std::io::Read + Send + 'static>(
    r: R,
    tx: Sender<Event>,
    wrap: impl Fn(String) -> Event + Send + 'static,
    end: Option<Event>,
) {
    std::thread::spawn(move || {
        for line in BufReader::new(r).lines() {
            let Ok(line) = line else { break };
            if tx.send(wrap(line)).is_err() {
                return;
            }
        }
        if let Some(e) = end {
            let _ = tx.send(e);
        }
    });
}

struct Running {
    child: Child,
    stdin: ChildStdin,
}

fn spawn(cmd: &[String], g: u64, tx: &Sender<Event>) -> Option<Running> {
    let mut c = match Command::new(&cmd[0])
        .args(&cmd[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("flynnos-bridge: cannot start {}: {e}", cmd[0]);
            return None;
        }
    };
    let stdin = c.stdin.take()?;
    let stdout = c.stdout.take()?;
    pump(
        stdout,
        tx.clone(),
        move |l| Event::Child(g, l),
        Some(Event::Gone(g)),
    );
    Some(Running { child: c, stdin })
}

fn stop(r: Option<Running>) {
    if let Some(mut r) = r {
        let _ = r.child.kill();
        let _ = r.child.wait();
    }
}

fn main() {
    let mut cmd: Vec<String> = std::env::args().skip(1).collect();
    if cmd.first().is_some_and(|a| a == "--") {
        cmd.remove(0);
    }
    if cmd.is_empty() || cmd[0] == "-h" || cmd[0] == "--help" {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }
    let (tx, rx) = mpsc::channel::<Event>();
    // the app closing stdin ends the bridge
    let (app_done_tx, app_done) = mpsc::channel::<()>();
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if tx.send(Event::App(line)).is_err() {
                    return;
                }
            }
            let _ = app_done_tx.send(());
            let _ = tx.send(Event::Tick);
        });
    }
    let mut bridge = Bridge::new(now_ms());
    let mut child: Option<Running> = None;
    let mut out = std::io::stdout().lock();
    let mut next = Some(Event::Tick);
    loop {
        if app_done.try_recv().is_ok() {
            stop(child.take());
            return;
        }
        let ev = match next.take() {
            Some(e) => e,
            None => match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(e) => e,
                Err(mpsc::RecvTimeoutError::Timeout) => Event::Tick,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            },
        };
        for a in bridge.on(ev, now_ms()) {
            match a {
                Action::ToApp(l) => {
                    if writeln!(out, "{l}").and_then(|()| out.flush()).is_err() {
                        stop(child.take());
                        return;
                    }
                }
                Action::ToChild(l) => {
                    let ok = child.as_mut().is_some_and(|r| {
                        writeln!(r.stdin, "{l}")
                            .and_then(|()| r.stdin.flush())
                            .is_ok()
                    });
                    if !ok && child.is_some() {
                        // the child is going away; its reader reports Gone
                        stop(child.take());
                    }
                }
                Action::Spawn(g) => {
                    stop(child.take());
                    child = spawn(&cmd, g, &tx);
                    if child.is_none() {
                        let _ = tx.send(Event::Gone(g));
                    }
                }
                Action::Log(l) => eprintln!("{l}"),
            }
        }
    }
}

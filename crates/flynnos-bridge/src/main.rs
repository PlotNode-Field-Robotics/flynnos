//! `flynnos-bridge [--] COMMAND [ARGS…]`: run COMMAND (the app's ssh line)
//! and keep it running for the app. See the library docs.
//!
//! The main loop never blocks on the child: each child has its own writer
//! thread fed by a channel, so a stalled ssh can never freeze the answers to
//! the app, the timers or the offline replies.

use flynnos_bridge::{Action, Bridge, Event};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const USAGE: &str = "usage: flynnos-bridge [--upload-root DIR]... [--] COMMAND [ARGS...]   (COMMAND is the app's ssh line)";
/// The most lines waiting for a child before it counts as stuck.
const MAX_BACKLOG: usize = 256;

enum Msg {
    Ev(Event),
    /// An answer the bridge made itself (a refused path upload).
    Answer(String),
    AppEof,
    /// A writer could not keep up or failed: give the child up.
    Stuck(u64),
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Lines of `r`, read as bytes so a bad byte never ends the stream.
fn lines<R: Read>(r: R, mut each: impl FnMut(String) -> bool) {
    let mut br = BufReader::new(r);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match br.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                while buf.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
                    buf.pop();
                }
                if !each(String::from_utf8_lossy(&buf).into_owned()) {
                    return;
                }
            }
        }
    }
}

struct Running {
    g: u64,
    child: Child,
    tx: Sender<String>,
    backlog: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

fn spawn(cmd: &[String], g: u64, tx: &Sender<Msg>) -> Option<Running> {
    use std::sync::atomic::{AtomicUsize, Ordering};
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
    let mut stdin = c.stdin.take()?;
    let stdout = c.stdout.take()?;
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            lines(stdout, |l| tx.send(Msg::Ev(Event::Child(g, l))).is_ok());
            let _ = tx.send(Msg::Ev(Event::Gone(g)));
        });
    }
    let backlog = std::sync::Arc::new(AtomicUsize::new(0));
    let (wtx, wrx) = mpsc::channel::<String>();
    {
        let tx = tx.clone();
        let backlog = backlog.clone();
        std::thread::spawn(move || {
            for l in wrx {
                let ok = writeln!(stdin, "{l}").and_then(|()| stdin.flush()).is_ok();
                backlog.fetch_sub(1, Ordering::SeqCst);
                if !ok {
                    let _ = tx.send(Msg::Stuck(g));
                    return;
                }
            }
        });
    }
    Some(Running {
        g,
        child: c,
        tx: wtx,
        backlog,
    })
}

fn stop(r: Option<Running>) {
    if let Some(mut r) = r {
        let _ = r.child.kill();
        let _ = r.child.wait();
    }
}

/// Give a child up: kill it and say so at once, without waiting for its
/// stdout to end (a grandchild may hold the pipe open). A second `Gone` for
/// the same generation is ignored by the state machine.
fn give_up(r: Option<Running>, tx: &Sender<Msg>) {
    if let Some(r) = r {
        let g = r.g;
        stop(Some(r));
        let _ = tx.send(Msg::Ev(Event::Gone(g)));
    }
}

fn main() {
    use std::sync::atomic::Ordering;
    let mut cmd: Vec<String> = std::env::args().skip(1).collect();
    let mut given_roots = Vec::new();
    while cmd.first().is_some_and(|a| a == "--upload-root") {
        if cmd.len() < 2 {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
        given_roots.push(cmd.remove(1));
        cmd.remove(0);
    }
    if cmd.first().is_some_and(|a| a == "--") {
        cmd.remove(0);
    }
    if cmd.is_empty() || cmd[0] == "-h" || cmd[0] == "--help" {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }
    let roots = match flynnos_bridge::upload::roots(&given_roots) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("flynnos-bridge: {e}");
            std::process::exit(2);
        }
    };
    let (tx, rx) = mpsc::channel::<Msg>();
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            use flynnos_bridge::upload::{Inline, inline_paths};
            lines(std::io::stdin().lock(), |l| {
                let m = match inline_paths(&l, &roots) {
                    Inline::Pass => Msg::Ev(Event::App(l)),
                    Inline::Line(n) => Msg::Ev(Event::App(n)),
                    Inline::Answer(a) => Msg::Answer(a),
                };
                tx.send(m).is_ok()
            });
            // after every line before it, so nothing the app sent is lost
            let _ = tx.send(Msg::AppEof);
        });
    }
    let mut bridge = Bridge::new(now_ms());
    let mut child: Option<Running> = None;
    let mut out = std::io::stdout().lock();
    let mut next = Some(Event::Tick);
    let mut ending = false;
    loop {
        let ev = match next.take() {
            Some(e) => e,
            None => match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(Msg::Ev(e)) => e,
                Ok(Msg::Answer(l)) => {
                    if writeln!(out, "{l}").and_then(|()| out.flush()).is_err() {
                        stop(child.take());
                        return;
                    }
                    continue;
                }
                Ok(Msg::AppEof) => {
                    // let answers already on their way arrive, briefly
                    ending = true;
                    Event::Tick
                }
                Ok(Msg::Stuck(g)) => {
                    if child.as_ref().is_some_and(|r| r.g == g) {
                        eprintln!("flynnos-bridge: ssh stopped taking input; restarting");
                        give_up(child.take(), &tx);
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Timeout) if ending => {
                    stop(child.take());
                    return;
                }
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
                    let Some(r) = child.as_ref() else { continue };
                    if r.backlog.load(Ordering::SeqCst) >= MAX_BACKLOG {
                        eprintln!("flynnos-bridge: ssh is not reading; restarting");
                        give_up(child.take(), &tx);
                        continue;
                    }
                    r.backlog.fetch_add(1, Ordering::SeqCst);
                    if r.tx.send(l).is_err() {
                        give_up(child.take(), &tx);
                    }
                }
                Action::Spawn(g) => {
                    stop(child.take());
                    child = spawn(&cmd, g, &tx);
                    if child.is_none() {
                        let _ = tx.send(Msg::Ev(Event::Gone(g)));
                    }
                }
                Action::Kill(g) => {
                    if child.as_ref().is_some_and(|r| r.g == g) {
                        give_up(child.take(), &tx);
                    }
                }
                Action::Log(l) => eprintln!("{l}"),
            }
        }
    }
}

//! Docker events over the Engine API on its unix socket, with a minimal
//! hand-written HTTP/1.1 client (no Docker crate): one `GET /events`
//! request with a filter for container events, then a streamed, usually
//! chunked, body of one JSON object per line.
//!
//! Messages follow `container <action> <name>`, the shape the starter
//! playbooks match (`container die *`, `container health_status:
//! unhealthy*`).

use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kora_core::expect::ContainerState;
use kora_core::{Event, Severity, Source};
use serde::Deserialize;

use super::{Collector, Sink, StopFlush, cut};
use crate::state_report::StateInventory;

/// The container actions reported.
pub const ACTIONS: &[&str] = &[
    "die",
    "oom",
    "restart",
    "kill",
    "stop",
    "start",
    "health_status",
];

/// The request line and headers.
pub fn request() -> String {
    // filters={"type":["container"],"event":[...]}, URL-encoded.
    let events: Vec<String> = ACTIONS.iter().map(|a| format!("%22{a}%22")).collect();
    format!(
        "GET /events?filters=%7B%22type%22%3A%5B%22container%22%5D%2C%22event%22%3A%5B{}%5D%7D HTTP/1.1\r\nHost: docker\r\nUser-Agent: tentacle/{}\r\nAccept: application/json\r\n\r\n",
        events.join("%2C"),
        env!("CARGO_PKG_VERSION")
    )
}

/// The response head: status code and whether the body is chunked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Head {
    /// The HTTP status.
    pub status: u16,
    /// `Transfer-Encoding: chunked`.
    pub chunked: bool,
}

/// Parse the head (everything before the blank line).
pub fn parse_head(head: &[u8]) -> Result<Head, String> {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.split("\r\n");
    let status_line = lines.next().ok_or("empty reply")?;
    let mut sp = status_line.split(' ');
    let proto = sp.next().unwrap_or("");
    if !proto.starts_with("HTTP/1.") {
        return Err("not an HTTP reply".into());
    }
    let status: u16 = sp
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or("bad status line")?;
    let chunked = lines.any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("transfer-encoding:") && l.contains("chunked")
    });
    Ok(Head { status, chunked })
}

/// Decodes a chunked body incrementally.
#[derive(Debug, Default)]
pub struct Chunked {
    buf: Vec<u8>,
    left: usize,
    in_data: bool,
    /// The last chunk arrived.
    pub done: bool,
}

/// Longest chunk accepted.
pub const MAX_CHUNK: usize = 1024 * 1024;

impl Chunked {
    /// Feed raw bytes; decoded body bytes are appended to `out`.
    pub fn feed(&mut self, input: &[u8], out: &mut Vec<u8>) -> Result<(), String> {
        self.buf.extend_from_slice(input);
        loop {
            if self.done {
                self.buf.clear();
                return Ok(());
            }
            if self.in_data {
                if self.left > 0 {
                    let take = self.left.min(self.buf.len());
                    out.extend_from_slice(&self.buf[..take]);
                    self.buf.drain(..take);
                    self.left -= take;
                    if self.left > 0 {
                        return Ok(());
                    }
                }
                // The CRLF after the data.
                if self.buf.len() < 2 {
                    return Ok(());
                }
                if &self.buf[..2] != b"\r\n" {
                    return Err("bad chunk end".into());
                }
                self.buf.drain(..2);
                self.in_data = false;
                continue;
            }
            let Some(i) = self.buf.windows(2).position(|w| w == b"\r\n") else {
                if self.buf.len() > 1024 {
                    return Err("chunk size line too long".into());
                }
                return Ok(());
            };
            let line = String::from_utf8_lossy(&self.buf[..i]).into_owned();
            self.buf.drain(..i + 2);
            let size_hex = line.split(';').next().unwrap_or("").trim();
            let size =
                usize::from_str_radix(size_hex, 16).map_err(|_| "bad chunk size".to_string())?;
            if size > MAX_CHUNK {
                return Err("chunk too large".into());
            }
            if size == 0 {
                self.done = true;
                continue;
            }
            self.left = size;
            self.in_data = true;
        }
    }
}

#[derive(Deserialize, Default)]
struct Actor {
    #[serde(rename = "Attributes", default)]
    attributes: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct DockerEvent {
    #[serde(rename = "Type", default)]
    kind: String,
    #[serde(rename = "Action", default)]
    action: String,
    #[serde(rename = "Actor", default)]
    actor: Actor,
    #[serde(rename = "timeNano", default)]
    time_nano: i64,
    #[serde(default)]
    time: i64,
}

/// A die this soon after a kill was asked for.
pub const STOP_WINDOW_MS: i64 = 60_000;
/// How long a requested stop's die is held for the start that makes it a
/// recreate or restart.
pub const RECREATE_WAIT_MS: i64 = 30_000;
/// Most containers remembered.
const MAX_STOPS: usize = 256;

/// Tells a container somebody stopped from one that died (FT-1565). Docker
/// says `kill` before the `die` of `docker stop`, `kill` and a compose
/// recreate; a crash has no `kill`.
#[derive(Debug, Default)]
pub struct StopFilter {
    killed: std::collections::BTreeMap<String, i64>,
    held: std::collections::BTreeMap<String, (i64, Event)>,
}

impl StopFilter {
    /// Take one event; returns what to send now, in order.
    pub fn push(&mut self, mut e: Event, now_ms: i64) -> Vec<Event> {
        let mut out = self.due(now_ms);
        let Some(name) = e.container.clone() else {
            out.push(e);
            return out;
        };
        match e.fields.get("action").map(String::as_str) {
            // only a signal that ends a process (none named: it may)
            Some("kill")
                if matches!(
                    e.fields.get("signal").map(String::as_str),
                    None | Some("2" | "3" | "9" | "15")
                ) =>
            {
                if self.killed.len() >= MAX_STOPS {
                    self.killed.clear();
                }
                self.killed.insert(name, now_ms);
            }
            Some("die") => {
                out.extend(self.held.remove(&name).map(|(_, old)| old));
                let asked = self
                    .killed
                    .remove(&name)
                    .is_some_and(|t| (0..=STOP_WINDOW_MS).contains(&(now_ms - t)));
                if asked {
                    match e.fields.get("exit_code").map(String::as_str) {
                        Some("0") => {}
                        Some("143") => {
                            e.fields
                                .insert("requested_stop".to_string(), "yes".to_string());
                        }
                        _ if self.held.len() < MAX_STOPS => {
                            self.held.insert(name, (now_ms + RECREATE_WAIT_MS, e));
                            return out;
                        }
                        _ => {}
                    }
                }
            }
            Some("start") => {
                if let Some((_, mut old)) = self.held.remove(&name) {
                    old.fields
                        .insert("recreated".to_string(), "yes".to_string());
                    out.push(old);
                }
            }
            _ => {}
        }
        out.push(e);
        out
    }

    /// The held events no start came for.
    pub fn due(&mut self, now_ms: i64) -> Vec<Event> {
        let names: Vec<String> = self
            .held
            .iter()
            // further off than the wait: the clock was set back (FT-1722)
            .filter(|(_, (at, _))| *at <= now_ms || at.saturating_sub(now_ms) > RECREATE_WAIT_MS)
            .map(|(n, _)| n.clone())
            .collect();
        names
            .iter()
            .filter_map(|n| self.held.remove(n))
            .map(|(_, e)| e)
            .collect()
    }
}

/// Parse one event line from the Docker events stream.
pub fn parse_event(device: &str, line: &[u8]) -> Option<Event> {
    let d: DockerEvent = serde_json::from_slice(line).ok()?;
    if d.kind != "container" {
        return None;
    }
    let name = d.actor.attributes.get("name").cloned().unwrap_or_default();
    if name.is_empty() {
        return None;
    }
    let action = d.action.trim().to_string();
    let base = action.split(':').next().unwrap_or("").trim();
    let exit = d.actor.attributes.get("exitCode").cloned();
    let sev = match base {
        "oom" => Severity::Error,
        "die" if exit.as_deref().is_some_and(|c| c != "0") => Severity::Error,
        "die" | "kill" | "stop" => Severity::Notice,
        "restart" => Severity::Warning,
        "health_status" if action.contains("unhealthy") => Severity::Warning,
        _ => Severity::Info,
    };
    let time_ms = if d.time_nano > 0 {
        d.time_nano / 1_000_000
    } else {
        d.time.checked_mul(1000).unwrap_or(0)
    };
    let mut msg = format!("container {action} {name}");
    if let Some(c) = &exit {
        msg.push_str(&format!(" (exit {c})"));
    }
    let mut e = Event::new(device, Source::Docker, time_ms, sev, cut(&msg, 1024))
        .with_container(cut(&name, 128))
        .with_field("action", cut(base, 32));
    if let Some(c) = exit {
        e = e.with_field("exit_code", cut(&c, 8));
    }
    if base == "kill"
        && let Some(sig) = d.actor.attributes.get("signal")
    {
        e = e.with_field("signal", cut(sig, 8));
    }
    if let Some(img) = d.actor.attributes.get("image") {
        e = e.with_field("image", cut(img, 200));
    }
    if let Some(h) = action.split_once(':').map(|(_, h)| h.trim()) {
        e = e.with_field("health", cut(h, 32));
    }
    Some(e)
}

/// Splits a byte stream into lines, keeping at most `max` bytes of each.
#[derive(Debug, Default)]
pub struct Lines {
    cur: Vec<u8>,
    over: bool,
}

impl Lines {
    /// Feed bytes; each complete line goes to `f`.
    pub fn feed(&mut self, bytes: &[u8], max: usize, mut f: impl FnMut(&[u8])) {
        for &b in bytes {
            if b == b'\n' {
                if !self.cur.is_empty() && !self.over {
                    f(&self.cur);
                }
                self.cur.clear();
                self.over = false;
            } else if self.cur.len() < max {
                self.cur.push(b);
            } else {
                self.over = true;
            }
        }
    }
}

/// How often the container list is read for the state report.
const LIST_EVERY_MS: i64 = 60_000;
/// Longest one read of the container list may take.
const LIST_LIMIT: Duration = Duration::from_secs(5);
/// Longest reply read.
const LIST_MAX_BYTES: usize = 4 * 1024 * 1024;

/// The list request: every container, running or not.
pub const LIST_REQUEST: &str = "GET /containers/json?all=1 HTTP/1.0\r\nHost: docker\r\nUser-Agent: tentacle\r\nAccept: application/json\r\n\r\n";

/// One row of the list. Only these three are ever read: labels, the command,
/// the image and the rest are dropped by the parser.
#[derive(Deserialize)]
struct Listed {
    #[serde(rename = "Names", default)]
    names: Vec<String>,
    #[serde(rename = "State", default)]
    state: String,
    #[serde(rename = "Status", default)]
    status: String,
}

/// The containers in a `/containers/json` body; `None` when it is not one.
pub fn parse_containers(body: &[u8]) -> Option<Vec<ContainerState>> {
    let rows: Vec<Listed> = serde_json::from_slice(body).ok()?;
    Some(
        rows.into_iter()
            .filter_map(|r| {
                // the container's own name has one slash; a link alias more
                let name = r
                    .names
                    .iter()
                    .filter_map(|n| n.strip_prefix('/'))
                    .find(|n| !n.contains('/'))?;
                let health = if r.status.contains("(healthy)") {
                    "healthy"
                } else if r.status.contains("(unhealthy)") {
                    "unhealthy"
                } else if r.status.contains("(health: starting)") {
                    "starting"
                } else {
                    ""
                };
                let state = match r.state.as_str() {
                    s @ ("created" | "running" | "paused" | "restarting" | "removing"
                    | "exited" | "dead") => s,
                    _ => "other",
                };
                Some(ContainerState {
                    name: cut(name, 128).to_string(),
                    state: state.to_string(),
                    health: health.to_string(),
                })
            })
            .collect(),
    )
}

/// Ask Docker for every container; `None` when it could not be read.
#[cfg(unix)]
pub fn list_containers(socket: &str) -> Option<Vec<ContainerState>> {
    use std::os::unix::net::UnixStream;
    let mut s = UnixStream::connect(socket).ok()?;
    s.set_read_timeout(Some(LIST_LIMIT)).ok()?;
    s.set_write_timeout(Some(LIST_LIMIT)).ok()?;
    s.write_all(LIST_REQUEST.as_bytes()).ok()?;
    let started = std::time::Instant::now();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        if started.elapsed() >= LIST_LIMIT || buf.len() > LIST_MAX_BYTES {
            return None;
        }
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return None,
        }
    }
    let i = buf.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = parse_head(&buf[..i]).ok()?;
    if head.status != 200 || head.chunked {
        return None;
    }
    parse_containers(&buf[i + 4..])
}

/// What the collector shares with the agent, which takes what is held when
/// it stops.
#[derive(Default)]
struct Shared {
    stops: Mutex<StopFilter>,
    /// The event stream is being read.
    reading: Mutex<bool>,
    read_to_end: Condvar,
}

/// Longest the stop waits for the last read (the read times out after 1 s).
const STOP_WAIT: Duration = Duration::from_secs(3);

impl Shared {
    fn filter(&self) -> MutexGuard<'_, StopFilter> {
        self.stops.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set_reading(&self, yes: bool) {
        *self.reading.lock().unwrap_or_else(PoisonError::into_inner) = yes;
        self.read_to_end.notify_all();
    }

    fn wait_until_read(&self) {
        let reading = self.reading.lock().unwrap_or_else(PoisonError::into_inner);
        drop(
            self.read_to_end
                .wait_timeout_while(reading, STOP_WAIT, |r| *r),
        );
    }
}

/// The Docker collector.
pub struct Docker {
    socket: String,
    shared: Arc<Shared>,
    /// Where the container list goes for the state report (FT-1374).
    inventory: Option<StateInventory>,
    listed_ms: i64,
}

impl Docker {
    /// A collector on this socket.
    pub fn new(socket: String) -> Docker {
        Docker {
            socket,
            shared: Arc::default(),
            inventory: None,
            listed_ms: 0,
        }
    }

    /// Also read the container list every minute, into `inventory`.
    #[must_use]
    pub fn with_inventory(mut self, inventory: StateInventory) -> Docker {
        self.inventory = Some(inventory);
        self
    }

    #[cfg(unix)]
    fn look_at_containers(&mut self, now_ms: i64) {
        let Some(inv) = &self.inventory else {
            return;
        };
        if (0..LIST_EVERY_MS).contains(&(now_ms - self.listed_ms)) {
            return;
        }
        self.listed_ms = now_ms;
        inv.set_containers(list_containers(&self.socket), now_ms);
    }
}

impl Collector for Docker {
    fn name(&self) -> &'static str {
        "docker"
    }

    fn run(&mut self, sink: &mut Sink) -> Result<(), String> {
        let res = self.stream(sink);
        // the stream ended: what was held is sent as it is. When the
        // Tentacle is stopping the agent takes it instead: an event sent
        // from here then may arrive after the queue was last read.
        if !sink.stopped() {
            let held = self.shared.filter().due(i64::MAX);
            for e in held {
                sink.emit(e);
            }
        }
        self.shared.set_reading(false);
        res
    }

    fn on_stop(&self) -> Option<StopFlush> {
        let shared = Arc::clone(&self.shared);
        Some(Box::new(move || {
            shared.wait_until_read();
            shared.filter().due(i64::MAX)
        }))
    }
}

impl Docker {
    #[cfg(unix)]
    fn stream(&mut self, sink: &mut Sink) -> Result<(), String> {
        use std::os::unix::net::UnixStream;
        // Docker not installed (yet): idle, not failing; look again now and then.
        while !std::path::Path::new(&self.socket).exists() {
            sink.set_idle("no Docker socket");
            if !sink.sleep(Duration::from_secs(60)) {
                return Ok(());
            }
        }
        let mut s = UnixStream::connect(&self.socket)
            .map_err(|e| format!("docker socket: {}", e.kind()))?;
        s.set_read_timeout(Some(Duration::from_secs(1)))
            .map_err(|e| format!("docker socket: {}", e.kind()))?;
        s.write_all(request().as_bytes())
            .map_err(|e| format!("docker request: {}", e.kind()))?;
        self.shared.set_reading(true);
        let mut head = Vec::new();
        let mut buf = vec![0u8; 16 * 1024];
        // Read the head.
        let body_start = loop {
            if sink.stopped() {
                return Ok(());
            }
            match s.read(&mut buf) {
                Ok(0) => return Err("docker closed the connection".into()),
                Ok(n) => {
                    head.extend_from_slice(&buf[..n]);
                    if let Some(i) = head.windows(4).position(|w| w == b"\r\n\r\n") {
                        let rest = head.split_off(i + 4);
                        head.truncate(i);
                        break rest;
                    }
                    if head.len() > 16 * 1024 {
                        return Err("docker reply head too long".into());
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => return Err(format!("docker read: {}", e.kind())),
            }
        };
        let h = parse_head(&head)?;
        if h.status != 200 {
            return Err(format!("docker events: HTTP {}", h.status));
        }
        sink.set_ok();
        let mut chunked = Chunked::default();
        let mut lines = Lines::default();
        let mut decoded = Vec::new();
        let mut pending = body_start;
        let mut last = false;
        loop {
            decoded.clear();
            if h.chunked {
                chunked.feed(&pending, &mut decoded)?;
            } else {
                decoded.extend_from_slice(&pending);
            }
            let dev = sink.device().to_string();
            let mut events = Vec::new();
            lines.feed(&decoded, 64 * 1024, |l| {
                if let Some(e) = parse_event(&dev, l) {
                    events.push(e);
                }
            });
            let now = crate::util::now_ms();
            self.look_at_containers(now);
            let mut out = Vec::new();
            {
                let mut stops = self.shared.filter();
                for e in events {
                    out.extend(stops.push(e, now));
                }
                out.extend(stops.due(now));
            }
            for e in out {
                sink.emit(e);
            }
            if chunked.done {
                return Err("docker ended the event stream".into());
            }
            pending.clear();
            if sink.stopped() {
                if last {
                    return Ok(());
                }
                // what Docker has already sent is read before going: a die
                // left in the socket would never be seen again
                last = true;
                read_waiting(&mut s, &mut pending);
                continue;
            }
            match s.read(&mut buf) {
                Ok(0) => return Err("docker closed the connection".into()),
                Ok(n) => pending.extend_from_slice(&buf[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => return Err(format!("docker read: {}", e.kind())),
            }
        }
    }

    #[cfg(not(unix))]
    fn stream(&mut self, sink: &mut Sink) -> Result<(), String> {
        sink.set_idle("Docker needs a unix socket");
        while sink.sleep(Duration::from_secs(3600)) {}
        Ok(())
    }
}

/// Take what is already in the socket, without waiting, and no more than 1 MiB.
#[cfg(unix)]
fn read_waiting(s: &mut std::os::unix::net::UnixStream, into: &mut Vec<u8>) {
    if s.set_nonblocking(true).is_err() {
        return;
    }
    let mut buf = [0u8; 16 * 1024];
    while into.len() < MAX_CHUNK {
        match s.read(&mut buf) {
            Ok(n) if n > 0 => into.extend_from_slice(&buf[..n]),
            _ => return,
        }
    }
}

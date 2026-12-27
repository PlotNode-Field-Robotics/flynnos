//! `tentacle docker-proxy` (FT-1391): a read-only door to Docker for the
//! Docker collector.
//!
//! The proxy's user is in the `docker` group, which is as good as root. The
//! Tentacle must never have that, so this file is the whole boundary:
//! whoever can talk to the proxy's socket gets three read-only answers and
//! nothing else.
//!
//! * No client byte is ever sent to Docker, except a container name that
//!   passed [`Name::new`]. The request line becomes a [`Request`] and the
//!   proxy writes its own request from constants.
//! * No Docker byte is passed through. Each answer is parsed into the few
//!   fields the collector reads and written anew: closed sets for states and
//!   actions, checked characters for names. What does not parse is dropped.
//! * One request per connection, then it is closed (`/events` stays open
//!   until either side goes). Heads, replies, lines, times and the number of
//!   connections are all capped.

use serde::Deserialize;
use serde_json::json;

/// Where Docker listens.
pub const DOCKER_SOCKET: &str = "/var/run/docker.sock";
/// dockerd's pid file, root's in a folder everyone can read.
///
/// systemd may hold Docker's socket (`docker.socket`, `dockerd -H fd://`),
/// and then a mere connect starts a Docker somebody stopped. So nothing is
/// connected to unless this file names a live process. A stat alone would
/// trust the file a killed dockerd leaves behind, so the process is asked
/// after with signal 0, which answers for another user's process even where
/// `ProtectProc=` hides it from `/proc`. A pid taken over by something else
/// would pass. This is the second line of defence: dockerd removes the file
/// only as it exits, and it is the proxy's units that stop before dockerd does
/// (`PartOf=` and `After=docker.service`) that cover the stop itself.
pub const DOCKER_PIDFILE: &str = "/run/docker.pid";

/// What is asked of Docker for `/events`: containers only, and only the
/// actions of [`crate::collectors::docker::ACTIONS`].
pub const EVENTS_REQUEST: &str = "GET /events?filters=%7B%22type%22%3A%5B%22container%22%5D%2C%22event%22%3A%5B%22die%22%2C%22oom%22%2C%22restart%22%2C%22kill%22%2C%22stop%22%2C%22start%22%2C%22health_status%22%5D%7D HTTP/1.1\r\nHost: docker\r\nUser-Agent: tentacle-docker-proxy\r\nAccept: application/json\r\n\r\n";
/// What is asked of Docker for the container list.
pub const LIST_REQUEST: &str = "GET /containers/json?all=1 HTTP/1.0\r\nHost: docker\r\nUser-Agent: tentacle-docker-proxy\r\nAccept: application/json\r\n\r\n";

/// What is asked of Docker about one container.
pub fn inspect_request(name: &Name) -> String {
    format!(
        "GET /containers/{}/json HTTP/1.0\r\nHost: docker\r\nUser-Agent: tentacle-docker-proxy\r\nAccept: application/json\r\n\r\n",
        name.0
    )
}

/// A container name that is safe to put in a path:
/// `[a-zA-Z0-9][a-zA-Z0-9_.-]{0,127}` without `..`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name(String);

impl Name {
    /// The name, when it is one.
    pub fn new(s: &str) -> Option<Name> {
        let ok = s.len() <= 128
            && s.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
            && !s.contains("..");
        ok.then(|| Name(s.to_string()))
    }
}

/// The requests the proxy answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// `GET /events`; the client's own filter is ignored.
    Events,
    /// `GET /containers/json?all=1`.
    List,
    /// `GET /containers/{name}/json`.
    Inspect(Name),
}

/// Longest request head read.
pub const MAX_HEAD: usize = 2048;

/// Parse a whole request head, blank line included; `None` refuses it. Only
/// the three headers the collector sends are allowed, each once, so nothing
/// can announce a body or an upgrade, and nothing may follow the blank line.
pub fn parse_request(head: &[u8]) -> Option<Request> {
    let text = std::str::from_utf8(head).ok()?.strip_suffix("\r\n\r\n")?;
    if head.len() > MAX_HEAD {
        return None;
    }
    let mut lines = text.split("\r\n");
    let printable = |l: &str| l.bytes().all(|b| (b' '..=b'~').contains(&b));
    let line = lines.next().filter(|l| printable(l))?;
    let mut parts = line.split(' ');
    let (method, target, proto) = (parts.next()?, parts.next()?, parts.next()?);
    if method != "GET" || !matches!(proto, "HTTP/1.0" | "HTTP/1.1") || parts.next().is_some() {
        return None;
    }
    let mut seen = [false; 3];
    for l in lines {
        let (key, _) = l.split_once(": ").filter(|_| printable(l))?;
        let i = ["Host", "User-Agent", "Accept"]
            .iter()
            .position(|k| *k == key)?;
        if std::mem::replace(&mut seen[i], true) {
            return None;
        }
    }
    match target {
        "/containers/json?all=1" => Some(Request::List),
        "/events" => Some(Request::Events),
        t if t.starts_with("/events?filters=") => Some(Request::Events),
        t => {
            let name = t.strip_prefix("/containers/")?.strip_suffix("/json")?;
            Name::new(name).map(Request::Inspect)
        }
    }
}

const STATES: &[&str] = &[
    "created",
    "running",
    "paused",
    "restarting",
    "removing",
    "exited",
    "dead",
];
const HEALTH: &[&str] = &["starting", "healthy", "unhealthy", "none"];
const EVENT_ACTIONS: &[&str] = &[
    "die",
    "oom",
    "restart",
    "kill",
    "stop",
    "start",
    "health_status",
    "health_status: starting",
    "health_status: running",
    "health_status: healthy",
    "health_status: unhealthy",
];
/// Most containers listed; more is an error, never a short list.
const MAX_ROWS: usize = 4096;

/// `value` as one of `set`'s own strings.
fn one_of(value: &str, set: &[&'static str]) -> Option<&'static str> {
    set.iter().find(|s| **s == value).copied()
}

#[derive(Deserialize)]
struct Inspected {
    #[serde(rename = "State")]
    state: InspectedState,
}

#[derive(Deserialize)]
struct InspectedState {
    #[serde(rename = "Status")]
    status: String,
    #[serde(rename = "Health")]
    health: Option<InspectedHealth>,
}

#[derive(Deserialize)]
struct InspectedHealth {
    #[serde(rename = "Status")]
    status: String,
}

/// An inspect answer with `State.Status` and `State.Health.Status` alone.
/// No environment, labels, mounts or health log.
pub fn rebuild_inspect(body: &[u8]) -> Option<Vec<u8>> {
    let c: Inspected = serde_json::from_slice(body).ok()?;
    let status = one_of(&c.state.status, STATES)?;
    let health = c.state.health.and_then(|h| one_of(&h.status, HEALTH));
    let out = match health {
        Some(h) => json!({"State": {"Status": status, "Health": {"Status": h}}}),
        None => json!({"State": {"Status": status}}),
    };
    serde_json::to_vec(&out).ok()
}

#[derive(Deserialize)]
struct Row {
    #[serde(rename = "Names", default)]
    names: Vec<String>,
    #[serde(rename = "State", default)]
    state: String,
    #[serde(rename = "Status", default)]
    status: String,
}

/// The list with each container's name, state and health mark alone.
pub fn rebuild_list(body: &[u8]) -> Option<Vec<u8>> {
    let rows: Vec<Row> = serde_json::from_slice(body).ok()?;
    if rows.len() > MAX_ROWS {
        return None;
    }
    let out: Vec<_> = rows
        .iter()
        .filter_map(|r| {
            // the container's own name has one slash; a link alias more
            let name = r
                .names
                .iter()
                .find_map(|n| Name::new(n.strip_prefix('/')?))?;
            // of "Up 2 hours (healthy)" only the mark is kept
            let mark = ["(healthy)", "(unhealthy)", "(health: starting)"]
                .into_iter()
                .find(|m| r.status.contains(m))
                .unwrap_or("");
            let state = one_of(&r.state, STATES).unwrap_or("other");
            Some(json!({"Names": [format!("/{}", name.0)], "State": state, "Status": mark}))
        })
        .collect();
    serde_json::to_vec(&out).ok()
}

#[derive(Deserialize)]
struct RawEvent {
    #[serde(rename = "Type")]
    kind: String,
    #[serde(rename = "Action")]
    action: String,
    #[serde(rename = "Actor")]
    actor: RawActor,
    #[serde(default)]
    time: i64,
    #[serde(rename = "timeNano", default)]
    time_nano: i64,
}

#[derive(Deserialize)]
struct RawActor {
    #[serde(rename = "Attributes")]
    attributes: RawAttributes,
}

/// The attributes are mostly the image's and container's labels; these four
/// are all that is read.
#[derive(Deserialize)]
struct RawAttributes {
    name: String,
    #[serde(rename = "exitCode")]
    exit_code: Option<String>,
    signal: Option<String>,
    image: Option<String>,
}

/// One event line, written anew; `None` drops it.
pub fn rebuild_event(line: &[u8]) -> Option<Vec<u8>> {
    let e: RawEvent = serde_json::from_slice(line).ok()?;
    if e.kind != "container" {
        return None;
    }
    let action = one_of(&e.action, EVENT_ACTIONS)?;
    let a = e.actor.attributes;
    let mut attrs = serde_json::Map::new();
    attrs.insert("name".into(), Name::new(&a.name)?.0.into());
    let number = |v: &str| (1..=4).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit());
    if let Some(v) = a.exit_code.filter(|v| number(v)) {
        attrs.insert("exitCode".into(), v.into());
    }
    if let Some(v) = a.signal.filter(|v| number(v)) {
        attrs.insert("signal".into(), v.into());
    }
    let image = |v: &str| {
        v.len() <= 200
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-/:@".contains(&b))
    };
    if let Some(v) = a.image.filter(|v| image(v)) {
        attrs.insert("image".into(), v.into());
    }
    serde_json::to_vec(&json!({
        "Type": "container",
        "Action": action,
        "Actor": {"Attributes": attrs},
        "time": e.time,
        "timeNano": e.time_nano,
    }))
    .ok()
}

/// Has the program at `installed` been replaced since `running` started?
#[cfg(unix)]
pub fn replaced(running: &std::path::Path, installed: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |p| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
    matches!((id(running), id(installed)), (Some(a), Some(b)) if a != b)
}

#[cfg(unix)]
pub use server::serve;

#[cfg(unix)]
mod server {
    use std::io::{ErrorKind, Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use super::{
        EVENTS_REQUEST, LIST_REQUEST, MAX_HEAD, Request, inspect_request, parse_request,
        rebuild_event, rebuild_inspect, rebuild_list,
    };
    use crate::collectors::docker::{Chunked, Lines, parse_head};

    /// Connections served at once.
    pub const MAX_CONNECTIONS: usize = 8;
    /// Of those, event streams, so they cannot crowd out the questions.
    const MAX_STREAMS: usize = 2;
    /// One blocking read or write; the limits below are checked between them.
    const TICK: Duration = Duration::from_millis(200);
    /// For the client to send its whole request.
    const REQUEST_LIMIT: Duration = Duration::from_secs(5);
    /// For one write to a client to get through.
    const SEND_LIMIT: Duration = Duration::from_secs(5);
    /// For Docker's answers: under the collector's own 3 s and 5 s.
    const INSPECT_LIMIT: Duration = Duration::from_millis(2500);
    const LIST_LIMIT: Duration = Duration::from_secs(4);
    const EVENTS_HEAD_LIMIT: Duration = Duration::from_secs(10);
    /// Most bytes of one answer of Docker's.
    const MAX_REPLY: usize = 4 * 1024 * 1024;
    /// Longest event line of Docker's (it carries every label).
    const MAX_LINE: usize = 256 * 1024;

    const REFUSED: &[u8] =
        b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const NOT_FOUND: &[u8] =
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const BAD_GATEWAY: &[u8] =
        b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const BUSY: &[u8] =
        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const STREAM_HEAD: &[u8] =
        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n";

    /// One of a limited number of places, given back on drop.
    struct Slot(Arc<AtomicUsize>);

    impl Slot {
        fn take(used: &Arc<AtomicUsize>, max: usize) -> Option<Slot> {
            let slot = Slot(Arc::clone(used));
            (used.fetch_add(1, Ordering::SeqCst) < max).then_some(slot)
        }
    }

    impl Drop for Slot {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Where Docker is, and the file that says it runs.
    struct Engine {
        socket: PathBuf,
        pidfile: PathBuf,
    }

    /// Does `pidfile` name a live process? See [`super::DOCKER_PIDFILE`].
    #[allow(unsafe_code)]
    fn running(pidfile: &Path) -> bool {
        let mut text = String::new();
        let read = std::fs::File::open(pidfile).and_then(|f| f.take(32).read_to_string(&mut text));
        // zero and below would ask after a whole group of processes
        let Some(pid) = text
            .trim()
            .parse::<libc::pid_t>()
            .ok()
            .filter(|p| read.is_ok() && *p > 0)
        else {
            return false;
        };
        // SAFETY: kill takes two numbers, and signal 0 sends nothing.
        let found = unsafe { libc::kill(pid, 0) } == 0;
        // not ours to signal, but there
        found || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    /// Answer connections on `listener` from the Docker socket `socket`, which
    /// is connected to only while `pidfile` names a live process.
    pub fn serve(listener: &UnixListener, socket: &Path, pidfile: &Path) {
        let engine = Arc::new(Engine {
            socket: socket.to_path_buf(),
            pidfile: pidfile.to_path_buf(),
        });
        let open = Arc::new(AtomicUsize::new(0));
        let streams = Arc::new(AtomicUsize::new(0));
        for client in listener.incoming() {
            let Ok(mut client) = client else {
                std::thread::sleep(TICK);
                continue;
            };
            if !set_ticks(&client) {
                continue;
            }
            let Some(slot) = Slot::take(&open, MAX_CONNECTIONS) else {
                send(&mut client, BUSY);
                continue;
            };
            let engine = Arc::clone(&engine);
            let streams = Arc::clone(&streams);
            // a thread that cannot start drops the connection and its slot
            let _ = std::thread::Builder::new().spawn(move || {
                let _slot = slot;
                handle(client, &engine, &streams);
            });
        }
    }

    fn set_ticks(s: &UnixStream) -> bool {
        s.set_read_timeout(Some(TICK)).is_ok() && s.set_write_timeout(Some(TICK)).is_ok()
    }

    fn waiting(e: &std::io::Error) -> bool {
        matches!(
            e.kind(),
            ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
        )
    }

    /// Read something before `end`; `Some(0)` at the end of the stream.
    fn read_some(s: &mut UnixStream, buf: &mut [u8], end: Instant) -> Option<usize> {
        while Instant::now() < end {
            match s.read(buf) {
                Ok(n) => return Some(n),
                Err(e) if waiting(&e) => {}
                Err(_) => return None,
            }
        }
        None
    }

    /// Write all of `data` within [`SEND_LIMIT`].
    fn send(s: &mut UnixStream, mut data: &[u8]) -> bool {
        let end = Instant::now() + SEND_LIMIT;
        while !data.is_empty() && Instant::now() < end {
            match s.write(data) {
                Ok(0) => return false,
                Ok(n) => data = &data[n..],
                Err(e) if waiting(&e) => {}
                Err(_) => return false,
            }
        }
        data.is_empty()
    }

    fn head_end(b: &[u8]) -> Option<usize> {
        b.windows(4).position(|w| w == b"\r\n\r\n")
    }

    /// The client's one request; `None` refuses it.
    fn read_request(client: &mut UnixStream) -> Option<Request> {
        let end = Instant::now() + REQUEST_LIMIT;
        let mut head = Vec::new();
        let mut buf = [0u8; MAX_HEAD + 1];
        while head_end(&head).is_none() {
            let n = read_some(client, &mut buf, end)?;
            if n == 0 || head.len() + n > MAX_HEAD {
                return None;
            }
            head.extend_from_slice(&buf[..n]);
        }
        parse_request(&head)
    }

    fn handle(mut client: UnixStream, docker: &Engine, streams: &Arc<AtomicUsize>) {
        match read_request(&mut client) {
            None => {
                send(&mut client, REFUSED);
            }
            Some(Request::List) => {
                let got = fetch(docker, LIST_REQUEST, LIST_LIMIT);
                answer(&mut client, got, rebuild_list);
            }
            Some(Request::Inspect(name)) => {
                let got = fetch(docker, &inspect_request(&name), INSPECT_LIMIT);
                answer(&mut client, got, rebuild_inspect);
            }
            Some(Request::Events) => match Slot::take(streams, MAX_STREAMS) {
                Some(_slot) => events(&mut client, docker),
                None => {
                    send(&mut client, BUSY);
                }
            },
        }
    }

    /// Answer with Docker's reply rebuilt, or with a fixed error.
    fn answer(
        client: &mut UnixStream,
        got: Option<(u16, Vec<u8>)>,
        rebuild: fn(&[u8]) -> Option<Vec<u8>>,
    ) {
        let body = match got {
            Some((200, body)) => rebuild(&body),
            Some((404, _)) => {
                send(client, NOT_FOUND);
                return;
            }
            _ => None,
        };
        let Some(body) = body else {
            send(client, BAD_GATEWAY);
            return;
        };
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        if send(client, head.as_bytes()) {
            send(client, &body);
        }
    }

    /// Connect and ask: the only connect to Docker there is.
    fn ask(docker: &Engine, request: &str) -> Option<UnixStream> {
        if !running(&docker.pidfile) {
            return None;
        }
        let mut s = UnixStream::connect(&docker.socket).ok()?;
        (set_ticks(&s) && send(&mut s, request.as_bytes())).then_some(s)
    }

    /// One whole reply of Docker's: status and body.
    fn fetch(docker: &Engine, request: &str, limit: Duration) -> Option<(u16, Vec<u8>)> {
        let end = Instant::now() + limit;
        let mut s = ask(docker, request)?;
        let mut reply = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            let n = read_some(&mut s, &mut buf, end)?;
            if n == 0 {
                break;
            }
            if reply.len() + n > MAX_REPLY {
                return None;
            }
            reply.extend_from_slice(&buf[..n]);
        }
        let i = head_end(&reply)?;
        let head = parse_head(&reply[..i]).ok()?;
        let mut body = reply.split_off(i + 4);
        if head.chunked {
            let mut chunks = Chunked::default();
            let mut plain = Vec::new();
            chunks.feed(&body, &mut plain).ok()?;
            if !chunks.done {
                return None;
            }
            body = plain;
        }
        Some((head.status, body))
    }

    /// Docker's event stream once it has said 200: the socket, whether it is
    /// chunked, and the body bytes already read.
    fn open_events(docker: &Engine) -> Option<(UnixStream, bool, Vec<u8>)> {
        let end = Instant::now() + EVENTS_HEAD_LIMIT;
        let mut s = ask(docker, EVENTS_REQUEST)?;
        let mut head = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = read_some(&mut s, &mut buf, end)?;
            if n == 0 || head.len() > 16 * 1024 {
                return None;
            }
            head.extend_from_slice(&buf[..n]);
            if let Some(i) = head_end(&head) {
                let rest = head.split_off(i + 4);
                let h = parse_head(&head[..i]).ok()?;
                return (h.status == 200).then_some((s, h.chunked, rest));
            }
        }
    }

    /// Stream events until Docker or the client goes.
    fn events(client: &mut UnixStream, docker: &Engine) {
        let Some((mut upstream, chunked, mut pending)) = open_events(docker) else {
            send(client, BAD_GATEWAY);
            return;
        };
        // from here the client is only looked at, to see that it is there
        if client
            .set_read_timeout(Some(Duration::from_millis(1)))
            .is_err()
            || !send(client, STREAM_HEAD)
        {
            return;
        }
        let mut chunks = Chunked::default();
        let mut lines = Lines::default();
        let mut buf = [0u8; 16 * 1024];
        loop {
            let mut plain = Vec::new();
            if !chunked {
                plain.append(&mut pending);
            } else if chunks.feed(&pending, &mut plain).is_err() {
                return;
            }
            let mut out = Vec::new();
            lines.feed(&plain, MAX_LINE, |line| {
                if let Some(e) = rebuild_event(line) {
                    out.extend_from_slice(&e);
                    out.push(b'\n');
                }
            });
            if !send(client, &out) || chunks.done {
                return;
            }
            // gone, or sending more than its one request: either ends it
            match client.read(&mut [0u8; 1]) {
                Err(e) if waiting(&e) => {}
                _ => return,
            }
            pending.clear();
            match upstream.read(&mut buf) {
                Ok(0) => return,
                Ok(n) => pending.extend_from_slice(&buf[..n]),
                Err(e) if waiting(&e) => {}
                Err(_) => return,
            }
        }
    }
}

/// The listening socket systemd passed as fd 3, checked to be one.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn passed_socket() -> Result<std::os::unix::net::UnixListener, String> {
    use std::os::fd::FromRawFd;
    let is = |key: &str, want: String| std::env::var(key).is_ok_and(|v| v == want);
    if !is("LISTEN_PID", std::process::id().to_string()) || !is("LISTEN_FDS", "1".into()) {
        return Err(
            "no socket was passed: it is started by docker-events-proxy.socket, not by hand".into(),
        );
    }
    let option = |name: libc::c_int| {
        let mut value: libc::c_int = -1;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: getsockopt writes at most `len` bytes into `value`, a live
        // c_int of that size; a bad or closed fd only makes it fail.
        let rc = unsafe {
            libc::getsockopt(
                3,
                libc::SOL_SOCKET,
                name,
                std::ptr::addr_of_mut!(value).cast(),
                &mut len,
            )
        };
        (rc == 0).then_some(value)
    };
    if option(libc::SO_DOMAIN) != Some(libc::AF_UNIX)
        || option(libc::SO_TYPE) != Some(libc::SOCK_STREAM)
        || option(libc::SO_ACCEPTCONN) != Some(1)
    {
        return Err("fd 3 is not a listening unix stream socket".into());
    }
    // SAFETY: fd 3 is open (checked above), systemd passed it to this process
    // (LISTEN_PID) and nothing else here owns it; this takes it over once.
    Ok(unsafe { std::os::unix::net::UnixListener::from_raw_fd(3) })
}

/// Run the proxy on the passed socket. When the program on disk is replaced
/// (an update) it exits; the next connection starts the new one.
#[cfg(target_os = "linux")]
pub fn run() -> Result<(), String> {
    let listener = passed_socket()?;
    let installed = std::env::current_exe().map_err(|e| format!("own path: {}", e.kind()))?;
    std::thread::Builder::new()
        .spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(30));
                if replaced(std::path::Path::new("/proc/self/exe"), &installed) {
                    std::process::exit(0);
                }
            }
        })
        .map_err(|e| format!("cannot start a thread: {}", e.kind()))?;
    serve(
        &listener,
        std::path::Path::new(DOCKER_SOCKET),
        std::path::Path::new(DOCKER_PIDFILE),
    );
    Ok(())
}

/// Other systems have no Docker proxy.
#[cfg(not(target_os = "linux"))]
pub fn run() -> Result<(), String> {
    Err("docker-proxy runs on Linux only".into())
}

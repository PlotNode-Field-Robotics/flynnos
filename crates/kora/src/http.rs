//! The ingest listener: two paths, signed posts only.
//!
//! Tentacles post batches to [`INGEST_PATH`] (and a watcher its grant
//! request to [`GRANT_PATH`]) on the Portal host over HTTPS; Caddy
//! proxies those paths to `[kora] listen`, a loopback address (the same
//! shape as PERISCOPE's webhook). The Ed25519 signature is the sign-in
//! (RL-57): a post without a valid one, any other path or method, or a
//! malformed request gets a bare `404`. Requests are small and few, so this
//! is plain blocking HTTP/1.1 with hard limits, one short-lived thread per
//! connection and at most [`MAX_CONNS`] at once.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::{Kora, Reply};

/// The batch path.
pub const INGEST_PATH: &str = "/kora/v1/ingest";
/// The watcher grant request path (FT-821).
pub const GRANT_PATH: &str = kora_core::grant::GRANT_PATH;
/// The largest request line plus headers.
pub const MAX_HEAD: usize = 16 * 1024;
/// The most header lines.
pub const MAX_HEADERS: usize = 64;
/// Requests handled at once; more are closed unanswered.
pub const MAX_CONNS: usize = 8;
/// How long one read may wait.
pub const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a whole request may take to arrive.
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(60);
/// The longest a stop waits for the requests being taken (FT-1376). It
/// waits only for those, so a stop with none is not slower.
pub const DRAIN_LIMIT: Duration = Duration::from_secs(5);
/// What a request read after the stop was asked for is told to wait.
pub const RESTARTING_RETRY_S: u64 = 5;

/// What a stop waits for.
#[derive(Default)]
struct Drain {
    stopping: AtomicBool,
    /// Requests read and not yet answered.
    taking: AtomicUsize,
}

/// One request being taken; dropping it (a panic too) ends that.
struct Taking<'a>(&'a Drain);

impl Drop for Taking<'_> {
    fn drop(&mut self) {
        self.0.taking.fetch_sub(1, Ordering::SeqCst);
    }
}

/// One request as read off the socket. Header names are lower case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// A header that appears exactly once.
    pub fn one(&self, name: &str) -> Option<&str> {
        let mut it = self.headers.iter().filter(|(n, _)| n == name);
        let first = it.next()?;
        it.next().is_none().then_some(first.1.as_str())
    }
}

/// Read one request. `None` for anything malformed, too large or too slow.
pub fn read_request(s: &mut impl Read, max_body: usize) -> Option<Request> {
    let start = Instant::now();
    let mut buf: Vec<u8> = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > MAX_HEAD || start.elapsed() > REQUEST_DEADLINE {
            return None;
        }
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = std::str::from_utf8(&buf[..head_end]).ok()?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    let target = first.next()?.to_string();
    let version = first.next()?;
    if first.next().is_some() || !version.starts_with("HTTP/1.") {
        return None;
    }
    let mut headers = Vec::new();
    for l in lines {
        if headers.len() >= MAX_HEADERS {
            return None;
        }
        let (k, v) = l.split_once(':')?;
        headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
    }
    let req = Request {
        method,
        target,
        headers,
        body: Vec::new(),
    };
    if req.headers.iter().any(|(k, _)| k == "transfer-encoding") {
        return None;
    }
    let len: usize = match req.one("content-length") {
        Some(v) => v.parse().ok()?,
        None => 0,
    };
    if len > max_body {
        return None;
    }
    let mut body = buf[head_end + 4..].to_vec();
    if body.len() > len {
        return None;
    }
    while body.len() < len {
        if start.elapsed() > REQUEST_DEADLINE {
            return None;
        }
        let want = (len - body.len()).min(chunk.len());
        let n = s.read(&mut chunk[..want]).ok()?;
        if n == 0 {
            return None;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Request { body, ..req })
}

/// The answer to one request.
pub fn route(kora: &Kora, req: &Request, now_ms: i64) -> Reply {
    let not_found = || Reply {
        status: 404,
        body: serde_json::Value::Null,
    };
    if req.method != "POST" || (req.target != INGEST_PATH && req.target != GRANT_PATH) {
        return not_found();
    }
    let (Some(key), Some(sig)) = (req.one("kora-key"), req.one("kora-signature")) else {
        return not_found();
    };
    if req.target == GRANT_PATH {
        return kora.grant_request(key, sig, &req.body, now_ms);
    }
    kora.ingest_from(key, sig, &req.body, now_ms, req.one("user-agent"))
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Content Too Large",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

/// Write an answer: JSON, or no body for a bare 404.
pub fn write_reply(s: &mut impl Write, r: &Reply) -> std::io::Result<()> {
    let body = if r.body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(&r.body).unwrap_or_default()
    };
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n",
        r.status,
        reason(r.status),
        body.len()
    );
    if !body.is_empty() {
        head.push_str("Content-Type: application/json\r\n");
    }
    if matches!(r.status, 429 | 503)
        && let Some(s) = r
            .body
            .get("retry_after_s")
            .and_then(serde_json::Value::as_u64)
    {
        head.push_str(&format!("Retry-After: {s}\r\n"));
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes())?;
    s.write_all(&body)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn handle(kora: &Kora, mut stream: TcpStream, drain: &Drain) {
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
    let req = read_request(&mut stream, crate::batch::MAX_BODY);
    // counted before the flag is read: a stop sets the flag and then reads
    // the count, so it waits for this request or this request sees the stop
    drain.taking.fetch_add(1, Ordering::SeqCst);
    let _taking = Taking(drain);
    let reply = match req {
        // nothing of it is taken: the sender keeps it and sends it again
        Some(_) if drain.stopping.load(Ordering::SeqCst) => Reply {
            status: 503,
            body: serde_json::json!({"error": "restarting", "retry_after_s": RESTARTING_RETRY_S}),
        },
        Some(req) => route(kora, &req, now_ms()),
        None => Reply {
            status: 404,
            body: serde_json::Value::Null,
        },
    };
    let _ = write_reply(&mut stream, &reply);
    let _ = stream.flush();
}

/// Serve on `listener` until `stop(d)` (which sleeps up to `d`) says to
/// stop. The listener must be bound to loopback by the caller.
///
/// A stop (FT-1376) closes the port, then waits up to [`DRAIN_LIMIT`] for
/// the requests being taken to be saved and answered. One still arriving is
/// not waited for: nothing of it has been taken, and if it does arrive it
/// hears `503`. So a service stop never leaves a batch half taken; a kill or
/// a power cut can, and then the batch is taken again (FT-1569).
pub fn serve(listener: TcpListener, kora: Arc<Kora>, stop: impl Fn(Duration) -> bool) {
    if listener.set_nonblocking(true).is_err() {
        return;
    }
    let live = Arc::new(AtomicUsize::new(0));
    let drain = Arc::new(Drain::default());
    while !stop(Duration::from_millis(100)) {
        while let Ok((stream, _)) = listener.accept() {
            if stream.set_nonblocking(false).is_err() {
                continue;
            }
            if live.load(Ordering::SeqCst) >= MAX_CONNS {
                // too many at once: closed unanswered
                continue;
            }
            live.fetch_add(1, Ordering::SeqCst);
            let (k, l) = (Arc::clone(&kora), Arc::clone(&live));
            let d = Arc::clone(&drain);
            let spawned = std::thread::Builder::new()
                .name("kora-ingest-conn".into())
                .spawn(move || {
                    handle(&k, stream, &d);
                    l.fetch_sub(1, Ordering::SeqCst);
                });
            if spawned.is_err() {
                live.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }
    drain.stopping.store(true, Ordering::SeqCst);
    drop(listener);
    let asked = Instant::now();
    while drain.taking.load(Ordering::SeqCst) > 0 && asked.elapsed() < DRAIN_LIMIT {
        std::thread::sleep(Duration::from_millis(10));
    }
}

//! The GitHub webhook intake (FT-181): one path, signed posts only.
//!
//! GitHub posts each delivery to [`WEBHOOK_PATH`] on the Portal host; Caddy
//! proxies that one exact path (every method) to `[webhook] listen`, a
//! loopback address. Here the signature is the sign-in (RL-57): a post is
//! taken only when its `X-Hub-Signature-256` is the HMAC-SHA256 of the body
//! under the shared secret, checked in constant time. Everything else (any
//! other method or path, no or a bad signature, a body that is too large, an
//! event PERISCOPE does not use, a malformed request) gets the same bare
//! `404` with no body, so a stranger learns nothing.
//!
//! A delivery is never a fact. It only says "look now": the repository it
//! names (if PERISCOPE watches it) has its token's next poll brought forward,
//! and the poll reads GitHub as usual. So a forged, replayed or lost
//! delivery cannot put anything into `state.json` that the poll would not;
//! the 60 s poll remains the source of truth and the safety net.
//!
//! Delivery ids (`X-GitHub-Delivery`) are remembered (the newest
//! [`SEEN_MAX`]): a delivery seen before is answered `204` again and does
//! nothing. The secret is read once at start, held in a [`Secret`] that
//! never prints, and never logged; neither is a body.

use crate::config::Secret;
use crate::{WEBHOOK_EVENTS, WEBHOOK_PATH, valid_repo};
use ring::hmac;
use serde_json::Value;
use std::collections::{HashSet, VecDeque};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The largest body taken. GitHub's payloads for these events are tens of
/// kilobytes (a push lists at most 20 commits); a larger one is refused
/// before it is read.
pub const MAX_BODY: usize = 1024 * 1024;
/// The largest request line plus headers.
pub const MAX_HEAD: usize = 16 * 1024;
/// The most header lines.
pub const MAX_HEADERS: usize = 64;
/// Delivery ids remembered, oldest forgotten first.
pub const SEEN_MAX: usize = 4096;
/// Requests handled at once; more are closed unanswered.
pub const MAX_CONNS: usize = 8;
/// How long one read may wait, and one whole request may take.
pub const READ_TIMEOUT: Duration = Duration::from_secs(5);
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(10);

/// One HTTP request as read off the socket. Header names are lower case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// The value of a header that appears exactly once.
    pub fn one(&self, name: &str) -> Option<&str> {
        let mut it = self.headers.iter().filter(|(n, _)| n == name);
        let first = it.next()?;
        it.next().is_none().then_some(first.1.as_str())
    }
}

/// What a delivery comes to. Only [`Outcome::Refused`] is a `404`; the rest
/// are `204`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Not a signed delivery PERISCOPE uses; `why` is for the log only,
    /// never sent.
    Refused(&'static str),
    /// GitHub's `ping` when the hook is made or tested.
    Ping,
    /// A delivery id already taken.
    Replay,
    /// A signed event about `repo` (`owner/name` as GitHub sent it): poll it
    /// soon.
    Poll { event: String, repo: String },
}

impl Outcome {
    pub fn status(&self) -> u16 {
        match self {
            Outcome::Refused(_) => 404,
            _ => 204,
        }
    }
}

/// The newest delivery ids, bounded.
#[derive(Default)]
pub struct Seen {
    set: HashSet<String>,
    order: VecDeque<String>,
}

impl Seen {
    pub fn contains(&self, id: &str) -> bool {
        self.set.contains(id)
    }
    pub fn insert(&mut self, id: &str) {
        if self.set.insert(id.to_string()) {
            self.order.push_back(id.to_string());
            while self.order.len() > SEEN_MAX {
                if let Some(old) = self.order.pop_front() {
                    self.set.remove(&old);
                }
            }
        }
    }
    pub fn len(&self) -> usize {
        self.order.len()
    }
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

/// The intake's judgement: the key and the delivery ids seen.
pub struct Hook {
    key: hmac::Key,
    seen: Seen,
}

/// `sha256=` and 64 hex digits, as bytes.
fn parse_signature(h: &str) -> Option<[u8; 32]> {
    let hex = h.strip_prefix("sha256=")?;
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, pair) in hex.as_bytes().chunks(2).enumerate() {
        let s = std::str::from_utf8(pair).ok()?;
        out[i] = u8::from_str_radix(s, 16).ok()?;
    }
    Some(out)
}

/// GitHub's delivery ids are GUIDs; accept hex digits and hyphens, 1 to 64.
fn valid_delivery(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

impl Hook {
    pub fn new(secret: &Secret) -> Hook {
        Hook {
            key: hmac::Key::new(hmac::HMAC_SHA256, secret.expose().as_bytes()),
            seen: Seen::default(),
        }
    }

    /// Whether `header` (`sha256=<hex>`) signs `body`; constant time.
    pub fn verify(&self, body: &[u8], header: &str) -> bool {
        match parse_signature(header) {
            Some(sig) => hmac::verify(&self.key, body, &sig).is_ok(),
            None => false,
        }
    }

    /// Judge one request. The signature is checked before anything that
    /// depends on the request's own claims, and a delivery id is remembered
    /// only once the delivery is taken.
    pub fn decide(&mut self, req: &Request) -> Outcome {
        if req.method != "POST" || req.target != WEBHOOK_PATH {
            return Outcome::Refused("not POST to the webhook path");
        }
        let Some(sig) = req.one("x-hub-signature-256") else {
            return Outcome::Refused("no signature");
        };
        if !self.verify(&req.body, sig) {
            return Outcome::Refused("bad signature");
        }
        let (Some(event), Some(delivery)) =
            (req.one("x-github-event"), req.one("x-github-delivery"))
        else {
            return Outcome::Refused("no event or delivery id");
        };
        if !valid_delivery(delivery) {
            return Outcome::Refused("bad delivery id");
        }
        if event != "ping" && !WEBHOOK_EVENTS.contains(&event) {
            return Outcome::Refused("event not used");
        }
        if self.seen.contains(delivery) {
            return Outcome::Replay;
        }
        if event == "ping" {
            self.seen.insert(delivery);
            return Outcome::Ping;
        }
        // the body must be JSON (the hook's content type `application/json`)
        let repo = serde_json::from_slice::<Value>(&req.body)
            .ok()
            .and_then(|v| {
                v.pointer("/repository/full_name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .filter(|r| valid_repo(r));
        let Some(repo) = repo else {
            return Outcome::Refused("no repository in the body");
        };
        self.seen.insert(delivery);
        Outcome::Poll {
            event: event.to_string(),
            repo,
        }
    }

    pub fn seen(&self) -> &Seen {
        &self.seen
    }
}

/// Why a request could not be read; each is answered `404`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bad {
    /// Not well-formed HTTP/1.x, chunked, or headers too large.
    Malformed,
    /// `Content-Length` over [`MAX_BODY`] (the body is not read).
    TooLarge,
    /// The client stopped or took too long.
    Io,
}

impl Bad {
    pub fn why(self) -> &'static str {
        match self {
            Bad::Malformed => "malformed request",
            Bad::TooLarge => "body too large",
            Bad::Io => "read failed or timed out",
        }
    }
}

fn find_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

/// Read one request: the head (at most [`MAX_HEAD`] bytes) then exactly
/// `Content-Length` bytes of body (at most `max_body`). No chunked bodies,
/// no folded headers, one `Content-Length`. `deadline` bounds the whole read.
pub fn read_request(r: &mut impl Read, max_body: usize, deadline: Instant) -> Result<Request, Bad> {
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(e) = find_end(&buf) {
            break e;
        }
        if buf.len() > MAX_HEAD || Instant::now() > deadline {
            return Err(if buf.len() > MAX_HEAD {
                Bad::Malformed
            } else {
                Bad::Io
            });
        }
        let n = r.read(&mut chunk).map_err(|_| Bad::Io)?;
        if n == 0 {
            return Err(Bad::Io);
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    if end > MAX_HEAD {
        return Err(Bad::Malformed);
    }
    let head = std::str::from_utf8(&buf[..end]).map_err(|_| Bad::Malformed)?;
    let mut lines = head.split("\r\n");
    let start = lines.next().ok_or(Bad::Malformed)?;
    let mut parts = start.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Bad::Malformed);
    };
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0")
        || method.is_empty()
        || !method.bytes().all(|b| b.is_ascii_uppercase())
        || !target.starts_with('/')
        || !target.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(Bad::Malformed);
    }
    let mut headers = Vec::new();
    for line in lines {
        if headers.len() >= MAX_HEADERS {
            return Err(Bad::Malformed);
        }
        let (name, value) = line.split_once(':').ok_or(Bad::Malformed)?;
        let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
        if name.is_empty() || !name.bytes().all(token) {
            // also refuses a folded line (it starts with a space)
            return Err(Bad::Malformed);
        }
        let value = value.trim_matches([' ', '\t']);
        if !value
            .bytes()
            .all(|b| b == b'\t' || (0x20..0x7f).contains(&b))
        {
            return Err(Bad::Malformed);
        }
        headers.push((name.to_ascii_lowercase(), value.to_string()));
    }
    let mut req = Request {
        method: method.to_string(),
        target: target.to_string(),
        headers,
        body: Vec::new(),
    };
    if req.headers.iter().any(|(n, _)| n == "transfer-encoding") {
        return Err(Bad::Malformed);
    }
    let lengths: Vec<&str> = req
        .headers
        .iter()
        .filter(|(n, _)| n == "content-length")
        .map(|(_, v)| v.as_str())
        .collect();
    let len: usize = match lengths.as_slice() {
        [] => 0,
        [v] if !v.is_empty() && v.len() <= 10 && v.bytes().all(|b| b.is_ascii_digit()) => {
            v.parse().map_err(|_| Bad::Malformed)?
        }
        _ => return Err(Bad::Malformed),
    };
    if len > max_body {
        return Err(Bad::TooLarge);
    }
    let mut body = buf[end + 4..].to_vec();
    if body.len() > len {
        // more than one request on the connection: not ours to guess at
        return Err(Bad::Malformed);
    }
    while body.len() < len {
        if Instant::now() > deadline {
            return Err(Bad::Io);
        }
        let want = (len - body.len()).min(chunk.len());
        let n = r.read(&mut chunk[..want]).map_err(|_| Bad::Io)?;
        if n == 0 {
            return Err(Bad::Io);
        }
        body.extend_from_slice(&chunk[..n]);
    }
    req.body = body;
    Ok(req)
}

/// The whole answer for `status`: no body, and the connection closes.
pub fn response(status: u16) -> &'static [u8] {
    match status {
        204 => b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n",
        _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    }
}

/// Read, judge and answer one connection. Returns the outcome for the log
/// (and the main loop).
pub fn handle(stream: &mut (impl Read + Write), hook: &Mutex<Hook>) -> Outcome {
    let deadline = Instant::now() + REQUEST_DEADLINE;
    let outcome = match read_request(stream, MAX_BODY, deadline) {
        Ok(req) => match hook.lock() {
            Ok(mut h) => h.decide(&req),
            Err(_) => Outcome::Refused("intake state lost"),
        },
        Err(b) => Outcome::Refused(b.why()),
    };
    let _ = stream.write_all(response(outcome.status()));
    let _ = stream.flush();
    outcome
}

/// One log line for an outcome: never a secret, a signature or a body.
pub fn log_line(o: &Outcome) -> String {
    match o {
        Outcome::Refused(why) => format!("periscope: webhook refused (404): {why}"),
        Outcome::Ping => "periscope: webhook ping".to_string(),
        Outcome::Replay => "periscope: webhook delivery seen before, ignored".to_string(),
        Outcome::Poll { event, repo } => {
            format!("periscope: webhook {event} for {repo}: poll soon")
        }
    }
}

/// Bind `listen` (loopback only) and serve in the background. Each taken
/// delivery sends its repository on `tx`; the main loop decides whether
/// and when to poll. Fails at once if the address is not loopback or cannot
/// be bound, so a bad config stops the service at start.
pub fn serve(
    listen: SocketAddr,
    secret: &Secret,
    tx: Sender<String>,
) -> Result<SocketAddr, String> {
    if !listen.ip().is_loopback() {
        return Err("webhook: `listen` must be a loopback address".into());
    }
    let listener = TcpListener::bind(listen)
        .map_err(|e| format!("webhook: cannot listen on {listen} ({:?})", e.kind()))?;
    let bound = listener
        .local_addr()
        .map_err(|e| format!("webhook: no local address ({:?})", e.kind()))?;
    let hook = Arc::new(Mutex::new(Hook::new(secret)));
    let active = Arc::new(AtomicUsize::new(0));
    std::thread::Builder::new()
        .name("periscope-webhook".into())
        .spawn(move || {
            for conn in listener.incoming() {
                let Ok(stream) = conn else {
                    // e.g. out of file descriptors: do not spin
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                };
                if active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNS {
                    active.fetch_sub(1, Ordering::SeqCst);
                    drop(stream);
                    continue;
                }
                let (hook, tx) = (hook.clone(), tx.clone());
                let in_thread = active.clone();
                let spawned = std::thread::Builder::new()
                    .name("periscope-webhook-conn".into())
                    .spawn(move || {
                        serve_one(stream, &hook, &tx);
                        in_thread.fetch_sub(1, Ordering::SeqCst);
                    });
                if spawned.is_err() {
                    // the closure never ran, so give the count back here
                    active.fetch_sub(1, Ordering::SeqCst);
                    eprintln!("periscope: webhook: cannot start a thread");
                }
            }
        })
        .map_err(|_| "webhook: cannot start the listener thread".to_string())?;
    Ok(bound)
}

fn serve_one(mut stream: TcpStream, hook: &Mutex<Hook>, tx: &Sender<String>) {
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
    let o = handle(&mut stream, hook);
    println!("{}", log_line(&o));
    if let Outcome::Poll { repo, .. } = o {
        let _ = tx.send(repo);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const SECRET: &str = "synthetic-webhook-secret-0123456789";
    const BODY: &str = r#"{"action":"completed","repository":{"full_name":"example-org/app"}}"#;

    fn sign(secret: &str, body: &[u8]) -> String {
        let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
        let tag = hmac::sign(&key, body);
        let hex: String = tag.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        format!("sha256={hex}")
    }

    fn hook() -> Hook {
        Hook::new(&Secret::new(SECRET))
    }

    fn req(method: &str, event: &str, delivery: &str, body: &str, sig: Option<String>) -> Request {
        let mut headers = vec![
            ("x-github-event".to_string(), event.to_string()),
            ("x-github-delivery".to_string(), delivery.to_string()),
            ("content-type".to_string(), "application/json".to_string()),
        ];
        if let Some(s) = sig {
            headers.push(("x-hub-signature-256".to_string(), s));
        }
        Request {
            method: method.to_string(),
            target: WEBHOOK_PATH.to_string(),
            headers,
            body: body.as_bytes().to_vec(),
        }
    }

    fn signed(event: &str, delivery: &str, body: &str) -> Request {
        req(
            "POST",
            event,
            delivery,
            body,
            Some(sign(SECRET, body.as_bytes())),
        )
    }

    #[test]
    fn a_good_signature_is_taken_and_names_the_repository() {
        let mut h = hook();
        for (i, event) in WEBHOOK_EVENTS.iter().enumerate() {
            let o = h.decide(&signed(event, &format!("d-{i}"), BODY));
            assert_eq!(
                o,
                Outcome::Poll {
                    event: event.to_string(),
                    repo: "example-org/app".into()
                }
            );
            assert_eq!(o.status(), 204);
        }
        assert_eq!(h.decide(&signed("ping", "abc-1", "{}")), Outcome::Ping);
    }

    #[test]
    fn a_bad_or_missing_signature_is_a_bare_404() {
        let mut h = hook();
        // no signature at all
        let o = h.decide(&req("POST", "push", "d-1", BODY, None));
        assert_eq!(o.status(), 404);
        // a signature of another body
        let o = h.decide(&req("POST", "push", "d-1", BODY, Some(sign(SECRET, b"{}"))));
        assert_eq!(o, Outcome::Refused("bad signature"));
        // malformed signatures
        let good = sign(SECRET, BODY.as_bytes());
        for bad in [
            String::new(),
            "sha256=".into(),
            good.replace("sha256=", "sha1="),
            good.replace("sha256=", ""),
            good[..good.len() - 2].to_string(),
            format!("{good}00"),
            good.replace("sha256=", "sha256=zz")
                .chars()
                .take(71)
                .collect(),
            good.to_uppercase(),
        ] {
            let o = h.decide(&req("POST", "push", "d-1", BODY, Some(bad.clone())));
            assert_eq!(o.status(), 404, "{bad}");
        }
        // one flipped bit of the body
        let mut r = signed("push", "d-1", BODY);
        r.body[5] ^= 1;
        assert_eq!(h.decide(&r), Outcome::Refused("bad signature"));
        // two signature headers are refused, even when one is right
        let mut r = signed("push", "d-1", BODY);
        r.headers
            .push(("x-hub-signature-256".into(), sign(SECRET, b"x")));
        assert_eq!(h.decide(&r).status(), 404);
        // nothing refused was remembered
        assert!(h.seen().is_empty());
        // and the same delivery, now signed right, is taken
        assert!(matches!(
            h.decide(&signed("push", "d-1", BODY)),
            Outcome::Poll { .. }
        ));
    }

    #[test]
    fn the_wrong_secret_is_refused() {
        let mut h = hook();
        let sig = sign("another-synthetic-secret-9876543210", BODY.as_bytes());
        let o = h.decide(&req("POST", "push", "d-1", BODY, Some(sig)));
        assert_eq!(o, Outcome::Refused("bad signature"));
        // a secret that is a prefix of the right one is wrong too
        let sig = sign(&SECRET[..SECRET.len() - 1], BODY.as_bytes());
        assert_eq!(
            h.decide(&req("POST", "push", "d-1", BODY, Some(sig)))
                .status(),
            404
        );
    }

    #[test]
    fn unknown_events_are_refused_even_when_signed() {
        let mut h = hook();
        for event in ["issues", "star", "fork", "member", "", "PUSH", "push "] {
            let o = h.decide(&signed(event, "d-1", BODY));
            assert_eq!(o.status(), 404, "{event:?}");
        }
        assert!(h.seen().is_empty());
    }

    #[test]
    fn a_replayed_delivery_id_does_nothing_twice() {
        let mut h = hook();
        assert!(matches!(
            h.decide(&signed(
                "push",
                "72d3162e-cc78-11e3-81ab-4c9367dc0958",
                BODY
            )),
            Outcome::Poll { .. }
        ));
        let again = h.decide(&signed(
            "push",
            "72d3162e-cc78-11e3-81ab-4c9367dc0958",
            BODY,
        ));
        assert_eq!(again, Outcome::Replay);
        assert_eq!(again.status(), 204);
        // a replayed ping too
        assert_eq!(h.decide(&signed("ping", "ab-1", "{}")), Outcome::Ping);
        assert_eq!(h.decide(&signed("ping", "ab-1", "{}")), Outcome::Replay);
        // a bad delivery id is refused
        for bad in ["", "not a guid", "../x", &"a".repeat(65)] {
            assert_eq!(
                h.decide(&signed("push", bad, BODY)).status(),
                404,
                "{bad:?}"
            );
        }
    }

    #[test]
    fn delivery_ids_are_bounded() {
        let mut s = Seen::default();
        for i in 0..SEEN_MAX + 10 {
            s.insert(&format!("{i:x}"));
        }
        assert_eq!(s.len(), SEEN_MAX);
        assert!(!s.contains("0"));
        assert!(s.contains(&format!("{:x}", SEEN_MAX + 9)));
    }

    #[test]
    fn a_signed_body_without_a_repository_is_refused() {
        let mut h = hook();
        for body in [
            "{}",
            "not json",
            r#"{"repository":{"full_name":"../etc"}}"#,
            r#"{"repository":{"full_name":7}}"#,
        ] {
            assert_eq!(
                h.decide(&signed("push", "d-1", body)).status(),
                404,
                "{body}"
            );
        }
    }

    #[test]
    fn every_other_method_and_path_is_refused() {
        let mut h = hook();
        for m in [
            "GET", "HEAD", "PUT", "PATCH", "DELETE", "OPTIONS", "TRACE", "CONNECT", "post",
        ] {
            let mut r = signed("push", "d-1", BODY);
            r.method = m.into();
            assert_eq!(h.decide(&r).status(), 404, "{m}");
        }
        for t in [
            "/",
            "/hooks/github/",
            "/hooks/github?x=1",
            "/hooks/githubx",
            "/hooks/GITHUB",
            "/api/v1/health",
        ] {
            let mut r = signed("push", "d-1", BODY);
            r.target = t.into();
            assert_eq!(h.decide(&r).status(), 404, "{t}");
        }
        assert!(h.seen().is_empty());
    }

    fn raw(method: &str, path: &str, body: &str, extra: &str) -> Vec<u8> {
        let sig = sign(SECRET, body.as_bytes());
        format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-GitHub-Event: push\r\n\
             X-GitHub-Delivery: d-9\r\nX-Hub-Signature-256: {sig}\r\n\
             Content-Type: application/json\r\n{extra}Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn later() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    #[test]
    fn requests_are_read_strictly() {
        let r = read_request(
            &mut Cursor::new(raw("POST", WEBHOOK_PATH, BODY, "")),
            MAX_BODY,
            later(),
        )
        .unwrap();
        assert_eq!(r.method, "POST");
        assert_eq!(r.target, WEBHOOK_PATH);
        assert_eq!(r.body, BODY.as_bytes());
        assert_eq!(r.one("x-github-event"), Some("push"));
        assert!(matches!(hook().decide(&r), Outcome::Poll { .. }));

        let bad = |bytes: Vec<u8>| read_request(&mut Cursor::new(bytes), MAX_BODY, later());
        // chunked bodies, two lengths, a bad length, folded headers
        assert_eq!(
            bad(raw(
                "POST",
                WEBHOOK_PATH,
                BODY,
                "Transfer-Encoding: chunked\r\n"
            )),
            Err(Bad::Malformed)
        );
        assert_eq!(
            bad(raw("POST", WEBHOOK_PATH, BODY, "Content-Length: 3\r\n")),
            Err(Bad::Malformed)
        );
        assert_eq!(
            bad(format!("POST {WEBHOOK_PATH} HTTP/1.1\r\nContent-Length: -1\r\n\r\n").into_bytes()),
            Err(Bad::Malformed)
        );
        assert_eq!(
            bad(raw("POST", WEBHOOK_PATH, BODY, " folded\r\n")),
            Err(Bad::Malformed)
        );
        // not HTTP
        assert_eq!(bad(b"hello\r\n\r\n".to_vec()), Err(Bad::Malformed));
        assert_eq!(
            bad(b"POST /hooks/github HTTP/2\r\n\r\n".to_vec()),
            Err(Bad::Malformed)
        );
        // a body shorter than it says, or a head that never ends
        let mut short = raw("POST", WEBHOOK_PATH, BODY, "");
        short.truncate(short.len() - 3);
        assert_eq!(bad(short), Err(Bad::Io));
        assert_eq!(bad(vec![b'a'; MAX_HEAD + 10]), Err(Bad::Malformed));
        // a second request behind the first is refused
        let mut two = raw("POST", WEBHOOK_PATH, BODY, "");
        two.extend_from_slice(b"GET / HTTP/1.1\r\n\r\n");
        assert_eq!(bad(two), Err(Bad::Malformed));
    }

    /// A reader that fails the test if the body is read at all.
    struct HeadOnly(Cursor<Vec<u8>>, usize);
    impl Read for HeadOnly {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1 += n;
            Ok(n)
        }
    }

    #[test]
    fn an_oversized_body_is_refused_unread() {
        let head = format!(
            "POST {WEBHOOK_PATH} HTTP/1.1\r\nX-GitHub-Event: push\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY + 1
        );
        let mut bytes = head.clone().into_bytes();
        bytes.extend(std::iter::repeat_n(b'x', 64 * 1024));
        let mut r = HeadOnly(Cursor::new(bytes), 0);
        assert_eq!(read_request(&mut r, MAX_BODY, later()), Err(Bad::TooLarge));
        // only the first chunk (head plus a little) was read
        assert!(r.1 <= 4096, "{}", r.1);
        // a big signed body under a small cap: the same
        let body = "x".repeat(2000);
        assert_eq!(
            read_request(
                &mut Cursor::new(raw("POST", WEBHOOK_PATH, &body, "")),
                1000,
                later()
            ),
            Err(Bad::TooLarge)
        );
        // and the answer is the bare 404
        let mut io = Duplex(Cursor::new(head.into_bytes()), Vec::new());
        let o = handle(&mut io, &Mutex::new(hook()));
        assert_eq!(o, Outcome::Refused("body too large"));
        assert_eq!(io.1, response(404));
    }

    struct Duplex(Cursor<Vec<u8>>, Vec<u8>);
    impl Read for Duplex {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(buf)
        }
    }
    impl Write for Duplex {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.1.write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn refusals_carry_no_detail_and_logs_no_secret() {
        let h = Mutex::new(hook());
        let mut io = Duplex(Cursor::new(raw("GET", WEBHOOK_PATH, "", "")), Vec::new());
        assert_eq!(handle(&mut io, &h).status(), 404);
        assert_eq!(
            io.1,
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let mut io = Duplex(Cursor::new(raw("POST", WEBHOOK_PATH, BODY, "")), Vec::new());
        let o = handle(&mut io, &h);
        assert_eq!(io.1, response(204));
        let line = log_line(&o);
        assert!(line.contains("example-org/app"), "{line}");
        for o in [
            o,
            Outcome::Refused("bad signature"),
            Outcome::Ping,
            Outcome::Replay,
        ] {
            let line = log_line(&o);
            assert!(
                !line.contains(SECRET) && !line.contains("sha256="),
                "{line}"
            );
        }
        assert!(!format!("{:?}", Secret::new(SECRET)).contains(SECRET));
    }

    #[test]
    fn the_listener_is_loopback_only_and_answers_over_tcp() {
        let (tx, rx) = std::sync::mpsc::channel();
        let secret = Secret::new(SECRET);
        assert!(serve("0.0.0.0:0".parse().unwrap(), &secret, tx.clone()).is_err());
        let addr = serve("127.0.0.1:0".parse().unwrap(), &secret, tx).unwrap();
        let ask = |bytes: Vec<u8>| {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            s.write_all(&bytes).unwrap();
            let mut out = Vec::new();
            s.read_to_end(&mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        assert!(ask(raw("GET", WEBHOOK_PATH, "", "")).starts_with("HTTP/1.1 404 "));
        assert!(ask(raw("POST", "/other", BODY, "")).starts_with("HTTP/1.1 404 "));
        assert!(ask(raw("POST", WEBHOOK_PATH, BODY, "")).starts_with("HTTP/1.1 204 "));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(10)).unwrap(),
            "example-org/app"
        );
        // the same delivery again: answered, not passed on
        assert!(ask(raw("POST", WEBHOOK_PATH, BODY, "")).starts_with("HTTP/1.1 204 "));
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    }
}

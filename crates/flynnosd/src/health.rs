//! The health endpoint: `GET /health` on a loopback port, one JSON object.
//! Plain `std::net`, one connection at a time, short timeouts. `flynnosd
//! status` is its client.
//!
//! `GET /system` on the same port is RECOGNIZER's read-only system status
//! (the System panel's data, with sparkline history) once it is attached.
//! It is served to loopback peers on a loopback listener only (404
//! otherwise), and it only reads the last published snapshot.
//!
//! A loopback connection must name this machine in `Host` (`localhost` or a
//! loopback address, any port), so a web page that rebinds its own name to
//! 127.0.0.1 reads nothing (421). A request with no `Host` at all is answered:
//! browsers always send one.

use flynnos_items::store::LedgerHealth;
use flynnos_platform::Shutdown;
use recognizer::SystemStatus;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const NONE: u64 = u64::MAX;

/// What the health endpoint reports. Updated by whoever owns the store.
#[derive(Debug)]
pub struct Status {
    started: Instant,
    ready: AtomicBool,
    records: AtomicU64,
    head_seq: AtomicU64,
    /// The live ledger; once attached it wins over the start-up counts.
    ledger: OnceLock<Arc<LedgerHealth>>,
    /// Why the store was opened read-only at start, if it was.
    read_only: OnceLock<String>,
    system: OnceLock<Arc<SystemStatus>>,
    /// 0 off, 1 unsigned, 2 signed (the sextant anchor card).
    card: AtomicU8,
    /// Where Caddy keeps the Portal certificate, the host names to look for
    /// and the warning threshold in days. Absent: `/health` has no `portal_cert`.
    cert: OnceLock<CertWatch>,
    /// The last certificate check and when (Unix seconds): `/health` is hit
    /// often and the check reads files, so it is reused for a minute.
    cert_last: std::sync::Mutex<Option<(i64, crate::cert::CertHealth)>>,
}

/// How long a certificate check is reused, in seconds.
const CERT_CACHE_S: i64 = 60;

/// What `/health` needs to report the Portal certificate's days left.
#[derive(Clone, Debug)]
pub struct CertWatch {
    pub dir: std::path::PathBuf,
    pub hosts: Vec<String>,
    pub warn_days: u32,
}

impl Status {
    pub fn new() -> Arc<Status> {
        Arc::new(Status {
            started: Instant::now(),
            ready: AtomicBool::new(false),
            records: AtomicU64::new(0),
            head_seq: AtomicU64::new(NONE),
            ledger: OnceLock::new(),
            read_only: OnceLock::new(),
            system: OnceLock::new(),
            card: AtomicU8::new(0),
            cert: OnceLock::new(),
            cert_last: std::sync::Mutex::new(None),
        })
    }

    pub fn set_store(&self, records: u64, head_seq: Option<u64>) {
        self.records.store(records, Ordering::SeqCst);
        self.head_seq
            .store(head_seq.unwrap_or(NONE), Ordering::SeqCst);
    }

    /// Report the live ledger: its counts, and `read_only` once writes have
    /// stopped. The first call wins.
    pub fn attach_ledger(&self, ledger: Arc<LedgerHealth>) {
        let _ = self.ledger.set(ledger);
    }

    /// The store was opened read-only at start: say so, and why.
    pub fn set_read_only(&self, why: &str) {
        let _ = self.read_only.set(why.to_string());
    }

    /// Serve RECOGNIZER's status at `/system`. The first call wins.
    pub fn attach_system(&self, system: Arc<SystemStatus>) {
        let _ = self.system.set(system);
    }

    /// The JSON body of `/system`, or None when RECOGNIZER is not attached.
    pub fn system_json(&self) -> Option<String> {
        self.system.get().map(|s| s.json(true).to_string())
    }

    /// Seconds since this process made its status.
    pub fn uptime_s(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    /// What the anchor card is: `off`, `unsigned` (no key) or `signed`.
    pub fn set_card(&self, state: crate::sextant::CardState) {
        let n = match state {
            crate::sextant::CardState::Off => 0,
            crate::sextant::CardState::Unsigned => 1,
            crate::sextant::CardState::Signed => 2,
        };
        self.card.store(n, Ordering::SeqCst);
    }

    /// Report the Portal certificate's days left in `/health`. First call wins.
    pub fn watch_cert(&self, w: CertWatch) {
        let _ = self.cert.set(w);
    }

    /// The certificate check now, or None when no check is set up.
    pub fn cert_health(&self) -> Option<crate::cert::CertHealth> {
        self.cert_health_at(crate::up::now_ms() / 1000)
    }

    fn cert_health_at(&self, now_s: i64) -> Option<crate::cert::CertHealth> {
        let w = self.cert.get()?;
        let mut last = self.cert_last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, c)) = *last
            && (0..CERT_CACHE_S).contains(&(now_s - at))
        {
            return Some(c);
        }
        let c = crate::cert::check(&w.dir, &w.hosts, w.warn_days, now_s);
        *last = Some((now_s, c));
        Some(c)
    }

    pub fn set_ready(&self, ready: bool) {
        self.ready.store(ready, Ordering::SeqCst);
    }

    /// The JSON body of `/health`.
    pub fn json(&self) -> String {
        self.body(self.ledger.get().and_then(|l| l.read_fault()))
    }

    /// The body, with the ledger record that could not be read back, if any.
    fn body(&self, read_fault: Option<&str>) -> String {
        let ledger = self.ledger.get();
        let (records, head_seq) = match ledger {
            Some(l) => (l.records(), l.head_seq()),
            None => (
                self.records.load(Ordering::SeqCst),
                Some(self.head_seq.load(Ordering::SeqCst)).filter(|n| *n != NONE),
            ),
        };
        let head = head_seq.map_or_else(|| "null".to_string(), |n| n.to_string());
        let stopped = self
            .read_only
            .get()
            .map(String::as_str)
            .or_else(|| ledger.and_then(|l| l.stopped()));
        let (status, reason) = match stopped {
            _ if !self.ready.load(Ordering::SeqCst) => ("starting", String::new()),
            Some(why) => (
                "read_only",
                format!(",\"reason\":{}", serde_json::Value::from(why)),
            ),
            // not "ok", and not "read_only": the updater rolls back on
            // nothing but the latter, and writes still work
            None if read_fault.is_some() => ("degraded", String::new()),
            None => ("ok", String::new()),
        };
        let cert = match self.cert_health() {
            Some(c) => format!(",\"portal_cert\":{}", c.json()),
            None => String::new(),
        };
        let fault = match read_fault {
            Some(why) => format!(",\"ledger_read_error\":{}", serde_json::Value::from(why)),
            None => String::new(),
        };
        format!(
            "{{\"status\":\"{status}\"{reason}{fault},\"version\":\"{}\",\"uptime_s\":{},\"records\":{records},\"head_seq\":{head},\"card\":\"{card}\"{cert}}}",
            env!("CARGO_PKG_VERSION"),
            self.uptime_s(),
            card = match self.card.load(Ordering::SeqCst) {
                2 => "signed",
                1 => "unsigned",
                _ => "off",
            },
        )
    }
}

/// Bind the listener (so a bad address or a busy port fails start-up).
pub fn bind(addr: SocketAddr) -> std::io::Result<TcpListener> {
    let l = TcpListener::bind(addr)?;
    l.set_nonblocking(true)?;
    Ok(l)
}

/// Serve until `shutdown`. Returns the thread to join.
pub fn serve(listener: TcpListener, status: Arc<Status>, shutdown: Shutdown) -> JoinHandle<()> {
    std::thread::spawn(move || {
        while !shutdown.is_requested() {
            match listener.accept() {
                Ok((conn, _)) => {
                    let _ = handle(conn, &status);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    shutdown.sleep(Duration::from_millis(50));
                }
                Err(_) => {
                    shutdown.sleep(Duration::from_millis(200));
                }
            }
        }
    })
}

fn handle(mut conn: TcpStream, status: &Status) -> std::io::Result<()> {
    conn.set_nonblocking(false)?;
    conn.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut buf = [0u8; 8192];
    let n = read_head(&mut conn, &mut buf)?;
    let head = String::from_utf8_lossy(&buf[..n]);
    let line = head.lines().next().unwrap_or("");
    let local = conn.local_addr()?.ip();
    let peer = conn.peer_addr()?.ip();
    let (code, reason, body) = if host_ok(&head, local) {
        respond(line, status, local, peer)
    } else {
        (
            421,
            "Misdirected Request",
            "{\"error\":\"wrong_host\"}".to_string(),
        )
    };
    write!(
        conn,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Read until the blank line that ends the headers, `buf` is full, the peer
/// stops, or a second has passed in all.
fn read_head(conn: &mut TcpStream, buf: &mut [u8]) -> std::io::Result<usize> {
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut n = 0;
    while n < buf.len() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        conn.set_read_timeout(Some(left))?;
        match conn.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if n == 0 => return Err(e),
            Err(_) => break,
        }
        if buf[..n].windows(2).any(|w| w == b"\n\n") || buf[..n].windows(3).any(|w| w == b"\n\r\n")
        {
            break;
        }
    }
    Ok(n)
}

/// May a request with these headers, arriving on `local`, be answered? Off
/// loopback, yes: anyone who can reach the port may read `/health`, and
/// `/system` is refused there anyway. On loopback every `Host` must name this
/// machine, and the headers must have arrived whole, so that none is hidden.
fn host_ok(head: &str, local: IpAddr) -> bool {
    if !local.to_canonical().is_loopback() {
        return true;
    }
    for line in head.split_inclusive('\n').skip(1) {
        if !line.ends_with('\n') {
            break;
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            return true;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("host")
            && !loopback_host(value.trim())
        {
            return false;
        }
    }
    false
}

/// Is this `Host` value `localhost` or a loopback address? Any port: a port
/// does not help a rebinding page, and an SSH forward changes it.
fn loopback_host(value: &str) -> bool {
    let port_ok = |p: &str| p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok();
    if let Some(rest) = value.strip_prefix('[') {
        return rest.split_once(']').is_some_and(|(ip, after)| {
            ip.parse::<Ipv6Addr>().is_ok_and(|ip| ip.is_loopback())
                && (after.is_empty() || after.strip_prefix(':').is_some_and(port_ok))
        });
    }
    let (name, port) = match value.split_once(':') {
        Some((n, p)) => (n, Some(p)),
        None => (value, None),
    };
    port.is_none_or(port_ok)
        && (name.eq_ignore_ascii_case("localhost")
            || name.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback()))
}

/// `/system` is served only over loopback: both the listener and the peer
/// must be loopback addresses, whatever `health_listen` says.
fn system_allowed(local: IpAddr, peer: IpAddr) -> bool {
    local.is_loopback() && peer.is_loopback()
}

/// The response to one request line from `peer` on `local`. `/system` only
/// clones RECOGNIZER's last published snapshot, so it never waits on a
/// collector and cannot stall `/health`.
fn respond(
    line: &str,
    status: &Status,
    local: IpAddr,
    peer: IpAddr,
) -> (u16, &'static str, String) {
    let not_found = || (404, "Not Found", "{\"error\":\"not found\"}".to_string());
    match route(line) {
        Route::Health => (200, "OK", status.json()),
        Route::System if system_allowed(local, peer) => match status.system_json() {
            Some(body) => (200, "OK", body),
            None => not_found(),
        },
        Route::System | Route::NotFound => not_found(),
        Route::BadMethod => (
            405,
            "Method Not Allowed",
            "{\"error\":\"use GET\"}".to_string(),
        ),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Health,
    System,
    NotFound,
    BadMethod,
}

fn route(request_line: &str) -> Route {
    let mut parts = request_line.split_whitespace();
    let (method, target) = (parts.next(), parts.next());
    match (method, target) {
        (Some("GET"), Some("/health" | "/healthz")) => Route::Health,
        (Some("GET"), Some("/system")) => Route::System,
        (Some("GET"), _) => Route::NotFound,
        (Some(_), _) => Route::BadMethod,
        (None, _) => Route::NotFound,
    }
}

/// Ask a running daemon for its health: the JSON body, or why not.
pub fn query(addr: SocketAddr) -> Result<String, String> {
    get(addr, "/health")
}

/// GET one path from the endpoint: the JSON body of a 200, or why not.
pub fn get(addr: SocketAddr, path: &str) -> Result<String, String> {
    let timeout = Duration::from_secs(2);
    let mut s = TcpStream::connect_timeout(&addr, timeout).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(timeout))
        .map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(timeout))
        .map_err(|e| e.to_string())?;
    s.write_all(
        format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    let mut resp = String::new();
    s.read_to_string(&mut resp).map_err(|e| e.to_string())?;
    let (head, body) = resp.split_once("\r\n\r\n").ok_or("malformed response")?;
    if !head.starts_with("HTTP/1.1 200") {
        return Err(head.lines().next().unwrap_or("bad response").to_string());
    }
    Ok(body.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes() {
        assert_eq!(route("GET /health HTTP/1.1"), Route::Health);
        assert_eq!(route("GET /healthz HTTP/1.1"), Route::Health);
        assert_eq!(route("GET /system HTTP/1.1"), Route::System);
        assert_eq!(route("GET /other HTTP/1.1"), Route::NotFound);
        assert_eq!(route("POST /health HTTP/1.1"), Route::BadMethod);
        assert_eq!(route(""), Route::NotFound);
    }

    #[test]
    fn json_reflects_state() {
        let s = Status::new();
        assert!(s.json().contains("\"status\":\"starting\""));
        assert!(s.json().contains("\"head_seq\":null"));
        s.set_store(10, Some(9));
        s.set_ready(true);
        let j = s.json();
        assert!(
            j.contains("\"status\":\"ok\"")
                && j.contains("\"records\":10")
                && j.contains("\"head_seq\":9")
        );
    }

    /// A record that cannot be read back is shown, and `status` stops saying
    /// `ok` without saying `read_only`, which the updater acts on.
    #[test]
    fn regression_ft_1913_health_shows_a_read_fault() {
        let s = Status::new();
        let why = "ledger record 7 could not be read back from disk";
        // not ready yet: still "starting"
        assert!(s.body(Some(why)).contains("\"status\":\"starting\""));
        s.set_ready(true);
        let j: serde_json::Value = serde_json::from_str(&s.body(Some(why))).unwrap();
        assert_eq!(j["status"], "degraded", "{j}");
        assert_eq!(j["ledger_read_error"], why, "{j}");
        let j: serde_json::Value = serde_json::from_str(&s.body(None)).unwrap();
        assert_eq!(j["status"], "ok", "{j}");
        assert!(j.get("ledger_read_error").is_none(), "{j}");
        s.set_read_only("no space left");
        let j: serde_json::Value = serde_json::from_str(&s.body(Some(why))).unwrap();
        assert_eq!(j["status"], "read_only", "{j}");
        assert_eq!(j["ledger_read_error"], why, "{j}");
    }

    /// A store that takes its first batch and then fails.
    #[derive(Default)]
    struct FailsLater {
        inner: disc_store_file::MemStore,
        fail: Arc<AtomicBool>,
    }

    impl disc::Store for FailsLater {
        type Error = disc_store_file::StoreError;
        fn len(&self) -> Result<u64, Self::Error> {
            self.inner.len()
        }
        fn read(&self, seq: u64) -> Result<Option<Vec<u8>>, Self::Error> {
            self.inner.read(seq)
        }
        fn append_batch(&mut self, batch: &[Vec<u8>]) -> Result<(), Self::Error> {
            if self.fail.load(Ordering::SeqCst) {
                return Err(disc_store_file::StoreError::Io("no space left".into()));
            }
            self.inner.append_batch(batch)
        }
        fn sync(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
    }

    /// FT-1505: after a disk error health stops saying `ok`, and the counts
    /// follow the ledger instead of staying at what start-up found.
    #[test]
    fn health_says_read_only_after_a_failed_write() {
        use flynnos_items::store::{CounterRng, ItemStore, ManualClock};
        let fail = Arc::new(AtomicBool::new(false));
        let store = FailsLater {
            fail: Arc::clone(&fail),
            ..FailsLater::default()
        };
        let (reader, items) = ItemStore::open_for_tests(
            store,
            Arc::new(flynnos_items::TestSchema::default()),
            Arc::new(ManualClock::new(1_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        let add = || {
            let who = flynnos_items::Actor {
                agent: "a".into(),
                session: "s".into(),
            };
            let ops = serde_json::json!([{"op":"create","kind":"task",
                "fields":{"title":"t","description":"d"}}]);
            let p = items.plan(&who, None, &ops).unwrap();
            let stamp = flynnos_items::Stamp::AI_GUESS;
            items
                .commit(&who, &stamp, None, &p, serde_json::json!({}))
                .map(drop)
                .map_err(|f| f.code)
        };
        let status = Status::new();
        status.set_store(0, None);
        status.attach_ledger(reader.ledger_health());
        status.set_ready(true);
        add().unwrap();
        let stored = reader.read_chain(|_, s| s.len() as u64);
        let counts = format!("\"records\":{stored},\"head_seq\":{}", stored - 1);
        let j = status.json();
        assert!(
            j.contains("\"status\":\"ok\"") && j.contains(&counts),
            "{j}"
        );

        fail.store(true, Ordering::SeqCst);
        assert!(add().is_err());
        let j: serde_json::Value = serde_json::from_str(&status.json()).unwrap();
        assert_eq!(j["status"], "read_only", "{j}");
        assert!(j["reason"].as_str().unwrap().contains("no space left"));
        assert_eq!(j["records"], stored);
    }

    #[test]
    fn json_carries_the_portal_cert_only_when_watched() {
        let s = Status::new();
        assert!(!s.json().contains("portal_cert"));
        let dir = std::env::temp_dir().join(format!("flynnosd-health-cert-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        s.watch_cert(CertWatch {
            dir: dir.clone(),
            hosts: vec!["portal.example".into()],
            warn_days: 14,
        });
        // Nothing stored under the folder: reported as missing, not hidden.
        assert!(
            s.json()
                .contains("\"portal_cert\":{\"state\":\"missing\",\"days_left\":null}"),
            "{}",
            s.json()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_cert_check_is_reused_for_a_minute() {
        use crate::cert::CertState;
        let s = Status::new();
        let dir =
            std::env::temp_dir().join(format!("flynnosd-health-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        s.watch_cert(CertWatch {
            dir: dir.clone(),
            hosts: vec!["portal.example".into()],
            warn_days: 14,
        });
        assert_eq!(s.cert_health_at(1_000).unwrap().state, CertState::Missing);
        let p = dir.join("i/portal.example");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("portal.example.crt"), "garbage").unwrap();
        // Within the minute: the old answer. After it: the new one.
        assert_eq!(s.cert_health_at(1_059).unwrap().state, CertState::Missing);
        assert_eq!(
            s.cert_health_at(1_060).unwrap().state,
            CertState::Unreadable
        );
        // A clock that went backwards is not served from the cache.
        assert_eq!(s.cert_health_at(500).unwrap().state, CertState::Unreadable);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn serves_and_stops() {
        let l = bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = l.local_addr().unwrap();
        let status = Status::new();
        status.set_ready(true);
        let sd = Shutdown::new();
        let h = serve(l, status, sd.clone());
        let body = query(addr).unwrap();
        assert!(body.contains("\"status\":\"ok\""));
        // Unknown path is a 404, which `query` reports as an error.
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"GET /nope HTTP/1.1\r\n\r\n").unwrap();
        let mut r = String::new();
        s.read_to_string(&mut r).unwrap();
        assert!(r.starts_with("HTTP/1.1 404"));
        sd.request();
        h.join().unwrap();
        assert!(query(addr).is_err());
    }

    #[test]
    fn serves_the_system_status() {
        use recognizer::schedule::Schedule;
        let l = bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = l.local_addr().unwrap();
        let status = Status::new();
        let sd = Shutdown::new();
        let h = serve(l, status.clone(), sd.clone());
        // Not attached yet: 404.
        assert!(get(addr, "/system").unwrap_err().contains("404"));
        let sys = Arc::new(SystemStatus::new(
            Box::new(recognizer::FakeSource::arcade()),
            Schedule::default(),
            Arc::new(|| 1_800_000_000_000),
        ));
        sys.refresh();
        status.attach_system(sys);
        let body = get(addr, "/system").unwrap();
        assert!(body.contains("\"component\":\"recognizer\""), "{body}");
        assert!(body.contains("\"source\":\"fake\""), "{body}");
        assert!(body.contains("\"history\""), "{body}");
        sd.request();
        h.join().unwrap();
    }

    #[test]
    fn system_is_loopback_only() {
        use recognizer::schedule::Schedule;
        let status = Status::new();
        let sys = Arc::new(SystemStatus::new(
            Box::new(recognizer::FakeSource::arcade()),
            Schedule::default(),
            Arc::new(|| 1_800_000_000_000),
        ));
        sys.refresh();
        status.attach_system(sys);
        let lo4: IpAddr = "127.0.0.1".parse().unwrap();
        let lo6: IpAddr = "::1".parse().unwrap();
        // Documentation ranges (RFC 5737, RFC 3849), never real hosts.
        let lan: IpAddr = "192.0.2.10".parse().unwrap();
        let lan6: IpAddr = "2001:db8::10".parse().unwrap();
        let get = "GET /system HTTP/1.1";
        assert_eq!(respond(get, &status, lo4, lo4).0, 200);
        assert_eq!(respond(get, &status, lo6, lo6).0, 200);
        assert_eq!(respond(get, &status, lan, lan).0, 404, "non-loopback peer");
        assert_eq!(respond(get, &status, lo4, lan).0, 404);
        assert_eq!(
            respond(get, &status, lan, lo4).0,
            404,
            "non-loopback listener"
        );
        assert_eq!(respond(get, &status, lan6, lan6).0, 404);
        // /health is unchanged for anyone.
        assert_eq!(respond("GET /health HTTP/1.1", &status, lan, lan).0, 200);
    }

    /// One raw request, sent in the given pieces; the whole response.
    fn send(addr: SocketAddr, pieces: &[&str]) -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        for (i, p) in pieces.iter().enumerate() {
            if i > 0 {
                std::thread::sleep(Duration::from_millis(100));
            }
            s.write_all(p.as_bytes()).unwrap();
        }
        let mut r = String::new();
        s.read_to_string(&mut r).unwrap();
        r
    }

    /// A running endpoint with `/system` attached.
    fn served() -> (SocketAddr, Shutdown, JoinHandle<()>) {
        use recognizer::schedule::Schedule;
        let l = bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = l.local_addr().unwrap();
        let status = Status::new();
        status.set_ready(true);
        let sys = Arc::new(SystemStatus::new(
            Box::new(recognizer::FakeSource::arcade()),
            Schedule::default(),
            Arc::new(|| 1_800_000_000_000),
        ));
        sys.refresh();
        status.attach_system(sys);
        let sd = Shutdown::new();
        let h = serve(l, status, sd.clone());
        (addr, sd, h)
    }

    /// FT-1472: a page that rebinds its own name to 127.0.0.1 reads nothing.
    #[test]
    fn a_rebinding_host_is_refused() {
        let (addr, sd, h) = served();
        for path in ["/system", "/health", "/healthz", "/nope"] {
            for host in [
                "evil.example",
                "evil.example:7870",
                "localhost.evil.example",
                "127.0.0.1.evil.example:7870",
                "localhost:7870@evil.example",
                "[2001:db8::10]:7870",
                "192.0.2.10",
                "",
                "localhost\r\nHost: evil.example",
            ] {
                let r = send(
                    addr,
                    &[&format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n")],
                );
                assert!(r.starts_with("HTTP/1.1 421"), "{path} {host:?}: {r}");
                assert!(r.ends_with("{\"error\":\"wrong_host\"}"), "{r}");
            }
        }
        // The name in a later piece is still read.
        let r = send(
            addr,
            &["GET /system HTTP/1.1\r\n", "Host: evil.example\r\n", "\r\n"],
        );
        assert!(r.starts_with("HTTP/1.1 421"), "{r}");
        // Headers that never end could hide the name.
        let r = send(addr, &["GET /system HTTP/1.1\r\nX-Pad: 1\r\n"]);
        assert!(r.starts_with("HTTP/1.1 421"), "{r}");
        sd.request();
        h.join().unwrap();
    }

    /// Every caller of this port keeps working: `flynnosd status` (and so the
    /// updater), a local curl, a probe with no `Host`.
    #[test]
    fn every_local_callers_host_passes() {
        let (addr, sd, h) = served();
        for path in ["/system", "/health"] {
            assert!(get(addr, path).is_ok(), "{path}");
            for host in [
                "Host: localhost\r\n",
                "host: LocalHost:7870\r\n",
                "Host: 127.0.0.1\r\n",
                "Host: 127.0.0.1:7870\r\n",
                "Host: 127.0.0.2:7870\r\n",
                "Host: [::1]\r\n",
                "Host: [::1]:7870\r\n",
                "",
            ] {
                let r = send(addr, &[&format!("GET {path} HTTP/1.1\r\n{host}\r\n")]);
                assert!(r.starts_with("HTTP/1.1 200"), "{path} {host:?}: {r}");
            }
        }
        sd.request();
        h.join().unwrap();
    }

    #[test]
    fn the_host_check_is_for_loopback_connections() {
        let head = "GET /health HTTP/1.1\r\nHost: box.example\r\n\r\n";
        // Documentation range (RFC 5737), never a real host.
        assert!(host_ok(head, "192.0.2.10".parse().unwrap()));
        for local in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            assert!(!host_ok(head, local.parse().unwrap()), "{local}");
        }
    }

    #[test]
    fn health_answers_while_a_collector_is_stuck() {
        use recognizer::schedule::Schedule;
        use std::sync::atomic::AtomicU64;
        // A clock that blocks the collector for 3 s on its second tick.
        let calls = Arc::new(AtomicU64::new(0));
        let c = calls.clone();
        let sys = Arc::new(SystemStatus::new(
            Box::new(recognizer::FakeSource::arcade()),
            Schedule::default(),
            Arc::new(move || {
                if c.fetch_add(1, Ordering::SeqCst) == 1 {
                    std::thread::sleep(Duration::from_secs(3));
                }
                1_800_000_000_000
            }),
        ));
        sys.refresh();
        let l = bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = l.local_addr().unwrap();
        let status = Status::new();
        status.set_ready(true);
        status.attach_system(Arc::clone(&sys));
        let sd = Shutdown::new();
        let h = serve(l, status, sd.clone());
        let stuck = std::thread::spawn(move || sys.refresh());
        std::thread::sleep(Duration::from_millis(100));
        let t = Instant::now();
        assert!(query(addr).unwrap().contains("\"status\":\"ok\""));
        assert!(get(addr, "/system").unwrap().contains("recognizer"));
        assert!(t.elapsed() < Duration::from_secs(2));
        sd.request();
        h.join().unwrap();
        stuck.join().unwrap();
    }
}

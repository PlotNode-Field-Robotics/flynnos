//! The health endpoint: `GET /health` on a loopback port, one JSON object.
//! Plain `std::net`, one connection at a time, short timeouts. `flynnosd
//! status` is its client.
//!
//! `GET /system` on the same port is RECOGNIZER's read-only system status
//! (the System panel's data, with sparkline history) once it is attached.

use flynnos_platform::Shutdown;
use recognizer::SystemStatus;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
    system: OnceLock<Arc<SystemStatus>>,
}

impl Status {
    pub fn new() -> Arc<Status> {
        Arc::new(Status {
            started: Instant::now(),
            ready: AtomicBool::new(false),
            records: AtomicU64::new(0),
            head_seq: AtomicU64::new(NONE),
            system: OnceLock::new(),
        })
    }

    pub fn set_store(&self, records: u64, head_seq: Option<u64>) {
        self.records.store(records, Ordering::SeqCst);
        self.head_seq
            .store(head_seq.unwrap_or(NONE), Ordering::SeqCst);
    }

    /// Serve RECOGNIZER's status at `/system`. The first call wins.
    pub fn attach_system(&self, system: Arc<SystemStatus>) {
        let _ = self.system.set(system);
    }

    /// The JSON body of `/system`, or None when RECOGNIZER is not attached.
    pub fn system_json(&self) -> Option<String> {
        self.system.get().map(|s| s.json(true).to_string())
    }

    pub fn set_ready(&self, ready: bool) {
        self.ready.store(ready, Ordering::SeqCst);
    }

    /// The JSON body of `/health`.
    pub fn json(&self) -> String {
        let head = match self.head_seq.load(Ordering::SeqCst) {
            NONE => "null".to_string(),
            n => n.to_string(),
        };
        format!(
            "{{\"status\":\"{}\",\"version\":\"{}\",\"uptime_s\":{},\"records\":{},\"head_seq\":{head}}}",
            if self.ready.load(Ordering::SeqCst) {
                "ok"
            } else {
                "starting"
            },
            env!("CARGO_PKG_VERSION"),
            self.started.elapsed().as_secs(),
            self.records.load(Ordering::SeqCst),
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
    conn.set_read_timeout(Some(Duration::from_secs(1)))?;
    conn.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut buf = [0u8; 2048];
    let n = conn.read(&mut buf)?;
    let head = String::from_utf8_lossy(&buf[..n]);
    let line = head.lines().next().unwrap_or("");
    let (code, reason, body) = match route(line) {
        Route::Health => (200, "OK", status.json()),
        Route::System => match status.system_json() {
            Some(body) => (200, "OK", body),
            None => (404, "Not Found", "{\"error\":\"not found\"}".to_string()),
        },
        Route::NotFound => (404, "Not Found", "{\"error\":\"not found\"}".to_string()),
        Route::BadMethod => (
            405,
            "Method Not Allowed",
            "{\"error\":\"use GET\"}".to_string(),
        ),
    };
    write!(
        conn,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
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
}

//! Clean shutdown: SIGTERM and SIGINT set a flag the main loops poll; and the
//! systemd readiness notification (`Type=notify`), which is a no-op anywhere
//! else.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A shutdown request, shared between threads. Cheap to clone.
#[derive(Clone, Debug, Default)]
pub struct Shutdown {
    flag: Arc<AtomicBool>,
}

impl Shutdown {
    /// A flag nothing sets yet (tests, or callers that call [`Shutdown::request`]).
    pub fn new() -> Shutdown {
        Shutdown::default()
    }

    /// A flag set by SIGTERM or SIGINT (what launchd, systemd and Ctrl-C send).
    pub fn on_signals() -> io::Result<Shutdown> {
        let s = Shutdown::new();
        for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
            signal_hook::flag::register(sig, Arc::clone(&s.flag))?;
        }
        Ok(s)
    }

    /// Ask everything holding this flag to stop.
    pub fn request(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    /// Whether a stop was asked for.
    pub fn is_requested(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    /// Sleep up to `d`, waking early (about every 50 ms) when a stop is
    /// requested. Returns whether a stop was requested.
    pub fn sleep(&self, d: Duration) -> bool {
        let end = Instant::now() + d;
        while !self.is_requested() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left.min(Duration::from_millis(50)));
        }
        self.is_requested()
    }
}

/// Tell systemd the service is ready (`READY=1`). Does nothing when not run by
/// systemd (no `NOTIFY_SOCKET`) and on macOS.
pub fn notify_ready() {
    notify("READY=1");
}

/// Tell systemd the service is stopping (`STOPPING=1`).
pub fn notify_stopping() {
    notify("STOPPING=1");
}

#[cfg(target_os = "linux")]
fn notify(msg: &str) {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixDatagram};
    let Some(path) = std::env::var_os("NOTIFY_SOCKET").filter(|p| !p.is_empty()) else {
        return;
    };
    let Ok(sock) = UnixDatagram::unbound() else {
        return;
    };
    let bytes = std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str());
    let _ = match bytes.strip_prefix(b"@") {
        // A leading '@' means an abstract socket.
        Some(name) => SocketAddr::from_abstract_name(name)
            .and_then(|addr| sock.send_to_addr(msg.as_bytes(), &addr)),
        None => sock.send_to(msg.as_bytes(), &path),
    };
}

#[cfg(not(target_os = "linux"))]
fn notify(_msg: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_is_seen_by_clones_and_wakes_sleep() {
        let s = Shutdown::new();
        let t = s.clone();
        assert!(!s.is_requested());
        let h = std::thread::spawn(move || t.sleep(Duration::from_secs(30)));
        std::thread::sleep(Duration::from_millis(100));
        s.request();
        assert!(h.join().unwrap());
        assert!(s.is_requested());
    }

    #[test]
    fn sleep_runs_to_the_end_without_a_request() {
        let s = Shutdown::new();
        let start = Instant::now();
        assert!(!s.sleep(Duration::from_millis(120)));
        assert!(start.elapsed() >= Duration::from_millis(100));
    }

    #[test]
    fn sigterm_sets_the_flag() {
        let s = Shutdown::on_signals().unwrap();
        signal_hook::low_level::raise(signal_hook::consts::SIGTERM).unwrap();
        assert!(s.sleep(Duration::from_secs(2)));
    }
}

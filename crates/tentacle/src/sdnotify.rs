//! `sd_notify`, written by hand: one datagram per message to the unix
//! socket named in `$NOTIFY_SOCKET` (a path, or `@name` for the Linux
//! abstract namespace). `READY=1` once the collectors run, `WATCHDOG=1`
//! from the main loop at half of `$WATCHDOG_USEC`, `STATUS=...`, and
//! `STOPPING=1`. Without `$NOTIFY_SOCKET` every call does nothing.

use std::time::Duration;

/// The notifier.
#[derive(Debug, Default)]
pub struct Notify {
    #[cfg(unix)]
    sock: Option<(std::os::unix::net::UnixDatagram, String)>,
    watchdog: Option<Duration>,
}

impl Notify {
    /// From the environment systemd sets.
    pub fn from_env() -> Notify {
        let mut n = Notify::default();
        let pid_ok = std::env::var("WATCHDOG_PID")
            .ok()
            .is_none_or(|p| p.trim() == std::process::id().to_string());
        if pid_ok
            && let Some(us) = std::env::var("WATCHDOG_USEC")
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
            && us > 0
        {
            n.watchdog = Some(Duration::from_micros(us));
        }
        #[cfg(unix)]
        if let Ok(target) = std::env::var("NOTIFY_SOCKET")
            && !target.is_empty()
            && let Ok(s) = std::os::unix::net::UnixDatagram::unbound()
        {
            n.sock = Some((s, target));
        }
        n
    }

    /// How often to send `WATCHDOG=1` (half the watchdog time), if asked.
    pub fn watchdog_every(&self) -> Option<Duration> {
        self.watchdog.map(|d| d / 2)
    }

    /// Send one message (errors are ignored: notification is best effort).
    pub fn send(&self, msg: &str) {
        #[cfg(unix)]
        if let Some((s, target)) = &self.sock {
            if let Some(name) = target.strip_prefix('@') {
                #[cfg(target_os = "linux")]
                {
                    use std::os::linux::net::SocketAddrExt;
                    if let Ok(addr) =
                        std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes())
                    {
                        let _ = s.send_to_addr(msg.as_bytes(), &addr);
                    }
                }
                #[cfg(not(target_os = "linux"))]
                let _ = name;
            } else {
                let _ = s.send_to(msg.as_bytes(), target);
            }
        }
        #[cfg(not(unix))]
        let _ = msg;
    }

    /// `READY=1`.
    pub fn ready(&self, status: &str) {
        self.send(&format!("READY=1\nSTATUS={}", one_line(status)));
    }

    /// `WATCHDOG=1`.
    pub fn watchdog(&self) {
        self.send("WATCHDOG=1");
    }

    /// `STATUS=...`.
    pub fn status(&self, status: &str) {
        self.send(&format!("STATUS={}", one_line(status)));
    }

    /// `STOPPING=1`.
    pub fn stopping(&self) {
        self.send("STOPPING=1");
    }
}

fn one_line(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(200).collect()
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn sends_to_a_path_socket() {
        let dir = std::env::temp_dir().join(format!("tentacle-notify-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("n.sock");
        let _ = std::fs::remove_file(&path);
        let rx = std::os::unix::net::UnixDatagram::bind(&path).unwrap();
        let n = super::Notify {
            sock: Some((
                std::os::unix::net::UnixDatagram::unbound().unwrap(),
                path.to_string_lossy().into_owned(),
            )),
            watchdog: Some(std::time::Duration::from_secs(30)),
        };
        n.ready("collectors up\nsecond line");
        let mut buf = [0u8; 256];
        let len = rx.recv(&mut buf).unwrap();
        assert_eq!(&buf[..len], b"READY=1\nSTATUS=collectors upsecond line");
        assert_eq!(n.watchdog_every(), Some(std::time::Duration::from_secs(15)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

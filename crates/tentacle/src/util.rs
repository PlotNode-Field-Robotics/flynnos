//! Small shared helpers: the clock, atomic file writes, hex, running a
//! program with a time limit, and reading kora-core results that may or
//! may not be fallible.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Now, unix milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Seconds since boot, from `<proc>/uptime`.
pub fn uptime_s(proc_root: &Path) -> Option<f64> {
    let t = std::fs::read_to_string(proc_root.join("uptime")).ok()?;
    t.split_whitespace().next()?.parse().ok()
}

/// Write a file atomically (temporary file, fsync, rename) with `mode`.
pub fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;
    let mut f = opts
        .open(&tmp)
        .map_err(|e| format!("write {}: {}", path.display(), e.kind()))?;
    f.write_all(bytes)
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("write {}: {}", path.display(), e.kind()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("rename {}: {}", path.display(), e.kind()))
}

/// Lower-case hex.
pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Decode hex.
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()))
        .collect()
}

/// kora-core's `Drain::to_json` and `Order::signed_payload` return plain
/// values today and `Result`s in the hardened version; this reads either.
pub trait Fallible<T> {
    /// The value, or why there is none.
    fn value(self) -> Result<T, String>;
}

impl Fallible<String> for String {
    fn value(self) -> Result<String, String> {
        Ok(self)
    }
}

impl<E: std::fmt::Display> Fallible<String> for Result<String, E> {
    fn value(self) -> Result<String, String> {
        self.map_err(|e| e.to_string())
    }
}

impl Fallible<Vec<u8>> for Vec<u8> {
    fn value(self) -> Result<Vec<u8>, String> {
        Ok(self)
    }
}

impl<E: std::fmt::Display> Fallible<Vec<u8>> for Result<Vec<u8>, E> {
    fn value(self) -> Result<Vec<u8>, String> {
        self.map_err(|e| e.to_string())
    }
}

/// What a program gave.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CmdOutput {
    /// Exit code (None when killed or timed out).
    pub code: Option<i32>,
    /// Standard output (capped).
    pub stdout: Vec<u8>,
    /// Standard error (capped).
    pub stderr: Vec<u8>,
}

/// Most output read from a program.
pub const MAX_CMD_OUTPUT: u64 = 4 * 1024 * 1024;

/// Run `argv` (no shell) with stdin closed, `LANG=C`, and a time limit.
/// Err when it could not start or ran out of time.
pub fn run_cmd(argv: &[String], timeout: Duration) -> Result<CmdOutput, String> {
    let (prog, args) = argv.split_first().ok_or("empty command")?;
    let mut child = Command::new(prog)
        .args(args)
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{prog}: cannot start: {}", e.kind()))?;
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let t_out = std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = o.take(MAX_CMD_OUTPUT).read_to_end(&mut b);
        }
        b
    });
    let t_err = std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(e) = err.as_mut() {
            let _ = e.take(MAX_CMD_OUTPUT).read_to_end(&mut b);
        }
        b
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => break None,
        }
    };
    let stdout = t_out.join().unwrap_or_default();
    let stderr = t_err.join().unwrap_or_default();
    match status {
        Some(s) => Ok(CmdOutput {
            code: s.code(),
            stdout,
            stderr,
        }),
        None => Err(format!("{prog}: timed out after {}s", timeout.as_secs())),
    }
}

/// Edge tracking for "is it failing?" checks: report when the state
/// changes, and remind while it stays bad.
#[derive(Debug, Clone, Default)]
pub struct Edge {
    bad_since_ms: Option<i64>,
    last_report_ms: i64,
}

impl Edge {
    /// Record a result. Returns true when it should be reported now: on
    /// the change to bad, and every `remind_ms` while it stays bad.
    pub fn bad(&mut self, now_ms: i64, remind_ms: i64) -> bool {
        match self.bad_since_ms {
            None => {
                self.bad_since_ms = Some(now_ms);
                self.last_report_ms = now_ms;
                true
            }
            Some(_) if now_ms - self.last_report_ms >= remind_ms => {
                self.last_report_ms = now_ms;
                true
            }
            Some(_) => false,
        }
    }

    /// Record a good result. Returns true when it just recovered.
    pub fn good(&mut self) -> bool {
        self.bad_since_ms.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_reports_changes_and_reminds() {
        let mut e = Edge::default();
        assert!(!e.good());
        assert!(e.bad(0, 100));
        assert!(!e.bad(50, 100));
        assert!(e.bad(100, 100));
        assert!(e.good());
        assert!(!e.good());
    }

    #[test]
    fn hex_round_trip() {
        assert_eq!(unhex(&hex(&[1, 2, 254])), Some(vec![1, 2, 254]));
        assert_eq!(unhex("x"), None);
    }
}

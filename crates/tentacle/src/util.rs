//! Small shared helpers: the clock, atomic file writes, hex, running a
//! program with a time limit, and reading kora-core results that may or
//! may not be fallible.

use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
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
        .map_err(|e| format!("write {}: {}", path.display(), e.kind()))
        .and_then(|()| {
            std::fs::rename(&tmp, path)
                .map_err(|e| format!("rename {}: {}", path.display(), e.kind()))
        })
        // A half-written temporary file must not keep the disk full.
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
}

/// [`write_atomic`], then sync the folder too, so that a power cut cannot
/// lose the rename. A file system that will not sync a folder is let be.
/// Not for files written often: it is one more flush of the disk.
pub fn write_durable(path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    write_atomic(path, bytes, mode)?;
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
    }
    Ok(())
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

/// The systemd variables meant for the Tentacle alone (sd_notify and the
/// watchdog). A child that inherits them may try to notify systemd, which
/// logs "reception only permitted for main PID" for every try.
pub const SYSTEMD_ONLY_ENV: &[&str] = &["NOTIFY_SOCKET", "WATCHDOG_PID", "WATCHDOG_USEC"];

/// Remove [`SYSTEMD_ONLY_ENV`] from a child's environment. Every program
/// the Tentacle starts goes through this.
pub fn no_systemd_env(cmd: &mut Command) -> &mut Command {
    for k in SYSTEMD_ONLY_ENV {
        cmd.env_remove(k);
    }
    cmd
}

/// Run `argv` (no shell) with stdin closed, `LANG=C`, and a time limit.
/// Err when it could not start or ran out of time.
pub fn run_cmd(argv: &[String], timeout: Duration) -> Result<CmdOutput, String> {
    let (prog, args) = argv.split_first().ok_or("empty command")?;
    let mut child = no_systemd_env(&mut Command::new(prog))
        .args(args)
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("{prog}: cannot start: {}", e.kind()))?;
    let t_out = reader(child.stdout.take(), MAX_CMD_OUTPUT);
    let t_err = reader(child.stderr.take(), MAX_CMD_OUTPUT);
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() >= timeout => {
                kill_group(&mut child);
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => break None,
        }
    };
    let stdout = t_out
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap_or_default();
    let stderr = t_err
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap_or_default();
    match status {
        Some(s) => Ok(CmdOutput {
            code: s.code(),
            stdout,
            stderr,
        }),
        None => Err(format!("{prog}: timed out after {}s", timeout.as_secs())),
    }
}

/// Is something done every `every_ms`, last at `last_ms`, due again? Yes
/// too when the wall clock was set back past `last_ms`, or nothing would be
/// due until it caught up (FT-1570).
pub fn due(now_ms: i64, last_ms: i64, every_ms: i64) -> bool {
    now_ms < last_ms || now_ms - last_ms >= every_ms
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
            Some(_) if due(now_ms, self.last_report_ms, remind_ms) => {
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

/// Kill a child's whole process group (it was started as a group leader),
/// so helpers it started cannot keep running or hold the output pipes.
#[allow(unsafe_code)]
fn kill_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    if let Ok(pid) = i32::try_from(child.id())
        && pid > 0
    {
        // SAFETY: kill(2) with a negative pid signals that process group;
        // the group is the child's own (process_group(0) at spawn).
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Read a pipe on a thread; the result arrives on a channel, so a reader
/// that never finishes cannot hang the caller.
fn reader(
    pipe: Option<impl Read + Send + 'static>,
    max: u64,
) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(p) = pipe {
            let _ = p.take(max).read_to_end(&mut b);
        }
        let _ = tx.send(b);
    });
    rx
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

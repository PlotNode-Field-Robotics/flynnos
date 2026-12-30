//! The [`Source`] trait the collector reads through, the injectable command
//! [`Runner`], and the one `statvfs` call.

use crate::limits::ServiceLimits;
use crate::model::{Backup, CpuTimes, Disk, Memory, NetIf, OsInfo, TopProcs};
use crate::throttle::Throttle;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Where the values come from. Every method is a read; None means "not
/// available here" (the platform lacks it, or the read failed this time).
pub trait Source: Send {
    /// A short name for output: `linux`, `macos`, `fake`, `none`.
    fn kind(&self) -> &'static str;
    /// Called once at the start of every collector tick with the tick's time.
    fn begin(&mut self, _now_ms: u64) {}
    fn cpu_times(&mut self) -> Option<CpuTimes>;
    fn load(&mut self) -> Option<[f64; 3]>;
    fn memory(&mut self) -> Option<Memory>;
    fn disk(&mut self) -> Option<Disk>;
    /// The SoC / CPU package temperature.
    fn temp_c(&mut self) -> Option<f64>;
    /// Raspberry Pi firmware flags.
    fn power(&mut self) -> Option<Throttle>;
    fn uptime_s(&mut self) -> Option<u64>;
    fn os(&mut self) -> Option<OsInfo>;
    fn net(&mut self) -> Option<Vec<NetIf>>;
    fn failed_units(&mut self) -> Option<Vec<String>>;
    fn clock_synced(&mut self) -> Option<bool>;
    /// The busiest processes (names only). Needs two samples for CPU.
    fn top_processes(&mut self) -> Option<TopProcs> {
        None
    }
    /// How many packages the OS could upgrade.
    fn updates(&mut self) -> Option<u32> {
        None
    }
    /// The newest Sea backup file (`None`: no backup folder here).
    fn backup(&mut self) -> Option<Backup> {
        None
    }
    /// The service's own task and memory use and limits (Linux cgroup v2).
    fn service_limits(&mut self) -> Option<ServiceLimits> {
        None
    }
}

/// Why a command gave no output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// The program is not installed: the source stops asking for it.
    NotFound,
    /// It ran but failed, timed out, or printed something unreadable.
    Failed(String),
}

/// Runs a fixed command and returns its stdout. Injected so tests never run a
/// real program, and so the commands a source may run are visible in one
/// place. Programs are always given as a bare name and fixed arguments; no
/// shell, no user input.
pub trait Runner: Send + Sync {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, RunError>;

    /// Like [`Runner::run`] with its own time limit, for the rare slow
    /// command (the package manager's dry run). Runners without a clock
    /// ignore the limit.
    fn run_for(&self, program: &str, args: &[&str], _limit: Duration) -> Result<String, RunError> {
        self.run(program, args)
    }
}

/// Runs nothing; every command is "not found". For sources that must not run
/// commands.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoRunner;

impl Runner for NoRunner {
    fn run(&self, _: &str, _: &[&str]) -> Result<String, RunError> {
        Err(RunError::NotFound)
    }
}

/// The real runner: `std::process::Command`, stdin closed, stderr dropped,
/// killed after `timeout`, output capped.
#[derive(Clone, Copy, Debug)]
pub struct StdRunner {
    pub timeout: Duration,
}

impl Default for StdRunner {
    fn default() -> Self {
        StdRunner {
            timeout: Duration::from_secs(2),
        }
    }
}

/// Most output kept from a command.
const MAX_OUTPUT: u64 = 64 * 1024;
/// Most kept from the rare slow one ([`Runner::run_for`]: the package
/// manager's dry run, long on a box with many updates waiting).
const MAX_SLOW_OUTPUT: u64 = 4 * 1024 * 1024;

impl Runner for StdRunner {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, RunError> {
        self.run_limit(program, args, self.timeout, MAX_OUTPUT)
    }

    fn run_for(&self, program: &str, args: &[&str], limit: Duration) -> Result<String, RunError> {
        self.run_limit(program, args, limit, MAX_SLOW_OUTPUT)
    }
}

impl StdRunner {
    fn run_limit(
        &self,
        program: &str,
        args: &[&str],
        limit: Duration,
        cap: u64,
    ) -> Result<String, RunError> {
        let mut child = match Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env("LC_ALL", "C")
            .spawn()
        {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(RunError::NotFound),
            Err(e) => return Err(RunError::Failed(e.to_string())),
        };
        let mut stdout = child.stdout.take().expect("piped");
        // The reader hands its output over a channel so the wait for it is
        // bounded too (a grandchild could keep the pipe open).
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let _ = (&mut stdout).take(cap).read_to_end(&mut out);
            // past the cap the rest is read and dropped: a closed pipe
            // would kill the command with a broken-pipe error (FT-1569)
            let dropped = std::io::copy(&mut stdout, &mut std::io::sink()).unwrap_or(0);
            if dropped > 0 {
                // whole lines only (and no half of a character)
                out.truncate(out.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1));
            }
            let _ = tx.send(out);
        });
        let end = Instant::now() + limit;
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(RunError::Failed(format!("{program} timed out")));
                }
                Err(e) => return Err(RunError::Failed(e.to_string())),
            }
        };
        let left = end
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(100));
        let out = rx
            .recv_timeout(left)
            .map_err(|_| RunError::Failed(format!("{program}: output not closed")))?;
        if !status.success() {
            return Err(RunError::Failed(format!("{program} exited with {status}")));
        }
        String::from_utf8(out).map_err(|_| RunError::Failed(format!("{program}: not utf-8")))
    }
}

/// A command a source runs, by absolute path (never looked up on PATH).
/// `programs` are tried in order while they are not found; once none is
/// found the command is remembered as unavailable, so a machine without it
/// is not asked again every poll.
#[derive(Debug)]
pub(crate) struct Cmd {
    pub programs: &'static [&'static str],
    pub args: &'static [&'static str],
    missing: bool,
}

impl Cmd {
    pub const fn new(programs: &'static [&'static str], args: &'static [&'static str]) -> Cmd {
        Cmd {
            programs,
            args,
            missing: false,
        }
    }

    pub fn run(&mut self, r: &dyn Runner) -> Option<String> {
        if self.missing {
            return None;
        }
        for p in self.programs {
            match r.run(p, self.args) {
                Ok(s) => return Some(s),
                Err(RunError::NotFound) => continue,
                Err(RunError::Failed(_)) => return None,
            }
        }
        self.missing = true;
        None
    }
}

/// The last path component of a program (for runners in tests).
pub fn base_name(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

/// Disk usage of the file system holding `path` (statvfs).
#[cfg(unix)]
#[allow(unsafe_code)]
pub fn disk_usage(path: &str) -> Option<Disk> {
    let c = std::ffi::CString::new(path).ok()?;
    // SAFETY: `c` is a valid NUL-terminated string and `st` is a properly
    // sized, writable statvfs that the call fills in; it is read only on
    // success.
    let st = unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut st) != 0 {
            return None;
        }
        st
    };
    #[allow(clippy::unnecessary_cast, clippy::useless_conversion)]
    let (frsize, blocks, bfree, bavail) = (
        u64::from(st.f_frsize as u64),
        u64::from(st.f_blocks as u64),
        u64::from(st.f_bfree as u64),
        u64::from(st.f_bavail as u64),
    );
    let total = blocks.saturating_mul(frsize);
    Some(Disk {
        path: path.to_string(),
        total_bytes: total,
        used_bytes: blocks.saturating_sub(bfree).saturating_mul(frsize),
        avail_bytes: bavail.saturating_mul(frsize),
    })
}

#[cfg(not(unix))]
pub fn disk_usage(_path: &str) -> Option<Disk> {
    None
}

/// The size of a memory page in bytes (4 KiB on most boards, 16 KiB on a
/// Pi 5's default kernel).
#[cfg(unix)]
#[allow(unsafe_code)]
pub fn page_size() -> u64 {
    // SAFETY: sysconf takes an int and returns a long; no pointers.
    let n = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if n > 0 { n as u64 } else { 4096 }
}

#[cfg(not(unix))]
pub fn page_size() -> u64 {
    4096
}

/// The source for this platform: Linux reads /proc and /sys, macOS uses
/// sysctl and vm_stat, anything else reports nothing.
pub fn platform_source() -> Box<dyn Source> {
    #[cfg(target_os = "linux")]
    {
        Box::new(crate::linux::LinuxSource::new(
            crate::linux::Paths::default(),
            Box::new(StdRunner::default()),
        ))
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(crate::macos::MacSource::new(
            crate::macos::DATA_VOLUME,
            Box::new(StdRunner::default()),
        ))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Box::new(NullSource)
    }
}

/// Reports nothing (unsupported platform).
#[derive(Clone, Copy, Debug, Default)]
pub struct NullSource;

impl Source for NullSource {
    fn kind(&self) -> &'static str {
        "none"
    }
    fn cpu_times(&mut self) -> Option<CpuTimes> {
        None
    }
    fn load(&mut self) -> Option<[f64; 3]> {
        None
    }
    fn memory(&mut self) -> Option<Memory> {
        None
    }
    fn disk(&mut self) -> Option<Disk> {
        None
    }
    fn temp_c(&mut self) -> Option<f64> {
        None
    }
    fn power(&mut self) -> Option<Throttle> {
        None
    }
    fn uptime_s(&mut self) -> Option<u64> {
        None
    }
    fn os(&mut self) -> Option<OsInfo> {
        None
    }
    fn net(&mut self) -> Option<Vec<NetIf>> {
        None
    }
    fn failed_units(&mut self) -> Option<Vec<String>> {
        None
    }
    fn clock_synced(&mut self) -> Option<bool> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Counting(Mutex<u32>);
    impl Runner for Counting {
        fn run(&self, _: &str, _: &[&str]) -> Result<String, RunError> {
            *self.0.lock().unwrap() += 1;
            Err(RunError::NotFound)
        }
    }

    #[test]
    fn missing_command_is_asked_once() {
        let r = Counting(Mutex::new(0));
        let mut c = Cmd::new(
            &["/usr/bin/vcgencmd", "/opt/vc/bin/vcgencmd"],
            &["get_throttled"],
        );
        assert_eq!(c.run(&r), None);
        assert_eq!(c.run(&r), None);
        assert_eq!(
            *r.0.lock().unwrap(),
            2,
            "each path tried once, then never again"
        );
        assert_eq!(base_name("/usr/bin/vcgencmd"), "vcgencmd");
        assert_eq!(base_name("vcgencmd"), "vcgencmd");
    }

    #[test]
    fn std_runner_not_found() {
        let r = StdRunner::default();
        assert_eq!(
            r.run("flynnos-no-such-program-xyz", &[]),
            Err(RunError::NotFound)
        );
    }

    #[cfg(unix)]
    #[test]
    fn std_runner_runs_and_times_out() {
        let r = StdRunner::default();
        assert_eq!(r.run("echo", &["hi"]).unwrap().trim(), "hi");
        assert!(matches!(r.run("false", &[]), Err(RunError::Failed(_))));
        let quick = StdRunner {
            timeout: Duration::from_millis(100),
        };
        assert!(matches!(
            quick.run("sleep", &["5"]),
            Err(RunError::Failed(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn std_runner_drops_output_past_the_cap_and_still_succeeds() {
        // 200,000 lines of 7 bytes or less: well past 64 KiB
        let r = StdRunner {
            timeout: Duration::from_secs(30),
        };
        let out = r.run("seq", &["200000"]).expect("not a broken pipe");
        assert!(out.len() <= 64 * 1024 && out.ends_with('\n'));
        assert!(out.starts_with("1\n2\n"));
        // the slow command keeps much more
        let all = r
            .run_for("seq", &["200000"], Duration::from_secs(30))
            .unwrap();
        assert!(all.ends_with("\n200000\n"), "{}", all.len());
    }

    #[cfg(unix)]
    #[test]
    fn statvfs_root() {
        let d = disk_usage("/").unwrap();
        assert!(d.total_bytes > 0);
        assert!(d.used_bytes <= d.total_bytes);
        assert!(disk_usage("/no/such/path/xyz").is_none());
        assert!(disk_usage("a\0b").is_none());
    }
}

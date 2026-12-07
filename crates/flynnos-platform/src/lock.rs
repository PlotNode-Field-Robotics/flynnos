//! The single-instance lock on a data directory.
//!
//! One process at a time may own a data dir (the DISC file store has one
//! writer). The lock is an advisory `flock` on `flynnosd.lock` inside the dir,
//! taken with `File::try_lock` (std). It is released when the process exits,
//! however it exits, so a crash never leaves a stale lock behind.

use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Name of the lock file inside the data dir. Never exported or imported.
pub const LOCK_FILE: &str = "flynnosd.lock";
/// Written by a starting flynnosd before it takes the data dir over from a
/// `flynnos-mcp --hub` (and removed once it holds the lock): while it is
/// fresh, no new hub takes the data dir.
pub const STARTING_FILE: &str = "flynnosd.starting";
/// How long a [`STARTING_FILE`] counts.
pub const STARTING_FRESH: std::time::Duration = std::time::Duration::from_secs(120);

/// Is `pid` a `flynnos-mcp --hub`? (Linux, from /proc; elsewhere: no.)
fn is_hub(pid: u32, data_dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    let Ok(b) = fs::read(format!("/proc/{pid}/cmdline")) else {
        return false;
    };
    let args: Vec<&[u8]> = b.split(|c| *c == 0).collect();
    let named = args
        .first()
        .is_some_and(|a| a.rsplit(|c| *c == b'/').next() == Some(b"flynnos-mcp".as_slice()))
        && args.iter().any(|a| *a == b"--hub");
    if !named {
        return false;
    }
    // its --data must be a ledger in this data dir (relative to its cwd)
    let Some(data) = args
        .iter()
        .position(|a| *a == b"--data")
        .and_then(|i| args.get(i + 1))
    else {
        return false;
    };
    let ledger = Path::new(std::ffi::OsStr::from_bytes(data));
    let ledger = if ledger.is_absolute() {
        ledger.to_path_buf()
    } else {
        match fs::read_link(format!("/proc/{pid}/cwd")) {
            Ok(cwd) => cwd.join(ledger),
            Err(_) => return false,
        }
    };
    let canon = |p: &Path| fs::canonicalize(p).ok();
    let inside = ledger
        .parent()
        .and_then(canon)
        .is_some_and(|d| Some(d) == canon(data_dir));
    // and it must run as the data dir's owner
    let owner = fs::metadata(data_dir).map(|m| m.uid()).ok();
    let uid = fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()
        .and_then(|st| {
            st.lines()
                .find_map(|l| l.strip_prefix("Uid:"))
                .and_then(|r| r.split_whitespace().next()?.parse::<u32>().ok())
        });
    inside && owner.is_some() && uid == owner
}

/// Ask `pid` to stop (SIGTERM).
#[allow(unsafe_code)]
fn sigterm(pid: u32) -> io::Result<()> {
    let p = libc::pid_t::try_from(pid).map_err(|_| io::Error::other("pid out of range"))?;
    if p <= 0 {
        return Err(io::Error::other("not a process id"));
    }
    // SAFETY: kill(2) with a positive pid and SIGTERM; no memory is touched.
    if unsafe { libc::kill(p, libc::SIGTERM) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Write (or refresh) the starting marker: never through a link, 0600,
/// an existing file kept as it is apart from its time.
fn mark_starting(marker: &Path) -> io::Result<()> {
    let f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(marker)?;
    f.set_modified(std::time::SystemTime::now())
}

/// Is a flynnosd starting on this data dir (a fresh [`STARTING_FILE`])?
pub fn flynnosd_starting(data_dir: &Path) -> bool {
    std::fs::metadata(data_dir.join(STARTING_FILE))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < STARTING_FRESH)
}

/// Should a `flynnos-mcp --hub` stay off this flynnosd data dir? Yes while
/// a flynnosd is starting on it, or when it is the data dir of the
/// installed flynnosd system service (that service serves it; between its
/// restarts clients wait for it instead).
pub fn hub_must_wait(data_dir: &Path) -> bool {
    if flynnosd_starting(data_dir) {
        return true;
    }
    let canon = |p: &Path| std::fs::canonicalize(p).ok();
    match crate::service::installed_data_dir() {
        Some(d) => canon(&d).is_some() && canon(&d) == canon(data_dir),
        None => false,
    }
}

/// Why the lock could not be taken.
#[derive(Debug)]
pub enum LockError {
    /// Another process holds it; `pid` is what that process wrote, if readable.
    Held {
        pid: Option<u32>,
    },
    Io(io::Error),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LockError::Held { pid: Some(p) } => {
                write!(f, "the data dir is in use by another flynnosd (pid {p})")
            }
            LockError::Held { pid: None } => {
                write!(f, "the data dir is in use by another flynnosd")
            }
            LockError::Io(e) => write!(f, "cannot lock the data dir: {e}"),
        }
    }
}

impl std::error::Error for LockError {}

impl From<io::Error> for LockError {
    fn from(e: io::Error) -> LockError {
        LockError::Io(e)
    }
}

/// A held lock. Dropping it (or exiting) releases it.
#[derive(Debug)]
pub struct DataLock {
    file: File,
    path: PathBuf,
}

impl DataLock {
    /// Take the lock on `data_dir`, creating the dir (mode 0700) and the lock
    /// file if needed. Does not wait: fails at once with [`LockError::Held`].
    /// [`DataLock::acquire`], taking the dir over from a
    /// `flynnos-mcp --hub` that holds it (as one started by a client while
    /// flynnosd was restarting does): write [`STARTING_FILE`] (so no new hub
    /// takes it), ask that hub to stop with SIGTERM (it drains its calls;
    /// its clients reconnect to flynnosd), and retry for up to `wait`.
    /// `told` hears the hub's pid once, with how the signal went. Only a
    /// hub whose `--data` is in this dir and that runs as the dir's owner
    /// is asked. Anything else holding the dir is an
    /// error at once. On success the caller removes [`STARTING_FILE`] once
    /// it also holds the ledger's own lock.
    pub fn acquire_taking_over(
        data_dir: &Path,
        wait: std::time::Duration,
        mut told: impl FnMut(u32, io::Result<()>),
    ) -> Result<DataLock, String> {
        let marker = data_dir.join(STARTING_FILE);
        let deadline = std::time::Instant::now() + wait;
        let mut asked = None;
        let r = loop {
            match DataLock::acquire(data_dir) {
                Ok(l) => break Ok(l),
                Err(LockError::Held { pid: Some(p) }) if is_hub(p, data_dir) => {
                    if asked != Some(p) {
                        if let Err(e) = mark_starting(&marker) {
                            break Err(format!("cannot write {}: {e}", marker.display()));
                        }
                        told(p, sigterm(p));
                        asked = Some(p);
                    }
                    if std::time::Instant::now() >= deadline {
                        break Err(format!(
                            "the data dir is held by a flynnos-mcp ledger service (pid {p}) that did not hand it over within {} s",
                            wait.as_secs()
                        ));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                Err(e) => {
                    break Err(format!(
                        "{e} (a flynnos-mcp ledger service also holds it while it serves clients; it exits after 60 s with none)"
                    ));
                }
            }
        };
        if r.is_err() {
            let _ = fs::remove_file(&marker);
        }
        r
    }

    pub fn acquire(data_dir: &Path) -> Result<DataLock, LockError> {
        create_private_dir(data_dir)?;
        let path = data_dir.join(LOCK_FILE);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)?;
        // `sudo flynnosd ...` on a data dir owned by the service account must
        // not leave a root-only lock file behind.
        crate::paths::match_owner(data_dir, &path)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                let mut text = String::new();
                let pid = file
                    .read_to_string(&mut text)
                    .ok()
                    .and_then(|_| text.trim().parse().ok());
                return Err(LockError::Held { pid });
            }
            Err(TryLockError::Error(e)) => return Err(LockError::Io(e)),
        }
        // Best effort: the pid is only a hint for the next person who is refused.
        let _ = file.set_len(0);
        let _ = file.seek(SeekFrom::Start(0));
        let _ = write!(file, "{}", std::process::id());
        let _ = file.flush();
        Ok(DataLock { file, path })
    }

    /// Where the lock file is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The pid the lock file names, if any. Reads only: it never takes the lock
    /// (a probe that locked could make a starting daemon fail), so the pid may
    /// be stale after a crash; check that the process exists before trusting it.
    pub fn recorded_pid(data_dir: &Path) -> Option<u32> {
        fs::read_to_string(data_dir.join(LOCK_FILE))
            .ok()?
            .trim()
            .parse()
            .ok()
    }
}

impl Drop for DataLock {
    fn drop(&mut self) {
        // A clean stop leaves no pid behind for `status` to mistake for a live one.
        let _ = self.file.set_len(0);
        let _ = self.file.unlock();
    }
}

/// Create `dir` (and parents) if missing; new directories are mode 0700 on unix.
pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("flynnos-lock-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn second_acquire_is_refused_until_the_first_drops() {
        let dir = tmp("two");
        let first = DataLock::acquire(&dir).unwrap();
        assert_eq!(DataLock::recorded_pid(&dir), Some(std::process::id()));
        match DataLock::acquire(&dir) {
            Err(LockError::Held { pid }) => assert_eq!(pid, Some(std::process::id())),
            other => panic!("expected Held, got {other:?}"),
        }
        drop(first);
        assert_eq!(DataLock::recorded_pid(&dir), None);
        let again = DataLock::acquire(&dir).unwrap();
        assert!(again.path().ends_with(LOCK_FILE));
        drop(again);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_dir_has_no_pid() {
        assert_eq!(
            DataLock::recorded_pid(Path::new("/nonexistent/flynnos/dir")),
            None
        );
    }
}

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

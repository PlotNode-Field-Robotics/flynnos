//! One copy at a time: an advisory `flock` on a lock file, non-blocking.
//! The lock is released when the value is dropped (or the process ends).

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;

/// A held lock.
#[derive(Debug)]
pub struct RunLock {
    _file: File,
}

/// Why the lock was not taken.
#[derive(Debug)]
pub enum LockError {
    /// Another run holds it.
    Busy,
    Io(io::Error),
}

impl RunLock {
    /// Take the lock at `path` without waiting.
    pub fn try_acquire(path: &Path) -> Result<RunLock, LockError> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .map_err(LockError::Io)?;
        match file.try_lock() {
            Ok(()) => Ok(RunLock { _file: file }),
            Err(TryLockError::WouldBlock) => Err(LockError::Busy),
            Err(TryLockError::Error(e)) => Err(LockError::Io(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_holder_is_busy_until_the_first_lets_go() {
        let dir = std::env::temp_dir().join(format!("fcopy-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("run.lock");
        let a = RunLock::try_acquire(&p).unwrap();
        assert!(matches!(RunLock::try_acquire(&p), Err(LockError::Busy)));
        drop(a);
        assert!(RunLock::try_acquire(&p).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

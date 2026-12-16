//! Trusting files as root: the config, Kora's key and the nonce directory
//! are only believed when root owns them and nobody else can write them,
//! nor any directory above them. Files are opened without following a
//! symlink and checked on the open handle (`fstat`), then read from that
//! same handle, so they cannot be swapped between the check and the read.

use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Largest file read this way.
pub const MAX_FILE: u64 = 1024 * 1024;

#[cfg(unix)]
fn mode_ok(uid: u32, mode: u32, want: u32, what: &str, path: &Path) -> Result<(), String> {
    if uid != want {
        return Err(format!("{}: {what} is not owned by root", path.display()));
    }
    if mode & 0o022 != 0 {
        return Err(format!(
            "{}: {what} is writable by group or others",
            path.display()
        ));
    }
    Ok(())
}

/// Check every directory above `path` (stopping after `stop_at`, if given,
/// otherwise at `/`): owned by `owner` (or root) and not writable by group
/// or others.
pub fn check_parents(path: &Path, owner: u32, stop_at: Option<&Path>) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mut cur = path.parent();
        while let Some(dir) = cur {
            if dir.as_os_str().is_empty() {
                break;
            }
            let m = std::fs::symlink_metadata(dir)
                .map_err(|e| format!("{}: {}", dir.display(), e.kind()))?;
            if m.uid() != owner && m.uid() != 0 {
                return Err(format!("{}: directory is not owned by root", dir.display()));
            }
            if !m.file_type().is_symlink() && m.mode() & 0o022 != 0 {
                return Err(format!(
                    "{}: directory is writable by group or others",
                    dir.display()
                ));
            }
            if m.file_type().is_symlink() {
                // A symlink root owns: check what it points at too.
                let t = std::fs::metadata(dir)
                    .map_err(|e| format!("{}: {}", dir.display(), e.kind()))?;
                if (t.uid() != owner && t.uid() != 0) || t.mode() & 0o022 != 0 {
                    return Err(format!(
                        "{}: link target is not root's alone",
                        dir.display()
                    ));
                }
            }
            if stop_at == Some(dir) {
                break;
            }
            cur = dir.parent();
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (path, owner, stop_at);
        Err("tentacle-act needs a Unix system".into())
    }
}

/// Open a regular file without following a symlink and check it on the
/// handle: owned by `owner`, not group or other writable.
pub fn open_checked(path: &Path, owner: u32, stop_at: Option<&Path>) -> Result<File, String> {
    check_parents(path, owner, stop_at)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let f = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)
            .map_err(|e| format!("{}: {}", path.display(), e.kind()))?;
        let m = f
            .metadata()
            .map_err(|e| format!("{}: {}", path.display(), e.kind()))?;
        if !m.is_file() {
            return Err(format!("{}: not a regular file", path.display()));
        }
        mode_ok(m.uid(), m.mode(), owner, "file", path)?;
        Ok(f)
    }
    #[cfg(not(unix))]
    {
        let _ = (path, owner);
        Err("tentacle-act needs a Unix system".into())
    }
}

/// Read a checked file (at most [`MAX_FILE`] bytes).
pub fn read_checked(path: &Path, owner: u32, stop_at: Option<&Path>) -> Result<String, String> {
    let f = open_checked(path, owner, stop_at)?;
    let mut s = String::new();
    f.take(MAX_FILE)
        .read_to_string(&mut s)
        .map_err(|e| format!("{}: {}", path.display(), e.kind()))?;
    Ok(s)
}

/// Check a directory itself (and the ones above it): owned by `owner`,
/// not group or other writable, not a symlink.
pub fn check_dir(dir: &Path, owner: u32, stop_at: Option<&Path>) -> Result<(), String> {
    check_parents(dir, owner, stop_at)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(dir)
            .map_err(|e| format!("{}: {}", dir.display(), e.kind()))?;
        if !m.is_dir() {
            return Err(format!("{}: not a directory", dir.display()));
        }
        mode_ok(m.uid(), m.mode(), owner, "directory", dir)
    }
    #[cfg(not(unix))]
    {
        let _ = owner;
        Err("tentacle-act needs a Unix system".into())
    }
}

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

/// Most symlinks followed while resolving one path (as the kernel's 40).
pub const MAX_LINKS: usize = 40;

/// One directory: owned by `owner` (or root), not writable by group or
/// others. Directories strictly above `stop` are not checked (tests).
#[cfg(unix)]
fn check_one_dir(dir: &Path, owner: u32, stop: Option<&Path>) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    if let Some(s) = stop
        && s != dir
        && s.starts_with(dir)
    {
        return Ok(());
    }
    let m =
        std::fs::symlink_metadata(dir).map_err(|e| format!("{}: {}", dir.display(), e.kind()))?;
    if !m.is_dir() {
        return Err(format!("{}: not a directory", dir.display()));
    }
    if m.uid() != owner && m.uid() != 0 {
        return Err(format!("{}: directory is not owned by root", dir.display()));
    }
    if m.mode() & 0o022 != 0 {
        return Err(format!(
            "{}: directory is writable by group or others",
            dir.display()
        ));
    }
    Ok(())
}

/// Resolve `dir` (absolute) to its real path one name at a time, like
/// `realpath`, checking every directory a name is looked up in, so a
/// symlink is only followed when it sits in a trusted directory, and the
/// directories a link leads through are checked too.
#[cfg(unix)]
fn resolve_checked(
    dir: &Path,
    owner: u32,
    stop: Option<&Path>,
) -> Result<std::path::PathBuf, String> {
    use std::collections::VecDeque;
    use std::ffi::OsString;
    use std::path::{Component, PathBuf};
    if !dir.is_absolute() {
        return Err(format!("{}: not an absolute path", dir.display()));
    }
    fn parts(p: &Path) -> VecDeque<OsString> {
        p.components()
            .filter_map(|c| match c {
                Component::Normal(n) => Some(n.to_os_string()),
                Component::ParentDir => Some(OsString::from("..")),
                _ => None,
            })
            .collect()
    }
    let mut todo = parts(dir);
    let mut cur = PathBuf::from("/");
    let mut links = 0;
    while let Some(name) = todo.pop_front() {
        if name == ".." {
            // `cur` holds no symlinks, so its parent is the real parent.
            cur.pop();
            continue;
        }
        check_one_dir(&cur, owner, stop)?;
        let next = cur.join(&name);
        let m = std::fs::symlink_metadata(&next)
            .map_err(|e| format!("{}: {}", next.display(), e.kind()))?;
        if m.file_type().is_symlink() {
            links += 1;
            if links > MAX_LINKS {
                return Err(format!("{}: too many symlinks", dir.display()));
            }
            let target = std::fs::read_link(&next)
                .map_err(|e| format!("{}: {}", next.display(), e.kind()))?;
            if target.is_absolute() {
                cur = PathBuf::from("/");
            }
            let mut t = parts(&target);
            t.extend(todo);
            todo = t;
        } else {
            cur = next;
        }
    }
    Ok(cur)
}

/// Check every directory above `path`: resolve its directory to the real
/// path (`realpath`, following symlinks only through trusted directories),
/// then check every ancestor of that real path, up to `/` (or `stop_at`,
/// if given, which is itself checked): owned by `owner` (or root) and not
/// writable by group or others.
pub fn check_parents(path: &Path, owner: u32, stop_at: Option<&Path>) -> Result<(), String> {
    #[cfg(unix)]
    {
        let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
            return Ok(());
        };
        let stop = stop_at.map(|s| std::fs::canonicalize(s).unwrap_or_else(|_| s.to_path_buf()));
        let real = resolve_checked(parent, owner, stop.as_deref())?;
        for dir in real.ancestors() {
            check_one_dir(dir, owner, stop.as_deref())?;
            if stop.as_deref() == Some(dir) {
                break;
            }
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

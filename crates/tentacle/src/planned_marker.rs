//! Planned work on this device (FT-1367): the file whoever does the work
//! leaves in `/run` ([`DEFAULT_MARKER`]), read by the Tentacle.
//!
//! The text is [`kora_core::planned::Window`]'s: who, what, units, start and
//! an end. Every writer in this repo (`dist/install.sh`, the macOS
//! installer, the NixOS module, the Home Assistant app, the fleet updater's
//! rollback) writes one, with an end at most [`MAX_WINDOW_MS`] after the
//! start.
//!
//! **Who may write it.** Only root: the file must be a plain file owned by
//! root, not writable by group or others, in a folder root owns and nobody
//! else can write. A file that is anything else is no marker, and so is
//! one that does not parse, is too long, has no end, or has an end more
//! than half an hour after its start. A log line cannot make one: the
//! pipeline removes the event field the marker becomes before it reads
//! the marker. The default is to report.
//!
//! Plain reads; nothing here changes the device.
//!
//! [`MAX_WINDOW_MS`]: kora_core::planned::MAX_WINDOW_MS

use std::io::Read;
use std::path::Path;

use kora_core::planned::Window;

/// Where the writers leave the marker (a tmpfs, so a reboot clears it).
pub const DEFAULT_MARKER: &str = "/run/tentacle-planned";

/// The same on a Mac, which has no `/run`.
pub const MACOS_MARKER: &str = "/var/run/tentacle-planned";

/// Who must own the marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    /// Root, the only owner a real device accepts.
    Root,
    /// This user id, for a test that cannot be root.
    Uid(u32),
}

#[cfg(unix)]
fn trusted(path: &Path, owner: Owner) -> bool {
    use std::os::unix::fs::MetadataExt;
    let want = match owner {
        Owner::Root => 0,
        Owner::Uid(u) => u,
    };
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file() || meta.uid() != want || meta.mode() & 0o022 != 0 {
        return false;
    }
    // the folder: the same owner, and nobody else can put a file in it
    let Some(dir) = path.parent() else {
        return false;
    };
    let Ok(d) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    d.file_type().is_dir() && d.uid() == want && d.mode() & 0o022 == 0
}

#[cfg(not(unix))]
fn trusted(_path: &Path, _owner: Owner) -> bool {
    false
}

/// The planned work in the marker, if there is a good one in force at
/// `now_ms`. `None` for no file, a file that is not trusted, one that does
/// not parse, and one whose window is not in force.
pub fn read(path: &Path, owner: Owner, now_ms: i64) -> Option<Window> {
    if !trusted(path, owner) {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(4096)
        .read_to_string(&mut text)
        .ok()?;
    let w = Window::parse(&text).ok()?;
    w.active(now_ms).then_some(w)
}

/// The window if the marker holds a good one, in force or not (the time it
/// ended is wanted to report what is still wrong after it).
pub fn read_any(path: &Path, owner: Owner) -> Option<Window> {
    if !trusted(path, owner) {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(4096)
        .read_to_string(&mut text)
        .ok()?;
    Window::parse(&text).ok()
}

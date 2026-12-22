//! Planned work on this device (FT-1367): the file whoever does the work
//! leaves in `/run` ([`DEFAULT_MARKER`]), read by the Tentacle.
//!
//! The text is [`kora_core::planned::Window`]'s: who, what, units, start and
//! an end. Every writer in this repo (`dist/install.sh`, the macOS
//! installer, the NixOS module, the Home Assistant app, the fleet updater's
//! rollback) writes one, with an end at most [`MAX_WINDOW_MS`] after the
//! start.
//!
//! **Who may write it.** Only root: the file is opened without following a
//! link and the opened file must be a plain file owned by root, not writable by group or others, in a folder root owns and nobody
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

/// Open the marker without following a link and check the thing that was
/// opened (not the name it was found by), so the file cannot be swapped
/// between the check and the read. `None` unless it is a plain file this
/// owner wrote that nobody else can change, in a folder only that owner can
/// write to.
#[cfg(unix)]
fn open_trusted(path: &Path, owner: Owner) -> Option<std::fs::File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let want = match owner {
        Owner::Root => 0,
        Owner::Uid(u) => u,
    };
    // the folder: the same owner, and nobody else can put a file in it. A
    // link in its place is not a folder.
    let d = std::fs::symlink_metadata(path.parent()?).ok()?;
    if !(d.file_type().is_dir() && d.uid() == want && d.mode() & 0o022 == 0) {
        return None;
    }
    // O_NOFOLLOW: a link fails to open (ELOOP). O_NONBLOCK: a fifo put
    // there cannot hold the Tentacle.
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let m = f.metadata().ok()?;
    (m.file_type().is_file() && m.uid() == want && m.mode() & 0o022 == 0).then_some(f)
}

#[cfg(not(unix))]
fn open_trusted(_path: &Path, _owner: Owner) -> Option<std::fs::File> {
    None
}

fn read_text(path: &Path, owner: Owner) -> Option<Window> {
    let mut text = String::new();
    open_trusted(path, owner)?
        .take(4096)
        .read_to_string(&mut text)
        .ok()?;
    Window::parse(&text).ok()
}

/// The planned work in the marker, if there is a good one in force at
/// `now_ms`. `None` for no file, a file that is not trusted, one that does
/// not parse, and one whose window is not in force.
pub fn read(path: &Path, owner: Owner, now_ms: i64) -> Option<Window> {
    read_text(path, owner).filter(|w| w.active(now_ms))
}

/// The window if the marker holds a good one, in force or not (the time it
/// ended is wanted to report what is still wrong after it).
pub fn read_any(path: &Path, owner: Owner) -> Option<Window> {
    read_text(path, owner)
}

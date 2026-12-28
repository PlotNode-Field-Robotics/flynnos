//! Planned work registered on ARCADE (FT-1367): the fleet updater (and the
//! FlynnOS device tool, for a reboot) leave one small file per piece of
//! work in `<kora data>/planned/`. Kora reads them to know that a device is
//! being worked on, on purpose, for a while.
//!
//! **Who may write one.** The same user that runs Kora and nobody else, in
//! her own folder or in the fleet updater's ([`FLEET_DIR`], which its service
//! can write because it is its own state folder): the
//! folder must belong to the owner of Kora's own data folder and not be
//! writable by group or others, and a file must belong to that owner too,
//! be a plain file (no link), not be writable by group or others, be short
//! and parse as a [`Window`] that names its device, ends, and is no longer
//! than half an hour. A program running as another user cannot write one,
//! and a log line is never read from here. Anything else is no window.
//!
//! What a window quiets is [`kora_core::planned`]'s decision: only what the
//! work explains, and Kora uses it for one thing: the silence of the device
//! it names (its Tentacle is being replaced): its incident and phone alert
//! wait for the work to end, at most [`kora_core::planned::MAX_WINDOW_MS`]
//! after its last heartbeat. Events are quieted on the device by its own
//! root-owned marker.

use std::io::Read;
use std::path::{Path, PathBuf};

use kora_core::planned::Window;

/// The folder under Kora's data folder.
pub const DIR_NAME: &str = "planned";

/// Most files read in one pass.
const MAX_FILES: usize = 64;

/// Longest file read.
const MAX_BYTES: u64 = 2048;

/// How long a window that ended is kept in the folder before Kora deletes
/// the file (a day).
const KEEP_AFTER_END_MS: i64 = 24 * 3600 * 1000;

/// Where the fleet updater (a service of its own, with its own state
/// folder and no way to write anywhere else) leaves its windows. Kora reads
/// it the same way, with the same checks.
pub const FLEET_DIR: &str = "/var/lib/tentacle-fleet/planned";

/// The planned-work folder for a Kora data folder.
pub fn dir_of(kora_dir: &Path) -> PathBuf {
    kora_dir.join(DIR_NAME)
}

/// Make the folder (owner only). Fine if it is there.
pub fn ensure(kora_dir: &Path) -> std::io::Result<()> {
    crate::files::ensure_dir(&dir_of(kora_dir))
}

#[cfg(unix)]
pub(crate) fn owner_of(p: &Path) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(p).ok().map(|m| m.uid())
}

#[cfg(unix)]
pub(crate) fn plain_and_private(p: &Path, owner: u32, want_dir: bool) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(m) = std::fs::symlink_metadata(p) else {
        return false;
    };
    let kind = if want_dir {
        m.file_type().is_dir()
    } else {
        m.file_type().is_file()
    };
    kind && m.uid() == owner && m.mode() & 0o022 == 0
}

/// Every good window in Kora's folder and in the fleet updater's, in no
/// order. Files that are not good are skipped; files long past their end
/// are removed.
#[cfg(unix)]
pub fn read_all(kora_dir: &Path, now_ms: i64) -> Vec<Window> {
    read_from(kora_dir, &[PathBuf::from(FLEET_DIR)], now_ms)
}

/// [`read_all`] with the other folders named (tests give their own).
#[cfg(unix)]
pub fn read_from(kora_dir: &Path, others: &[PathBuf], now_ms: i64) -> Vec<Window> {
    let Some(owner) = owner_of(kora_dir) else {
        return Vec::new();
    };
    let mut out = read_dir_of(&dir_of(kora_dir), owner, now_ms);
    for d in others {
        out.extend(read_dir_of(d, owner, now_ms));
    }
    out
}

#[cfg(unix)]
fn read_dir_of(dir: &Path, owner: u32, now_ms: i64) -> Vec<Window> {
    if !plain_and_private(dir, owner, true) {
        return Vec::new();
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten().take(MAX_FILES) {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("window")
            || !plain_and_private(&path, owner, false)
        {
            continue;
        }
        let mut text = String::new();
        let Ok(f) = std::fs::File::open(&path) else {
            continue;
        };
        if f.take(MAX_BYTES).read_to_string(&mut text).is_err() {
            continue;
        }
        let Ok(w) = Window::parse(&text) else {
            continue;
        };
        if w.device.is_empty() {
            continue;
        }
        if now_ms.saturating_sub(w.end_ms) > KEEP_AFTER_END_MS {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        out.push(w);
    }
    out
}

/// No windows where there are no owners to check.
#[cfg(not(unix))]
pub fn read_all(_kora_dir: &Path, _now_ms: i64) -> Vec<Window> {
    Vec::new()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn window() -> Window {
        Window {
            who: "fleet-updater".into(),
            what: "update".into(),
            device: "DV-13".into(),
            units: vec![],
            start_ms: 1_800_000_000_000,
            end_ms: 1_800_000_000_000 + 600_000,
        }
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kora-win-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_fleet_updaters_folder_is_read_with_the_same_checks() {
        let kora = tmp("kora");
        ensure(&kora).unwrap();
        let fleet = tmp("fleet");
        std::fs::set_permissions(&fleet, std::fs::Permissions::from_mode(0o700)).unwrap();
        let f = fleet.join("DV-13-update.window");
        std::fs::write(&f, window().to_text()).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        let now = 1_800_000_000_000 + 60_000;
        assert_eq!(
            read_from(&kora, std::slice::from_ref(&fleet), now),
            vec![window()]
        );
        // not Kora's own folder: nothing without it named
        assert!(read_from(&kora, &[], now).is_empty());
        // a file others can write is not believed
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(read_from(&kora, std::slice::from_ref(&fleet), now).is_empty());
        // nor is a folder others can write
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::set_permissions(&fleet, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(read_from(&kora, std::slice::from_ref(&fleet), now).is_empty());
        let _ = std::fs::remove_dir_all(&kora);
        let _ = std::fs::remove_dir_all(&fleet);
    }
}

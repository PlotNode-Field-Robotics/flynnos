//! The few small files the updater keeps in its state folder. A device's
//! version is never stored: each run asks the device.

use super::release::Version;
use super::script;
use std::io::Write;
use std::path::{Path, PathBuf};

/// An install that was started on a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    pub target: Version,
    pub prev: Version,
    pub pikvm: bool,
    /// A Mac (launchd, not systemd): settled and put back with the Mac scripts.
    pub mac: bool,
    /// NixOS: the system generation that was current before the switch, the
    /// only one a settle may go back to.
    pub generation: Option<u64>,
    /// NixOS: the generation the switch made, once that is known. Going back
    /// is allowed from this one; any other was made by someone else.
    pub made: Option<u64>,
}

const MAC_HOLD: &str = "hold-mac";
const MAC_HOLD_MIGRATED: &str = "hold-mac-migrated";
/// How the FT-1380 hold text begins (the only text the migration accepts).
const FT1380_HOLD_PREFIX: &str = "HOLD (FT-1380";

/// The first paragraph of a hold file, on one line.
fn hold_reason(t: &str) -> String {
    t.trim()
        .split("\n\n")
        .next()
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub struct State {
    dir: PathBuf,
}

/// Replace a state file in one step: a temporary file beside it, synced,
/// renamed over it, and the folder synced. A crash leaves the old text or the
/// new, never part of one. The temporary name starts with a dot, so no list
/// of records by prefix takes it for one.
fn put(file: &Path, text: impl AsRef<[u8]>) -> std::io::Result<()> {
    let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
        return Err(std::io::ErrorKind::InvalidInput.into());
    };
    let tmp = dir.join(format!(
        ".tmp-{}-{}",
        std::process::id(),
        name.to_string_lossy()
    ));
    let done = std::fs::File::create(&tmp)
        .and_then(|mut f| {
            f.write_all(text.as_ref())?;
            f.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, file))
        .and_then(|()| std::fs::File::open(dir)?.sync_all());
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Whether anything at all is at this path (also when that cannot be told).
fn there(file: &Path) -> bool {
    !std::fs::symlink_metadata(file).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// The text of a halt file. One that is there and cannot be read halts too.
fn halt_text(file: &Path) -> Option<String> {
    there(file).then(|| {
        std::fs::read_to_string(file).unwrap_or_else(|_| "the halt file cannot be read".into())
    })
}

/// The reason a hold file gives. Only a plain file is read: a FIFO or a
/// device there would hang the run. Anything else gives no text (the caller
/// still holds).
fn file_reason(file: &std::path::Path) -> String {
    std::fs::metadata(file)
        .is_ok_and(|m| m.is_file())
        .then(|| std::fs::read(file).ok())
        .flatten()
        .map(|b| hold_reason(&String::from_utf8_lossy(&b)))
        .unwrap_or_default()
}

impl State {
    pub fn open(dir: &Path) -> Result<State, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("state dir {}: {e}", dir.display()))?;
        Ok(State {
            dir: dir.to_owned(),
        })
    }

    fn file(&self, kind: &str, v: Version) -> PathBuf {
        self.dir.join(format!("{kind}-{v}"))
    }

    /// A halted version is never tried again by itself (the next release is).
    /// Delete the file `halted-<version>` to try it again.
    pub fn halted(&self, v: Version) -> Option<String> {
        halt_text(&self.file("halted", v))
    }

    pub fn halt(&self, v: Version, why: &str) -> Result<(), String> {
        put(&self.file("halted", v), why).map_err(|e| format!("halt file: {e}"))
    }

    /// The Macs only are halted on this version (a Mac failed it). The Linux
    /// devices are not: only `halted-<version>` stops everyone.
    pub fn halted_mac(&self, v: Version) -> Option<String> {
        halt_text(&self.file("halted-mac", v))
    }

    pub fn halt_mac(&self, v: Version, why: &str) -> Result<(), String> {
        put(&self.file("halted-mac", v), why).map_err(|e| format!("halt file: {e}"))
    }

    /// The standing Mac hold (FT-1446): while the file `hold-mac` exists, no
    /// Mac is updated to any version. Its text is the reason. It is removed
    /// only by hand. Before the first run that migrated, the hold an older
    /// per-version file carried counts too (so a dry run says the same).
    pub fn mac_hold(&self) -> Option<String> {
        let generic = "standing hold (hold-mac)";
        // The file exists in any form (unreadable, not text, a folder), or
        // whether it exists cannot be told: hold. Only "not found" is no.
        let file = self.dir.join(MAC_HOLD);
        let missing = std::fs::symlink_metadata(&file)
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if !missing {
            let why = file_reason(&file);
            return Some(if why.is_empty() { generic.into() } else { why });
        }
        // The old hold counts only before the migration has ever run; once
        // the marker is there a removed hold-mac stays removed.
        if self.dir.join(MAC_HOLD_MIGRATED).exists() {
            return None;
        }
        self.migration_candidate().map(|t| hold_reason(&t))
    }

    /// A standing hold on one Mac (FT-1380): while `hold-mac-<device id>`
    /// exists, in any form, that Mac is updated to no version. Its text is the
    /// reason. It is removed only by hand. `hold-mac` (all Macs) is separate.
    pub fn mac_device_hold(&self, dev: &str) -> Option<String> {
        // only `DV-<n>` names a hold file, so it can never be `hold-mac-migrated`
        let file = kora_core::batch::valid_device(dev)
            .then(|| self.dev_file(MAC_HOLD, dev).ok())
            .flatten();
        let Some(file) = file else {
            return Some("its device id cannot name a hold file".into());
        };
        match std::fs::symlink_metadata(&file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            _ => {}
        }
        // only a plain file is read: a pipe there must not stop the run
        let why = file_reason(&file);
        Some(if why.is_empty() {
            "standing hold".into()
        } else {
            why
        })
    }

    /// The text of the newest `halted-mac-*` file when it is the FT-1380 hold
    /// (and not a failure's text). Only the newest file is looked at.
    fn migration_candidate(&self) -> Option<String> {
        let mut newest: Option<(Version, PathBuf)> = None;
        for e in std::fs::read_dir(&self.dir).ok()?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(v) = name.strip_prefix("halted-mac-").and_then(Version::parse) else {
                continue;
            };
            if newest.as_ref().is_none_or(|(n, _)| v > *n) {
                newest = Some((v, e.path()));
            }
        }
        let text = std::fs::read_to_string(newest?.1).ok()?;
        text.trim_start()
            .starts_with(FT1380_HOLD_PREFIX)
            .then_some(text)
    }

    /// Once, on the first run after FT-1446: if the newest `halted-mac-*`
    /// file is the FT-1380 hold, `hold-mac` is created from it, so the hold
    /// stays in force without a hand step. The hold is written first, then
    /// the marker `hold-mac-migrated`; a run that finds `hold-mac` and no
    /// marker (a cut-off run) writes the marker. With the marker there, a
    /// `hold-mac` that was removed by hand is never made again.
    pub fn migrate_mac_hold(&self) {
        let marker = self.dir.join(MAC_HOLD_MIGRATED);
        if marker.exists() {
            return;
        }
        let hold = self.dir.join(MAC_HOLD);
        if std::fs::symlink_metadata(&hold).is_err()
            && let Some(t) = self.migration_candidate()
            && put(&hold, t).is_err()
        {
            return; // try again next run: never lose the hold
        }
        let _ = put(&marker, "done");
    }

    /// Count one more time that a failure that may never fix itself happened
    /// on a device for a version (`code` is the exit code). Returns the count.
    pub fn repeat_bump(&self, dev: &str, v: Version, code: i32) -> u32 {
        let Ok(f) = self.dev_file("repeat", &format!("{dev}-{v}-{code}")) else {
            return 0;
        };
        let n = std::fs::read_to_string(&f)
            .ok()
            .and_then(|t| t.trim().parse::<u32>().ok())
            .unwrap_or(0)
            + 1;
        let _ = put(&f, n.to_string());
        n
    }

    /// Forget every repeat counter of a device (after a good install).
    pub fn repeat_reset(&self, dev: &str) {
        let prefixes = [format!("repeat-{dev}-"), format!("told-mac-{dev}-")];
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let name = e.file_name();
                if prefixes
                    .iter()
                    .any(|p| name.to_string_lossy().starts_with(p))
                {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }

    /// A failure that must halt the release as soon as the release is known
    /// (it was settled while GitHub could not be asked). Applied and cleared
    /// by the next run that knows the version.
    pub fn halt_pending(&self) -> Option<String> {
        halt_text(&self.dir.join("halt-pending"))
    }

    pub fn set_halt_pending(&self, why: &str) -> Result<(), String> {
        put(&self.dir.join("halt-pending"), why).map_err(|e| format!("halt-pending file: {e}"))
    }

    pub fn clear_halt_pending(&self) {
        let _ = std::fs::remove_file(self.dir.join("halt-pending"));
    }

    /// The key of the last status line written for this version.
    pub fn recorded(&self, v: Version) -> Option<String> {
        std::fs::read_to_string(self.file("recorded", v)).ok()
    }

    pub fn set_recorded(&self, v: Version, key: &str) -> Result<(), String> {
        put(&self.file("recorded", v), key).map_err(|e| format!("record file: {e}"))
    }

    /// Have the tickets of the PRs this release carries been told?
    pub fn commented(&self, v: Version) -> bool {
        self.file("commented", v).exists()
    }

    pub fn set_commented(&self, v: Version) -> Result<(), String> {
        put(&self.file("commented", v), "").map_err(|e| format!("comment file: {e}"))
    }

    /// A device is "install started": the install may have replaced the
    /// binary, and the run that started it may not have seen the end (the
    /// device went off). The next contact checks it and puts `prev` back if
    /// it is not healthy. File `installing-<device>`: `target prev kind`.
    pub fn set_pending(&self, dev: &str, p: &Pending) -> Result<(), String> {
        let f = self.dev_file("installing", dev)?;
        let kind = match p.generation {
            Some(n) => match p.made {
                Some(m) => format!("nixos {n} {m}"),
                None => format!("nixos {n}"),
            },
            None if p.mac => "mac".into(),
            None if p.pikvm => "pikvm".into(),
            None => "linux".into(),
        };
        put(&f, format!("{} {} {kind}", p.target, p.prev)).map_err(|e| format!("pending file: {e}"))
    }

    pub fn pending(&self, dev: &str) -> Option<Pending> {
        let f = self.dev_file("installing", dev).ok()?;
        let text = std::fs::read_to_string(f).ok()?;
        let mut it = text.split_whitespace();
        let target = Version::parse(it.next()?)?;
        let prev = Version::parse(it.next()?)?;
        let kind = it.next()?;
        // a NixOS record without its generation is not one to act on
        let generation = match kind {
            "nixos" => Some(it.next()?.parse().ok()?),
            _ => None,
        };
        let made = match generation {
            Some(_) => it.next().and_then(|m| m.parse().ok()),
            None => None,
        };
        Some(Pending {
            made,
            target,
            prev,
            pikvm: kind == "pikvm",
            mac: kind == "mac",
            generation,
        })
    }

    /// Is an install recorded as started on this device? Also true for a
    /// record that cannot be read: that is not "none".
    pub fn has_pending(&self, dev: &str) -> bool {
        self.dev_file("installing", dev).is_ok_and(|f| there(&f))
    }

    pub fn clear_pending(&self, dev: &str) {
        if let Ok(f) = self.dev_file("installing", dev) {
            let _ = std::fs::remove_file(f);
        }
    }

    /// Did the Mac's log job work just before the last update started
    /// (FT-1863)? `None`: that could not be asked, or nothing is recorded
    /// (FT-1880). Only one known to have worked makes one that does not work
    /// afterwards the update's fault.
    pub fn set_log_worked(&self, dev: &str, worked: Option<bool>) -> Result<(), String> {
        let f = self.dev_file("logworked", dev)?;
        match worked {
            Some(w) => {
                put(&f, if w { "1" } else { "0" }).map_err(|e| format!("log job record: {e}"))
            }
            None => match std::fs::remove_file(&f) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    Err(format!("log job record: {e}"))
                }
                _ => Ok(()),
            },
        }
    }

    pub fn log_worked(&self, dev: &str) -> Option<bool> {
        let f = self.dev_file("logworked", dev).ok()?;
        match std::fs::read_to_string(f).ok()?.trim() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        }
    }

    /// Device ids that have an install started and not finished.
    pub fn pending_devices(&self) -> Vec<String> {
        self.ids("installing-")
    }

    /// Device ids whose half-done install is set aside.
    pub fn parked_devices(&self) -> Vec<String> {
        self.ids("parked-")
    }

    fn ids(&self, prefix: &str) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                e.file_name()
                    .to_str()
                    .and_then(|n| n.strip_prefix(prefix))
                    .map(str::to_owned)
            })
            .collect();
        v.sort();
        v
    }

    /// A device that left the list in the middle of an install: its record is
    /// set aside (`parked-<device>`) so that it blocks nobody, and comes back
    /// if the device is listed again.
    pub fn park_pending(&self, dev: &str) {
        if let (Ok(a), Ok(b)) = (
            self.dev_file("installing", dev),
            self.dev_file("parked", dev),
        ) {
            let _ = std::fs::rename(a, b);
        }
    }

    pub fn unpark_pending(&self, dev: &str) {
        if let (Ok(a), Ok(b)) = (
            self.dev_file("parked", dev),
            self.dev_file("installing", dev),
        ) {
            let _ = std::fs::rename(a, b);
        }
    }

    /// One more run in a row in which a download for this version did not go
    /// through on this device. Returns the count.
    pub fn note_net_fail(&self, dev: &str, v: Version) -> u32 {
        let Ok(f) = self.dev_file("netfail", dev) else {
            return 0;
        };
        let n = std::fs::read_to_string(&f)
            .ok()
            .and_then(|t| {
                let (ver, n) = t.trim().split_once(' ')?;
                (ver == v.to_string()).then(|| n.parse::<u32>().ok())?
            })
            .unwrap_or(0)
            + 1;
        let _ = put(&f, format!("{v} {n}"));
        n
    }

    pub fn clear_net_fail(&self, dev: &str) {
        if let Ok(f) = self.dev_file("netfail", dev) {
            let _ = std::fs::remove_file(f);
        }
    }

    /// The last Tentacle version a device was seen with.
    pub fn had(&self, dev: &str) -> Option<Version> {
        let f = self.dev_file("had", dev).ok()?;
        Version::parse(std::fs::read_to_string(f).ok()?.trim())
    }

    pub fn note_had(&self, dev: &str, v: Version) {
        if self.had(dev) != Some(v)
            && let Ok(f) = self.dev_file("had", dev)
        {
            let _ = put(&f, v.to_string());
        }
    }

    /// Since when a device has been behind the newest release: the time of
    /// the first run that saw it, kept until it is seen current.
    pub fn behind_since(&self, dev: &str, now_ms: i64) -> i64 {
        let Ok(f) = self.dev_file("behind", dev) else {
            return now_ms;
        };
        if let Some(t) = std::fs::read_to_string(&f)
            .ok()
            .and_then(|t| t.trim().parse().ok())
        {
            return t;
        }
        let _ = put(&f, now_ms.to_string());
        now_ms
    }

    pub fn clear_behind(&self, dev: &str) {
        if let Ok(f) = self.dev_file("behind", dev) {
            let _ = std::fs::remove_file(f);
        }
    }

    /// Count one more run in a row in which something was seen (`count-<key>`).
    pub fn bump(&self, key: &str) -> u32 {
        let Ok(f) = self.dev_file("count", key) else {
            return 0;
        };
        let n = std::fs::read_to_string(&f)
            .ok()
            .and_then(|t| t.trim().parse::<u32>().ok())
            .unwrap_or(0)
            + 1;
        let _ = put(&f, n.to_string());
        n
    }

    pub fn unbump(&self, key: &str) {
        if let Ok(f) = self.dev_file("count", key) {
            let _ = std::fs::remove_file(f);
        }
    }

    pub fn forget_told(&self, key: &str) {
        if let Ok(f) = self.dev_file("told", key) {
            let _ = std::fs::remove_file(f);
        }
    }

    /// Was something already said once (a ticket filed)? Kept as
    /// `told-<key>`.
    pub fn told(&self, key: &str) -> bool {
        self.dev_file("told", key).is_ok_and(|f| f.exists())
    }

    pub fn set_told(&self, key: &str) {
        if let Ok(f) = self.dev_file("told", key) {
            let _ = put(&f, "");
        }
    }

    /// Forget that a record could not be read, once it reads again or is
    /// gone, so that the next time is ticketed too.
    pub fn forget_readable_records(&self) {
        for key in self.ids("told-unreadable-") {
            let over = if let Some(id) = key.strip_prefix("installing-") {
                !self.has_pending(id) || self.pending(id).is_some()
            } else if let Some(id) = key.strip_prefix("ha-pending-") {
                !self.has_ha_pending(id) || self.ha_pending(id).is_some()
            } else {
                false
            };
            if over && let Ok(f) = self.dev_file("told", &format!("unreadable-{key}")) {
                let _ = std::fs::remove_file(f);
            }
        }
    }

    /// Was the ticket about this device being behind already filed, for this
    /// kind (`off`, `broken`, `behind`) and release line (`0.3`)?
    pub fn behind_told(&self, dev: &str, kind: &str, line: &str) -> bool {
        self.dev_file("behind-told", &format!("{dev}-{kind}-{line}"))
            .is_ok_and(|f| f.exists())
    }

    pub fn set_behind_told(&self, dev: &str, kind: &str, line: &str) {
        if let Ok(f) = self.dev_file("behind-told", &format!("{dev}-{kind}-{line}")) {
            let _ = put(&f, "");
        }
    }

    /// The device is current again: a later problem is a new one. A device
    /// that was only off keeps its mark, so that one that is often off is not
    /// ticketed again and again.
    pub fn clear_behind_told(&self, dev: &str) {
        for kind in ["broken", "behind"] {
            for line in self.ids(&format!("behind-told-{dev}-{kind}-")) {
                if let Ok(f) = self.dev_file("behind-told", &format!("{dev}-{kind}-{line}")) {
                    let _ = std::fs::remove_file(f);
                }
            }
        }
    }

    /// What the last real look at a device found: `plain`, `mac`, or
    /// `ha <app version> <ms>` for the Home Assistant app.
    pub fn kind(&self, dev: &str) -> Option<String> {
        let f = self.dev_file("kind", dev).ok()?;
        std::fs::read_to_string(f).ok().map(|t| t.trim().to_owned())
    }

    pub fn note_kind(&self, dev: &str, kind: &str) {
        if self.kind(dev).as_deref() != Some(kind)
            && let Ok(f) = self.dev_file("kind", dev)
        {
            let _ = put(&f, kind);
        }
    }

    /// Is there a hold file for this one device (FT-1380)?
    pub fn has_device_hold(&self, dev: &str) -> bool {
        self.dev_file(MAC_HOLD, dev).is_ok_and(|f| {
            !std::fs::symlink_metadata(f).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        })
    }

    /// The question an earlier updater asked Flynn about a device and a
    /// version of the Home Assistant app (its item id). The updater no longer
    /// asks; the id is kept only so that such a question can be retired.
    pub fn ha_ask(&self, dev: &str, latest: &str) -> Option<String> {
        let f = self.dev_file("ha-ask", &format!("{dev}-{latest}")).ok()?;
        std::fs::read_to_string(f)
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }

    pub fn set_ha_ask(&self, dev: &str, latest: &str, id: &str) -> Result<(), String> {
        let f = self.dev_file("ha-ask", &format!("{dev}-{latest}"))?;
        put(&f, id).map_err(|e| format!("ask file: {e}"))
    }

    /// Every kept question id of a device: (app version, item id).
    pub fn ha_asks(&self, dev: &str) -> Vec<(String, String)> {
        let prefix = format!("ha-ask-{dev}-");
        let mut v: Vec<(String, String)> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_str()?.to_owned();
                let latest = n.strip_prefix(&prefix)?.to_owned();
                let id = self.ha_ask(dev, &latest)?;
                Some((latest, id))
            })
            .collect();
        v.sort();
        v
    }

    pub fn clear_ha_ask(&self, dev: &str, latest: &str) {
        if let Ok(f) = self.dev_file("ha-ask", &format!("{dev}-{latest}")) {
            let _ = std::fs::remove_file(f);
        }
    }

    /// An app version that failed after its backup was made: never tried
    /// again (a newer one is). Delete the file `ha-bad-<device>-<version>` to
    /// try it again. The text is the reason.
    pub fn ha_bad(&self, dev: &str, version: &str) -> Option<String> {
        let f = self.dev_file("ha-bad", &format!("{dev}-{version}")).ok()?;
        std::fs::read_to_string(f).ok()
    }

    pub fn set_ha_bad(&self, dev: &str, version: &str, why: &str) -> Result<(), String> {
        let f = self.dev_file("ha-bad", &format!("{dev}-{version}"))?;
        put(&f, why).map_err(|e| format!("bad-version file: {e}"))
    }

    /// The backups this updater made on a device, newest first. A line that
    /// is not exactly `slug <TAB> time <TAB> name` with a real slug and the
    /// updater's own name pattern is ignored.
    pub fn ha_backups(&self, dev: &str) -> Vec<HaBackup> {
        let Ok(f) = self.dev_file("ha-backups", dev) else {
            return vec![];
        };
        let mut v: Vec<HaBackup> = std::fs::read_to_string(f)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let mut p = l.splitn(3, '\t');
                let slug = p.next()?.to_owned();
                let at_ms = p.next()?.parse().ok()?;
                let name = p.next()?.to_owned();
                (script::valid_backup_slug(&slug) && script::is_fleet_backup_name(&name))
                    .then_some(HaBackup { slug, at_ms, name })
            })
            .collect();
        v.sort_by(|a, b| b.at_ms.cmp(&a.at_ms).then_with(|| a.slug.cmp(&b.slug)));
        v.dedup_by(|a, b| a.slug == b.slug);
        v
    }

    fn write_ha_backups(&self, dev: &str, list: &[HaBackup]) -> Result<(), String> {
        let f = self.dev_file("ha-backups", dev)?;
        let text: String = list
            .iter()
            .map(|b| format!("{}\t{}\t{}\n", b.slug, b.at_ms, b.name))
            .collect();
        put(&f, text).map_err(|e| format!("backup record: {e}"))
    }

    /// Remember a backup this updater made.
    pub fn add_ha_backup(&self, dev: &str, b: HaBackup) -> Result<(), String> {
        if !script::valid_backup_slug(&b.slug) || !script::is_fleet_backup_name(&b.name) {
            return Err("not a backup this updater makes".into());
        }
        let mut all = self.ha_backups(dev);
        all.retain(|x| x.slug != b.slug);
        all.push(b);
        self.write_ha_backups(dev, &all)
    }

    pub fn drop_ha_backup(&self, dev: &str, slug: &str) {
        let mut all = self.ha_backups(dev);
        all.retain(|x| x.slug != slug);
        let _ = self.write_ha_backups(dev, &all);
    }

    /// The backup attempt for a device and app version: the random part of the
    /// backup's name (kept so a backup that was made but not confirmed is found
    /// again by name instead of made twice), how many tries were made and when
    /// the last one began.
    pub fn ha_attempt(&self, dev: &str, latest: &str) -> Option<HaAttempt> {
        let f = self
            .dev_file("ha-attempt", &format!("{dev}-{latest}"))
            .ok()?;
        let t = std::fs::read_to_string(f).ok()?;
        let mut l = t.lines();
        let nonce = l.next()?.trim().to_owned();
        let attempts = l.next()?.trim().parse().ok()?;
        let last_ms = l.next()?.trim().parse().ok()?;
        // older files have no start count
        let starts = l.next().and_then(|x| x.trim().parse().ok()).unwrap_or(0);
        let start_ms = l.next().and_then(|x| x.trim().parse().ok()).unwrap_or(0);
        Some(HaAttempt {
            nonce,
            attempts,
            last_ms,
            starts,
            start_ms,
        })
    }

    pub fn set_ha_attempt(&self, dev: &str, latest: &str, a: &HaAttempt) -> Result<(), String> {
        let f = self.dev_file("ha-attempt", &format!("{dev}-{latest}"))?;
        put(
            &f,
            format!(
                "{}\n{}\n{}\n{}\n{}\n",
                a.nonce, a.attempts, a.last_ms, a.starts, a.start_ms
            ),
        )
        .map_err(|e| format!("attempt file: {e}"))
    }

    /// A wait that keeps repeating (FT-1419): the same cause for this device,
    /// when it was first seen, and in how many runs. A different cause starts
    /// over. Returns (first_seen_ms, runs including this one).
    pub fn note_ha_wait(&self, dev: &str, cause: &str, now_ms: i64) -> Result<(i64, u32), String> {
        let f = self.dev_file("ha-wait", dev)?;
        let (first, runs) = std::fs::read_to_string(&f)
            .ok()
            .and_then(|t| {
                let mut l = t.lines();
                (l.next()? == cause).then_some(())?;
                Some((
                    l.next()?.trim().parse().ok()?,
                    l.next()?.trim().parse().ok()?,
                ))
            })
            .unwrap_or((now_ms, 0u32));
        let runs = runs + 1;
        put(&f, format!("{cause}\n{first}\n{runs}\n")).map_err(|e| format!("wait file: {e}"))?;
        Ok((first, runs))
    }

    /// The device is no longer waiting on anything of that kind.
    pub fn clear_ha_wait(&self, dev: &str) {
        if let Ok(f) = self.dev_file("ha-wait", dev) {
            let _ = std::fs::remove_file(f);
        }
    }

    pub fn clear_ha_attempt(&self, dev: &str, latest: &str) {
        if let Ok(f) = self.dev_file("ha-attempt", &format!("{dev}-{latest}")) {
            let _ = std::fs::remove_file(f);
        }
    }

    /// An app update that was started on a device and not yet settled. Written
    /// before the update command, so a run that was cut off is picked up by the
    /// next one. A file that is not exactly well formed is ignored.
    pub fn ha_pending(&self, dev: &str) -> Option<HaPending> {
        let f = self.dev_file("ha-pending", dev).ok()?;
        let t = std::fs::read_to_string(f).ok()?;
        let p: Vec<&str> = t.trim_end_matches('\n').splitn(9, '\t').collect();
        if p.len() != 9 {
            return None;
        }
        let stage = match p[4] {
            "updating" => HaStage::Updating,
            "restoring" => HaStage::Restoring,
            _ => return None,
        };
        let hb_before = (p[8] != "-").then(|| p[8].to_owned());
        let ok = script::valid_slug(p[0])
            && script::valid_version(p[1])
            && script::valid_version(p[2])
            && script::valid_backup_slug(p[3])
            && hb_before.as_deref().is_none_or(script::valid_version);
        ok.then(|| HaPending {
            app: p[0].to_owned(),
            from: p[1].to_owned(),
            to: p[2].to_owned(),
            backup: p[3].to_owned(),
            stage,
            started_ms: p[5].parse().unwrap_or(0),
            checks: p[6].parse().unwrap_or(0),
            why: p[7].to_owned(),
            hb_before,
        })
    }

    /// Device ids that have an app update begun and not settled.
    pub fn ha_pending_devices(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                e.file_name()
                    .to_str()
                    .and_then(|n| n.strip_prefix("ha-pending-"))
                    .map(str::to_owned)
            })
            .filter(|id| self.ha_pending(id).is_some())
            .collect();
        v.sort();
        v
    }

    pub fn set_ha_pending(&self, dev: &str, p: &HaPending) -> Result<(), String> {
        let f = self.dev_file("ha-pending", dev)?;
        let why: String = p
            .why
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        let text = format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            p.app,
            p.from,
            p.to,
            p.backup,
            match p.stage {
                HaStage::Updating => "updating",
                HaStage::Restoring => "restoring",
            },
            p.started_ms,
            p.checks,
            why,
            p.hb_before.as_deref().unwrap_or("-"),
        );
        put(&f, text).map_err(|e| format!("pending marker: {e}"))
    }

    /// Like [`State::has_pending`], for the app update.
    pub fn has_ha_pending(&self, dev: &str) -> bool {
        self.dev_file("ha-pending", dev).is_ok_and(|f| there(&f))
    }

    pub fn clear_ha_pending(&self, dev: &str) {
        if let Ok(f) = self.dev_file("ha-pending", dev) {
            let _ = std::fs::remove_file(f);
        }
    }

    fn dev_file(&self, kind: &str, name: &str) -> Result<PathBuf, String> {
        let ok = !name.is_empty()
            && name.len() <= 64
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'));
        if !ok {
            return Err(format!("not a usable state name: {name:?}"));
        }
        Ok(self.dir.join(format!("{kind}-{name}")))
    }

    /// The run's result line, appended.
    pub fn log(&self, line: &str) {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("tentacle-fleet.log"))
        {
            let _ = writeln!(f, "{line}");
        }
    }
}

/// Tries to make the backup for one app version on one device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HaAttempt {
    pub nonce: String,
    pub attempts: u32,
    pub last_ms: i64,
    /// Times the update command was started for this version, and when the
    /// last start was (an update that never takes is not started again at
    /// once, and not for ever).
    pub starts: u32,
    pub start_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HaStage {
    /// The update command is about to run, or ran; the result is not settled.
    Updating,
    /// The app is being put back from the backup.
    Restoring,
}

/// An app update begun and not settled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HaPending {
    pub app: String,
    pub from: String,
    pub to: String,
    pub backup: String,
    pub stage: HaStage,
    pub started_ms: i64,
    /// Runs in a row that could not tell whether the app is healthy.
    pub checks: u32,
    /// Why the update failed (stage `Restoring` only).
    pub why: String,
    /// The Tentacle version Kora's heartbeat showed before the update.
    pub hb_before: Option<String>,
}

/// A backup this updater made of the Home Assistant Tentacle app: the record
/// that, with the exact name pattern, lets it clean up its own backups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HaBackup {
    pub slug: String,
    pub at_ms: i64,
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_that_cannot_be_read_is_not_none_and_a_write_replaces_the_file() {
        use std::os::unix::fs::MetadataExt;
        let d = std::env::temp_dir().join(format!("fleet-state-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let s = State::open(&d).unwrap();
        let v = Version(0, 3, 22);
        // cut off in the middle of the old kind of write: an empty file
        std::fs::write(d.join("installing-DV-9"), "").unwrap();
        std::fs::write(d.join("ha-pending-DV-9"), "").unwrap();
        assert!(s.pending("DV-9").is_none() && s.has_pending("DV-9"));
        assert!(s.has_ha_pending("DV-9"));
        assert!(!s.has_pending("DV-7") && !s.has_ha_pending("DV-7"));
        // a halt file that cannot be read halts
        std::fs::create_dir(d.join("halted-0.3.22")).unwrap();
        std::fs::write(d.join("halted-mac-0.3.22"), [0xff, 0xfe]).unwrap();
        assert!(s.halted(v).is_some() && s.halted_mac(v).is_some());
        assert!(s.halted(Version(0, 3, 23)).is_none());
        // a new file is renamed over the old one, never rewritten in place
        let f = d.join("recorded-0.3.22");
        s.set_recorded(v, "one").unwrap();
        let first = std::fs::File::open(&f).unwrap();
        s.set_recorded(v, "two").unwrap();
        assert_ne!(
            first.metadata().unwrap().ino(),
            std::fs::metadata(&f).unwrap().ino()
        );
        assert_eq!(std::io::read_to_string(first).unwrap(), "one");
        assert_eq!(s.recorded(v).as_deref(), Some("two"));
        let left = std::fs::read_dir(&d)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(".tmp-"));
        assert!(!left);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn files_round_trip() {
        let d = std::env::temp_dir().join(format!("fleet-state-{}", std::process::id()));
        let s = State::open(&d).unwrap();
        let v = Version(0, 3, 22);
        assert!(s.halted(v).is_none() && !s.commented(v) && s.recorded(v).is_none());
        s.halt(v, "canary rolled back").unwrap();
        s.set_commented(v).unwrap();
        s.set_recorded(v, "k1").unwrap();
        assert_eq!(s.halted(v).as_deref(), Some("canary rolled back"));
        assert!(s.halted(Version(0, 3, 23)).is_none());
        assert!(s.halted_mac(v).is_none());
        assert_eq!(s.repeat_bump("DV-7", v, 22), 1);
        assert_eq!(s.repeat_bump("DV-7", v, 22), 2);
        assert_eq!(s.repeat_bump("DV-7", v, 60), 1);
        assert_eq!(s.repeat_bump("DV-70", v, 60), 1);
        s.repeat_reset("DV-7");
        assert_eq!(s.repeat_bump("DV-7", v, 22), 1);
        assert_eq!(s.repeat_bump("DV-70", v, 60), 2, "another device is kept");
        s.halt_mac(v, "a Mac failed").unwrap();
        assert_eq!(s.halted_mac(v).as_deref(), Some("a Mac failed"));
        assert_eq!(s.halted(v).as_deref(), Some("canary rolled back"));
        assert!(s.halted_mac(Version(0, 3, 23)).is_none());
        assert!(s.commented(v));
        assert_eq!(s.recorded(v).as_deref(), Some("k1"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pending_installs_and_asks_round_trip() {
        let d = std::env::temp_dir().join(format!("fleet-state-p-{}", std::process::id()));
        let s = State::open(&d).unwrap();
        let p = Pending {
            target: Version(0, 3, 22),
            prev: Version(0, 3, 21),
            pikvm: true,
            mac: false,
            generation: None,
            made: None,
        };
        assert!(s.pending("DV-5").is_none());
        s.set_pending("DV-5", &p).unwrap();
        assert_eq!(s.pending("DV-5"), Some(p));
        let m = Pending {
            pikvm: false,
            mac: true,
            ..p
        };
        s.set_pending("DV-7", &m).unwrap();
        assert_eq!(s.pending("DV-7"), Some(m));
        s.clear_pending("DV-7");
        assert_eq!(s.pending_devices(), ["DV-5"]);
        s.clear_pending("DV-5");
        assert!(s.pending_devices().is_empty());
        assert!(s.set_pending("../x", &p).is_err());
        s.set_ha_ask("DV-9", "0.1.8", "FT-77").unwrap();
        assert_eq!(s.ha_ask("DV-9", "0.1.8").as_deref(), Some("FT-77"));
        assert!(s.ha_ask("DV-9", "0.1.9").is_none());
        assert_eq!(
            s.ha_asks("DV-9"),
            [("0.1.8".to_owned(), "FT-77".to_owned())]
        );
        assert!(s.ha_asks("DV-1").is_empty());
        s.clear_ha_ask("DV-9", "0.1.8");
        assert!(s.ha_asks("DV-9").is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pending_and_attempt_files_round_trip_and_reject_forgeries() {
        let d = std::env::temp_dir().join(format!("fleet-state-q-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let s = State::open(&d).unwrap();
        let p = HaPending {
            app: "a1b2c3d4_flynnos_tentacle".into(),
            from: "0.1.7".into(),
            to: "0.1.8".into(),
            backup: "b0000001".into(),
            stage: HaStage::Restoring,
            started_ms: 42,
            checks: 2,
            why: "not healthy: stopped".into(),
            hb_before: Some("0.3.21".into()),
        };
        assert!(s.ha_pending("DV-9").is_none());
        s.set_ha_pending("DV-9", &p).unwrap();
        assert_eq!(s.ha_pending("DV-9"), Some(p.clone()));
        let q = HaPending {
            hb_before: None,
            stage: HaStage::Updating,
            why: String::new(),
            ..p.clone()
        };
        s.set_ha_pending("DV-9", &q).unwrap();
        assert_eq!(s.ha_pending("DV-9"), Some(q));
        // a file that is not exactly the format is ignored
        std::fs::write(
            d.join("ha-pending-DV-9"),
            "x; reboot\t0.1.7\t0.1.8\tb0000001\tupdating\t1\t0\t\t-\n",
        )
        .unwrap();
        assert!(s.ha_pending("DV-9").is_none());
        std::fs::write(d.join("ha-pending-DV-9"), "garbage").unwrap();
        assert!(s.ha_pending("DV-9").is_none());
        s.clear_ha_pending("DV-9");
        let a = HaAttempt {
            nonce: "0123456789abcdef0123456789abcdef".into(),
            attempts: 2,
            last_ms: 9,
            starts: 1,
            start_ms: 7,
        };
        assert!(s.ha_attempt("DV-9", "0.1.8").is_none());
        s.set_ha_attempt("DV-9", "0.1.8", &a).unwrap();
        assert_eq!(s.ha_attempt("DV-9", "0.1.8"), Some(a));
        assert!(s.ha_attempt("DV-9", "0.1.9").is_none());
        s.clear_ha_attempt("DV-9", "0.1.8");
        assert!(s.ha_attempt("DV-9", "0.1.8").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn backup_records_keep_only_well_formed_lines() {
        let d = std::env::temp_dir().join(format!("fleet-state-b-{}", std::process::id()));
        let s = State::open(&d).unwrap();
        let n = "0123456789abcdef0123456789abcdef";
        let name = |v: &str| format!("tentacle-fleet app update 0.1.7 to {v} {n}");
        let mk = |slug: &str, at: i64, v: &str| HaBackup {
            slug: slug.into(),
            at_ms: at,
            name: name(v),
        };
        s.add_ha_backup("DV-9", mk("aaaaaaaa", 10, "0.1.8"))
            .unwrap();
        s.add_ha_backup("DV-9", mk("bbbbbbbb", 30, "0.1.9"))
            .unwrap();
        s.add_ha_backup("DV-9", mk("cccccccc", 20, "0.1.10"))
            .unwrap();
        let slugs: Vec<String> = s.ha_backups("DV-9").into_iter().map(|b| b.slug).collect();
        assert_eq!(slugs, ["bbbbbbbb", "cccccccc", "aaaaaaaa"], "newest first");
        // a foreign name or a slug that is not hex cannot be recorded
        let foreign = HaBackup {
            slug: "dddddddd".into(),
            at_ms: 1,
            name: "Full backup 2026-12-14".into(),
        };
        assert!(s.add_ha_backup("DV-9", foreign).is_err());
        assert!(
            s.add_ha_backup("DV-9", mk("x; reboot", 1, "0.1.8"))
                .is_err()
        );
        // a forged line in the file is ignored when read
        let f = d.join("ha-backups-DV-9");
        let mut t = std::fs::read_to_string(&f).unwrap();
        t.push_str("eeeeeeee\t5\tFull backup 2026-12-14\n");
        t.push_str("zzzzzzzz\t5\t");
        t.push_str(&name("0.1.8"));
        t.push('\n');
        std::fs::write(&f, t).unwrap();
        assert_eq!(s.ha_backups("DV-9").len(), 3);
        s.drop_ha_backup("DV-9", "cccccccc");
        assert_eq!(s.ha_backups("DV-9").len(), 2);
        assert!(s.ha_backups("DV-1").is_empty());
        // a bad version is remembered per device and version
        assert!(s.ha_bad("DV-9", "0.1.8").is_none());
        s.set_ha_bad("DV-9", "0.1.8", "health failed").unwrap();
        assert_eq!(s.ha_bad("DV-9", "0.1.8").as_deref(), Some("health failed"));
        assert!(s.ha_bad("DV-9", "0.1.9").is_none() && s.ha_bad("DV-1", "0.1.8").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}

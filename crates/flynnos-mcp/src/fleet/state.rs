//! The few small files the updater keeps in its state folder. A device's
//! version is never stored: each run asks the device.

use super::release::Version;
use super::script;
use std::path::{Path, PathBuf};

/// An install that was started on a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    pub target: Version,
    pub prev: Version,
    pub pikvm: bool,
}

pub struct State {
    dir: PathBuf,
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
        std::fs::read_to_string(self.file("halted", v)).ok()
    }

    pub fn halt(&self, v: Version, why: &str) -> Result<(), String> {
        std::fs::write(self.file("halted", v), why).map_err(|e| format!("halt file: {e}"))
    }

    /// The key of the last status line written for this version.
    pub fn recorded(&self, v: Version) -> Option<String> {
        std::fs::read_to_string(self.file("recorded", v)).ok()
    }

    pub fn set_recorded(&self, v: Version, key: &str) -> Result<(), String> {
        std::fs::write(self.file("recorded", v), key).map_err(|e| format!("record file: {e}"))
    }

    /// Have the tickets of the PRs this release carries been told?
    pub fn commented(&self, v: Version) -> bool {
        self.file("commented", v).exists()
    }

    pub fn set_commented(&self, v: Version) -> Result<(), String> {
        std::fs::write(self.file("commented", v), "").map_err(|e| format!("comment file: {e}"))
    }

    /// A device is "install started": the install may have replaced the
    /// binary, and the run that started it may not have seen the end (the
    /// device went off). The next contact checks it and puts `prev` back if
    /// it is not healthy. File `installing-<device>`: `target prev kind`.
    pub fn set_pending(&self, dev: &str, p: &Pending) -> Result<(), String> {
        let f = self.dev_file("installing", dev)?;
        std::fs::write(
            f,
            format!(
                "{} {} {}",
                p.target,
                p.prev,
                if p.pikvm { "pikvm" } else { "linux" }
            ),
        )
        .map_err(|e| format!("pending file: {e}"))
    }

    pub fn pending(&self, dev: &str) -> Option<Pending> {
        let f = self.dev_file("installing", dev).ok()?;
        let text = std::fs::read_to_string(f).ok()?;
        let mut it = text.split_whitespace();
        let target = Version::parse(it.next()?)?;
        let prev = Version::parse(it.next()?)?;
        let pikvm = it.next()? == "pikvm";
        Some(Pending {
            target,
            prev,
            pikvm,
        })
    }

    pub fn clear_pending(&self, dev: &str) {
        if let Ok(f) = self.dev_file("installing", dev) {
            let _ = std::fs::remove_file(f);
        }
    }

    /// Device ids that have an install started and not finished.
    pub fn pending_devices(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                e.file_name()
                    .to_str()
                    .and_then(|n| n.strip_prefix("installing-"))
                    .map(str::to_owned)
            })
            .collect();
        v.sort();
        v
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
        std::fs::write(f, id).map_err(|e| format!("ask file: {e}"))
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
        std::fs::write(f, why).map_err(|e| format!("bad-version file: {e}"))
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
        let tmp = f.with_extension("tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("backup record: {e}"))?;
        std::fs::rename(&tmp, &f).map_err(|e| format!("backup record: {e}"))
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
        };
        assert!(s.pending("DV-5").is_none());
        s.set_pending("DV-5", &p).unwrap();
        assert_eq!(s.pending("DV-5"), Some(p));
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

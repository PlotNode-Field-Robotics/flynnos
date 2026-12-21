//! The few small files the updater keeps in its state folder. A device's
//! version is never stored: each run asks the device.

use super::release::Version;
use std::path::{Path, PathBuf};

/// An install that was started on a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    pub target: Version,
    pub prev: Version,
    pub pikvm: bool,
    /// A Mac (launchd, not systemd): settled and put back with the Mac scripts.
    pub mac: bool,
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

    /// The Macs only are halted on this version (a Mac failed it). The Linux
    /// devices are not: only `halted-<version>` stops everyone.
    pub fn halted_mac(&self, v: Version) -> Option<String> {
        std::fs::read_to_string(self.file("halted-mac", v)).ok()
    }

    pub fn halt_mac(&self, v: Version, why: &str) -> Result<(), String> {
        std::fs::write(self.file("halted-mac", v), why).map_err(|e| format!("halt file: {e}"))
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
        let _ = std::fs::write(f, n.to_string());
        n
    }

    /// Forget every repeat counter of a device (after a good install).
    pub fn repeat_reset(&self, dev: &str) {
        let prefix = format!("repeat-{dev}-");
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with(&prefix) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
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
                if p.mac {
                    "mac"
                } else if p.pikvm {
                    "pikvm"
                } else {
                    "linux"
                }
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
        let kind = it.next()?;
        Some(Pending {
            target,
            prev,
            pikvm: kind == "pikvm",
            mac: kind == "mac",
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

    /// The question this updater itself asked Flynn about a device and a
    /// version of the Home Assistant app (its item id).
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

    /// A question that was written but not found again: its nonce, key and
    /// the time it was written.
    pub fn ha_unconfirmed(&self, dev: &str, latest: &str) -> Option<Unconfirmed> {
        let f = self
            .dev_file("ha-asked-unconfirmed", &format!("{dev}-{latest}"))
            .ok()?;
        let t = std::fs::read_to_string(f).ok()?;
        let mut l = t.lines();
        let nonce = l.next()?.trim().to_owned();
        let key = l.next()?.trim().to_owned();
        let at_ms = l.next()?.trim().parse().ok()?;
        (!nonce.is_empty()).then_some(Unconfirmed { nonce, key, at_ms })
    }

    pub fn set_ha_unconfirmed(
        &self,
        dev: &str,
        latest: &str,
        nonce: &str,
        key: &str,
        at_ms: i64,
    ) -> Result<(), String> {
        let f = self.dev_file("ha-asked-unconfirmed", &format!("{dev}-{latest}"))?;
        std::fs::write(f, format!("{nonce}\n{key}\n{at_ms}\n")).map_err(|e| format!("marker: {e}"))
    }

    pub fn clear_ha_unconfirmed(&self, dev: &str, latest: &str) {
        if let Ok(f) = self.dev_file("ha-asked-unconfirmed", &format!("{dev}-{latest}")) {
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

/// A question written to FlynnOS that has not been found again yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Unconfirmed {
    pub nonce: String,
    pub key: String,
    pub at_ms: i64,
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
        let _ = std::fs::remove_dir_all(&d);
    }
}

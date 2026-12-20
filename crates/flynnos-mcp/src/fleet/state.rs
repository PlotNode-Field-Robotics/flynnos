//! The few small files the updater keeps in its state folder. A device's
//! version is never stored: each run asks the device.

use super::release::Version;
use std::path::{Path, PathBuf};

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
}

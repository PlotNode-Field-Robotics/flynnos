//! The topics a publisher has announced, kept in a small file, so that what
//! left the list while the service was stopped is still removed from the
//! broker afterwards (FT-1543). One topic per line; topics only, no payloads.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};

pub(crate) struct AnnouncedFile {
    path: PathBuf,
    saved: BTreeSet<String>,
}

/// Where a publisher run by the service keeps its file: the service unit is
/// `Type=notify` (so `NOTIFY_SOCKET` is set) and starts in its data
/// directory. A run by hand or in a test keeps none.
pub(crate) fn service_file(name: &str) -> Option<PathBuf> {
    file_in(
        std::env::var_os("NOTIFY_SOCKET").is_some(),
        std::env::current_dir().ok()?,
        name,
    )
}

fn file_in(service: bool, dir: PathBuf, name: &str) -> Option<PathBuf> {
    (service && dir != Path::new("/")).then(|| dir.join(name))
}

impl AnnouncedFile {
    /// Read the file; a missing or unreadable one holds nothing.
    pub(crate) fn open(path: PathBuf) -> Self {
        let saved = std::fs::read_to_string(&path)
            .map(|t| t.lines().map(str::to_string).collect())
            .unwrap_or_default();
        AnnouncedFile { path, saved }
    }

    pub(crate) fn topics(&self) -> &BTreeSet<String> {
        &self.saved
    }

    /// Write `now` when it differs from what the file holds. A new file is
    /// renamed over the old one, so a cut-off save keeps the old list.
    pub(crate) fn save(&mut self, now: BTreeSet<String>) -> std::io::Result<()> {
        if now == self.saved {
            return Ok(());
        }
        let tmp = self.path.with_extension("tmp");
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut f = o.open(&tmp)?;
        for t in &now {
            writeln!(f, "{t}")?;
        }
        f.sync_all()?;
        std::fs::rename(&tmp, &self.path)?;
        self.saved = now;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_service_keeps_a_file_and_never_in_the_root() {
        let d = PathBuf::from("/var/lib/example");
        assert_eq!(file_in(true, d.clone(), "a.txt"), Some(d.join("a.txt")));
        assert_eq!(file_in(false, d, "a.txt"), None);
        assert_eq!(file_in(true, "/".into(), "a.txt"), None);
    }
}

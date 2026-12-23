//! The session token file. Root-only or service-user-only: mode 0600, and the
//! reader refuses a file other users can read. The token is never printed.

use crate::secret::Secret;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, fchown};
use std::path::{Path, PathBuf};

pub const DEFAULT_PATH: &str = "/etc/flynnos/keys/eero-session";

/// Where the token lives.
pub trait Store {
    fn load(&self) -> Result<Secret, String>;
    fn save(&self, token: &Secret) -> Result<(), String>;
}

#[derive(Debug, Clone)]
pub struct FileStore {
    path: PathBuf,
}

impl FileStore {
    pub fn new(path: impl Into<PathBuf>) -> FileStore {
        FileStore { path: path.into() }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn reason(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "does not exist".into(),
        std::io::ErrorKind::PermissionDenied => "permission denied".into(),
        k => format!("{k:?}"),
    }
}

impl Store for FileStore {
    fn load(&self) -> Result<Secret, String> {
        let shown = self.path.display();
        let meta = fs::metadata(&self.path)
            .map_err(|e| format!("session file {shown}: {}", reason(&e)))?;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(format!(
                "session file {shown} is readable by other users; run `chmod 600` on it"
            ));
        }
        let text = fs::read_to_string(&self.path)
            .map_err(|e| format!("session file {shown}: {}", reason(&e)))?;
        let t = text.trim();
        if t.is_empty() {
            return Err(format!(
                "session file {shown} is empty; run `eero-reader login`"
            ));
        }
        if t.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(format!("session file {shown} does not look like a token"));
        }
        Ok(Secret::new(t))
    }

    /// Written to a new 0600 file that is synced and renamed over the old one,
    /// so a failed or cut-off save keeps the old token. Where the directory
    /// takes no new file (root-owned or read-only for the service on ARCADE)
    /// the file is overwritten in place, without emptying it first.
    fn save(&self, token: &Secret) -> Result<(), String> {
        let shown = self.path.display();
        let fail = |e: std::io::Error| format!("session file {shown}: {}", reason(&e));
        let text = format!("{}\n", token.expose());
        let mut tmp = self.path.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let _ = fs::remove_file(&tmp);
        let new = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp);
        match new {
            Ok(mut f) => {
                // keep the owner, so the service can still read its file
                if let Ok(old) = fs::metadata(&self.path) {
                    let _ = fchown(&f, Some(old.uid()), Some(old.gid()));
                }
                let done = write_synced(&mut f, text.as_bytes())
                    .and_then(|()| fs::rename(&tmp, &self.path));
                if done.is_err() {
                    let _ = fs::remove_file(&tmp);
                }
                done.map_err(fail)?;
                if let Some(dir) = self.path.parent().and_then(|d| fs::File::open(d).ok()) {
                    let _ = dir.sync_all();
                }
                Ok(())
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
                ) =>
            {
                let mut f = fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .mode(0o600)
                    .open(&self.path)
                    .map_err(fail)?;
                write_synced(&mut f, text.as_bytes()).map_err(fail)
            }
            Err(e) => Err(fail(e)),
        }
    }
}

/// Make `f` hold exactly `bytes`, mode 0600, on disk.
fn write_synced(f: &mut fs::File, bytes: &[u8]) -> std::io::Result<()> {
    f.set_permissions(fs::Permissions::from_mode(0o600))?;
    f.write_all(bytes)?;
    f.set_len(bytes.len() as u64)?;
    f.sync_all()
}

#[cfg(test)]
pub mod mem {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct Mem(pub Mutex<Option<Secret>>);
    impl Store for Mem {
        fn load(&self) -> Result<Secret, String> {
            self.0.lock().unwrap().clone().ok_or("no token".into())
        }
        fn save(&self, t: &Secret) -> Result<(), String> {
            *self.0.lock().unwrap() = Some(t.clone());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("eero-reader-test-{}-{name}", std::process::id()));
        let _ = fs::remove_file(&d);
        d
    }

    #[test]
    fn saves_0600_and_loads() {
        let p = tmp("save");
        let st = FileStore::new(&p);
        st.save(&Secret::new("tok-SYNTHETIC")).unwrap();
        let mode = fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(st.load().unwrap().expose(), "tok-SYNTHETIC");
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn a_save_replaces_the_file_instead_of_rewriting_it() {
        let p = tmp("replace");
        let st = FileStore::new(&p);
        st.save(&Secret::new("tok-OLD-SYNTHETIC-and-longer"))
            .unwrap();
        let mut old = fs::File::open(&p).unwrap();
        st.save(&Secret::new("tok-NEW-SYNTHETIC")).unwrap();
        // the old file was never touched, so a cut-off save cannot empty it
        let mut was = String::new();
        std::io::Read::read_to_string(&mut old, &mut was).unwrap();
        assert_eq!(was, "tok-OLD-SYNTHETIC-and-longer\n");
        assert_eq!(fs::read_to_string(&p).unwrap(), "tok-NEW-SYNTHETIC\n");
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn a_folder_that_takes_no_new_file_is_overwritten_in_place() {
        let dir = tmp("locked");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        let p = dir.join("eero-session");
        let st = FileStore::new(&p);
        st.save(&Secret::new("tok-OLD-SYNTHETIC-and-much-longer"))
            .unwrap();
        let ino = fs::metadata(&p).unwrap().ino();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
        let saved = st.save(&Secret::new("tok-NEW-SYNTHETIC"));
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        saved.unwrap();
        let meta = fs::metadata(&p).unwrap();
        assert_eq!(meta.ino(), ino, "not the in-place path (run as non-root)");
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        // nothing of the longer old token is left behind
        assert_eq!(fs::read_to_string(&p).unwrap(), "tok-NEW-SYNTHETIC\n");
        assert_eq!(st.load().unwrap().expose(), "tok-NEW-SYNTHETIC");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_a_readable_file_without_printing_it() {
        let p = tmp("open");
        fs::write(&p, "tok-SYNTHETIC\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        let e = FileStore::new(&p).load().unwrap_err();
        assert!(e.contains("readable by other users"));
        assert!(!e.contains("SYNTHETIC"));
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn missing_and_empty_files_have_clear_errors() {
        let p = tmp("missing");
        assert!(
            FileStore::new(&p)
                .load()
                .unwrap_err()
                .contains("does not exist")
        );
        fs::write(&p, "\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(FileStore::new(&p).load().unwrap_err().contains("empty"));
        let _ = fs::remove_file(&p);
    }
}

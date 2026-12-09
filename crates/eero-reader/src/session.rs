//! The session token file. Root-only or service-user-only: mode 0600, and the
//! reader refuses a file other users can read. The token is never printed.

use crate::secret::Secret;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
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

    /// Written in place (the directory may be root-owned), mode 0600 from the
    /// first byte when the file is created.
    fn save(&self, token: &Secret) -> Result<(), String> {
        let shown = self.path.display();
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&self.path)
            .map_err(|e| format!("session file {shown}: {}", reason(&e)))?;
        f.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("session file {shown}: {}", reason(&e)))?;
        f.write_all(token.expose().as_bytes())
            .and_then(|_| f.write_all(b"\n"))
            .and_then(|_| f.sync_all())
            .map_err(|e| format!("session file {shown}: {}", reason(&e)))
    }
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

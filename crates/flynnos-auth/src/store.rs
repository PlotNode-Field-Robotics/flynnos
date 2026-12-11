//! The auth dir on disk: `<data dir>/auth/` (0700), with
//!
//! - `.lock`: a stable lock file, never replaced; every change holds an
//!   exclusive `flock` on it, every read a shared one;
//! - `grants.json`: the [`State`], written atomically (temp file, fsync,
//!   rename, fsync dir), 0600;
//! - `pin`: the owner PIN's Argon2id hash, 0600.
//!
//! Every change is read-modify-write from disk under the exclusive lock
//! ([`AuthDir::update`]), so nobody writes back a copy read earlier and a
//! revoke from the shell is never lost to a server write. `generation` in the
//! file is bumped on every write; readers compare it to know they are stale.
//! A damaged file is an error (fail closed), never an empty store.

use crate::state::State;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
    Corrupt(String),
    /// The auth dir is a symlink, another user's, or open to others.
    Unsafe(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Io(e) => write!(f, "auth store: {e}"),
            StoreError::Corrupt(m) => write!(f, "auth store is damaged: {m}"),
            StoreError::Unsafe(m) => write!(f, "auth store refused: {m}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        StoreError::Io(e)
    }
}

pub const GRANTS: &str = "grants.json";
pub const PIN: &str = "pin";
pub const LOCK: &str = ".lock";

#[derive(Clone, Debug)]
pub struct AuthDir {
    dir: PathBuf,
}

fn open_private(path: &Path, write: bool, create: bool) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.read(true).write(write).create(create);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

/// Only a plain file name may be addressed in the auth dir.
fn plain_name(name: &str) -> Result<(), StoreError> {
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\']) {
        return Err(StoreError::Unsafe(format!(
            "{name:?} is not a plain file name"
        )));
    }
    Ok(())
}

fn write_atomic(dir: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    // under the exclusive lock, so a leftover temp file is stale: remove it
    // and create a fresh one 0600 (never reuse a file someone else made)
    let tmp = dir.join(format!("{name}.tmp"));
    match fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    {
        let mut o = OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, dir.join(name))?;
    File::open(dir)?.sync_all()
}

/// The uid this process creates files as (no libc: the owner of a file made
/// in the temp dir).
#[cfg(unix)]
pub fn current_uid() -> io::Result<u32> {
    use std::os::unix::fs::MetadataExt;
    let mut b = [0u8; 8];
    crate::Rng::fill(&crate::OsRng, &mut b);
    let probe = std::env::temp_dir().join(format!(".flynnos-uid-{}", crate::secret::hex(&b)));
    let f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)?;
    let uid = f.metadata()?.uid();
    drop(f);
    fs::remove_file(&probe)?;
    Ok(uid)
}

/// Refuse a directory (the data dir) that belongs to someone else: run as
/// the service's user, never as root over another user's data.
#[cfg(unix)]
pub fn check_owner(dir: &Path) -> Result<(), StoreError> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::metadata(dir)?;
    if m.uid() != current_uid()? {
        return Err(StoreError::Unsafe(format!(
            "{} belongs to another user; run this as the service's user (for example `sudo -u <service user> flynnosd ...`)",
            dir.display()
        )));
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn check_owner(_: &Path) -> Result<(), StoreError> {
    Ok(())
}

/// Refuse an auth dir that is a symlink, not ours, or open to others.
#[cfg(unix)]
fn check_dir(dir: &Path) -> Result<(), StoreError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let m = fs::symlink_metadata(dir)?;
    if m.file_type().is_symlink() || !m.is_dir() {
        return Err(StoreError::Unsafe(format!(
            "{} is not a plain directory",
            dir.display()
        )));
    }
    if m.uid() != current_uid()? {
        return Err(StoreError::Unsafe(format!(
            "{} belongs to another user; run as the service's user",
            dir.display()
        )));
    }
    if m.permissions().mode() & 0o077 != 0 {
        return Err(StoreError::Unsafe(format!(
            "{} is open to other users; it must be mode 0700",
            dir.display()
        )));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_dir(_: &Path) -> Result<(), StoreError> {
    Ok(())
}

impl AuthDir {
    /// `dir` is `<data dir>/auth`. Created 0700 if missing (its parent must
    /// exist). An existing dir that is a symlink, belongs to another user or
    /// is open to others is refused, never repaired.
    pub fn open(dir: impl Into<PathBuf>) -> Result<AuthDir, StoreError> {
        let dir = dir.into();
        // never create auth/ inside someone else's data dir (e.g. as root)
        if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
            check_owner(parent)?;
        }
        if fs::symlink_metadata(&dir).is_err() {
            let mut b = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                b.mode(0o700);
            }
            match b.create(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        check_dir(&dir)?;
        open_private(&dir.join(LOCK), true, true)?;
        Ok(AuthDir { dir })
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }

    fn lock(&self) -> io::Result<File> {
        open_private(&self.dir.join(LOCK), true, true)
    }

    fn load(&self) -> Result<State, StoreError> {
        let mut s = String::new();
        match File::open(self.dir.join(GRANTS)) {
            Ok(mut f) => {
                f.read_to_string(&mut s)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(State::default()),
            Err(e) => return Err(e.into()),
        }
        let v: serde_json::Value =
            serde_json::from_str(&s).map_err(|e| StoreError::Corrupt(e.to_string()))?;
        State::from_json(&v).map_err(StoreError::Corrupt)
    }

    /// The state as on disk now (shared lock).
    pub fn read(&self) -> Result<State, StoreError> {
        let l = self.lock()?;
        l.lock_shared()?;
        let r = self.load();
        drop(l);
        r
    }

    /// Read-modify-write; the caller holds the exclusive lock.
    fn rmw<R>(&self, f: impl FnOnce(&mut State) -> R) -> Result<(R, State), StoreError> {
        let before = self.load()?;
        let mut st = before.clone();
        let r = f(&mut st);
        if st != before {
            st.generation = before.generation + 1;
            let mut bytes = serde_json::to_vec_pretty(&st.to_json())
                .map_err(|e| StoreError::Corrupt(e.to_string()))?;
            bytes.push(b'\n');
            write_atomic(&self.dir, GRANTS, &bytes)?;
        }
        Ok((r, st))
    }

    /// Read-modify-write under the exclusive lock. `f` sees the state as on
    /// disk now; if it changed anything, the new state is written with
    /// `generation + 1`. Returns `f`'s result and the state as saved.
    pub fn update<R>(&self, f: impl FnOnce(&mut State) -> R) -> Result<(R, State), StoreError> {
        let l = self.lock()?;
        l.lock()?;
        let r = self.rmw(f);
        drop(l);
        r
    }

    /// A named file in the auth dir, read under the shared lock. `None` if it
    /// does not exist. `name` is a plain file name.
    pub fn read_file(&self, name: &str) -> Result<Option<String>, StoreError> {
        plain_name(name)?;
        let l = self.lock()?;
        l.lock_shared()?;
        let r = match fs::read_to_string(self.dir.join(name)) {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        };
        drop(l);
        r
    }

    /// Read-modify-write a named file under the exclusive lock (the same lock
    /// as the grant store, so the two never interleave). `f` gets the current
    /// text and returns a result plus the new bytes to write (`None` = no
    /// change). Written atomically, 0600. An `Err` from `f` is a damaged file
    /// (fail closed).
    pub fn update_file<R>(
        &self,
        name: &str,
        f: impl FnOnce(Option<&str>) -> Result<(R, Option<Vec<u8>>), String>,
    ) -> Result<R, StoreError> {
        plain_name(name)?;
        let l = self.lock()?;
        l.lock()?;
        let r = (|| {
            let cur = match fs::read_to_string(self.dir.join(name)) {
                Ok(s) => Some(s),
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.into()),
            };
            let (r, new) = f(cur.as_deref()).map_err(StoreError::Corrupt)?;
            if let Some(bytes) = new {
                write_atomic(&self.dir, name, &bytes)?;
            }
            Ok(r)
        })();
        drop(l);
        r
    }

    /// [`AuthDir::update_file`], with the files named in `also` read (not
    /// written) inside the same exclusive lock section, so `f` decides on
    /// one consistent view of all of them: none can change between its
    /// read and the write. `f` gets their texts in the order named (`None`
    /// for a missing file).
    pub fn update_file_reading<R>(
        &self,
        name: &str,
        also: &[&str],
        f: impl FnOnce(Option<&str>, &[Option<String>]) -> Result<(R, Option<Vec<u8>>), String>,
    ) -> Result<R, StoreError> {
        plain_name(name)?;
        for n in also {
            plain_name(n)?;
        }
        let l = self.lock()?;
        l.lock()?;
        let r = (|| {
            let read = |n: &str| match fs::read_to_string(self.dir.join(n)) {
                Ok(s) => Ok(Some(s)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(StoreError::from(e)),
            };
            let cur = read(name)?;
            let others = also
                .iter()
                .map(|n| read(n))
                .collect::<Result<Vec<_>, _>>()?;
            let (r, new) = f(cur.as_deref(), &others).map_err(StoreError::Corrupt)?;
            if let Some(bytes) = new {
                write_atomic(&self.dir, name, &bytes)?;
            }
            Ok(r)
        })();
        drop(l);
        r
    }

    /// The stored PIN hash, if a PIN is set.
    pub fn pin(&self) -> Result<Option<String>, StoreError> {
        let l = self.lock()?;
        l.lock_shared()?;
        let r = match fs::read_to_string(self.dir.join(PIN)) {
            Ok(s) => Ok(Some(s.trim().to_string()).filter(|s| !s.is_empty())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        };
        drop(l);
        r
    }

    /// Store a new PIN hash and run `also` on the state (`set-pin` clears
    /// the lock), both in one exclusive lock section.
    pub fn set_pin(&self, hash: &str, also: impl FnOnce(&mut State)) -> Result<(), StoreError> {
        let l = self.lock()?;
        l.lock()?;
        let r = write_atomic(&self.dir, PIN, format!("{hash}\n").as_bytes())
            .map_err(StoreError::from)
            .and_then(|()| self.rmw(also).map(|_| ()));
        drop(l);
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Revoked;

    fn tmp() -> PathBuf {
        let mut b = [0u8; 8];
        crate::Rng::fill(&crate::OsRng, &mut b);
        let p = std::env::temp_dir().join(format!("flynnos-auth-test-{}", crate::secret::hex(&b)));
        fs::create_dir_all(&p).unwrap();
        p.join("auth")
    }

    #[test]
    fn empty_then_update_then_read() {
        let p = tmp();
        let d = AuthDir::open(&p).unwrap();
        assert_eq!(d.read().unwrap(), State::default());
        let (_, saved) = d.update(|s| s.pin_lock.failures = 2).unwrap();
        assert_eq!(saved.generation, 1);
        let back = d.read().unwrap();
        assert_eq!(back.pin_lock.failures, 2);
        assert_eq!(back.generation, 1);
        // no change, no write
        let (_, same) = d.update(|_| ()).unwrap();
        assert_eq!(same.generation, 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o700
            );
            let m = fs::metadata(p.join(GRANTS)).unwrap().permissions().mode() & 0o777;
            assert_eq!(m, 0o600);
        }
        fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn two_handles_never_lose_a_write() {
        let p = tmp();
        let a = AuthDir::open(&p).unwrap();
        let b = AuthDir::open(&p).unwrap();
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let d = if i % 2 == 0 { a.clone() } else { b.clone() };
                std::thread::spawn(move || {
                    for _ in 0..10 {
                        d.update(|s| s.pin_lock.failures += 1).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let s = a.read().unwrap();
        assert_eq!(s.pin_lock.failures, 80);
        assert_eq!(s.generation, 80);
        fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unsafe_dirs_are_refused_not_repaired() {
        use std::os::unix::fs::PermissionsExt;
        let p = tmp();
        fs::create_dir(&p).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(AuthDir::open(&p), Err(StoreError::Unsafe(_))));
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o755
        );
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(AuthDir::open(&p).is_ok());
        let link = p.parent().unwrap().join("link");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        assert!(matches!(AuthDir::open(&link), Err(StoreError::Unsafe(_))));
        // a missing parent is an error, not a tree of new dirs
        assert!(AuthDir::open(p.parent().unwrap().join("no/such/auth")).is_err());
        fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_stale_temp_file_is_replaced() {
        let p = tmp();
        let d = AuthDir::open(&p).unwrap();
        fs::write(p.join(format!("{GRANTS}.tmp")), b"junk").unwrap();
        d.update(|s| s.pin_lock.failures = 1).unwrap();
        assert_eq!(d.read().unwrap().pin_lock.failures, 1);
        assert!(!p.join(format!("{GRANTS}.tmp")).exists());
        fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn damaged_file_fails_closed() {
        let p = tmp();
        let d = AuthDir::open(&p).unwrap();
        fs::write(p.join(GRANTS), b"{not json").unwrap();
        assert!(matches!(d.read(), Err(StoreError::Corrupt(_))));
        assert!(d.update(|_| ()).is_err());
        fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn pin_set_and_read() {
        let p = tmp();
        let d = AuthDir::open(&p).unwrap();
        assert_eq!(d.pin().unwrap(), None);
        d.update(|s| s.pin_lock.locked = true).unwrap();
        d.set_pin("$argon2id$x", |s| s.pin_lock = Default::default())
            .unwrap();
        assert_eq!(d.pin().unwrap().as_deref(), Some("$argon2id$x"));
        assert!(!d.read().unwrap().pin_lock.locked);
        fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn json_round_trip_with_everything() {
        let p = tmp();
        let d = AuthDir::open(&p).unwrap();
        let mut st = crate::engine::tests::full_state();
        st.grants[0].revoked = Some(Revoked {
            at: 5,
            reason: "x".into(),
        });
        let want = st.clone();
        d.update(move |s| *s = st).unwrap();
        let mut got = d.read().unwrap();
        got.generation = want.generation;
        assert_eq!(got, want);
        fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
}

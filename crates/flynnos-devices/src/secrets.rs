//! The secrets store (devices.md §9.3): device credentials, by name, in one
//! private directory on ARCADE.
//!
//! - The directory is mode 0700 and each secret is a file, mode 0600, written
//!   to a temporary file and renamed into place. A directory that others can
//!   enter is refused, not repaired.
//! - Names are validated (no path can be built from one).
//! - Values are never in `[[device]]` config, MCP output, DISC or logs. This
//!   module returns a value only to a plugin, through [`Credentials`], and
//!   metadata (kind, times, length) to everyone else.
//! - A replaced value is kept for [`PREVIOUS_KEEP_MS`], only so the masker
//!   still hides it.
//! - The store is left out of export and backups by `flynnosd` (the data dir
//!   walk skips it, and an archive that names it is refused).
//!
//! **Not yet:** values are stored as they are, protected by the file modes.
//! The design wraps them with a key held in the hardware key (§9.3); that
//! comes with the hardware CA key. Until then root on ARCADE reads them, which
//! F-031 already accepts.

use crate::plugin::{Credentials, Secret};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How long a replaced value is still masked.
pub const PREVIOUS_KEEP_MS: i64 = 7 * 24 * 3600 * 1000;
/// The shortest secret (a shorter one would mask ordinary words).
pub const MIN_LEN: usize = 8;
/// The longest (a private key fits).
pub const MAX_LEN: usize = 16 * 1024;
const SUFFIX: &str = ".secret.json";
/// What a removed secret leaves for [`PREVIOUS_KEEP_MS`]: its values, so the
/// masker still knows them (a value that was just deleted is as sensitive as
/// one that was just rotated).
const GONE_SUFFIX: &str = ".removed.json";

/// What a secret is, for the listing.
pub const KINDS: &[&str] = &["token", "password", "key", "other"];

#[derive(Debug, PartialEq, Eq)]
pub enum SecretError {
    BadName,
    BadKind,
    BadValue(String),
    Exists,
    NotFound,
    /// The directory or a file is open to other users.
    Insecure(String),
    Io(String),
}

impl std::fmt::Display for SecretError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SecretError::BadName => f.write_str(
                "a secret name is letters, digits, . _ - (starting with a letter or digit), up to 64",
            ),
            SecretError::BadKind => write!(f, "kind is one of {}", KINDS.join(", ")),
            SecretError::BadValue(m) => f.write_str(m),
            SecretError::Exists => f.write_str("a secret with that name exists (use edit or rotate)"),
            SecretError::NotFound => f.write_str("no secret with that name"),
            SecretError::Insecure(m) => write!(f, "refusing to use it: {m}"),
            SecretError::Io(m) => write!(f, "secrets store: {m}"),
        }
    }
}

impl std::error::Error for SecretError {}

fn io(e: std::io::Error) -> SecretError {
    SecretError::Io(e.to_string())
}

/// What the listing shows: everything but the value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    pub name: String,
    pub kind: String,
    pub created_ms: i64,
    pub updated_ms: i64,
    /// How many times the value was replaced.
    pub rotations: u32,
    /// The value's length in bytes.
    pub len: usize,
}

impl Meta {
    pub fn to_json(&self) -> Value {
        json!({"name": self.name, "kind": self.kind, "created_ms": self.created_ms,
               "updated_ms": self.updated_ms, "rotations": self.rotations, "len": self.len})
    }
}

/// A secret name that cannot make a path.
pub fn valid_name(s: &str) -> bool {
    crate::config::valid_credential_name(s)
}

/// The store.
pub struct SecretStore {
    dir: PathBuf,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// The values the masker last had, for when the directory cannot be read:
    /// a masker never goes empty because of a read error.
    last_values: std::sync::Mutex<Vec<String>>,
}

fn system_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn private_dir(dir: &Path) -> Result<(), SecretError> {
    match fs::metadata(dir) {
        Ok(m) if m.is_dir() => {
            if m.mode() & 0o077 != 0 {
                return Err(SecretError::Insecure(format!(
                    "{} is mode {:o}; it must be 0700 (chmod 700 it)",
                    dir.display(),
                    m.mode() & 0o777
                )));
            }
            Ok(())
        }
        Ok(_) => Err(SecretError::Io(format!(
            "{} is not a directory",
            dir.display()
        ))),
        Err(_) => fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(io),
    }
}

impl SecretStore {
    /// Open (creating, mode 0700) the store in `dir`.
    pub fn open(dir: impl Into<PathBuf>) -> Result<SecretStore, SecretError> {
        Self::open_with_clock(dir, Arc::new(system_now))
    }

    pub fn open_with_clock(
        dir: impl Into<PathBuf>,
        now: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Result<SecretStore, SecretError> {
        let dir = dir.into();
        private_dir(&dir)?;
        Ok(SecretStore {
            dir,
            now,
            last_values: std::sync::Mutex::new(Vec::new()),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, name: &str) -> Result<PathBuf, SecretError> {
        if !valid_name(name) {
            return Err(SecretError::BadName);
        }
        Ok(self.dir.join(format!("{name}{SUFFIX}")))
    }

    fn read(&self, name: &str) -> Result<Value, SecretError> {
        let p = self.path(name)?;
        let m = fs::metadata(&p).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                SecretError::NotFound
            } else {
                io(e)
            }
        })?;
        if m.mode() & 0o077 != 0 {
            return Err(SecretError::Insecure(format!(
                "{} is mode {:o}; it must be 0600",
                p.display(),
                m.mode() & 0o777
            )));
        }
        self.read_raw(name)
    }

    /// Read a record without judging its mode: the masker wants every value
    /// it can get, even from a file it would refuse to use.
    fn read_raw(&self, name: &str) -> Result<Value, SecretError> {
        let p = self.path(name)?;
        let text = fs::read_to_string(&p).map_err(io)?;
        serde_json::from_str(&text).map_err(|e| SecretError::Io(format!("{name}: {e}")))
    }

    /// Write `rec` for `name`: a new file with mode 0600, then rename.
    fn write(&self, name: &str, rec: &Value) -> Result<(), SecretError> {
        let p = self.path(name)?;
        let tmp = self.dir.join(format!(".{name}.tmp"));
        let _ = fs::remove_file(&tmp);
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(io)?;
        f.write_all(rec.to_string().as_bytes()).map_err(io)?;
        f.sync_all().map_err(io)?;
        fs::rename(&tmp, &p).map_err(io)?;
        if let Ok(d) = fs::File::open(&self.dir) {
            let _ = d.sync_all();
        }
        Ok(())
    }

    fn meta_of(name: &str, rec: &Value) -> Meta {
        Meta {
            name: name.to_owned(),
            kind: rec["kind"].as_str().unwrap_or("other").to_owned(),
            created_ms: rec["created_ms"].as_i64().unwrap_or(0),
            updated_ms: rec["updated_ms"].as_i64().unwrap_or(0),
            rotations: rec["rotations"].as_u64().unwrap_or(0) as u32,
            len: rec["value"].as_str().map_or(0, str::len),
        }
    }

    fn check_value(value: &str) -> Result<(), SecretError> {
        if value.len() < MIN_LEN {
            return Err(SecretError::BadValue(format!(
                "a secret is at least {MIN_LEN} characters"
            )));
        }
        if value.len() > MAX_LEN {
            return Err(SecretError::BadValue(format!(
                "a secret is at most {MAX_LEN} bytes"
            )));
        }
        Ok(())
    }

    /// Add a new secret. Refuses a name that is taken.
    pub fn add(&self, name: &str, kind: &str, value: &str) -> Result<Meta, SecretError> {
        if !KINDS.contains(&kind) {
            return Err(SecretError::BadKind);
        }
        Self::check_value(value)?;
        if self.path(name)?.exists() {
            return Err(SecretError::Exists);
        }
        let now = (self.now)();
        let rec = json!({"v": 1, "kind": kind, "value": value, "created_ms": now,
                         "updated_ms": now, "rotations": 0, "previous": []});
        self.write(name, &rec)?;
        Ok(Self::meta_of(name, &rec))
    }

    /// Replace a value. The old one stays, for masking only, for
    /// [`PREVIOUS_KEEP_MS`]. `rotate` also counts it as a rotation.
    fn replace(&self, name: &str, value: &str, rotate: bool) -> Result<Meta, SecretError> {
        Self::check_value(value)?;
        let mut rec = self.read(name)?;
        let now = (self.now)();
        let old = rec["value"].as_str().unwrap_or("").to_owned();
        if old == value {
            return Err(SecretError::BadValue("that is the current value".into()));
        }
        let mut prev: Vec<Value> = rec["previous"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p["until_ms"].as_i64().unwrap_or(0) > now)
            .collect();
        prev.push(json!({"value": old, "until_ms": now + PREVIOUS_KEEP_MS}));
        rec["previous"] = Value::Array(prev);
        rec["value"] = json!(value);
        rec["updated_ms"] = json!(now);
        if rotate {
            rec["rotations"] = json!(rec["rotations"].as_u64().unwrap_or(0) + 1);
        }
        self.write(name, &rec)?;
        Ok(Self::meta_of(name, &rec))
    }

    /// Change a value by hand.
    pub fn edit(&self, name: &str, value: &str) -> Result<Meta, SecretError> {
        self.replace(name, value, false)
    }

    /// Replace a value as a rotation (counted).
    pub fn rotate(&self, name: &str, value: &str) -> Result<Meta, SecretError> {
        self.replace(name, value, true)
    }

    /// A new random secret: 32 bytes from the system, as 64 hex characters.
    pub fn generate() -> Result<String, SecretError> {
        use std::io::Read;
        let mut b = [0u8; 32];
        fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut b))
            .map_err(io)?;
        Ok(b.iter().map(|x| format!("{x:02x}")).collect())
    }

    pub fn remove(&self, name: &str) -> Result<(), SecretError> {
        let p = self.path(name)?;
        let now = (self.now)();
        // the live value and the still-kept old ones become the tombstone
        let mut keep: Vec<Value> = Vec::new();
        if let Ok(rec) = self.read_raw(name) {
            if let Some(v) = rec["value"].as_str() {
                keep.push(json!({"value": v, "until_ms": now + PREVIOUS_KEEP_MS}));
            }
            keep.extend(
                rec["previous"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| p["until_ms"].as_i64().unwrap_or(0) > now)
                    .cloned(),
            );
        }
        if !p.exists() {
            return Err(SecretError::NotFound);
        }
        if !keep.is_empty() {
            let gone = self.dir.join(format!("{name}{GONE_SUFFIX}"));
            let mut all: Vec<Value> = fs::read_to_string(&gone)
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .and_then(|v| v["previous"].as_array().cloned())
                .unwrap_or_default();
            all.extend(keep);
            let tmp = self.dir.join(format!(".{name}.gone.tmp"));
            let _ = fs::remove_file(&tmp);
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)
                .map_err(io)?;
            f.write_all(json!({"previous": all}).to_string().as_bytes())
                .map_err(io)?;
            f.sync_all().map_err(io)?;
            fs::rename(&tmp, &gone).map_err(io)?;
        }
        fs::remove_file(&p).map_err(io)
    }

    pub fn meta(&self, name: &str) -> Result<Meta, SecretError> {
        Ok(Self::meta_of(name, &self.read(name)?))
    }

    /// Every secret's metadata, by name.
    pub fn list(&self) -> Result<Vec<Meta>, SecretError> {
        let mut out = Vec::new();
        for e in fs::read_dir(&self.dir).map_err(io)? {
            let e = e.map_err(io)?;
            let n = e.file_name().to_string_lossy().into_owned();
            if let Some(name) = n.strip_suffix(SUFFIX)
                && valid_name(name)
            {
                match self.meta(name) {
                    Ok(m) => out.push(m),
                    Err(e) => eprintln!("flynnos: secret file {n} skipped in the list: {e}"),
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }
}

impl SecretStore {
    /// The values a removed secret left that are still inside their keep
    /// time; an all-expired tombstone is deleted.
    fn gone_values(&self, name: &str, now: i64, out: &mut Vec<String>) {
        let p = self.dir.join(format!("{name}{GONE_SUFFIX}"));
        let rec = match fs::read_to_string(&p)
            .map_err(|e| e.to_string())
            .and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string()))
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("flynnos: tombstone {name} skipped by the masker: {e}");
                return;
            }
        };
        let mut any = false;
        for v in rec["previous"].as_array().into_iter().flatten() {
            if v["until_ms"].as_i64().unwrap_or(0) > now
                && let Some(x) = v["value"].as_str()
            {
                out.push(x.to_owned());
                any = true;
            }
        }
        if !any {
            let _ = fs::remove_file(&p);
        }
    }
}

impl Credentials for SecretStore {
    fn has(&self, name: &str) -> bool {
        self.path(name).is_ok_and(|p| p.exists())
    }

    fn get(&self, name: &str) -> Option<Secret> {
        self.read(name)
            .ok()?
            .get("value")?
            .as_str()
            .map(Secret::new)
    }

    /// Every live value and every replaced value still inside its keep time.
    ///
    /// Never fails open. A file that cannot be read or parsed is skipped and
    /// reported on stderr, the others still count; if the directory itself
    /// cannot be read, the values of the last good read are used.
    fn secret_values(&self) -> Vec<String> {
        let now = (self.now)();
        let rd = match fs::read_dir(&self.dir) {
            Ok(rd) => rd,
            Err(e) => {
                eprintln!(
                    "flynnos: secrets dir unreadable ({e}); masking with the last known values"
                );
                return self
                    .last_values
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
            }
        };
        let mut out = Vec::new();
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if let Some(name) = n.strip_suffix(GONE_SUFFIX).filter(|n| valid_name(n)) {
                self.gone_values(name, now, &mut out);
                continue;
            }
            let Some(name) = n.strip_suffix(SUFFIX).filter(|n| valid_name(n)) else {
                continue;
            };
            let rec = match self.read_raw(name) {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("flynnos: secret file {n} skipped by the masker: {err}");
                    continue;
                }
            };
            if let Some(v) = rec["value"].as_str() {
                out.push(v.to_owned());
            }
            for p in rec["previous"].as_array().into_iter().flatten() {
                if p["until_ms"].as_i64().unwrap_or(0) > now
                    && let Some(v) = p["value"].as_str()
                {
                    out.push(v.to_owned());
                }
            }
        }
        *self.last_values.lock().unwrap_or_else(|e| e.into_inner()) = out.clone();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicI64, Ordering};

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("flynnos-secrets-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn store(tag: &str) -> (SecretStore, Arc<AtomicI64>, PathBuf) {
        let d = tmp(tag);
        let t = Arc::new(AtomicI64::new(1_000));
        let t2 = t.clone();
        let s =
            SecretStore::open_with_clock(&d, Arc::new(move || t2.load(Ordering::SeqCst))).unwrap();
        (s, t, d)
    }

    #[test]
    fn a_removed_secret_stays_masked_for_a_week() {
        let (s, t, d) = store("removed");
        s.add("a.tok", "token", "first-value-0123456").unwrap();
        s.rotate("a.tok", "second-value-012345").unwrap();
        s.remove("a.tok").unwrap();
        assert!(s.list().unwrap().is_empty() && !s.has("a.tok"));
        let v = s.secret_values();
        assert!(v.contains(&"first-value-0123456".to_owned()));
        assert!(v.contains(&"second-value-012345".to_owned()));
        // after the keep time the tombstone is gone
        t.store(1_000 + PREVIOUS_KEEP_MS + 1, Ordering::SeqCst);
        assert!(s.secret_values().is_empty());
        assert_eq!(fs::read_dir(&d).unwrap().count(), 0);
        assert_eq!(s.remove("a.tok"), Err(SecretError::NotFound));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn one_bad_file_never_empties_the_masker() {
        let (s, _, d) = store("failopen");
        s.add("a.good", "token", "good-value-0123456").unwrap();
        s.add("b.loose", "token", "loose-value-0123456").unwrap();
        s.add("c.broken", "token", "broken-value-012345").unwrap();
        // a file with a loose mode, and one that is not JSON
        fs::set_permissions(
            d.join("b.loose.secret.json"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        fs::write(d.join("c.broken.secret.json"), b"{not json").unwrap();
        let v = s.secret_values();
        assert!(v.contains(&"good-value-0123456".to_owned()));
        // the loose one is still masked (more masking is safe), though it can
        // no longer be used as a credential
        assert!(v.contains(&"loose-value-0123456".to_owned()));
        assert!(s.get("b.loose").is_none());
        assert_eq!(s.list().unwrap().len(), 1);
        // the directory vanishing keeps the last known values
        fs::remove_dir_all(&d).unwrap();
        let v = s.secret_values();
        assert!(v.contains(&"good-value-0123456".to_owned()), "{v:?}");
    }

    #[test]
    fn the_directory_is_0700_and_a_file_0600() {
        let (s, _, d) = store("modes");
        assert_eq!(fs::metadata(&d).unwrap().mode() & 0o777, 0o700);
        s.add("ha.admin-token", "token", "abcdefgh12345678")
            .unwrap();
        let f = d.join("ha.admin-token.secret.json");
        assert_eq!(fs::metadata(&f).unwrap().mode() & 0o777, 0o600);
        // no temporary file is left behind
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_directory_others_can_enter_is_refused() {
        let d = tmp("loose");
        fs::create_dir_all(&d).unwrap();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
        let e = SecretStore::open(&d).err().unwrap();
        assert!(matches!(e, SecretError::Insecure(_)), "{e}");
        fs::set_permissions(&d, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(SecretStore::open(&d).is_ok());
        // and a file that others can read is not used
        let s = SecretStore::open(&d).unwrap();
        s.add("a.b", "token", "abcdefgh12345678").unwrap();
        let f = d.join("a.b.secret.json");
        fs::set_permissions(&f, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(s.meta("a.b"), Err(SecretError::Insecure(_))));
        assert!(s.get("a.b").is_none());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn names_cannot_make_a_path_and_values_have_limits() {
        let (s, _, d) = store("names");
        for bad in ["", "../x", "a/b", ".hidden", "a b", "a\0b", &"x".repeat(65)] {
            assert_eq!(
                s.add(bad, "token", "abcdefgh12345678"),
                Err(SecretError::BadName),
                "{bad:?}"
            );
        }
        assert_eq!(
            s.add("ok", "nope", "abcdefgh12345678"),
            Err(SecretError::BadKind)
        );
        assert!(matches!(
            s.add("ok", "token", "short"),
            Err(SecretError::BadValue(_))
        ));
        assert!(matches!(
            s.add("ok", "key", &"x".repeat(MAX_LEN + 1)),
            Err(SecretError::BadValue(_))
        ));
        s.add("ok", "token", "abcdefgh12345678").unwrap();
        assert_eq!(
            s.add("ok", "token", "abcdefgh12345679"),
            Err(SecretError::Exists)
        );
        assert_eq!(s.meta("zzz"), Err(SecretError::NotFound));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn metadata_never_holds_the_value_and_rotation_is_counted() {
        let (s, t, d) = store("meta");
        s.add("ha.admin-token", "token", "first-value-1234")
            .unwrap();
        t.store(5_000, Ordering::SeqCst);
        let m = s.rotate("ha.admin-token", "second-value-5678").unwrap();
        assert_eq!(
            (m.rotations, m.created_ms, m.updated_ms, m.len),
            (1, 1_000, 5_000, 17)
        );
        let edited = s.edit("ha.admin-token", "third-value-9012").unwrap();
        assert_eq!(edited.rotations, 1);
        let list = s.list().unwrap();
        assert_eq!(list.len(), 1);
        let shown = list[0].to_json().to_string();
        assert!(!shown.contains("value-"), "{shown}");
        assert_eq!(
            s.get("ha.admin-token").unwrap().expose(),
            "third-value-9012"
        );
        assert!(matches!(
            s.edit("ha.admin-token", "third-value-9012"),
            Err(SecretError::BadValue(_))
        ));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_replaced_value_is_masked_for_a_while_then_forgotten() {
        let (s, t, d) = store("prev");
        s.add("x.y", "password", "old-password-1").unwrap();
        s.rotate("x.y", "new-password-2").unwrap();
        let vals = s.secret_values();
        assert!(
            vals.contains(&"old-password-1".to_owned())
                && vals.contains(&"new-password-2".to_owned())
        );
        t.store(1_000 + PREVIOUS_KEEP_MS + 1, Ordering::SeqCst);
        let vals = s.secret_values();
        assert_eq!(vals, vec!["new-password-2".to_owned()]);
        s.remove("x.y").unwrap();
        // a removed value is masked for the keep time, like a rotated one
        assert_eq!(s.secret_values(), vec!["new-password-2".to_owned()]);
        assert!(!s.has("x.y"));
        assert_eq!(s.remove("x.y"), Err(SecretError::NotFound));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_generated_secret_is_64_hex_and_different_each_time() {
        let a = SecretStore::generate().unwrap();
        let b = SecretStore::generate().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn a_secret_has_no_display_and_a_debug_that_shows_nothing() {
        let (s, _, d) = store("dbg");
        s.add("a.b", "token", "abcdefgh12345678").unwrap();
        let shown = format!("{:?}", s.get("a.b").unwrap());
        assert!(!shown.contains("abcdefgh"), "{shown}");
        fs::remove_dir_all(&d).unwrap();
    }
}

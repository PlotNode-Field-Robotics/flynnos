//! Generations on disk, atomic writes, the apply lock and the `--try` marker.
//!
//! ```text
//! <state dir>/
//!   current                 the number of the current generation
//!   generations/0001/       meta.toml, flynnos.toml, flynnosd.toml, portal.toml
//!   saved/                  copies of a flynnos.toml a rollback replaced
//!   pending-try.toml        a --try waiting for `flynnos keep`
//!   apply.lock              held while a change is being made
//! ```
//!
//! A generation is never changed after it is written (only `kept` is added
//! next to it). Phase 1 keeps them here; recording each one through TRON is
//! phase 2.

use crate::model::Table;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use toml::Value;

/// One recorded setup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Generation {
    pub number: u32,
    pub parent: Option<u32>,
    /// Unix seconds, UTC.
    pub at: i64,
    /// `apply`, `adopt` (the first record of what is already in place),
    /// `rollback`, or `revert` (a `--try` that ran out).
    pub kind: String,
    pub machine: String,
    pub author: String,
    pub why: String,
    pub rollback_of: Option<u32>,
    pub plan_hash: String,
    /// The whole `flynnos.toml` as it was.
    pub master: String,
    /// `(component, text)` as written.
    pub files: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub generation: u32,
    pub revert_to: u32,
    /// Unix seconds.
    pub deadline: i64,
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// `2026-12-06T14:03:09Z` for unix seconds.
pub fn iso(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // civil from days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn io(what: &str, e: std::io::Error) -> String {
    format!("{what}: {e}")
}

fn random_suffix() -> String {
    use std::io::Read;
    let mut b = [0u8; 8];
    let ok = fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .is_ok();
    if !ok {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        b = (n ^ (u64::from(std::process::id()) << 32)).to_le_bytes();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Create `dir` (and parents) private to the owner (0700).
pub fn private_dir(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| io(&format!("cannot create {}", dir.display()), e))
}

/// Write `bytes` to `path` so a reader sees the old file or the new one,
/// never half: a fresh temp file beside it (`create_new`, random name, never
/// following a link), synced, then renamed over it.
///
/// - A target that is a symlink or not a regular file is refused, so a link
///   cannot steer a root write to another file.
/// - An existing file keeps its owner, group and permissions (a root apply
///   must not turn `root:flynnos 0640` into `root:root`); a new one gets
///   `new_mode`.
pub fn write_atomic(path: &Path, bytes: &[u8], new_mode: u32) -> Result<(), String> {
    write_atomic_as(path, bytes, new_mode, None)
}

/// `write_atomic` with an explicit `(mode, uid, gid)` applied to the open
/// temp file before the rename, instead of whatever the target had.
pub fn write_atomic_as(
    path: &Path,
    bytes: &[u8],
    new_mode: u32,
    explicit: Option<(u32, u32, u32)>,
) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    let existing = match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            return Err(format!(
                "{} is a symlink: refusing to write through it (point the target at the real file)",
                path.display()
            ));
        }
        Ok(m) if !m.is_file() => {
            return Err(format!("{} is not a regular file", path.display()));
        }
        Ok(m) => Some(m),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(io(&format!("cannot look at {}", path.display()), e)),
    };
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty());
    let dir = dir.unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(|e| io(&format!("cannot create {}", dir.display()), e))?;
    let name = path
        .file_name()
        .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
    let tmp = dir.join(format!(".{name}.flynnos-{}", random_suffix()));
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)?;
        f.write_all(bytes)?;
        let mode = match (&explicit, &existing) {
            (Some((mode, uid, gid)), _) => {
                let mine = f.metadata()?;
                if (mine.uid(), mine.gid()) != (*uid, *gid) {
                    std::os::unix::fs::fchown(&f, Some(*uid), Some(*gid))?;
                }
                *mode & 0o7777
            }
            (None, Some(m)) => {
                let mine = f.metadata()?;
                if (mine.uid(), mine.gid()) != (m.uid(), m.gid()) {
                    std::os::unix::fs::fchown(&f, Some(m.uid()), Some(m.gid()))?;
                }
                m.permissions().mode() & 0o7777
            }
            (None, None) => new_mode,
        };
        f.set_permissions(fs::Permissions::from_mode(mode))?;
        f.sync_all()?;
        fs::rename(&tmp, path)?;
        if let Ok(d) = fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res.map_err(|e| io(&format!("cannot write {}", path.display()), e))
}

/// Mode, uid and gid of a regular file (never through a link).
pub fn mode_owner(path: &Path) -> Result<(u32, u32, u32), String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let m = fs::symlink_metadata(path)
        .map_err(|e| io(&format!("cannot look at {}", path.display()), e))?;
    if !m.is_file() {
        return Err(format!(
            "{} is a symlink or not a regular file: refusing to copy it",
            path.display()
        ));
    }
    Ok((m.permissions().mode() & 0o7777, m.uid(), m.gid()))
}

/// Keep what `path` held as `<path>.prev`, with the same mode and owner
/// (set on the open file, so there is no moment it is more open than the
/// original), before it is replaced. An older `.prev` is unlinked first, so
/// nothing planted there is followed or inherited. A live file that is a
/// symlink is refused. Returns where the copy is.
pub fn keep_prev(path: &Path, before: &[u8]) -> Result<PathBuf, String> {
    let (mode, uid, gid) = mode_owner(path)?;
    let mut name = path
        .file_name()
        .map_or_else(|| "file".into(), |n| n.to_os_string());
    name.push(".prev");
    let prev = path.with_file_name(name);
    match fs::remove_file(&prev) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io(&format!("cannot replace {}", prev.display()), e)),
    }
    write_atomic_as(&prev, before, mode, Some((mode, uid, gid)))?;
    Ok(prev)
}

/// Why the lock was not taken.
#[derive(Debug, PartialEq, Eq)]
pub enum LockError {
    /// Another change holds it.
    Busy,
    Other(String),
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LockError::Busy => write!(f, "another flynnos change is running; try again"),
            LockError::Other(e) => write!(f, "{e}"),
        }
    }
}

/// Held while a change is being made. It is an `flock` on `apply.lock`: the
/// system drops it when the process dies, so a crash never leaves a stale
/// lock behind.
#[derive(Debug)]
pub struct Lock {
    _file: fs::File,
}

pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    pub fn new(dir: &Path) -> Store {
        Store {
            dir: dir.to_path_buf(),
        }
    }

    fn gens(&self) -> PathBuf {
        self.dir.join("generations")
    }

    fn gen_dir(&self, n: u32) -> PathBuf {
        self.gens().join(format!("{n:04}"))
    }

    pub fn lock(&self) -> Result<Lock, LockError> {
        use std::os::unix::fs::OpenOptionsExt;
        private_dir(&self.dir).map_err(LockError::Other)?;
        let p = self.dir.join("apply.lock");
        let f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&p)
            .map_err(|e| LockError::Other(io("cannot open the lock", e)))?;
        match f.try_lock() {
            Ok(()) => {
                let _ = f.set_len(0);
                let mut g = &f;
                let _ = writeln!(g, "{}", std::process::id());
                Ok(Lock { _file: f })
            }
            Err(fs::TryLockError::WouldBlock) => Err(LockError::Busy),
            Err(fs::TryLockError::Error(e)) => Err(LockError::Other(io("cannot take the lock", e))),
        }
    }

    /// [`Store::lock`], retrying while it is busy for up to `secs` seconds.
    pub fn lock_wait(&self, secs: u32) -> Result<Lock, LockError> {
        let mut left = secs * 10;
        loop {
            match self.lock() {
                Err(LockError::Busy) if left > 0 => {
                    left -= 1;
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                other => return other,
            }
        }
    }

    /// Every generation number, ascending.
    pub fn list(&self) -> Vec<u32> {
        let mut v: Vec<u32> = fs::read_dir(self.gens())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_string_lossy().parse().ok())
            .collect();
        v.sort_unstable();
        v
    }

    pub fn current(&self) -> Option<u32> {
        fs::read_to_string(self.dir.join("current"))
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    pub fn next_number(&self) -> u32 {
        self.list().last().map_or(1, |n| n + 1)
    }

    pub fn is_kept(&self, n: u32) -> bool {
        self.gen_dir(n).join("kept").exists()
    }

    pub fn mark_kept(&self, n: u32) -> Result<(), String> {
        write_atomic(&self.gen_dir(n).join("kept"), b"kept\n", 0o600)
    }

    /// Write the generation whole, then make it current.
    pub fn record(&self, g: &Generation) -> Result<(), String> {
        let tmp = self.gens().join(format!(".tmp-{:04}", g.number));
        let _ = fs::remove_dir_all(&tmp);
        private_dir(&tmp)?;
        let mut m = Table::new();
        m.insert("number".into(), Value::Integer(i64::from(g.number)));
        if let Some(p) = g.parent {
            m.insert("parent".into(), Value::Integer(i64::from(p)));
        }
        m.insert("at".into(), Value::Integer(g.at));
        m.insert("when".into(), Value::String(iso(g.at)));
        m.insert("kind".into(), Value::String(g.kind.clone()));
        m.insert("machine".into(), Value::String(g.machine.clone()));
        m.insert("author".into(), Value::String(g.author.clone()));
        m.insert("why".into(), Value::String(g.why.clone()));
        if let Some(r) = g.rollback_of {
            m.insert("rollback_of".into(), Value::Integer(i64::from(r)));
        }
        m.insert("plan_hash".into(), Value::String(g.plan_hash.clone()));
        m.insert(
            "files".into(),
            Value::Array(
                g.files
                    .iter()
                    .map(|(n, _)| Value::String(n.clone()))
                    .collect(),
            ),
        );
        let meta = toml::to_string(&m).map_err(|e| e.to_string())?;
        write_atomic(&tmp.join("meta.toml"), meta.as_bytes(), 0o600)?;
        write_atomic(&tmp.join("flynnos.toml"), g.master.as_bytes(), 0o600)?;
        for (n, t) in &g.files {
            write_atomic(&tmp.join(format!("{n}.toml")), t.as_bytes(), 0o600)?;
        }
        fs::rename(&tmp, self.gen_dir(g.number))
            .map_err(|e| io("cannot finish the generation", e))?;
        write_atomic(
            &self.dir.join("current"),
            format!("{}\n", g.number).as_bytes(),
            0o600,
        )
    }

    pub fn load(&self, n: u32) -> Result<Generation, String> {
        let d = self.gen_dir(n);
        let meta: Table = fs::read_to_string(d.join("meta.toml"))
            .map_err(|_| format!("there is no generation {n}"))?
            .parse()
            .map_err(|e| format!("generation {n} is damaged: {e}"))?;
        let s = |k: &str| {
            meta.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let i = |k: &str| meta.get(k).and_then(Value::as_integer);
        let names: Vec<String> = meta
            .get("files")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let mut files = Vec::new();
        for name in names {
            let t = fs::read_to_string(d.join(format!("{name}.toml")))
                .map_err(|e| io(&format!("generation {n} lacks {name}"), e))?;
            files.push((name, t));
        }
        Ok(Generation {
            number: n,
            parent: i("parent").map(|x| x as u32),
            at: i("at").unwrap_or(0),
            kind: s("kind"),
            machine: s("machine"),
            author: s("author"),
            why: s("why"),
            rollback_of: i("rollback_of").map(|x| x as u32),
            plan_hash: s("plan_hash"),
            master: fs::read_to_string(d.join("flynnos.toml"))
                .map_err(|e| io(&format!("generation {n} lacks its source"), e))?,
            files,
        })
    }

    /// Keep a copy of a `flynnos.toml` before a rollback replaces it.
    pub fn save_master_copy(&self, text: &str) -> Result<PathBuf, String> {
        self.save_copy("flynnos.toml", text.as_bytes())
    }

    /// Keep a copy of a file an apply, rollback or revert is about to replace
    /// (`saved/<name>.<unix time>`, 0600). Returns where it is.
    pub fn save_copy(&self, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
        private_dir(&self.dir.join("saved"))?;
        let p = self.dir.join("saved").join(format!("{name}.{}", now()));
        write_atomic(&p, bytes, 0o600)?;
        Ok(p)
    }

    pub fn pending(&self) -> Option<Pending> {
        let t: Table = fs::read_to_string(self.dir.join("pending-try.toml"))
            .ok()?
            .parse()
            .ok()?;
        let i = |k: &str| t.get(k).and_then(Value::as_integer);
        Some(Pending {
            generation: i("generation")? as u32,
            revert_to: i("revert_to")? as u32,
            deadline: i("deadline")?,
        })
    }

    pub fn set_pending(&self, p: &Pending) -> Result<(), String> {
        let text = format!(
            "generation = {}\nrevert_to = {}\ndeadline = {}\n",
            p.generation, p.revert_to, p.deadline
        );
        write_atomic(&self.dir.join("pending-try.toml"), text.as_bytes(), 0o600)
    }

    pub fn clear_pending(&self) {
        let _ = fs::remove_file(self.dir.join("pending-try.toml"));
    }
}

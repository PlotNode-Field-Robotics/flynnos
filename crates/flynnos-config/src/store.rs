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

/// Write `bytes` to `path` so a reader sees the old file or the new one,
/// never half: a temp file beside it, synced, then renamed over it. An
/// existing file keeps its permissions; a new one is `0644`.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty());
    let dir = dir.unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(|e| io(&format!("cannot create {}", dir.display()), e))?;
    let name = path
        .file_name()
        .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
    let tmp = dir.join(format!(".{name}.flynnos-tmp-{}", std::process::id()));
    let mode = fs::metadata(path).map_or(0o644, |m| m.permissions().mode() & 0o7777);
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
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

/// Held while a change is being made; released on drop.
#[derive(Debug)]
pub struct Lock(PathBuf);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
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

    pub fn lock(&self) -> Result<Lock, String> {
        fs::create_dir_all(&self.dir).map_err(|e| io("cannot create the state dir", e))?;
        let p = self.dir.join("apply.lock");
        match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(mut f) => {
                let _ = writeln!(f, "{}", std::process::id());
                Ok(Lock(p))
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(format!(
                "another flynnos change is running (or died: delete {} if you are sure)",
                p.display()
            )),
            Err(e) => Err(io("cannot take the lock", e)),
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
        write_atomic(&self.gen_dir(n).join("kept"), b"kept\n")
    }

    /// Write the generation whole, then make it current.
    pub fn record(&self, g: &Generation) -> Result<(), String> {
        let tmp = self.gens().join(format!(".tmp-{:04}", g.number));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).map_err(|e| io("cannot create the generation", e))?;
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
        fs::write(tmp.join("meta.toml"), meta).map_err(|e| io("cannot write meta", e))?;
        fs::write(tmp.join("flynnos.toml"), &g.master).map_err(|e| io("cannot write source", e))?;
        for (n, t) in &g.files {
            fs::write(tmp.join(format!("{n}.toml")), t).map_err(|e| io("cannot write file", e))?;
        }
        fs::rename(&tmp, self.gen_dir(g.number))
            .map_err(|e| io("cannot finish the generation", e))?;
        write_atomic(
            &self.dir.join("current"),
            format!("{}\n", g.number).as_bytes(),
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
        let p = self
            .dir
            .join("saved")
            .join(format!("flynnos.toml.{}", now()));
        write_atomic(&p, text.as_bytes())?;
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
        write_atomic(&self.dir.join("pending-try.toml"), text.as_bytes())
    }

    pub fn clear_pending(&self) {
        let _ = fs::remove_file(self.dir.join("pending-try.toml"));
    }
}

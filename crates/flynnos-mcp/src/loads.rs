//! Procedure loads (FT-177): which procedure version, by digest, each agent
//! and session loaded, kept beside the ledger so the record outlives a
//! restart.
//!
//! Two uses. Evidence: how often each digest is loaded and by whom (prune
//! counts, "was the review procedure loaded at all", which version was in
//! force when). And retractions: a session that loaded the version that was
//! current is told, once, when another version becomes current (or none is
//! live any more), the same way a changed ticket is retracted.
//!
//! The file is JSON lines, each `{"f":"procedure-loads/1","k":...}`:
//!
//! - `load`: one per agent, connection and digest (the first load).
//! - `seen`: one per session handle and digest, with whether it was the
//!   current version then.
//! - `told`: a session was told its digest is no longer current (`now` is
//!   the digest that is, or null).
//! - `sum`: totals per digest, written when the file is compacted.
//!
//! An unknown format or a line that does not parse is skipped. Past
//! [`MAX_FILE`] the file is compacted at open: the totals become `sum`
//! lines, `seen` and `told` lines older than [`KEEP_MS`] are dropped, and the
//! old file is kept once as `.1`.

use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The line format.
pub const FORMAT: &str = "procedure-loads/1";
/// The file name, beside the ledger.
pub const FILE: &str = "procedure-loads.jsonl";
/// Past this the file is compacted at open.
pub const MAX_FILE: u64 = 16 * 1024 * 1024;
/// How long `seen` and `told` lines are kept through a compaction.
pub const KEEP_MS: i64 = 30 * 24 * 3600 * 1000;
/// The most distinct agents kept per digest in memory.
const MAX_AGENTS: usize = 200;

/// Totals for one digest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DigestLoads {
    pub name: String,
    /// The `PRC-n` that holds it.
    pub id: String,
    /// Distinct agent and connection pairs that loaded it.
    pub loads: u64,
    pub first_ms: i64,
    pub last_ms: i64,
    /// Agent names, at most [`MAX_AGENTS`].
    pub agents: BTreeSet<String>,
}

/// One digest a session loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionLoad {
    pub name: String,
    pub id: String,
    pub digest: String,
    /// It was the current version when loaded (a pin of an old one is not
    /// retracted).
    pub was_current: bool,
    pub t: i64,
    /// What the session was last told is current (`Some(None)`: none).
    pub told: Option<Option<String>>,
}

#[derive(Default)]
struct State {
    digests: BTreeMap<String, DigestLoads>,
    /// (agent, conn, digest) already written.
    written: BTreeSet<(String, String, String)>,
    /// session handle -> digest -> load
    sessions: BTreeMap<String, BTreeMap<String, SessionLoad>>,
}

/// The load record. Without a file it keeps everything in memory.
pub struct Loads {
    path: Option<PathBuf>,
    st: Mutex<State>,
}

impl Default for Loads {
    fn default() -> Self {
        Loads::memory()
    }
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_owned()
}

impl Loads {
    /// In memory only (tests, a server with no data directory).
    pub fn memory() -> Self {
        Loads {
            path: None,
            st: Mutex::new(State::default()),
        }
    }

    /// Open (or start) the file at `path`, replaying it; compacts a file
    /// past [`MAX_FILE`]. `now` is for the compaction's age cut.
    pub fn open(path: &Path, now: i64) -> std::io::Result<Self> {
        let mut st = State::default();
        let mut size = 0;
        match std::fs::File::open(path) {
            Ok(f) => {
                size = f.metadata()?.len();
                for line in std::io::BufReader::new(f).lines() {
                    let Ok(line) = line else { break };
                    if let Ok(v) = serde_json::from_str::<Value>(&line) {
                        replay(&mut st, &v);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let me = Loads {
            path: Some(path.to_owned()),
            st: Mutex::new(st),
        };
        if size > MAX_FILE {
            me.compact(now)?;
        }
        Ok(me)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn append(&self, line: &Value) {
        let Some(p) = &self.path else { return };
        let r = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
            .and_then(|mut f| writeln!(f, "{line}"));
        // the record is evidence, not a gate: a full disk never fails a read
        let _ = r;
    }

    fn compact(&self, now: i64) -> std::io::Result<()> {
        let Some(p) = &self.path else { return Ok(()) };
        let st = self.lock();
        let tmp = p.with_extension("jsonl.tmp");
        {
            let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
            for (d, x) in &st.digests {
                writeln!(
                    f,
                    "{}",
                    json!({"f": FORMAT, "k": "sum", "digest": d, "name": x.name, "id": x.id,
                        "loads": x.loads, "first": x.first_ms, "last": x.last_ms,
                        "agents": x.agents})
                )?;
            }
            for (h, m) in &st.sessions {
                for l in m.values().filter(|l| now - l.t <= KEEP_MS) {
                    writeln!(f, "{}", seen_line(h, l))?;
                    if let Some(now_d) = &l.told {
                        writeln!(f, "{}", told_line(l.t, h, &l.digest, now_d.as_deref()))?;
                    }
                }
            }
            f.flush()?;
        }
        let _ = std::fs::rename(p, p.with_extension("jsonl.1"));
        std::fs::rename(&tmp, p)
    }

    /// A load by `agent` on connection `conn` (FT-177 evidence).
    pub fn loaded(&self, name: &str, id: &str, digest: &str, agent: &str, conn: &str, t: i64) {
        let line = json!({"f": FORMAT, "k": "load", "t": t, "name": name, "id": id,
            "digest": digest, "agent": agent, "conn": conn});
        let mut st = self.lock();
        if !st
            .written
            .insert((agent.to_owned(), conn.to_owned(), digest.to_owned()))
        {
            return;
        }
        replay(&mut st, &line);
        drop(st);
        self.append(&line);
    }

    /// Session `handle` read `digest` (first time only).
    pub fn seen(&self, handle: &str, name: &str, id: &str, digest: &str, current: bool, t: i64) {
        let l = SessionLoad {
            name: name.to_owned(),
            id: id.to_owned(),
            digest: digest.to_owned(),
            was_current: current,
            t,
            told: None,
        };
        let line = seen_line(handle, &l);
        let mut st = self.lock();
        let m = st.sessions.entry(handle.to_owned()).or_default();
        if m.contains_key(digest) {
            return;
        }
        m.insert(digest.to_owned(), l);
        drop(st);
        self.append(&line);
    }

    /// Session `handle` was told `digest` is no longer current; `now` is the
    /// one that is.
    pub fn told(&self, handle: &str, digest: &str, now: Option<&str>, t: i64) {
        let mut st = self.lock();
        let Some(l) = st.sessions.get_mut(handle).and_then(|m| m.get_mut(digest)) else {
            return;
        };
        l.told = Some(now.map(str::to_owned));
        drop(st);
        self.append(&told_line(t, handle, digest, now));
    }

    /// What session `handle` loaded.
    pub fn of_session(&self, handle: &str) -> Vec<SessionLoad> {
        self.lock()
            .sessions
            .get(handle)
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Totals for one digest.
    pub fn of_digest(&self, digest: &str) -> Option<DigestLoads> {
        self.lock().digests.get(digest).cloned()
    }
}

fn seen_line(handle: &str, l: &SessionLoad) -> Value {
    json!({"f": FORMAT, "k": "seen", "t": l.t, "s": handle, "name": l.name, "id": l.id,
        "digest": l.digest, "cur": l.was_current})
}

fn told_line(t: i64, handle: &str, digest: &str, now: Option<&str>) -> Value {
    json!({"f": FORMAT, "k": "told", "t": t, "s": handle, "digest": digest, "now": now})
}

fn replay(st: &mut State, v: &Value) {
    if v.get("f").and_then(Value::as_str) != Some(FORMAT) {
        return;
    }
    let t = v.get("t").and_then(Value::as_i64).unwrap_or(0);
    match v.get("k").and_then(Value::as_str) {
        Some("load") => {
            let d = s(v, "digest");
            let agent = s(v, "agent");
            st.written.insert((agent.clone(), s(v, "conn"), d.clone()));
            let e = st.digests.entry(d).or_insert_with(|| DigestLoads {
                first_ms: t,
                ..DigestLoads::default()
            });
            e.name = s(v, "name");
            e.id = s(v, "id");
            e.loads += 1;
            e.first_ms = e.first_ms.min(t);
            e.last_ms = e.last_ms.max(t);
            if e.agents.len() < MAX_AGENTS {
                e.agents.insert(agent);
            }
        }
        Some("sum") => {
            let e = st.digests.entry(s(v, "digest")).or_default();
            e.name = s(v, "name");
            e.id = s(v, "id");
            e.loads += v.get("loads").and_then(Value::as_u64).unwrap_or(0);
            let first = v.get("first").and_then(Value::as_i64).unwrap_or(0);
            e.first_ms = if e.first_ms == 0 {
                first
            } else {
                e.first_ms.min(first)
            };
            e.last_ms = e
                .last_ms
                .max(v.get("last").and_then(Value::as_i64).unwrap_or(0));
            for a in v
                .get("agents")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(a) = a.as_str()
                    && e.agents.len() < MAX_AGENTS
                {
                    e.agents.insert(a.to_owned());
                }
            }
        }
        Some("seen") => {
            let l = SessionLoad {
                name: s(v, "name"),
                id: s(v, "id"),
                digest: s(v, "digest"),
                was_current: v.get("cur").and_then(Value::as_bool).unwrap_or(false),
                t,
                told: None,
            };
            st.sessions
                .entry(s(v, "s"))
                .or_default()
                .entry(l.digest.clone())
                .or_insert(l);
        }
        Some("told") => {
            if let Some(l) = st
                .sessions
                .get_mut(&s(v, "s"))
                .and_then(|m| m.get_mut(&s(v, "digest")))
            {
                l.told = Some(v.get("now").and_then(Value::as_str).map(str::to_owned));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fm-loads-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn loads_survive_a_restart_and_count_once_per_connection() {
        let d = dir("restart");
        let p = d.join(FILE);
        let l = Loads::open(&p, 0).unwrap();
        l.loaded("orient", "PRC-1", "sha256:aa", "desk-a", "c1", 10);
        l.loaded("orient", "PRC-1", "sha256:aa", "desk-a", "c1", 11);
        l.loaded("orient", "PRC-1", "sha256:aa", "worker", "c2", 12);
        l.seen("s-1-ab", "orient", "PRC-1", "sha256:aa", true, 10);
        l.seen("s-1-ab", "orient", "PRC-1", "sha256:aa", true, 13);
        l.told("s-1-ab", "sha256:aa", Some("sha256:bb"), 20);
        drop(l);
        let l = Loads::open(&p, 0).unwrap();
        let x = l.of_digest("sha256:aa").unwrap();
        assert_eq!(x.loads, 2);
        assert_eq!((x.first_ms, x.last_ms), (10, 12));
        assert_eq!(x.agents.len(), 2);
        let s = l.of_session("s-1-ab");
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].t, 10);
        assert_eq!(s[0].told, Some(Some("sha256:bb".to_owned())));
        // the same load again after the restart is not a new one
        l.loaded("orient", "PRC-1", "sha256:aa", "desk-a", "c1", 30);
        assert_eq!(l.of_digest("sha256:aa").unwrap().loads, 2);
        // junk and other formats are skipped
        std::fs::OpenOptions::new()
            .append(true)
            .open(&p)
            .unwrap()
            .write_all(b"not json\n{\"f\":\"procedure-loads/9\",\"k\":\"load\"}\n")
            .unwrap();
        let l = Loads::open(&p, 0).unwrap();
        assert_eq!(l.of_digest("sha256:aa").unwrap().loads, 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn compaction_keeps_totals_and_recent_sessions() {
        let d = dir("compact");
        let p = d.join(FILE);
        let l = Loads::open(&p, 0).unwrap();
        l.loaded("orient", "PRC-1", "sha256:aa", "desk-a", "c1", 5);
        l.seen("old", "orient", "PRC-1", "sha256:aa", true, 5);
        l.seen("new", "orient", "PRC-1", "sha256:aa", true, KEEP_MS + 100);
        l.compact(KEEP_MS + 200).unwrap();
        drop(l);
        let l = Loads::open(&p, 0).unwrap();
        assert_eq!(l.of_digest("sha256:aa").unwrap().loads, 1);
        assert!(l.of_session("old").is_empty());
        assert_eq!(l.of_session("new").len(), 1);
        assert!(p.with_extension("jsonl.1").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn memory_only_keeps_no_file() {
        let l = Loads::memory();
        l.loaded("orient", "PRC-1", "sha256:aa", "a", "c", 1);
        assert_eq!(l.of_digest("sha256:aa").unwrap().loads, 1);
    }
}

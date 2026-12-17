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
//! An unknown format or a line that does not parse (not JSON, not UTF-8) is
//! skipped and the rest is read. Past [`MAX_FILE`] the file is compacted, at
//! open and when an append takes it past: the totals become `sum` lines
//! (with the agent and connection pairs, so a pair is still counted once),
//! sessions older than [`KEEP_MS`] are dropped from memory and file, and the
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
/// The most agent and connection pairs a `sum` line keeps per digest.
const MAX_PAIRS: usize = 4096;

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
    /// Recorded for this session because another session on the same
    /// connection loaded it (a skills-extension load has no handle): it
    /// earns this session a retraction, but never stands in for this
    /// session having loaded a version itself.
    pub inferred: bool,
}

#[derive(Default)]
struct State {
    digests: BTreeMap<String, DigestLoads>,
    /// (agent, conn, digest) already written.
    written: BTreeSet<(String, String, String)>,
    /// session handle -> digest -> load
    sessions: BTreeMap<String, BTreeMap<String, SessionLoad>>,
    /// Bytes in the file (as far as this process knows).
    size: u64,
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
                // bytes per line: a damaged line (bad UTF-8 too) is skipped
                // and the lines after it are still read
                for line in std::io::BufReader::new(f).split(b'\n') {
                    let line = line?;
                    if let Ok(v) = serde_json::from_slice::<Value>(&line) {
                        replay(&mut st, &v);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        st.size = size;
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

    /// Append one line; past [`MAX_FILE`] compact (`t` is the age cut's now).
    fn append(&self, line: &Value, t: i64) {
        let Some(p) = &self.path else { return };
        let text = format!("{line}\n");
        let r = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
            .and_then(|mut f| f.write_all(text.as_bytes()));
        // the record is evidence, not a gate: a full disk never fails a read
        if r.is_ok() {
            let big = {
                let mut st = self.lock();
                st.size += text.len() as u64;
                st.size > MAX_FILE
            };
            if big {
                let _ = self.compact(t);
            }
        }
    }

    fn compact(&self, now: i64) -> std::io::Result<()> {
        let Some(p) = &self.path else { return Ok(()) };
        let mut st = self.lock();
        // old sessions go from memory too, so it does not grow without end
        for m in st.sessions.values_mut() {
            m.retain(|_, l| now - l.t <= KEEP_MS);
        }
        st.sessions.retain(|_, m| !m.is_empty());
        let mut pairs: BTreeMap<&str, Vec<[&str; 2]>> = BTreeMap::new();
        for (a, c, d) in &st.written {
            let v = pairs.entry(d.as_str()).or_default();
            if v.len() < MAX_PAIRS {
                v.push([a.as_str(), c.as_str()]);
            }
        }
        let tmp = p.with_extension("jsonl.tmp");
        let mut size = 0u64;
        {
            let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
            let mut put = |v: Value| -> std::io::Result<()> {
                let t = format!("{v}\n");
                size += t.len() as u64;
                f.write_all(t.as_bytes())
            };
            for (d, x) in &st.digests {
                put(
                    json!({"f": FORMAT, "k": "sum", "digest": d, "name": x.name, "id": x.id,
                    "loads": x.loads, "first": x.first_ms, "last": x.last_ms,
                    "agents": x.agents, "pairs": pairs.get(d.as_str())}),
                )?;
            }
            for (h, m) in &st.sessions {
                for l in m.values() {
                    put(seen_line(h, l))?;
                    if let Some(now_d) = &l.told {
                        put(told_line(l.t, h, &l.digest, now_d.as_deref()))?;
                    }
                }
            }
            f.flush()?;
        }
        let _ = std::fs::rename(p, p.with_extension("jsonl.1"));
        std::fs::rename(&tmp, p)?;
        st.size = size;
        Ok(())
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
        self.append(&line, t);
    }

    /// Session `handle` read `digest` (first time only).
    pub fn seen(&self, handle: &str, name: &str, id: &str, digest: &str, current: bool, t: i64) {
        self.seen_as(handle, name, id, digest, current, t, false);
    }

    /// [`Loads::seen`] for a load by another session on the same connection
    /// ([`SessionLoad::inferred`]).
    pub fn seen_inferred(&self, handle: &str, name: &str, id: &str, digest: &str, t: i64) {
        self.seen_as(handle, name, id, digest, true, t, true);
    }

    #[allow(clippy::too_many_arguments)]
    fn seen_as(
        &self,
        handle: &str,
        name: &str,
        id: &str,
        digest: &str,
        current: bool,
        t: i64,
        inferred: bool,
    ) {
        let l = SessionLoad {
            name: name.to_owned(),
            id: id.to_owned(),
            digest: digest.to_owned(),
            was_current: current,
            t,
            told: None,
            inferred,
        };
        let line = seen_line(handle, &l);
        let mut st = self.lock();
        let m = st.sessions.entry(handle.to_owned()).or_default();
        // first load only; a direct load replaces an inferred one
        if m.get(digest).is_some_and(|x| !x.inferred || inferred) {
            return;
        }
        m.insert(digest.to_owned(), l);
        drop(st);
        self.append(&line, t);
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
        self.append(&told_line(t, handle, digest, now), t);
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
    let mut v = json!({"f": FORMAT, "k": "seen", "t": l.t, "s": handle, "name": l.name,
        "id": l.id, "digest": l.digest, "cur": l.was_current});
    if l.inferred {
        v["inf"] = json!(true);
    }
    v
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
            let d = s(v, "digest");
            for p in v
                .get("pairs")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let (Some(a), Some(c)) = (p[0].as_str(), p[1].as_str()) {
                    st.written.insert((a.to_owned(), c.to_owned(), d.clone()));
                }
            }
            let e = st.digests.entry(d).or_default();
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
                inferred: v.get("inf").and_then(Value::as_bool).unwrap_or(false),
            };
            let m = st.sessions.entry(s(v, "s")).or_default();
            if m.get(&l.digest).is_none_or(|x| x.inferred && !l.inferred) {
                m.insert(l.digest.clone(), l);
            }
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
        // the pair is kept in the sum line: the same load is still not new
        l.loaded(
            "orient",
            "PRC-1",
            "sha256:aa",
            "desk-a",
            "c1",
            KEEP_MS + 300,
        );
        assert_eq!(l.of_digest("sha256:aa").unwrap().loads, 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_damaged_line_is_skipped_and_the_rest_is_read() {
        let d = dir("damaged");
        let p = d.join(FILE);
        let mut bytes = b"\xff\xfe not utf-8\n".to_vec();
        bytes.extend_from_slice(
            format!(
                "{}\n",
                json!({"f": FORMAT, "k": "load", "t": 1, "name": "orient", "id": "PRC-1",
                    "digest": "sha256:aa", "agent": "a", "conn": "c"})
            )
            .as_bytes(),
        );
        std::fs::write(&p, bytes).unwrap();
        let l = Loads::open(&p, 0).unwrap();
        assert_eq!(l.of_digest("sha256:aa").unwrap().loads, 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_append_past_the_cap_compacts() {
        let d = dir("cap");
        let p = d.join(FILE);
        // a file just under the cap: one more line takes it past
        let pad = format!("{}\n", "x".repeat(1023));
        let mut f = std::fs::File::create(&p).unwrap();
        for _ in 0..(MAX_FILE / 1024) {
            f.write_all(pad.as_bytes()).unwrap();
        }
        drop(f);
        let l = Loads::open(&p, 0).unwrap();
        l.seen("s", "orient", "PRC-1", "sha256:aa", true, 1);
        assert!(std::fs::metadata(&p).unwrap().len() < 4096);
        assert_eq!(l.of_session("s").len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_inferred_load_is_kept_apart_and_a_direct_one_replaces_it() {
        let d = dir("inferred");
        let p = d.join(FILE);
        let l = Loads::open(&p, 0).unwrap();
        l.seen_inferred("s", "orient", "PRC-1", "sha256:aa", 1);
        assert!(l.of_session("s")[0].inferred);
        l.seen_inferred("s", "orient", "PRC-1", "sha256:aa", 2);
        l.seen("s", "orient", "PRC-1", "sha256:aa", true, 3);
        assert!(!l.of_session("s")[0].inferred);
        drop(l);
        let l = Loads::open(&p, 0).unwrap();
        let s = l.of_session("s");
        assert_eq!(s.len(), 1);
        assert!(!s[0].inferred);
        assert_eq!(s[0].t, 3);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn memory_only_keeps_no_file() {
        let l = Loads::memory();
        l.loaded("orient", "PRC-1", "sha256:aa", "a", "c", 1);
        assert_eq!(l.of_digest("sha256:aa").unwrap().loads, 1);
    }
}

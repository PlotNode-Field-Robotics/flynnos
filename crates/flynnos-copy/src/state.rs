//! The state file: what the importer wrote, so a later run can tell "the
//! record is unchanged since my write" from "someone else changed it".

use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;

pub const FORMAT: &str = "import-state/1";

/// What the importer last knew of one record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    /// `v:N`, the version after the importer's last write.
    pub v: String,
    /// Words files: how many parts are attached.
    pub parts: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub records: BTreeMap<String, Entry>,
    /// `LinkWant::id` of every link the importer added.
    pub links: BTreeSet<String>,
}

impl State {
    pub fn load(path: &Path) -> io::Result<State> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(State::default()),
            Err(e) => return Err(e),
        };
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "state file is not valid");
        let v: Value = serde_json::from_str(&text).map_err(|_| bad())?;
        if v["format"] != FORMAT {
            return Err(bad());
        }
        let mut s = State::default();
        for (k, e) in v["records"].as_object().ok_or_else(bad)? {
            s.records.insert(
                k.clone(),
                Entry {
                    id: e["id"].as_str().ok_or_else(bad)?.to_string(),
                    v: e["v"].as_str().ok_or_else(bad)?.to_string(),
                    parts: e["parts"].as_u64().unwrap_or(0) as u32,
                },
            );
        }
        for l in v["links"].as_array().ok_or_else(bad)? {
            s.links.insert(l.as_str().ok_or_else(bad)?.to_string());
        }
        Ok(s)
    }

    pub fn to_json(&self) -> Value {
        let mut recs = Map::new();
        for (k, e) in &self.records {
            recs.insert(k.clone(), json!({"id": e.id, "v": e.v, "parts": e.parts}));
        }
        json!({"format": FORMAT, "records": recs, "links": self.links})
    }

    /// Write atomically (temp file, then rename).
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(&self.to_json())?)?;
        std::fs::rename(&tmp, path)
    }
}

// ------------------------------------------------------------ the copy

/// Format of the copy's state file.
pub const COPY_FORMAT: &str = "copy-state/1";
/// Format of `last.json`.
pub const LAST_FORMAT: &str = "copy-last/1";

/// What the nightly copy last pushed: the git blob id of every owned path
/// as it stood in the commit the copy last saw on the remote. A different
/// blob on the remote later means someone edited that path by hand.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CopyState {
    pub blobs: BTreeMap<String, String>,
    /// The marker of the last run that finished.
    pub marker: String,
}

fn is_hex_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64)
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl CopyState {
    pub fn load(path: &Path) -> io::Result<CopyState> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(CopyState::default()),
            Err(e) => return Err(e),
        };
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "state file is not valid");
        let v: Value = serde_json::from_str(&text).map_err(|_| bad())?;
        if v["format"] != COPY_FORMAT {
            return Err(bad());
        }
        let mut s = CopyState {
            marker: v["marker"].as_str().unwrap_or("").to_string(),
            ..CopyState::default()
        };
        for (k, b) in v["blobs"].as_object().ok_or_else(bad)? {
            let b = b.as_str().filter(|b| is_hex_id(b)).ok_or_else(bad)?;
            s.blobs.insert(k.clone(), b.to_string());
        }
        Ok(s)
    }

    pub fn to_json(&self) -> Value {
        json!({"format": COPY_FORMAT, "marker": self.marker, "blobs": self.blobs})
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_atomic(path, &serde_json::to_string_pretty(&self.to_json())?)
    }
}

/// Write `text` to `path` through a temp file in the same directory.
pub fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// The file that keeps the last write run that finished cleanly. A later
/// failed or verify run replaces `last.json`, never this.
pub const LAST_GOOD_FILE: &str = "last-good.json";

/// `last.json`: how the last run went. Counts and a class, never contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastRun {
    /// `ok`, `busy`, `hand_edit`, `content_diff`, `failed`.
    pub status: String,
    pub mode: String,
    pub marker: String,
    /// Counts by name.
    pub counts: BTreeMap<String, u64>,
    /// The error class (a short fixed word), when there was one.
    pub error: Option<String>,
    /// Seconds since the epoch.
    pub at: u64,
}

impl LastRun {
    pub fn to_json(&self) -> Value {
        json!({"format": LAST_FORMAT, "status": self.status, "mode": self.mode,
               "marker": self.marker, "counts": self.counts, "error": self.error, "at": self.at})
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_atomic(path, &serde_json::to_string_pretty(&self.to_json())?)
    }

    /// The record at `path`, without its counts; `None` when there is no file.
    pub fn load(path: &Path) -> io::Result<Option<LastRun>> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "last run file is not valid");
        let v: Value = serde_json::from_str(&text).map_err(|_| bad())?;
        if v["format"] != LAST_FORMAT {
            return Err(bad());
        }
        let text_of = |k: &str| v[k].as_str().map(str::to_string);
        Ok(Some(LastRun {
            status: text_of("status").ok_or_else(bad)?,
            mode: text_of("mode").ok_or_else(bad)?,
            marker: text_of("marker").unwrap_or_default(),
            counts: BTreeMap::new(),
            error: text_of("error"),
            at: v["at"].as_u64().ok_or_else(bad)?,
        }))
    }
}

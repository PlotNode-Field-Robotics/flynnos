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

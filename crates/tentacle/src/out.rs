//! JSON Lines output: the local warn-mode log (`<log_dir>/would-have.jsonl`,
//! rotated) and the `--out` file of the Proving Ground hook.
//!
//! Each line is one object tagged by `kind`:
//!
//! ```text
//! {"kind":"event","event":{...kora_core::Event...}}
//! {"kind":"would_have","would_have":{...kora_core::WouldHave...}}
//! {"kind":"heartbeat","heartbeat":{...kora_core::Heartbeat...}}
//! ```

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use kora_core::{Event, Heartbeat, WouldHave};
use serde::Serialize;

/// One output line.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Line<'a> {
    /// An event.
    Event {
        /// The event.
        event: &'a Event,
    },
    /// A plan it would have run.
    WouldHave {
        /// The plan.
        would_have: &'a WouldHave,
    },
    /// A heartbeat.
    Heartbeat {
        /// The heartbeat.
        heartbeat: &'a Heartbeat,
    },
}

/// A JSONL file, flushed after every line, rotated to `<name>.1` past
/// `max_bytes` (0: never).
pub struct Jsonl {
    path: PathBuf,
    file: Option<BufWriter<File>>,
    bytes: u64,
    max_bytes: u64,
}

impl Jsonl {
    /// Open for appending (creating the directory if needed).
    pub fn open(path: &Path, max_bytes: u64) -> Result<Jsonl, String> {
        if let Some(d) = path.parent()
            && !d.as_os_str().is_empty()
        {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {}", d.display(), e.kind()))?;
        }
        let mut j = Jsonl {
            path: path.to_path_buf(),
            file: None,
            bytes: 0,
            max_bytes,
        };
        j.reopen()?;
        Ok(j)
    }

    fn reopen(&mut self) -> Result<(), String> {
        let mut o = std::fs::OpenOptions::new();
        o.append(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o640);
        }
        let f = o
            .open(&self.path)
            .map_err(|e| format!("{}: {}", self.path.display(), e.kind()))?;
        self.bytes = f.metadata().map(|m| m.len()).unwrap_or(0);
        self.file = Some(BufWriter::new(f));
        Ok(())
    }

    /// Write one line.
    pub fn write(&mut self, line: &Line<'_>) -> Result<(), String> {
        let mut text = serde_json::to_vec(line).map_err(|_| "cannot encode a line".to_string())?;
        text.push(b'\n');
        if self.max_bytes > 0 && self.bytes + text.len() as u64 > self.max_bytes {
            self.file = None;
            let old = self.path.with_extension("jsonl.1");
            let _ = std::fs::rename(&self.path, old);
            self.reopen()?;
        }
        let f = self.file.as_mut().ok_or("output closed")?;
        f.write_all(&text)
            .and_then(|()| f.flush())
            .map_err(|e| format!("{}: {}", self.path.display(), e.kind()))?;
        self.bytes += text.len() as u64;
        Ok(())
    }
}

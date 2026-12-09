//! Recording a config change in the ledger (RL-47: one recorded change
//! through TRON).
//!
//! The record is made BEFORE any file is written. If it cannot be made
//! (the service is down, the socket refuses us), nothing is written. A
//! failure after the record is followed by a second record saying so.
//!
//! What goes in the record: who, why, which machine, the plan hash, the
//! generation number, which files and which setting NAMES changed with what
//! each needs. Never a value: a setting's old and new values stay out of the
//! ledger, so a secret-looking one could never land there (RL-51).
//!
//! The channel is flynnosd's owner socket (`<data>/disc.seg.mcp/owner.sock`),
//! the same one `flynnosd owner` uses: it takes local root only, and `flynnos
//! apply` runs as root on ARCADE because it writes /etc/flynnos. The ledger
//! shows the writer as the owner CLI channel, so the real person or agent
//! (`sudo`'s user) is written into the record text itself.

use serde_json::{Value, json};
use std::fmt::Debug;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

/// The longest summary a checkpoint takes.
const SUMMARY_MAX: usize = 300;
/// How many `done` lines, and how long each, a checkpoint takes.
const DONE_MAX: usize = 20;
const DONE_LEN: usize = 200;
/// The longest reply read from the socket.
const MAX_REPLY: u64 = 1 << 20;
const IO_TIMEOUT: Duration = Duration::from_secs(10);

/// One generated file in a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub component: String,
    pub path: String,
    pub changed: bool,
}

/// What the ledger is told about one change. No values, ever.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// `apply`, `rollback`, `migrate` or `migrate-undo`.
    pub kind: String,
    pub machine: String,
    pub author: String,
    pub why: String,
    /// The generation about to be recorded, when there is one.
    pub generation: Option<u32>,
    pub plan_hash: String,
    pub files: Vec<FileChange>,
    /// `component.key (IMPACT)` for each changed setting: names only.
    pub settings: Vec<String>,
    /// Set on the follow-up record when the write did not finish.
    pub failed: Option<String>,
}

/// Where a change gets recorded. Tests use their own.
pub trait Recorder: Debug + Send + Sync {
    /// Record the change; the answer is the new record's id(s).
    fn record(&self, c: &Change) -> Result<String, String>;
}

fn clip(s: &str, max: usize) -> String {
    let one_line: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if one_line.chars().count() <= max {
        one_line
    } else {
        format!("{}...", one_line.chars().take(max - 3).collect::<String>())
    }
}

/// The ops that write the record: one checkpoint.
pub fn checkpoint_ops(c: &Change) -> Value {
    let what = match &c.failed {
        None => format!("config {} on {}", c.kind, c.machine),
        Some(_) => format!("config {} on {} FAILED", c.kind, c.machine),
    };
    let summary = clip(&format!("{what} by {}: {}", c.author, c.why), SUMMARY_MAX);
    let mut done: Vec<String> = Vec::new();
    if let Some(n) = c.generation {
        done.push(format!("generation {n}, plan {}", c.plan_hash));
    } else {
        done.push(format!("plan {}", c.plan_hash));
    }
    if let Some(why) = &c.failed {
        done.push(format!("not written: {why}"));
    }
    for f in &c.files {
        done.push(format!(
            "{} {} ({})",
            f.component,
            f.path,
            if f.changed { "changed" } else { "same" }
        ));
    }
    let room = DONE_MAX.saturating_sub(done.len());
    if c.settings.len() <= room {
        done.extend(c.settings.iter().cloned());
    } else if room > 0 {
        done.extend(c.settings.iter().take(room - 1).cloned());
        done.push(format!(
            "and {} more settings",
            c.settings.len() - (room - 1)
        ));
    }
    let done: Vec<String> = done
        .iter()
        .take(DONE_MAX)
        .map(|s| clip(s, DONE_LEN))
        .collect();
    json!([{
        "op": "create",
        "kind": "checkpoint",
        "fields": {
            "summary": summary,
            "done": done,
            "by_kind": "mechanical",
        }
    }])
}

/// Records through flynnosd's owner socket (local root only).
#[derive(Clone, Debug)]
pub struct OwnerSocket {
    /// The service's data dir (the ledger's folder).
    pub data: PathBuf,
}

impl Recorder for OwnerSocket {
    fn record(&self, c: &Change) -> Result<String, String> {
        let sock = flynnosd::owner::socket_path(&self.data);
        let stream = UnixStream::connect(&sock).map_err(|e| {
            format!(
                "cannot reach the ledger service at {} ({e}); is flynnosd running, and are you root?",
                sock.display()
            )
        })?;
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        let req = json!({ "ops": checkpoint_ops(c) });
        let mut w = &stream;
        writeln!(w, "{req}").map_err(|e| format!("cannot send the record: {e}"))?;
        let mut line = String::new();
        BufReader::new((&stream).take(MAX_REPLY))
            .read_line(&mut line)
            .map_err(|e| format!("no answer from the ledger service: {e}"))?;
        let v: Value = serde_json::from_str(line.trim())
            .map_err(|_| "the ledger service's answer was not JSON".to_string())?;
        if v.get("ok") == Some(&Value::Bool(true)) {
            let ids: Vec<&str> = v["created"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            Ok(ids.join(","))
        } else {
            Err(format!(
                "the ledger refused the record: {}",
                v["message"].as_str().unwrap_or("no reason given")
            ))
        }
    }
}

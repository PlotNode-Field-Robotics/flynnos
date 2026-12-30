//! `memory_breakdown` of `get @system` (FT-1913): this process's memory, the
//! allocator's, and what each big holder has in it.
//!
//! The process and allocator figures are read on every call. The holders are
//! counted by walking the ledger and the read model, so that count is kept
//! and taken again only when it is older than [`SAMPLE_MS`].
//!
//! Byte figures of holders are the size of the text they keep, not of the
//! memory that holds it: a parsed JSON tree takes several times its text.

use flynnos_items::model::View;
use serde_json::{Value, json};
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

use super::Core;

/// How old the holder count may be before it is taken again.
pub const SAMPLE_MS: u128 = 5 * 60 * 1000;

/// The last holder count of one service, shared by its clients.
pub(crate) type Sample = Arc<Mutex<Option<(Instant, Value)>>>;

type CacheRef = Weak<Mutex<Option<Arc<crate::recall::index::Index>>>>;

/// Every `recall` cache made in this process: each holds its own copy of the
/// search index.
static INDEXES: Mutex<Vec<CacheRef>> = Mutex::new(Vec::new());

/// Remember a new `recall` cache, so its index is counted.
pub(super) fn register(cache: &crate::recall::Cache) {
    let mut all = INDEXES.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|w| w.strong_count() > 0);
    all.push(Arc::downgrade(cache));
}

/// Counts the bytes written to it and keeps none.
struct Count(u64);

impl Write for Count {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0 += b.len() as u64;
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The length of a value as JSON text, without building the text.
macro_rules! json_len {
    ($v:expr) => {{
        let mut c = Count(0);
        // a counter never fails, and these values always serialise
        let _ = serde_json::to_writer(&mut c, $v);
        c.0
    }};
}

fn holder(count: usize, bytes: u64) -> Value {
    json!({"count": count, "bytes": bytes})
}

/// What the ledger and the read model hold. Walks all of them.
fn holders(v: &View, s: &disc::State) -> Value {
    let payload: u64 = s.records().iter().map(|r| r.payload.len() as u64).sum();
    let mut journal = 0;
    let mut keys = 0;
    for j in v.journal.values() {
        journal += json_len!(&j.blob);
        keys += usize::from(j.blob.get("key").is_some());
    }
    let actions: u64 = v.device_actions.values().map(|a| json_len!(&a.rec)).sum();
    let (mut fields, mut history) = (0, 0);
    let (mut articles, mut article_bytes) = (0, 0);
    for i in v.items.values() {
        let n = json_len!(&i.fields);
        fields += n;
        history += i.history.len();
        if i.kind == "article" {
            articles += 1;
            article_bytes += n;
        }
    }
    let comments = v.comments.values().map(Vec::len).sum();
    let comment_bytes = v
        .comments
        .values()
        .flatten()
        .map(|c| c.body.len() as u64)
        .sum();
    json!({
        "ledger_records": holder(s.records().len(), payload),
        "journal_entries": holder(v.journal.len(), journal),
        "device_actions": holder(v.device_actions.len(), actions),
        "items": holder(v.items.len(), fields),
        "item_history_entries": {"count": history},
        "comments": holder(comments, comment_bytes),
        "articles": holder(articles, article_bytes),
        "idempotency_keys": {"count": keys},
    })
}

/// Kora's files in `dir`: what she reads into memory when she starts.
fn kora_files(dir: &Path) -> Value {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Value::Null;
    };
    let (mut n, mut bytes) = (0, 0);
    for m in entries.filter_map(|e| e.ok()?.metadata().ok()) {
        if m.is_file() {
            n += 1;
            bytes += m.len();
        }
    }
    holder(n, bytes)
}

/// The search index copies built in this process now.
fn search_index() -> Value {
    let caches: Vec<_> = INDEXES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter_map(Weak::upgrade)
        .collect();
    let (mut copies, mut passages, mut bytes) = (0, 0, 0);
    for c in caches {
        // a build holds the cache's lock: never wait for one
        let Ok(index) = c.try_lock().map(|i| i.clone()) else {
            continue;
        };
        if let Some(i) = index {
            copies += 1;
            passages += i.passages.len();
            bytes += i.passages.iter().map(|p| p.text.len() as u64).sum::<u64>();
        }
    }
    json!({"copies": copies, "passages": passages, "text_bytes": bytes})
}

impl<S: disc::Store> Core<S> {
    pub(super) fn memory_breakdown(&self) -> Value {
        let mut last = self.memory_sample.lock().unwrap_or_else(|e| e.into_inner());
        let (at, held) = match &*last {
            Some((at, held)) if at.elapsed().as_millis() < SAMPLE_MS => (*at, held.clone()),
            _ => {
                let held = self.store.read_chain(holders);
                let at = Instant::now();
                *last = Some((at, held.clone()));
                (at, held)
            }
        };
        drop(last);
        let threads = recognizer::memory::thread_names();
        // the scrubber keeps one set of pattern caches on each of these
        let scrubber = threads.map(|t| {
            let sets = t.iter().filter(|n| n.starts_with("scrub")).count();
            json!({"cache_sets": sets})
        });
        json!({
            "process": recognizer::memory::ProcessMemory::of_this_process().map(|m| m.json()),
            "allocator": recognizer::memory::allocator(),
            "holders": held,
            "holders_age_s": at.elapsed().as_secs(),
            "scrubber": scrubber,
            "search_index": search_index(),
            "kora_files": self
                .planned_dir
                .as_deref()
                .and_then(Path::parent)
                .map(kora_files),
        })
    }
}

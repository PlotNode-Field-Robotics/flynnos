//! `memory_breakdown` of `get @system` (FT-1913): this process's memory, the
//! allocator's, and what each big holder has in it.
//!
//! The process and allocator figures are read on every call. The holders are
//! counted by walking the ledger and the read model, so that count is kept
//! and taken again only when it is older than [`SAMPLE_MS`].
//!
//! A holder's `bytes` are the size of the text it keeps. Its `heap_bytes` are
//! an estimate of the memory that holds it (`heap.rs`): a parsed JSON tree
//! takes several times its text. Resident memory less all `heap_bytes` is
//! `unexplained_bytes`.

use flynnos_items::model::{Comment, DeviceActionState, ItemState, JournalRec, View};
use serde_json::{Value, json};
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

mod heap;

use super::Core;

/// How old the holder count may be before it is taken again.
pub const SAMPLE_MS: u128 = 5 * 60 * 1000;

/// The last holder count of one service, shared by its clients.
pub(crate) type Sample = Arc<Mutex<Option<(Instant, Value)>>>;

type CacheRef = Weak<Mutex<Option<crate::recall::index::Index>>>;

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

fn holder(count: usize, bytes: u64, heap: u64) -> Value {
    json!({"count": count, "bytes": bytes, "heap_bytes": heap})
}

/// What the ledger and the read model hold. Walks all of them.
///
/// `articles` is a part of `items` and their history; `other_view` is the rest
/// of the read model. So every `heap_bytes` but that of `articles` adds up.
pub fn holders(v: &View, s: &disc::State) -> Value {
    let payload: u64 = s.records().iter().map(|r| r.payload.len() as u64).sum();

    let (mut journal, mut journal_heap) = (0, heap::btree::<(u64, JournalRec)>(v.journal.len()));
    // The idempotency index is private to the kernel: it is worked out from
    // the journal it is built from, `(agent, key) -> (hash, receipt)`.
    let (mut keys, mut key_bytes, mut key_heap) = (0, 0, 0);
    for j in v.journal.values() {
        journal += j.blob.text_len() as u64;
        journal_heap += j
            .blob
            .tree()
            .map_or_else(|| heap::owned(j.blob.text_len()), heap::value)
            + heap::meta(&j.meta)
            + heap::btree::<(u64, u32)>(j.touched.len());
        if let Some(key) = j.blob.str("key").as_deref() {
            let hash = j.blob.str("hash").unwrap_or_default();
            keys += 1;
            for t in [j.meta.agent.as_str(), key, &hash] {
                key_bytes += t.len() as u64;
                key_heap += heap::owned(t.len());
            }
        }
    }
    key_heap += heap::btree::<((String, String), (String, u64))>(keys);

    let (mut actions, mut action_heap) = (
        0,
        heap::btree::<(u64, DeviceActionState)>(v.device_actions.len()),
    );
    // only the newest rows keep their long texts (`DEVICE_FULL`)
    for a in v.device_actions.values() {
        action_heap += heap::device_row(&a.rec) + heap::meta(&a.meta);
        if a.trimmed() {
            actions += heap::row_text(&a.rec);
        } else if let Ok(full) = a.full_rec(s) {
            actions += json_len!(&full);
            action_heap += heap::device_texts(&full);
        }
    }

    let (mut fields, mut item_heap) = (0, heap::btree::<(u64, ItemState)>(v.items.len()));
    let (mut history, mut history_bytes, mut history_heap) = (0, 0, 0);
    let (mut articles, mut article_bytes, mut article_heap) = (0, 0, 0);
    for i in v.items.values() {
        let n = json_len!(&i.fields);
        let own = heap::item(i);
        let past = heap::history(&i.history);
        fields += n;
        item_heap += own;
        history += i.history.len();
        history_bytes += i.history.iter().map(|h| json_len!(&h.ev)).sum::<u64>();
        history_heap += past;
        if i.kind == "article" {
            articles += 1;
            article_bytes += n;
            article_heap += own + past;
        }
    }

    let comments = v.comments.values().map(Vec::len).sum();
    let mut comment_bytes = 0;
    let mut comment_heap = heap::btree::<(u64, Vec<Comment>)>(v.comments.len());
    for c in v.comments.values() {
        comment_heap += heap::owned(c.capacity() * std::mem::size_of::<Comment>());
        for c in c {
            comment_bytes += c.body.len() as u64;
            comment_heap += heap::owned(c.body.capacity()) + heap::meta(&c.meta);
        }
    }

    json!({
        "ledger_records": holder(s.records().len(), payload, s.heap_bytes()),
        "journal_entries": holder(v.journal.len(), journal, journal_heap),
        "device_actions": holder(v.device_actions.len(), actions, action_heap),
        "items": holder(v.items.len(), fields, item_heap),
        "item_history_entries": holder(history, history_bytes, history_heap),
        "comments": holder(comments, comment_bytes, comment_heap),
        "articles": holder(articles, article_bytes, article_heap),
        "idempotency_keys": holder(keys, key_bytes, key_heap),
        "other_view": {"heap_bytes": heap::rest_of_view(v)},
    })
}

/// The heap the holders are estimated to take, `articles` counted once.
fn accounted(held: &Value) -> u64 {
    held.as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| name.as_str() != "articles")
        .filter_map(|(_, h)| h["heap_bytes"].as_u64())
        .sum()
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
    json!({"count": n, "bytes": bytes})
}

/// The search index copies built in this process now. It keeps no text of its
/// own (the read model has it), so `heap_bytes` is the index's own count.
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
        let Ok(index) = c.try_lock() else {
            continue;
        };
        if let Some(i) = index.as_ref() {
            copies += 1;
            passages += i.passages.len();
            bytes += i.bytes() as u64;
        }
    }
    json!({"copies": copies, "passages": passages, "heap_bytes": bytes})
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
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
        let process = recognizer::memory::ProcessMemory::of_this_process();
        let search = search_index();
        let accounted = accounted(&held) + search["heap_bytes"].as_u64().unwrap_or(0);
        let unexplained = process
            .and_then(|m| m.resident)
            .map(|r| r as i64 - accounted as i64);
        json!({
            "process": process.map(|m| m.json()),
            "allocator": recognizer::memory::allocator(),
            "holders": held,
            "holders_age_s": at.elapsed().as_secs(),
            "accounted_heap_bytes": accounted,
            "unexplained_bytes": unexplained,
            "scrubber": {"cache_sets": kora_core::scrub::cache_sets()},
            "search_index": search,
            "kora_files": self
                .planned_dir
                .as_deref()
                .and_then(Path::parent)
                .map(kora_files),
        })
    }
}

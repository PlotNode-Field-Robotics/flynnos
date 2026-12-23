//! What the explain feature keeps on ARCADE: one entry per incident id
//! (the cache, so an incident is explained once), and the count of model
//! calls made today (the rate limit survives a restart). One small JSON
//! file next to Kora's other records; written atomically.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::files;

/// What the Portal shows beside the line.
pub const LABEL: &str = "AI-written and unverified";

/// Most entries kept (the oldest go first).
pub const MAX_ENTRIES: usize = 2000;

/// How an explanation turned out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// The model's answer passed the shield.
    Ok,
    /// Nothing is shown: the shield dropped the answer, or the leak check
    /// refused to send. Kept so the incident is not tried again.
    Dropped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub status: Status,
    /// The explanation, names restored (on ARCADE only). Empty if dropped.
    #[serde(default)]
    pub text: String,
    /// Why it was dropped (the shield's reason, never the model's words).
    #[serde(default)]
    pub reason: String,
    pub model: String,
    pub at_ms: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    entries: BTreeMap<String, Entry>,
    /// The day `calls` counts.
    #[serde(default)]
    day: String,
    #[serde(default)]
    calls: u32,
}

#[derive(Debug, Default)]
struct Inner {
    saved: Saved,
    /// No model call before this time (after a failure). Memory only.
    pause_until_ms: i64,
    /// When each reason class was last logged. Memory only.
    warned: BTreeMap<String, i64>,
}

#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    inner: Mutex<Inner>,
}

impl Store {
    pub fn open(dir: &Path) -> Store {
        let path = dir.join("explain.json");
        let saved: Saved = files::read_capped(&path, 16 << 20)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Store {
            path,
            inner: Mutex::new(Inner {
                saved,
                pause_until_ms: 0,
                warned: BTreeMap::new(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, g: &Inner) {
        if let Ok(b) = serde_json::to_vec(&g.saved) {
            let _ = files::write_atomic(&self.path, &b);
        }
    }

    pub fn has(&self, incident: &str) -> bool {
        self.lock().saved.entries.contains_key(incident)
    }

    pub fn entry(&self, incident: &str) -> Option<Entry> {
        self.lock().saved.entries.get(incident).cloned()
    }

    /// The `explain` field the Portal views carry: `null` when there is no
    /// shown explanation.
    pub fn view(&self, incident: &str) -> Value {
        match self.entry(incident) {
            Some(e) if e.status == Status::Ok => json!({
                "text": e.text,
                "label": LABEL,
                "ai": true,
                "verified": false,
                "model": e.model,
                "at_ms": e.at_ms,
            }),
            _ => Value::Null,
        }
    }

    pub fn put(&self, incident: &str, e: Entry) {
        let mut g = self.lock();
        g.saved.entries.insert(incident.to_string(), e);
        while g.saved.entries.len() > MAX_ENTRIES {
            let oldest = g
                .saved
                .entries
                .iter()
                .min_by_key(|(_, e)| e.at_ms)
                .map(|(k, _)| k.clone());
            match oldest {
                Some(k) => g.saved.entries.remove(&k),
                None => break,
            };
        }
        self.save(&g);
    }

    /// Calls still allowed on `day` out of `limit`.
    pub fn calls_left(&self, day: &str, limit: u32) -> u32 {
        let g = self.lock();
        if g.saved.day == day {
            limit.saturating_sub(g.saved.calls)
        } else {
            limit
        }
    }

    /// Count one model call on `day`; false (and nothing counted) when the
    /// limit is used up.
    pub fn take_call(&self, day: &str, limit: u32) -> bool {
        let mut g = self.lock();
        if g.saved.day != day {
            g.saved.day = day.to_string();
            g.saved.calls = 0;
        }
        if g.saved.calls >= limit {
            return false;
        }
        g.saved.calls += 1;
        self.save(&g);
        true
    }

    /// May a warning for this reason class be logged now? One per class per
    /// hour, like the token warning.
    pub fn warn_due(&self, class: &str, now_ms: i64) -> bool {
        let mut g = self.lock();
        match g.warned.get(class) {
            Some(&t) if now_ms - t < 3_600_000 => false,
            _ => {
                g.warned.insert(class.to_string(), now_ms);
                true
            }
        }
    }

    pub fn pause_until(&self, ms: i64) {
        let mut g = self.lock();
        g.pause_until_ms = g.pause_until_ms.max(ms);
    }

    pub fn paused(&self, now_ms: i64) -> bool {
        now_ms < self.lock().pause_until_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        // tests start together, and a Mac's clock counts whole microseconds
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "kora-explain-store-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn entry(status: Status, at: i64) -> Entry {
        Entry {
            status,
            text: "t".into(),
            reason: String::new(),
            model: "m".into(),
            at_ms: at,
        }
    }

    #[test]
    fn the_limit_counts_per_day_and_survives_a_restart() {
        let d = tmp();
        let s = Store::open(&d);
        assert!(s.take_call("2026-12-17", 2));
        assert!(s.take_call("2026-12-17", 2));
        assert!(!s.take_call("2026-12-17", 2));
        assert_eq!(s.calls_left("2026-12-17", 2), 0);
        assert_eq!(s.calls_left("2026-12-18", 2), 2);
        let s2 = Store::open(&d);
        assert!(!s2.take_call("2026-12-17", 2));
        assert!(s2.take_call("2026-12-18", 2));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn only_ok_entries_are_shown_and_all_are_cached() {
        let d = tmp();
        let s = Store::open(&d);
        s.put("inc-1", entry(Status::Ok, 1));
        s.put("inc-2", entry(Status::Dropped, 2));
        assert_eq!(s.view("inc-1")["label"], LABEL);
        assert_eq!(s.view("inc-1")["verified"], false);
        assert!(s.view("inc-2").is_null() && s.has("inc-2"));
        assert!(s.view("inc-3").is_null() && !s.has("inc-3"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_pause_holds_until_its_time() {
        let s = Store::open(&tmp());
        assert!(!s.paused(10));
        s.pause_until(100);
        assert!(s.paused(99) && !s.paused(100));
    }
}

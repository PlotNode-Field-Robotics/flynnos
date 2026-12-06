//! The shared, thread-safe bus: a [`Feed`] behind a mutex, an injected clock
//! and an optional persistence hook.

use crate::Entry;
use crate::entry::{Level, Record, Source};
use crate::feed::{AckOutcome, Config, Feed, Filter, Outcome, Summary, Tail};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

/// Where the bus gets "now" (ms since 1970 UTC).
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> i64;
}

/// The system clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
    }
}

/// A clock set by hand, for tests.
#[derive(Debug, Default)]
pub struct ManualClock(AtomicI64);

impl ManualClock {
    pub fn new(ms: i64) -> ManualClock {
        ManualClock(AtomicI64::new(ms))
    }
    pub fn set(&self, ms: i64) {
        self.0.store(ms, Ordering::SeqCst);
    }
    pub fn advance(&self, ms: i64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// Keeps warn-and-louder entries past the ring. Called once per new entry
/// (a new line, or a new "lines dropped" notice), outside the bus lock. It
/// must not block for long and must not log to this bus. This crate ships
/// no implementation: whoever owns a store provides one.
pub trait Persist: Send + Sync {
    fn persist(&self, entry: &Entry);
}

/// The bus. Cheap to share as `Arc<LogBus>`.
pub struct LogBus {
    feed: Mutex<Feed>,
    clock: Arc<dyn Clock>,
    persist: Option<Arc<dyn Persist>>,
}

impl LogBus {
    pub fn new(cfg: Config, clock: Arc<dyn Clock>) -> LogBus {
        LogBus {
            feed: Mutex::new(Feed::new(cfg)),
            clock,
            persist: None,
        }
    }

    /// The default config on the system clock.
    pub fn system() -> LogBus {
        LogBus::new(Config::default(), Arc::new(SystemClock))
    }

    pub fn with_persist(mut self, p: Arc<dyn Persist>) -> LogBus {
        self.persist = Some(p);
        self
    }

    fn lock(&self) -> MutexGuard<'_, Feed> {
        // a panic while holding the lock leaves a consistent feed (every
        // change is a few field writes), so a poisoned lock is still usable
        self.feed.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    /// Take one record.
    pub fn ingest(&self, rec: Record) -> Outcome {
        let now = self.clock.now_ms();
        let (out, keep) = {
            let mut f = self.lock();
            let out = f.ingest(rec, now);
            let keep = match (&self.persist, out) {
                (Some(_), Outcome::Added { seq })
                | (
                    Some(_),
                    Outcome::Dropped {
                        notice: seq,
                        new_notice: true,
                    },
                ) => f.get(seq).filter(|e| e.level >= Level::Warn).cloned(),
                _ => None,
            };
            (out, keep)
        };
        if let (Some(p), Some(e)) = (&self.persist, keep) {
            p.persist(&e);
        }
        out
    }

    /// Log a line. An invalid source name is sanitized, never refused.
    pub fn log(&self, source: &str, level: Level, msg: &str, fields: &[(&str, &str)]) -> Outcome {
        let src = Source::new(source).unwrap_or_else(|_| Source::sanitize(source));
        let mut r = Record::new(src, level, msg);
        for (k, v) in fields {
            r = r.field(*k, *v);
        }
        self.ingest(r)
    }

    pub fn tail(&self, f: &Filter, since: Option<u64>, limit: usize) -> Tail {
        self.lock().tail(f, since, limit)
    }

    /// How many retained entries match, with no limit.
    pub fn count(&self, f: &Filter, since: Option<u64>) -> usize {
        self.lock().count(f, since)
    }

    pub fn summary(&self) -> Summary {
        self.lock().summary()
    }

    pub fn ack(&self, seq: u64) -> AckOutcome {
        self.lock().ack(seq)
    }

    pub fn ack_all(&self, f: &Filter) -> usize {
        self.lock().ack_all(f)
    }

    pub fn pin(&self, seq: u64) -> bool {
        self.lock().pin(seq)
    }

    pub fn floor(&self) -> Level {
        self.lock().floor()
    }

    pub fn set_floor(&self, l: Level) {
        self.lock().set_floor(l)
    }

    pub fn set_source_floor(&self, prefix: &str, l: Option<Level>) -> bool {
        self.lock().set_source_floor(prefix, l)
    }
}

impl std::fmt::Debug for LogBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogBus")
            .field("cursor", &self.lock().cursor())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Keep(Mutex<Vec<(String, Level)>>);
    impl Persist for Keep {
        fn persist(&self, e: &Entry) {
            self.0.lock().unwrap().push((e.message.clone(), e.level));
        }
    }

    #[test]
    fn the_clock_is_injected_and_persist_sees_warn_and_up_once() {
        let clock = Arc::new(ManualClock::new(5_000));
        let keep = Arc::new(Keep::default());
        let cfg = Config {
            burst: 3,
            rate_per_sec: 1,
            ..Config::default()
        };
        let bus = LogBus::new(cfg, clock.clone()).with_persist(keep.clone());
        bus.log("usb", Level::Info, "added", &[]);
        bus.log("usb", Level::Warn, "slow", &[]);
        bus.log("usb", Level::Warn, "slow", &[]); // a repeat: not persisted again
        bus.log("usb", Level::Error, "gone", &[]);
        bus.log("usb", Level::Info, "x", &[]); // dropped: the notice is persisted once
        bus.log("usb", Level::Info, "y", &[]);
        let got = keep.0.lock().unwrap().clone();
        assert_eq!(
            got,
            [
                ("slow".to_string(), Level::Warn),
                ("gone".into(), Level::Error),
                ("1 line dropped (rate limit)".into(), Level::Warn)
            ]
        );
        let t = bus.tail(&Filter::default(), None, 10);
        assert_eq!(t.entries[0].ts_ms, 5_000);
        clock.advance(10);
        bus.log("mcp", Level::Info, "later", &[]);
        assert_eq!(
            bus.tail(&Filter::default(), None, 1).entries[0].ts_ms,
            5_010
        );
    }

    #[test]
    fn bad_source_names_are_sanitized_and_threads_share_one_order() {
        let bus = Arc::new(LogBus::new(
            Config {
                rate_per_sec: 10_000,
                burst: 10_000,
                ..Config::default()
            },
            Arc::new(SystemClock),
        ));
        bus.log("Plugin.My Thing", Level::Info, "hi", &[]);
        assert_eq!(
            bus.tail(&Filter::default(), None, 1).entries[0]
                .source
                .as_str(),
            "plugin.my-thing"
        );
        let hs: Vec<_> = (0..4)
            .map(|t| {
                let b = bus.clone();
                std::thread::spawn(move || {
                    for i in 0..100 {
                        b.log(&format!("t{t}"), Level::Info, &format!("{i}"), &[]);
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        let t = bus.tail(&Filter::default(), None, 1000);
        assert_eq!(t.entries.len(), 401);
        assert!(t.entries.windows(2).all(|w| w[0].seq < w[1].seq));
        // within one source, arrival order is the order sent
        for th in 0..4 {
            let f = Filter {
                sources: vec![format!("t{th}")],
                ..Filter::default()
            };
            let msgs: Vec<String> = bus
                .tail(&f, None, 1000)
                .entries
                .into_iter()
                .map(|e| e.message)
                .collect();
            let want: Vec<String> = (0..100).map(|i| i.to_string()).collect();
            assert_eq!(msgs, want);
        }
        assert_eq!(bus.ack_all(&Filter::default()), 0);
        bus.set_floor(Level::Error);
        assert_eq!(bus.floor(), Level::Error);
    }
}

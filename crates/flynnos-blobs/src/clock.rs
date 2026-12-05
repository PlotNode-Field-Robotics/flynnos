use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Source of "now" in whole seconds since the Unix epoch. Injected so GC
/// timing can be tested without sleeping.
pub trait Clock: Send + Sync {
    fn now_secs(&self) -> u64;
    /// Whether the time is known to be right (for example, NTP has
    /// synchronised it). A Raspberry Pi without a real-time clock restores the
    /// last shutdown time at boot, which is above any floor but wrong, so a
    /// platform clock should report `false` until it is synchronised. The
    /// store treats stamps made while this is `false` as unknown. The default
    /// is `true`.
    fn synced(&self) -> bool {
        true
    }
}

/// The wall clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_secs(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
}

/// A clock that only moves when told to. Share it with `Arc`.
#[derive(Debug, Default)]
pub struct ManualClock {
    now: AtomicU64,
    unsynced: AtomicBool,
}

impl ManualClock {
    pub fn new(start: u64) -> Self {
        ManualClock {
            now: AtomicU64::new(start),
            unsynced: AtomicBool::new(false),
        }
    }
    pub fn set(&self, secs: u64) {
        self.now.store(secs, Ordering::SeqCst);
    }
    /// Pretend NTP has (true) or has not (false) set the time.
    pub fn set_synced(&self, synced: bool) {
        self.unsynced.store(!synced, Ordering::SeqCst);
    }
    pub fn advance(&self, secs: u64) {
        self.now.fetch_add(secs, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_secs(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn synced(&self) -> bool {
        !self.unsynced.load(Ordering::SeqCst)
    }
}

impl<T: Clock + ?Sized> Clock for std::sync::Arc<T> {
    fn now_secs(&self) -> u64 {
        (**self).now_secs()
    }
    fn synced(&self) -> bool {
        (**self).synced()
    }
}

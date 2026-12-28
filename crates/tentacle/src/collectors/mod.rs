//! The collectors (design v2 section 3). Each is a module behind the
//! [`Collector`] trait, can be turned off in the config, and has its own
//! budget ([`Budget`]). Streaming collectors (journal, kernel log, udev,
//! Docker) block on their source; polled ones implement [`Poll`] and run
//! through [`Polled`].
//!
//! Every parser is a plain function over bytes or text, so it is tested
//! with fixtures; the live readers around them are thin.
//!
//! A collector builds [`Event`]s with the raw (unscrubbed) text; nothing
//! leaves the process before the pipeline has scrubbed it.

pub mod apps;
pub mod docker;
pub mod journal;
pub mod kmsg;
pub mod mac_metrics;
pub mod mac_power;
pub mod mac_system;
pub mod metrics;
pub mod network;
pub mod oslog;
pub mod packages;
pub mod pi;
pub mod quiet;
pub mod rollup;
pub mod smart;
pub mod standing;
pub mod supervisor;
pub mod systemd;
pub mod told;
pub mod udev;

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kora_core::wire::CollectorState;
use kora_core::{Event, Severity, Source};

use crate::util::now_ms;

/// Where a stream has got to, saved so a restart resumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cursor {
    /// The journal's `__CURSOR`.
    Journal(String),
    /// The kernel log's sequence number in this boot.
    Kmsg {
        /// The boot id.
        boot: String,
        /// The last sequence number handled.
        seq: u64,
    },
}

/// One collected event, with the position to save once it is handled.
#[derive(Debug, Clone, PartialEq)]
pub struct Raw {
    /// Which collector.
    pub collector: &'static str,
    /// The event (raw text, not yet scrubbed).
    pub event: Event,
    /// The stream position after this event.
    pub cursor: Option<Cursor>,
    /// Told that the event is in the spool ([`told`]).
    pub receipt: Option<told::Receipt>,
}

/// Most bytes of events waiting in the queue to the pipeline, all
/// collectors together: the slots alone would let 16 KB lines pile up past a
/// small device's memory limit.
pub const QUEUE_MAX_BYTES: usize = 8 << 20;

/// About what one queued event takes.
pub fn event_bytes(e: &Event) -> usize {
    let fields: usize = e.fields.iter().map(|(k, v)| k.len() + v.len() + 64).sum();
    let ids = e.unit.as_ref().map_or(0, String::len) + e.container.as_ref().map_or(0, String::len);
    256 + e.message.len() + fields + ids
}

/// The collector states every heartbeat carries.
pub type States = Arc<Mutex<BTreeMap<String, CollectorState>>>;

/// A token bucket: at most `per_min` events a minute, bursting to that.
#[derive(Debug, Clone)]
pub struct Budget {
    per_min: u32,
    tokens: f64,
    last_ms: i64,
    /// Events dropped for being over budget, since start.
    pub dropped: u64,
}

impl Budget {
    /// A full bucket.
    pub fn new(per_min: u32, now_ms: i64) -> Budget {
        Budget {
            per_min,
            tokens: f64::from(per_min),
            last_ms: now_ms,
            dropped: 0,
        }
    }

    /// Take one token; false (and counted) when the budget is spent.
    pub fn take(&mut self, now_ms: i64) -> bool {
        let cap = f64::from(self.per_min);
        let dt = (now_ms - self.last_ms).max(0) as f64;
        self.tokens = (self.tokens + dt * cap / 60_000.0).min(cap);
        self.last_ms = now_ms;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            self.dropped += 1;
            false
        }
    }
}

/// What a collector writes into.
pub struct Sink {
    name: &'static str,
    device: String,
    tx: SyncSender<Raw>,
    stop: Arc<AtomicBool>,
    states: States,
    budget: Budget,
    /// Events lost because the pipeline queue was full.
    pub queue_full: Arc<AtomicU64>,
    /// Has this collector read anything or polled well at least once?
    worked: AtomicBool,
    /// Events handed to the pipeline since the start.
    sent: u64,
    /// Bytes waiting in the queue, shared by every sink of one queue.
    queued: Arc<AtomicUsize>,
    /// An event with a position to keep was not handed over (the Tentacle
    /// was stopping): no later one may be, or the position would pass it.
    lost_place: bool,
}

impl Sink {
    /// A sink for one collector.
    pub fn new(
        name: &'static str,
        device: &str,
        per_min: u32,
        tx: SyncSender<Raw>,
        stop: Arc<AtomicBool>,
        states: States,
        queue_full: Arc<AtomicU64>,
    ) -> Sink {
        Sink {
            name,
            device: device.to_string(),
            tx,
            stop,
            states,
            budget: Budget::new(per_min, now_ms()),
            queue_full,
            worked: AtomicBool::new(false),
            sent: 0,
            queued: Arc::default(),
            lost_place: false,
        }
    }

    /// Count this sink's queued bytes together with the other sinks'. Whoever
    /// takes an event off the queue subtracts its [`event_bytes`].
    pub fn share_queue(&mut self, queued: Arc<AtomicUsize>) {
        self.queued = queued;
    }

    /// Events handed to the pipeline since the start.
    pub fn sent(&self) -> u64 {
        self.sent
    }

    /// Has the collector worked at least once since the Tentacle started?
    /// A program that was there and is gone is not "not present" (FT-1385).
    pub fn has_worked(&self) -> bool {
        self.worked.load(Ordering::Relaxed)
    }

    /// The device id, for building events.
    pub fn device(&self) -> &str {
        &self.device
    }

    /// The collector's name.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The stop flag, for helper threads.
    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }

    /// Has the Tentacle been asked to stop?
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Sleep up to `d`, waking early on stop. False when stopped.
    pub fn sleep(&self, d: Duration) -> bool {
        let step = Duration::from_millis(200);
        let mut left = d;
        while !left.is_zero() {
            if self.stopped() {
                return false;
            }
            let s = left.min(step);
            std::thread::sleep(s);
            left = left.saturating_sub(s);
        }
        !self.stopped()
    }

    /// Send one event (within the budget).
    pub fn emit(&mut self, event: Event) {
        self.send(event, None, false, None);
    }

    /// Send one event read from a file or stream whose position is saved: a
    /// full queue is waited for, not dropped into (FT-1577). False when it
    /// could not be handed over, so the position must not move past it.
    pub fn emit_kept(&mut self, event: Event) -> bool {
        self.send(event, None, true, None)
    }

    /// Send one event that is told only once it is in the spool (FT-1393).
    /// One that is dropped here drops its receipt: not told.
    pub fn emit_told(&mut self, event: Event, receipt: told::Receipt) {
        self.send(event, None, false, Some(receipt));
    }

    /// Send one event with its stream position. With one, a full queue is
    /// waited for, as in [`Sink::emit_kept`].
    pub fn emit_raw(&mut self, event: Event, cursor: Option<Cursor>) {
        let wait = cursor.is_some();
        self.send(event, cursor, wait, None);
    }

    fn send(
        &mut self,
        event: Event,
        cursor: Option<Cursor>,
        wait: bool,
        receipt: Option<told::Receipt>,
    ) -> bool {
        if wait && self.lost_place {
            self.queue_full.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let now = now_ms();
        if !self.budget.take(now) {
            // Dropped on purpose, and counted.
            self.note_budget();
            return true;
        }
        let mut raw = Raw {
            collector: self.name,
            event,
            cursor,
            receipt,
        };
        let size = event_bytes(&raw.event);
        loop {
            // Counted before it is sent, so the taker cannot subtract first.
            // An empty queue takes any one event.
            let before = self.queued.fetch_add(size, Ordering::Relaxed);
            let tried = if before > 0 && before + size > QUEUE_MAX_BYTES {
                Err(TrySendError::Full(raw))
            } else {
                self.tx.try_send(raw)
            };
            if tried.is_err() {
                self.queued.fetch_sub(size, Ordering::Relaxed);
            }
            match tried {
                Ok(()) => {
                    self.sent += 1;
                    self.worked.store(true, Ordering::Relaxed);
                    self.update(|s| {
                        s.ok = true;
                        s.last_event_ms = Some(now);
                        if s.error
                            .as_deref()
                            .is_some_and(|e| !e.starts_with("over budget"))
                        {
                            s.error = None;
                        }
                    });
                    return true;
                }
                Err(TrySendError::Full(back)) => {
                    if wait && !self.stopped() {
                        raw = back;
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                    self.lost_place |= wait;
                    self.queue_full.fetch_add(1, Ordering::Relaxed);
                    return false;
                }
                Err(TrySendError::Disconnected(_)) => {
                    self.stop.store(true, Ordering::Relaxed);
                    self.lost_place |= wait;
                    return false;
                }
            }
        }
    }

    fn note_budget(&self) {
        let dropped = self.budget.dropped;
        if dropped == 1 || dropped.is_power_of_two() {
            self.update(|s| s.error = Some(format!("over budget: {dropped} events dropped")));
        }
    }

    /// Mark the collector healthy.
    pub fn set_ok(&self) {
        self.worked.store(true, Ordering::Relaxed);
        self.update(|s| {
            s.ok = true;
            s.error = None;
        });
    }

    /// Mark the collector idle: fine, but with nothing to read (for
    /// example Docker is not installed). Not reported as stalled.
    pub fn set_idle(&self, why: &str) {
        let why: String = why.chars().take(200).collect();
        self.update(|s| {
            s.ok = true;
            s.error = Some(why);
        });
    }

    /// Mark the collector failing, with a short reason (no secrets).
    pub fn set_error(&self, why: &str) {
        let why: String = why.chars().take(200).collect();
        self.update(|s| {
            s.ok = false;
            s.error = Some(why);
        });
    }

    fn update(&self, f: impl FnOnce(&mut CollectorState)) {
        if let Ok(mut m) = self.states.lock() {
            let s = m.entry(self.name.to_string()).or_insert(CollectorState {
                ok: true,
                last_event_ms: None,
                error: None,
            });
            f(s);
        }
    }
}

/// Does this error say the program the collector reads from is not installed
/// (`util::run_cmd`'s "cannot start: entity not found")? Such a collector has
/// nothing to read on this machine: it is idle ("not present"), not stalled
/// (FT-1385), and is not restarted by a plan.
pub fn not_present(err: &str) -> bool {
    err.contains("cannot start: entity not found")
}

/// Mark the collector from its error: idle when the program is not installed
/// and never was (it has not worked since the start), failing otherwise: a
/// collector that worked and then lost its program is stalled, as before.
fn note_failure(sink: &Sink, err: &str) {
    if not_present(err) && !sink.has_worked() {
        sink.set_idle(&format!("not present: {err}"));
    } else {
        sink.set_error(err);
    }
}

/// A collector is reported stalled only after it has not been ok for this
/// long: longer than a failed poll's early retry and the retry itself
/// (FT-1564).
pub const STALL_AFTER_MS: i64 = 10 * 60 * 1000;
/// ...and it runs again only after it has been ok this long, so one that
/// starts and fails over and over is still the same stall.
pub const RECOVERED_AFTER_MS: i64 = 2 * 60 * 1000;
/// Looks further apart than this are a device that slept: the time between
/// says nothing about a collector.
const LOOK_GAP_MS: i64 = 5 * 60 * 1000;
/// A failed poll is tried again this soon, once, when the interval is longer.
const RETRY_AFTER: Duration = Duration::from_secs(120);

#[derive(Debug, Default)]
struct Watched {
    down_since: Option<i64>,
    ok_since: Option<i64>,
    said: bool,
}

/// What [`CollectorWatch::look`] has to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectorChange {
    /// Not ok for [`STALL_AFTER_MS`]; said once.
    Stalled {
        /// The collector.
        name: String,
        /// Its latest error.
        why: String,
    },
    /// Ok again, after it was said to be stalled.
    Running {
        /// The collector.
        name: String,
    },
}

/// Turns the collectors' states into "stalled" and "running again".
#[derive(Debug, Default)]
pub struct CollectorWatch {
    seen: BTreeMap<String, Watched>,
    looked_ms: i64,
}

impl CollectorWatch {
    /// One look at every collector's state.
    pub fn look(
        &mut self,
        states: &BTreeMap<String, CollectorState>,
        now_ms: i64,
    ) -> Vec<CollectorChange> {
        let hole = now_ms < self.looked_ms || now_ms - self.looked_ms > LOOK_GAP_MS;
        self.looked_ms = now_ms;
        let mut out = Vec::new();
        for (name, st) in states {
            if name == "push" {
                continue;
            }
            let w = self.seen.entry(name.clone()).or_default();
            if hole {
                w.down_since = None;
                w.ok_since = None;
            }
            if st.ok {
                let since = *w.ok_since.get_or_insert(now_ms);
                if now_ms - since >= RECOVERED_AFTER_MS {
                    w.down_since = None;
                    if std::mem::take(&mut w.said) {
                        out.push(CollectorChange::Running { name: name.clone() });
                    }
                }
            } else {
                w.ok_since = None;
                let since = *w.down_since.get_or_insert(now_ms);
                if !w.said && now_ms - since >= STALL_AFTER_MS {
                    w.said = true;
                    out.push(CollectorChange::Stalled {
                        name: name.clone(),
                        why: st.error.clone().unwrap_or_default(),
                    });
                }
            }
        }
        out
    }
}

/// Takes the events a collector still holds back.
pub type StopFlush = Box<dyn Fn() -> Vec<Event> + Send>;

/// A collector: runs until stopped, or returns an error (it is then
/// restarted with a growing pause, and reported as stalled).
pub trait Collector: Send {
    /// Its name (`journal`, `kmsg`...).
    fn name(&self) -> &'static str;
    /// Run until `sink.stopped()`.
    fn run(&mut self, sink: &mut Sink) -> Result<(), String>;
    /// How the agent takes, as it stops, the events this collector still
    /// holds back.
    fn on_stop(&self) -> Option<StopFlush> {
        None
    }
    /// The read positions this collector leaves for the agent to save once
    /// the events before them are on disk.
    fn positions(&self) -> Option<oslog::Positions> {
        None
    }
}

/// A polled collector.
pub trait Poll: Send {
    /// Its name.
    fn name(&self) -> &'static str;
    /// Time between polls.
    fn interval(&self) -> Duration;
    /// Wait this long after start before the first poll (default none).
    fn startup_delay(&self) -> Duration {
        Duration::ZERO
    }
    /// Set when the last poll was tolerated but not clean (a slow call): the
    /// collector is then shown with this note, not as plainly healthy.
    fn degraded(&self) -> Option<String> {
        None
    }
    /// One poll: push events into `out`.
    fn poll(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String>;
    /// The receipts for events of the last poll, by their place in `out`.
    fn receipts(&mut self) -> Vec<(usize, told::Receipt)> {
        Vec::new()
    }
}

/// Turns a [`Poll`] into a [`Collector`].
pub struct Polled<P: Poll>(pub P);

impl<P: Poll> Collector for Polled<P> {
    fn name(&self) -> &'static str {
        self.0.name()
    }

    fn run(&mut self, sink: &mut Sink) -> Result<(), String> {
        let first = self.0.startup_delay();
        if !first.is_zero() && !sink.sleep(first) {
            return Ok(());
        }
        let mut failed_before = false;
        loop {
            if sink.stopped() {
                return Ok(());
            }
            let mut out = Vec::new();
            let res = self.0.poll(sink.device(), now_ms(), &mut out);
            let mut receipts: BTreeMap<usize, told::Receipt> =
                self.0.receipts().into_iter().collect();
            for (i, e) in out.into_iter().enumerate() {
                match receipts.remove(&i) {
                    Some(r) => sink.emit_told(e, r),
                    None => sink.emit(e),
                }
            }
            let failed = res.is_err();
            match res {
                Ok(()) => match self.0.degraded() {
                    Some(why) => sink.set_idle(&why),
                    None => sink.set_ok(),
                },
                Err(e) => note_failure(sink, &e),
            }
            // one early retry, so a single failed read of a collector that
            // polls hourly is over before it would be reported
            let mut wait = self.0.interval();
            if failed && !failed_before {
                wait = wait.min(RETRY_AFTER);
            }
            failed_before = failed;
            if !sink.sleep(wait) {
                return Ok(());
            }
        }
    }
}

/// The first pause before something that failed or panicked runs again.
pub const RESTART_PAUSE: Duration = Duration::from_secs(5);
/// The longest one.
const MAX_RESTART_PAUSE: Duration = Duration::from_secs(300);

/// The pause before a failed collector runs again: one that had run for the
/// longest pause or more was working, so it starts over from the first.
pub fn pause_after(pause: Duration, ran: Duration, first_pause: Duration) -> Duration {
    if ran >= MAX_RESTART_PAUSE {
        first_pause
    } else {
        pause
    }
}

/// Run `body` until it returns. A panic in it is caught (FT-1582): `panicked`
/// is told, and after a growing pause `body` runs again.
pub fn keep_running<S>(
    state: &mut S,
    stopped: impl Fn(&S) -> bool,
    first_pause: Duration,
    mut body: impl FnMut(&mut S),
    mut panicked: impl FnMut(&mut S),
) {
    let mut pause = first_pause;
    while catch_unwind(AssertUnwindSafe(|| body(state))).is_err() {
        panicked(state);
        let until = Instant::now() + pause;
        while Instant::now() < until && !stopped(state) {
            std::thread::sleep(Duration::from_millis(50));
        }
        if stopped(state) {
            return;
        }
        pause = (pause * 2).min(MAX_RESTART_PAUSE);
    }
}

/// Run a collector on its own thread, restarting it with a growing pause
/// (5 s up to 5 min) when it fails or panics.
pub fn spawn(c: Box<dyn Collector>, sink: Sink) -> std::io::Result<std::thread::JoinHandle<()>> {
    spawn_with(c, sink, RESTART_PAUSE)
}

/// [`spawn`] with its own first pause.
pub fn spawn_with(
    c: Box<dyn Collector>,
    sink: Sink,
    first_pause: Duration,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name(format!("tentacle-{}", c.name()))
        .spawn(move || {
            let mut running = (c, sink);
            keep_running(
                &mut running,
                |(_, sink)| sink.stopped(),
                first_pause,
                |(c, sink)| {
                    let mut pause = first_pause;
                    loop {
                        let began = Instant::now();
                        let Err(e) = c.run(sink) else { break };
                        note_failure(sink, &e);
                        pause = pause_after(pause, began.elapsed(), first_pause);
                        if !sink.sleep(pause) {
                            return;
                        }
                        pause = (pause * 2).min(MAX_RESTART_PAUSE);
                    }
                },
                |(c, sink)| {
                    // The panic's own words may quote a log line, so they
                    // stay in this Tentacle's own log.
                    let name = c.name();
                    sink.set_error("panicked; starting it again");
                    let e = Event::new(
                        sink.device(),
                        Source::App,
                        now_ms(),
                        Severity::Error,
                        format!("collector {name} panicked and is started again"),
                    )
                    .with_field("component", "tentacle")
                    .with_field("collector", name);
                    sink.emit(e);
                },
            );
        })
}

/// Cut a string to at most `max` bytes on a character boundary.
pub fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut i = max;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    &s[..i]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_refills_per_minute() {
        let mut b = Budget::new(2, 0);
        assert!(b.take(0));
        assert!(b.take(0));
        assert!(!b.take(0));
        assert_eq!(b.dropped, 1);
        assert!(b.take(30_000));
        assert!(!b.take(30_000));
        assert!(b.take(90_000));
    }

    #[test]
    fn cut_keeps_characters_whole() {
        assert_eq!(cut("héllo", 2), "h");
        assert_eq!(cut("abc", 10), "abc");
    }
}

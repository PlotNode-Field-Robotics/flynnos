//! The bounded in-memory ring, call handles and subscriptions.
//!
//! One lock guards the ring, the sequence counter, the turn tracker and the
//! subscriber list, so `seq` order, ring order and the order every
//! subscriber receives events are the same order.
//!
//! Bounds: the ring keeps the last [`FeedConfig::capacity`] events (older
//! ones are counted in [`FeedStats::evicted`]); each subscriber has a channel
//! of [`FeedConfig::subscriber_buffer`] events and a slow subscriber loses
//! events (counted in [`Subscription::lagged`]) instead of slowing the
//! server; at most [`FeedConfig::max_subscribers`] subscribers are kept (the
//! oldest is dropped first, and sees [`Subscription::is_closed`]). Text
//! fields are cut on record (see [`crate::event`]).
//!
//! Gap detection: `seq` is gap-free within a feed's epoch, so a subscriber
//! that receives `seq` n+2 after n lost n+1 (its buffer was full, see
//! [`Subscription::lagged`]); it catches up with [`Feed::since`] while the
//! events are still in the ring. A different `epoch` means the server
//! restarted: start over.
//!
//! Epoch: each feed gets a boot epoch (from the wall clock at boot, made
//! unique within the process), carried in every event and in every call and
//! turn id, so ids from before a restart never collide with new ones.

use crate::event::{CallId, Event, Kind, PlannedOp, TurnId};
use crate::turn::{TurnConfig, TurnTracker};
use crate::view::{TurnTimeline, reconstruct_with};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Wall-clock milliseconds since the Unix epoch.
pub type Clock = Box<dyn Fn() -> u64 + Send + Sync>;

pub fn system_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[derive(Clone, Debug)]
pub struct FeedConfig {
    /// Events kept in the ring.
    pub capacity: usize,
    /// Events queued per subscriber before it starts losing them.
    pub subscriber_buffer: usize,
    /// Subscribers kept.
    pub max_subscribers: usize,
    pub turns: TurnConfig,
    /// The boot epoch; `None` picks one from the wall clock.
    pub epoch: Option<u64>,
}

impl FeedConfig {
    /// A ring of `capacity` events with these turn settings; the other
    /// bounds keep their defaults.
    pub fn new(capacity: usize, turns: TurnConfig) -> Self {
        FeedConfig {
            capacity,
            turns,
            ..Default::default()
        }
    }
}

/// A boot epoch: wall-clock milliseconds at boot times 1024, plus a counter
/// so two feeds made in the same millisecond still differ.
pub fn boot_epoch() -> u64 {
    static N: AtomicU64 = AtomicU64::new(0);
    system_ms()
        .wrapping_mul(1024)
        .wrapping_add(N.fetch_add(1, Ordering::Relaxed) % 1024)
}

impl Default for FeedConfig {
    fn default() -> Self {
        FeedConfig {
            capacity: 4096,
            subscriber_buffer: 1024,
            max_subscribers: 64,
            turns: TurnConfig::default(),
            epoch: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeedStats {
    /// Events in the ring now.
    pub len: usize,
    /// Events pushed out of the ring by newer ones.
    pub evicted: u64,
    /// Live subscribers.
    pub subscribers: usize,
    /// The next `seq`.
    pub next_seq: u64,
    pub epoch: u64,
}

struct Sub {
    tx: SyncSender<Arc<Event>>,
    lagged: Arc<AtomicU64>,
    closed: Arc<AtomicBool>,
}

struct Inner {
    ring: VecDeque<Arc<Event>>,
    /// The seq of each turn's first event (bounded like the ring), so a
    /// timeline knows when the ring cut earlier calls of a turn.
    turn_first: BTreeMap<TurnId, u64>,
    /// The highest turn whose first seq was dropped from `turn_first`:
    /// a turn at or below it may have lost events, so its timeline is
    /// marked partial.
    forgotten_below: Option<TurnId>,
    next_seq: u64,
    next_call: u64,
    evicted: u64,
    subs: Vec<Sub>,
    turns: TurnTracker,
}

pub struct Feed {
    cfg: FeedConfig,
    epoch: u64,
    clock: Clock,
    inner: Mutex<Inner>,
}

impl Default for Feed {
    fn default() -> Self {
        Feed::new(FeedConfig::default())
    }
}

impl std::fmt::Debug for Feed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Feed")
            .field("stats", &self.stats())
            .finish()
    }
}

/// What the producer knows when a call starts.
#[derive(Clone, Debug)]
pub struct CallStart<'a> {
    /// The turn session key (see [`crate::turn`]).
    pub session: &'a str,
    /// An explicit turn key from the request, if any.
    pub explicit_turn: Option<&'a str>,
    pub server: &'a str,
    pub group: &'a str,
    pub tool: &'a str,
}

impl Feed {
    pub fn new(cfg: FeedConfig) -> Self {
        Feed::with_clock(cfg, Box::new(system_ms))
    }

    pub fn with_clock(cfg: FeedConfig, clock: Clock) -> Self {
        let epoch = cfg.epoch.unwrap_or_else(boot_epoch);
        let turns = TurnTracker::with_epoch(cfg.turns.clone(), epoch);
        Feed {
            epoch,
            inner: Mutex::new(Inner {
                ring: VecDeque::with_capacity(cfg.capacity.min(4096)),
                turn_first: BTreeMap::new(),
                forgotten_below: None,
                next_seq: 1,
                next_call: 0,
                evicted: 0,
                subs: Vec::new(),
                turns,
            }),
            cfg,
            clock,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // a panic elsewhere must not take the feed (or the server) down
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn record(&self, g: &mut Inner, ts_ms: u64, turn_id: TurnId, call_id: CallId, kind: Kind) {
        let ev = Arc::new(
            Event {
                epoch: self.epoch,
                seq: g.next_seq,
                ts_ms,
                turn_id,
                call_id,
                kind,
            }
            .bounded(),
        );
        if let std::collections::btree_map::Entry::Vacant(v) = g.turn_first.entry(turn_id) {
            v.insert(ev.seq);
            while g.turn_first.len() > self.cfg.capacity.max(64) {
                if let Some((t, _)) = g.turn_first.pop_first() {
                    g.forgotten_below = g.forgotten_below.max(Some(t));
                }
            }
        }
        g.next_seq += 1;
        g.subs.retain(|s| match s.tx.try_send(ev.clone()) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                s.lagged.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(TrySendError::Disconnected(_)) => {
                s.closed.store(true, Ordering::Relaxed);
                false
            }
        });
        if self.cfg.capacity == 0 {
            g.evicted += 1;
            return;
        }
        while g.ring.len() >= self.cfg.capacity {
            g.ring.pop_front();
            g.evicted += 1;
        }
        g.ring.push_back(ev);
    }

    /// A call starts: assign its call id and turn, record `CallStarted`.
    /// The handle records exactly one terminal event, `CallFailed
    /// internal_error` if it is dropped unfinished.
    pub fn start(&self, s: CallStart<'_>) -> Active<'_> {
        let ts = (self.clock)();
        let mut g = self.lock();
        g.next_call += 1;
        let call = CallId::new(self.epoch, g.next_call);
        let turn = g.turns.begin(s.session, s.explicit_turn, ts);
        let kind = Kind::CallStarted {
            server: s.server.to_owned(),
            group: s.group.to_owned(),
            tool: s.tool.to_owned(),
            session: s.session.to_owned(),
        };
        self.record(&mut g, ts, turn, call, kind);
        Active {
            feed: self,
            call,
            turn,
            session: s.session.to_owned(),
            explicit: s.explicit_turn.is_some(),
            t0: Instant::now(),
            done: false,
        }
    }

    /// A new subscriber: it receives every event recorded from now on.
    pub fn subscribe(&self) -> Subscription {
        let (tx, rx) = mpsc::sync_channel(self.cfg.subscriber_buffer.max(1));
        let lagged = Arc::new(AtomicU64::new(0));
        let closed = Arc::new(AtomicBool::new(false));
        let mut g = self.lock();
        // dead subscribers are dropped on the next record
        while g.subs.len() >= self.cfg.max_subscribers.max(1) {
            let old = g.subs.remove(0);
            old.closed.store(true, Ordering::Relaxed);
        }
        g.subs.push(Sub {
            tx,
            lagged: lagged.clone(),
            closed: closed.clone(),
        });
        Subscription { rx, lagged, closed }
    }

    /// The boot epoch of this feed.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// The seq of a turn's first event, if the feed still remembers it.
    pub fn turn_first_seq(&self, turn: TurnId) -> Option<u64> {
        self.lock().turn_first.get(&turn).copied()
    }

    /// One turn's timeline from the ring, marked `partial` when the ring
    /// no longer holds the turn's first event (earlier calls were cut).
    pub fn timeline(&self, turn: TurnId) -> TurnTimeline {
        let (evs, first) = {
            let g = self.lock();
            let evs: Vec<Event> = g
                .ring
                .iter()
                .filter(|e| e.turn_id == turn)
                .map(|e| Event::clone(e))
                .collect();
            let first = match g.turn_first.get(&turn) {
                Some(f) => Some(*f),
                // its first seq was forgotten: assume earlier events were
                // cut (seq starts at 1, so every event counts as later)
                None if g.forgotten_below.is_some_and(|f| turn <= f) => Some(0),
                None => None,
            };
            (evs, first)
        };
        reconstruct_with(&evs, turn, first)
    }

    /// The events of one turn still in the ring, in order.
    pub fn recent(&self, turn: TurnId) -> Vec<Event> {
        self.lock()
            .ring
            .iter()
            .filter(|e| e.turn_id == turn)
            .map(|e| Event::clone(e))
            .collect()
    }

    /// Everything in the ring, in order.
    pub fn snapshot(&self) -> Vec<Event> {
        self.lock().ring.iter().map(|e| Event::clone(e)).collect()
    }

    /// The newest `n` events, in order. Clones only those, so a reader that
    /// wants a window does not copy a large ring.
    pub fn tail(&self, n: usize) -> Vec<Event> {
        let g = self.lock();
        let mut out: Vec<Event> = g
            .ring
            .iter()
            .rev()
            .take(n)
            .map(|e| Event::clone(e))
            .collect();
        out.reverse();
        out
    }

    /// The events with `seq` greater than `after` (a client catching up
    /// after a lag), in order.
    pub fn since(&self, after: u64) -> Vec<Event> {
        self.lock()
            .ring
            .iter()
            .filter(|e| e.seq > after)
            .map(|e| Event::clone(e))
            .collect()
    }

    /// The turns with events in the ring, oldest first by first event.
    pub fn turns(&self) -> Vec<TurnId> {
        let g = self.lock();
        let mut out: Vec<TurnId> = Vec::new();
        for e in &g.ring {
            if !out.contains(&e.turn_id) {
                out.push(e.turn_id);
            }
        }
        out
    }

    pub fn stats(&self) -> FeedStats {
        let g = self.lock();
        FeedStats {
            len: g.ring.len(),
            evicted: g.evicted,
            subscribers: g.subs.len(),
            next_seq: g.next_seq,
            epoch: self.epoch,
        }
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        for s in &self.lock().subs {
            s.closed.store(true, Ordering::Relaxed);
        }
    }
}

/// One running call. Finish it with [`Active::finished`] or
/// [`Active::failed`]; dropping it unfinished records `CallFailed` with
/// `internal_error`.
pub struct Active<'a> {
    feed: &'a Feed,
    call: CallId,
    turn: TurnId,
    session: String,
    explicit: bool,
    t0: Instant,
    done: bool,
}

impl Active<'_> {
    pub fn call_id(&self) -> CallId {
        self.call
    }
    pub fn turn_id(&self) -> TurnId {
        self.turn
    }

    fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.t0.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn emit(&self, kind: Kind) {
        let ts = (self.feed.clock)();
        let mut g = self.feed.lock();
        self.feed.record(&mut g, ts, self.turn, self.call, kind);
    }

    /// A plan was made by this call.
    pub fn plan_ready(&self, plan_id: String, ops: Vec<PlannedOp>, more_ops: u32) {
        self.emit(Kind::PlanReady {
            plan_id,
            ops,
            more_ops,
        });
    }

    /// This call applied a plan.
    pub fn apply_result(
        &self,
        plan_id: Option<String>,
        applied_ops: u32,
        items_touched: u32,
        receipt: Option<String>,
        replayed: bool,
    ) {
        self.emit(Kind::ApplyResult {
            plan_id,
            applied_ops,
            items_touched,
            receipt,
            replayed,
        });
    }

    fn end(mut self, kind: Kind, closes_turn: bool) {
        self.done = true;
        let ts = (self.feed.clock)();
        let mut g = self.feed.lock();
        if !self.explicit {
            g.turns.end(&self.session, self.turn, ts, closes_turn);
        }
        self.feed.record(&mut g, ts, self.turn, self.call, kind);
    }

    /// The call returned a result that is not an error. `closes_turn` is
    /// true for a successful apply (see [`crate::turn`]).
    pub fn finished(self, summary: String, result_bytes: u64, closes_turn: bool) {
        let duration_ms = self.elapsed_ms();
        self.end(
            Kind::CallFinished {
                ok: true,
                duration_ms,
                summary,
                result_bytes,
            },
            closes_turn,
        );
    }

    /// The call ended in an error. `message` must already be scrubbed.
    pub fn failed(self, code: String, message: String) {
        let duration_ms = self.elapsed_ms();
        self.end(
            Kind::CallFailed {
                duration_ms,
                code,
                message,
            },
            false,
        );
    }

    /// For tests: how long the call has run.
    pub fn elapsed(&self) -> Duration {
        self.t0.elapsed()
    }
}

impl Drop for Active<'_> {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        self.done = true;
        let duration_ms = self.elapsed_ms();
        let ts = (self.feed.clock)();
        let mut g = self.feed.lock();
        if !self.explicit {
            g.turns.end(&self.session, self.turn, ts, false);
        }
        self.feed.record(
            &mut g,
            ts,
            self.turn,
            self.call,
            Kind::CallFailed {
                duration_ms,
                code: "internal_error".into(),
                message: "the call ended without a result".into(),
            },
        );
    }
}

/// A live view of the feed. Events arrive in `seq` order, shared
/// ([`Arc`]) with the ring and other subscribers; when the buffer is full
/// newer events are lost and counted in [`Subscription::lagged`] (see the
/// module docs for gap detection and catch-up).
pub struct Subscription {
    rx: Receiver<Arc<Event>>,
    lagged: Arc<AtomicU64>,
    closed: Arc<AtomicBool>,
}

impl Subscription {
    pub fn try_recv(&self) -> Option<Arc<Event>> {
        match self.rx.try_recv() {
            Ok(e) => Some(e),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.closed.store(true, Ordering::Relaxed);
                None
            }
        }
    }

    pub fn recv_timeout(&self, d: Duration) -> Option<Arc<Event>> {
        match self.rx.recv_timeout(d) {
            Ok(e) => Some(e),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.closed.store(true, Ordering::Relaxed);
                None
            }
        }
    }

    /// The feed dropped this subscriber (the subscriber cap) or is gone:
    /// nothing more will arrive after what is queued. Subscribe again.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Everything queued now, without waiting.
    pub fn drain(&self) -> Vec<Arc<Event>> {
        std::iter::from_fn(|| self.try_recv()).collect()
    }

    /// Events this subscriber lost because its buffer was full.
    pub fn lagged(&self) -> u64 {
        self.lagged.load(Ordering::Relaxed)
    }
}

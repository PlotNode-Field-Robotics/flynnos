//! The change notices behind `/events`.
//!
//! A notice says only that something changed: `changed(kind, id, seq)`. The
//! client refetches what it shows; no data rides on the stream. `seq` is the
//! ledger seq of the change, and it is the SSE event id, so a client that
//! reconnects sends `Last-Event-ID` and gets what it missed.
//!
//! The hub keeps the last [`RING_CAP`] notices. A reconnecting client is
//! complete when every notice after its id is still in the ring; otherwise (it
//! has been away too long, or its id is from another ledger) it gets
//! `resync` and refetches everything it shows.
//!
//! **Shows** (FT-283, "Show me") ride the same stream as their own `show`
//! event, never as a `changed` notice: a show carries no event id (so the
//! ledger seq a client resumes from is untouched), is never written to the
//! ledger, and only a [`ShowRequest`] (a path that passed `show::check`) can
//! be published. A separate one-slot ring keeps the last show; a stream that
//! starts within [`SHOW_REPLAY`] of it gets it once (the browser acts on one
//! show seq once).

use crate::show::ShowRequest;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

/// How many recent notices a reconnecting client can be replayed.
pub const RING_CAP: usize = 256;
/// How far a live subscriber may lag before it is told to `resync`.
const LIVE_CAP: usize = 64;
/// A stream that starts this long after the last show still gets it.
pub const SHOW_REPLAY: Duration = Duration::from_secs(60);
/// Shows a live subscriber may lag behind (a missed show is just missed).
const SHOW_LIVE_CAP: usize = 4;

/// One change notice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    /// What changed: an item kind, or `ledger` when the source knows only
    /// that the ledger moved.
    pub kind: String,
    /// The item id (`FT-12`), empty when `kind` is `ledger`.
    pub id: String,
    /// The ledger seq of the change (the SSE event id).
    pub seq: u64,
}

/// What a new subscriber is sent before live notices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Backlog {
    /// Set when the client missed more than the hub remembers: send `resync`
    /// carrying this head seq, and nothing else.
    pub resync: Option<u64>,
    /// The notices after the client's last event id, oldest first.
    pub notices: Vec<Notice>,
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    /// Publish order; tells a live notice apart from one already in a backlog.
    pub(crate) ord: u64,
    pub(crate) notice: Notice,
}

struct Ring {
    buf: VecDeque<Entry>,
    /// The notices up to this seq are no longer in `buf`.
    floor: u64,
    /// The newest seq published (or the ledger head when the hub started).
    head: u64,
    ord: u64,
}

/// One show as the stream sends it: `{path, label, seq}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    /// A path that passed `show::check`.
    pub path: String,
    /// Plain text, cleaned and cut (`show::clean_label`); may be empty.
    pub label: String,
    /// Grows with every show, also across restarts (it starts from the
    /// time); the browser acts on one seq once.
    pub seq: u64,
}

/// The last show and when it was published.
struct ShowSlot {
    last: Option<(Instant, Shown)>,
    seq: u64,
}

pub struct Hub {
    ring: Mutex<Ring>,
    tx: broadcast::Sender<Entry>,
    show: Mutex<ShowSlot>,
    show_tx: broadcast::Sender<Shown>,
}

impl Hub {
    /// A hub for a ledger whose head is `start_seq` now. Changes before that
    /// are not remembered.
    pub fn new(start_seq: u64) -> Hub {
        Hub {
            ring: Mutex::new(Ring {
                buf: VecDeque::new(),
                floor: start_seq,
                head: start_seq,
                ord: 0,
            }),
            tx: broadcast::channel(LIVE_CAP).0,
            show: Mutex::new(ShowSlot { last: None, seq: 0 }),
            show_tx: broadcast::channel(SHOW_LIVE_CAP).0,
        }
    }

    fn ring(&self) -> std::sync::MutexGuard<'_, Ring> {
        self.ring.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Record a change and wake the streams. Callable from any thread.
    pub fn publish(&self, kind: &str, id: &str, seq: u64) {
        let entry = {
            let mut r = self.ring();
            r.ord += 1;
            r.head = r.head.max(seq);
            let entry = Entry {
                ord: r.ord,
                notice: Notice {
                    kind: kind.to_string(),
                    id: id.to_string(),
                    seq,
                },
            };
            r.buf.push_back(entry.clone());
            if r.buf.len() > RING_CAP
                && let Some(old) = r.buf.pop_front()
            {
                r.floor = r.floor.max(old.notice.seq);
            }
            entry
        };
        // no receiver is fine: nobody is watching
        let _ = self.tx.send(entry);
    }

    /// The newest seq the hub knows.
    pub fn head(&self) -> u64 {
        self.ring().head
    }

    /// Start a stream: the live receiver and what the client missed.
    /// `last` is the client's `Last-Event-ID`, if it sent one.
    pub(crate) fn subscribe(
        &self,
        last: Option<u64>,
    ) -> (Backlog, broadcast::Receiver<Entry>, u64) {
        let r = self.ring();
        // subscribe under the lock so no notice falls between backlog and live
        let rx = self.tx.subscribe();
        let backlog = match last {
            None => Backlog::default(),
            Some(l) if l > r.head || l < r.floor => Backlog {
                resync: Some(r.head),
                notices: Vec::new(),
            },
            Some(l) => Backlog {
                resync: None,
                notices: r
                    .buf
                    .iter()
                    // an approval notice carries the head it was raised at,
                    // not a new seq: a client already at that head may have
                    // missed it, so it is sent again (FT-1476)
                    .filter(|e| {
                        e.notice.seq > l || (e.notice.seq == l && e.notice.kind == "approval")
                    })
                    .map(|e| e.notice.clone())
                    .collect(),
            },
        };
        (backlog, rx, r.ord)
    }

    fn show_slot(&self) -> std::sync::MutexGuard<'_, ShowSlot> {
        self.show.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Send a show to every open stream and keep it as the last one. `now_ms`
    /// is the wall clock: the seq is the larger of it and the last seq plus
    /// one, so it keeps growing across a restart. Never a ledger change and
    /// never a `changed` notice. Callable from any thread.
    pub fn show(&self, req: &ShowRequest, now_ms: u64) -> Shown {
        let mut s = self.show_slot();
        s.seq = now_ms.max(s.seq + 1);
        let shown = Shown {
            path: req.path().to_string(),
            label: req.label().to_string(),
            seq: s.seq,
        };
        s.last = Some((Instant::now(), shown.clone()));
        // sent under the lock: a new stream gets this show either as its
        // replay or live, never both (no receiver is fine: nobody watching)
        let _ = self.show_tx.send(shown.clone());
        shown
    }

    /// The last show, if it is under [`SHOW_REPLAY`] old.
    pub fn last_show(&self) -> Option<Shown> {
        self.last_show_at(Instant::now())
    }

    fn last_show_at(&self, now: Instant) -> Option<Shown> {
        let s = self.show_slot();
        let (at, shown) = s.last.as_ref()?;
        (now.saturating_duration_since(*at) < SHOW_REPLAY).then(|| shown.clone())
    }

    /// Start following shows: the last one if it is fresh, and the live
    /// receiver.
    pub(crate) fn subscribe_show(&self) -> (Option<Shown>, broadcast::Receiver<Shown>) {
        let s = self.show_slot();
        let rx = self.show_tx.subscribe();
        let last = s
            .last
            .as_ref()
            .filter(|(at, _)| at.elapsed() < SHOW_REPLAY)
            .map(|(_, shown)| shown.clone());
        (last, rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_stream_has_no_backlog() {
        let h = Hub::new(10);
        h.publish("ledger", "", 11);
        let (b, _rx, _) = h.subscribe(None);
        assert_eq!(b, Backlog::default());
    }

    #[test]
    fn a_reconnect_gets_what_it_missed() {
        let h = Hub::new(10);
        h.publish("ledger", "", 11);
        h.publish("FT", "FT-1", 12);
        h.publish("ledger", "", 15);
        let (b, _rx, _) = h.subscribe(Some(11));
        assert_eq!(b.resync, None);
        let seqs: Vec<u64> = b.notices.iter().map(|n| n.seq).collect();
        assert_eq!(seqs, vec![12, 15]);
        assert_eq!(b.notices[0].id, "FT-1");
        // caught up: nothing to replay
        let (b, _rx, _) = h.subscribe(Some(15));
        assert_eq!(b, Backlog::default());
    }

    #[test]
    fn an_approval_raised_at_the_clients_own_seq_is_replayed() {
        let h = Hub::new(3);
        h.publish("ledger", "", 5);
        h.publish("approval", "", h.head());
        // the client saw seq 5, then dropped before the approval notice
        let (b, _rx, _) = h.subscribe(Some(5));
        assert_eq!(b.resync, None);
        let kinds: Vec<&str> = b.notices.iter().map(|n| n.kind.as_str()).collect();
        assert_eq!(kinds, vec!["approval"]);
    }

    #[test]
    fn too_far_behind_or_from_another_ledger_is_a_resync() {
        let h = Hub::new(1000);
        // before the hub's memory starts
        let (b, _rx, _) = h.subscribe(Some(5));
        assert_eq!(b.resync, Some(1000));
        // ahead of anything published
        let (b, _rx, _) = h.subscribe(Some(5000));
        assert_eq!(b.resync, Some(1000));
        // the ring drops its oldest
        for i in 0..(RING_CAP as u64 + 10) {
            h.publish("ledger", "", 1001 + i);
        }
        let (b, _rx, _) = h.subscribe(Some(1001));
        assert_eq!(b.resync, Some(h.head()));
        assert!(b.notices.is_empty());
        let recent = h.head() - 3;
        let (b, _rx, _) = h.subscribe(Some(recent));
        assert_eq!(b.resync, None);
        assert_eq!(b.notices.len(), 3);
    }

    #[tokio::test]
    async fn live_notices_reach_a_subscriber() {
        let h = Hub::new(0);
        let (_b, mut rx, ord) = h.subscribe(None);
        h.publish("ledger", "", 1);
        let e = rx.recv().await.unwrap();
        assert!(e.ord > ord);
        assert_eq!(e.notice.seq, 1);
    }

    fn req(path: &str, label: &str) -> ShowRequest {
        ShowRequest::new(path, label).unwrap()
    }

    #[test]
    fn a_show_is_kept_apart_from_the_change_ring() {
        let h = Hub::new(10);
        h.publish("ledger", "", 11);
        let s = h.show(&req("/i/FT-1", "Pump A"), 5_000);
        assert_eq!(s.path, "/i/FT-1");
        assert_eq!(s.label, "Pump A");
        // never a change notice, never moves the head
        assert_eq!(h.head(), 11);
        let (b, _rx, _) = h.subscribe(Some(10));
        assert_eq!(b.notices.len(), 1);
        assert_eq!(b.notices[0].kind, "ledger");
    }

    #[test]
    fn show_seqs_grow_from_the_clock_and_never_repeat() {
        let h = Hub::new(0);
        assert_eq!(h.show(&req("/", ""), 5_000).seq, 5_000);
        // the same millisecond, or a clock that went back: still one more
        assert_eq!(h.show(&req("/", ""), 5_000).seq, 5_001);
        assert_eq!(h.show(&req("/", ""), 10).seq, 5_002);
        assert_eq!(h.show(&req("/", ""), 9_000).seq, 9_000);
    }

    #[test]
    fn only_the_last_show_is_replayed_and_only_while_fresh() {
        let h = Hub::new(0);
        assert_eq!(h.last_show(), None);
        h.show(&req("/search", "first"), 1);
        let last = h.show(&req("/views?kind=task", "second"), 2);
        assert_eq!(h.last_show(), Some(last.clone()));
        let (replay, _rx) = h.subscribe_show();
        assert_eq!(replay, Some(last.clone()));
        let later = Instant::now() + SHOW_REPLAY - Duration::from_secs(1);
        assert_eq!(h.last_show_at(later), Some(last));
        let stale = Instant::now() + SHOW_REPLAY + Duration::from_secs(1);
        assert_eq!(h.last_show_at(stale), None);
    }

    #[tokio::test]
    async fn a_live_show_reaches_a_subscriber_once() {
        let h = Hub::new(0);
        let (replay, mut rx) = h.subscribe_show();
        assert_eq!(replay, None);
        let s = h.show(&req("/github", "the runs"), 7);
        assert_eq!(rx.recv().await.unwrap(), s);
        assert!(rx.try_recv().is_err());
    }
}

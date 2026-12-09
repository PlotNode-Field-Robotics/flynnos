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

use std::collections::VecDeque;
use std::sync::Mutex;
use tokio::sync::broadcast;

/// How many recent notices a reconnecting client can be replayed.
pub const RING_CAP: usize = 256;
/// How far a live subscriber may lag before it is told to `resync`.
const LIVE_CAP: usize = 64;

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

pub struct Hub {
    ring: Mutex<Ring>,
    tx: broadcast::Sender<Entry>,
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
                    .filter(|e| e.notice.seq > l)
                    .map(|e| e.notice.clone())
                    .collect(),
            },
        };
        (backlog, rx, r.ord)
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
}

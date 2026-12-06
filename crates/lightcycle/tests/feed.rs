//! The feed: ordering, concurrency, failure paths, bounds, and the two
//! views. Synthetic data only.

use lightcycle::event::{MAX_NAME, MAX_PLANNED_OPS, MAX_TEXT};
use lightcycle::replay::{NoActivityJournal, Replay, ReplayError};
use lightcycle::view::{CallState, aggregate, reconstruct};
use lightcycle::{CallStart, Event, Feed, FeedConfig, Kind, PlannedOp, TurnConfig, TurnId};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

fn manual(cfg: FeedConfig) -> (Arc<Feed>, Arc<AtomicU64>) {
    let now = Arc::new(AtomicU64::new(1_000));
    let n = now.clone();
    let feed = Feed::with_clock(cfg, Box::new(move || n.load(Ordering::SeqCst)));
    (Arc::new(feed), now)
}

fn start<'a>(
    f: &'a Feed,
    session: &'a str,
    group: &'a str,
    tool: &'a str,
) -> lightcycle::Active<'a> {
    f.start(CallStart {
        session,
        explicit_turn: None,
        server: "flynnos",
        group,
        tool,
    })
}

fn plain(v: Vec<Arc<Event>>) -> Vec<Event> {
    v.into_iter().map(|e| Event::clone(&e)).collect()
}

fn kinds(evs: &[Event]) -> Vec<&'static str> {
    evs.iter()
        .map(|e| match e.kind {
            Kind::CallStarted { .. } => "start",
            Kind::CallFinished { .. } => "ok",
            Kind::CallFailed { .. } => "fail",
            Kind::PlanReady { .. } => "plan",
            Kind::ApplyResult { .. } => "apply",
        })
        .collect()
}

#[test]
fn a_plan_and_apply_turn_is_recorded_in_order_and_reconstructed() {
    let (f, now) = manual(FeedConfig::default());
    let sub = f.subscribe();

    let a = start(&f, "agent/s1", "items", "find");
    now.store(1_010, Ordering::SeqCst);
    a.finished("rows 3".into(), 120, false);

    let p = start(&f, "agent/s1", "items", "plan");
    p.plan_ready(
        "pl-1".into(),
        vec![
            PlannedOp {
                group: "items".into(),
                op: "create".into(),
                target: "new task".into(),
            },
            PlannedOp {
                group: "items".into(),
                op: "update".into(),
                target: "FT-5".into(),
            },
        ],
        0,
    );
    p.finished("pl-1, 2 ops".into(), 400, false);

    now.store(1_050, Ordering::SeqCst);
    let ap = start(&f, "agent/s1", "items", "apply");
    let turn = ap.turn_id();
    ap.apply_result(Some("pl-1".into()), 2, 2, Some("rc-7".into()), false);
    now.store(1_060, Ordering::SeqCst);
    ap.finished("rc-7, 2 ops, 2 items".into(), 300, true);

    let evs = f.recent(turn);
    assert_eq!(
        kinds(&evs),
        ["start", "ok", "start", "plan", "ok", "start", "apply", "ok"]
    );
    // seq is gap-free and the subscriber saw exactly the ring, in order
    let seqs: Vec<u64> = evs.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (1..=8).collect::<Vec<_>>());
    assert_eq!(plain(sub.drain()), evs);

    let t = reconstruct(&evs, turn);
    assert_eq!(t.calls.len(), 3);
    assert_eq!((t.ok, t.failed, t.running, t.partial), (3, 0, 0, false));
    assert_eq!(t.first_ms, Some(1_000));
    assert_eq!(t.last_ms, Some(1_060));
    assert_eq!(t.plans.len(), 1);
    assert_eq!(t.plans[0].ops[1].target, "FT-5");
    assert_eq!(
        t.plans[0].applied_by,
        Some((t.calls[2].call_id, Some("rc-7".into())))
    );
    assert_eq!(t.applies[0].receipt.as_deref(), Some("rc-7"));

    // the apply closed the turn: the next call starts a new one
    let next = start(&f, "agent/s1", "items", "find");
    assert_ne!(next.turn_id(), turn);
    next.finished(String::new(), 0, false);
}

#[test]
fn reconstruction_does_not_depend_on_slice_order() {
    let (f, _) = manual(FeedConfig::default());
    let a = start(&f, "s", "items", "get");
    let turn = a.turn_id();
    let b = start(&f, "s", "claims", "claim");
    b.failed("locked".into(), "held by another agent".into());
    a.finished("items 1".into(), 10, false);
    let evs = f.snapshot();
    let mut rev = evs.clone();
    rev.reverse();
    assert_eq!(reconstruct(&evs, turn), reconstruct(&rev, turn));
    assert_eq!(aggregate(&evs), aggregate(&rev));
}

#[test]
fn concurrent_calls_keep_one_order_and_every_call_ends_once() {
    let (f, _) = manual(FeedConfig::default());
    let sub = f.subscribe();
    let threads: Vec<_> = (0..8)
        .map(|i| {
            let f = f.clone();
            std::thread::spawn(move || {
                for j in 0..25 {
                    let a = start(
                        &f,
                        "agent/s",
                        if i % 2 == 0 { "items" } else { "claims" },
                        "t",
                    );
                    if j % 5 == 0 {
                        a.failed("conflict".into(), "changed since read".into());
                    } else {
                        a.finished("ok".into(), 1, false);
                    }
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let evs = f.snapshot();
    assert_eq!(evs.len(), 8 * 25 * 2);
    assert!(evs.windows(2).all(|w| w[0].seq + 1 == w[1].seq));
    assert_eq!(plain(sub.drain()), evs);
    // every start has exactly one terminal event after it
    let mut open = std::collections::BTreeMap::new();
    for e in &evs {
        if matches!(e.kind, Kind::CallStarted { .. }) {
            assert!(open.insert(e.call_id, 0).is_none());
        } else {
            assert!(e.is_terminal());
            *open.get_mut(&e.call_id).expect("start first") += 1;
        }
    }
    assert!(open.values().all(|n| *n == 1));
    let agg = aggregate(&evs);
    assert_eq!(agg.len(), 2);
    for g in &agg {
        assert_eq!((g.calls, g.ok, g.failed, g.running), (100, 80, 20, 0));
    }
}

#[test]
fn overlapping_calls_in_one_session_share_the_turn_and_show_as_running() {
    let (f, now) = manual(FeedConfig {
        turns: TurnConfig {
            idle_gap_ms: 100,
            max_sessions: 16,
        },
        ..Default::default()
    });
    let slow = start(&f, "s", "items", "find");
    now.store(5_000, Ordering::SeqCst); // long past the idle gap
    let fast = start(&f, "s", "items", "get");
    assert_eq!(slow.turn_id(), fast.turn_id());
    fast.finished("items 1".into(), 5, false);
    let turn = slow.turn_id();
    let agg = aggregate(&f.snapshot());
    assert_eq!((agg[0].calls, agg[0].ok, agg[0].running), (2, 1, 1));
    assert_eq!(agg[0].glow(9_999_999, 1_000), 1.0, "running stays lit");
    let t = reconstruct(&f.recent(turn), turn);
    assert_eq!(t.calls[0].state, CallState::Running);
    assert_eq!(t.calls[1].state, CallState::Ok);
    slow.finished("rows 0".into(), 5, false);
    let agg = aggregate(&f.snapshot());
    assert_eq!(agg[0].running, 0);
    assert_eq!(agg[0].last_used_ms, 5_000);
    assert_eq!(agg[0].glow(5_000, 1_000), 1.0);
    assert_eq!(agg[0].glow(5_500, 1_000), 0.5);
    assert_eq!(agg[0].glow(6_000, 1_000), 0.0);
}

#[test]
fn failure_paths_end_the_call_with_a_code() {
    let (f, _) = manual(FeedConfig::default());
    let a = start(&f, "s", "items", "apply");
    let turn = a.turn_id();
    a.failed("plan_expired".into(), "pl-3 expired; plan again".into());
    // a handle dropped without a result (a panic in the tool) still ends
    {
        let _b = start(&f, "s", "items", "get");
    }
    let t = reconstruct(&f.recent(turn), turn);
    assert_eq!(t.failed, 2);
    assert_eq!(
        t.calls[0].state,
        CallState::Failed {
            code: "plan_expired".into()
        }
    );
    assert_eq!(
        t.calls[1].state,
        CallState::Failed {
            code: "internal_error".into()
        }
    );
    // a failed apply does not close the turn
    let c = start(&f, "s", "items", "plan");
    assert_eq!(c.turn_id(), turn);
}

#[test]
fn the_ring_is_bounded_and_a_cut_turn_is_marked_partial() {
    let (f, _) = manual(FeedConfig {
        capacity: 5,
        ..Default::default()
    });
    let a = start(&f, "s", "items", "find");
    let turn = a.turn_id();
    for _ in 0..3 {
        start(&f, "s", "items", "get").finished(String::new(), 0, false);
    }
    a.finished("late".into(), 0, false);
    let st = f.stats();
    assert_eq!(st.len, 5);
    assert_eq!(st.evicted, 3);
    assert_eq!(st.next_seq, 9);
    let t = reconstruct(&f.recent(turn), turn);
    assert!(t.partial);
    let late = t.calls.iter().find(|c| c.text == "late").unwrap();
    assert_eq!(late.start_ms, None);
    assert_eq!(late.group, None);
    // aggregates skip what they cannot place
    let agg = aggregate(&f.snapshot());
    assert_eq!(
        (agg[0].calls, agg[0].ok, agg[0].failed, agg[0].running),
        (2, 2, 0, 0)
    );
    // catch-up after a lag
    assert_eq!(f.since(7).iter().map(|e| e.seq).collect::<Vec<_>>(), [8]);
}

#[test]
fn text_and_lists_are_bounded() {
    let (f, _) = manual(FeedConfig::default());
    let long = "x".repeat(10_000);
    let a = f.start(CallStart {
        session: &long,
        explicit_turn: None,
        server: &long,
        group: &long,
        tool: &long,
    });
    let ops = (0..MAX_PLANNED_OPS + 7)
        .map(|_| PlannedOp {
            group: long.clone(),
            op: long.clone(),
            target: long.clone(),
        })
        .collect();
    a.plan_ready(long.clone(), ops, 0);
    a.failed(long.clone(), long.clone());
    for e in f.snapshot() {
        match e.kind {
            Kind::CallStarted {
                server,
                group,
                tool,
                session,
            } => {
                for s in [server, group, tool, session] {
                    assert!(s.len() <= MAX_NAME);
                }
            }
            Kind::PlanReady {
                plan_id,
                ops,
                more_ops,
            } => {
                assert!(plan_id.len() <= MAX_NAME);
                assert_eq!(ops.len(), MAX_PLANNED_OPS);
                assert_eq!(more_ops, 7);
                assert!(ops.iter().all(|o| o.target.len() <= MAX_NAME));
            }
            Kind::CallFailed { code, message, .. } => {
                assert!(code.len() <= MAX_NAME);
                assert!(message.len() <= MAX_TEXT);
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn a_slow_subscriber_lags_instead_of_blocking_and_a_dropped_one_is_removed() {
    let (f, _) = manual(FeedConfig {
        subscriber_buffer: 2,
        max_subscribers: 2,
        ..Default::default()
    });
    let slow = f.subscribe();
    let gone = f.subscribe();
    drop(gone);
    for _ in 0..5 {
        start(&f, "s", "items", "get").finished(String::new(), 0, false);
    }
    assert!(!slow.is_closed());
    assert_eq!(slow.drain().len(), 2);
    assert_eq!(slow.lagged(), 8);
    assert_eq!(f.stats().subscribers, 1);
    // the subscriber cap drops the oldest
    let _b = f.subscribe();
    let _c = f.subscribe();
    assert_eq!(f.stats().subscribers, 2);
    start(&f, "s", "items", "get").finished(String::new(), 0, false);
    assert!(slow.is_closed(), "the cap closed the oldest subscriber");
    assert!(slow.recv_timeout(Duration::from_millis(1)).is_none());
}

#[test]
fn explicit_turn_keys_group_calls_across_gaps() {
    let (f, now) = manual(FeedConfig {
        turns: TurnConfig {
            idle_gap_ms: 10,
            max_sessions: 16,
        },
        ..Default::default()
    });
    let go = |key| {
        let a = f.start(CallStart {
            session: "s",
            explicit_turn: Some(key),
            server: "flynnos",
            group: "items",
            tool: "find",
        });
        let t = a.turn_id();
        a.finished(String::new(), 0, false);
        t
    };
    let a = go("k1");
    now.store(99_999, Ordering::SeqCst);
    assert_eq!(go("k1"), a);
    assert_ne!(go("k2"), a);
    assert_eq!(f.turns().len(), 2);
}

#[test]
fn ledger_replay_is_a_stub_for_now() {
    assert_eq!(
        NoActivityJournal.replay_turn(TurnId::new(0, 1)),
        Err(ReplayError::Unsupported)
    );
}

#[test]
fn a_turn_whose_earlier_calls_were_cut_out_whole_is_partial() {
    let (f, _) = manual(FeedConfig::new(4, TurnConfig::default()));
    let a = start(&f, "s", "items", "find");
    let turn = a.turn_id();
    a.finished("rows 1".into(), 1, false);
    for _ in 0..2 {
        start(&f, "s", "items", "get").finished(String::new(), 0, false);
    }
    // the first call (seq 1 and 2) is gone; every call left is whole
    let evs = f.recent(turn);
    assert_eq!(evs.first().map(|e| e.seq), Some(3));
    assert!(
        !reconstruct(&evs, turn).partial,
        "a slice alone cannot tell"
    );
    assert_eq!(f.turn_first_seq(turn), Some(1));
    let t = f.timeline(turn);
    assert!(t.partial);
    assert_eq!((t.calls.len(), t.ok), (2, 2));
    // a turn still whole in the ring is not partial
    let (g, _) = manual(FeedConfig::default());
    let b = start(&g, "s", "items", "find");
    let turn = b.turn_id();
    b.finished(String::new(), 0, false);
    assert!(!g.timeline(turn).partial);
}

#[test]
fn ids_carry_the_boot_epoch_so_restarts_never_collide() {
    let one = Feed::default();
    let two = Feed::default();
    assert_ne!(one.epoch(), two.epoch());
    let a = one.start(CallStart {
        session: "s",
        explicit_turn: None,
        server: "f",
        group: "g",
        tool: "t",
    });
    let b = two.start(CallStart {
        session: "s",
        explicit_turn: None,
        server: "f",
        group: "g",
        tool: "t",
    });
    assert_eq!((a.call_id().n, b.call_id().n), (1, 1));
    assert_ne!(a.call_id(), b.call_id());
    assert_ne!(a.turn_id(), b.turn_id());
    drop((a, b));
    let e1 = one.snapshot();
    assert!(e1.iter().all(|e| e.epoch == one.epoch()));
    let pinned = Feed::new(FeedConfig {
        epoch: Some(7),
        ..Default::default()
    });
    assert_eq!(pinned.stats().epoch, 7);
}

#[test]
fn a_dropped_feed_closes_its_subscribers() {
    let f = Feed::default();
    let sub = f.subscribe();
    drop(f);
    assert!(sub.is_closed());
    assert!(sub.try_recv().is_none());
}

#[test]
fn a_long_lived_turn_whose_first_seq_was_forgotten_is_partial() {
    let (f, _) = manual(FeedConfig::new(64, TurnConfig::default()));
    let go = |key: &str| {
        let a = f.start(CallStart {
            session: "s",
            explicit_turn: Some(key),
            server: "flynnos",
            group: "items",
            tool: "find",
        });
        let t = a.turn_id();
        a.finished(String::new(), 0, false);
        t
    };
    let long = go("long");
    for i in 0..200 {
        go(&format!("other-{i}"));
    }
    assert_eq!(go("long"), long);
    assert_eq!(f.turn_first_seq(long), None, "forgotten");
    let t = f.timeline(long);
    assert_eq!(t.calls.len(), 1);
    assert!(t.partial);
    // a recent turn is still whole
    let fresh = go("fresh");
    assert!(!f.timeline(fresh).partial);
}

#[test]
fn tail_returns_only_the_newest_in_order() {
    let (f, _) = manual(FeedConfig::default());
    for _ in 0..5 {
        start(&f, "s", "items", "find").finished(String::new(), 0, false);
    }
    let all = f.snapshot();
    let t = f.tail(3);
    assert_eq!(t.len(), 3);
    assert_eq!(
        t.iter().map(|e| e.seq).collect::<Vec<_>>(),
        all[all.len() - 3..]
            .iter()
            .map(|e| e.seq)
            .collect::<Vec<_>>()
    );
    assert_eq!(f.tail(0).len(), 0);
    assert_eq!(f.tail(1000).len(), all.len());
}

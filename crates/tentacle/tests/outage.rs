//! A Kora that is restarting (FT-1376): nothing is lost or sent under a new
//! id, the wait is short and spread, and the log says nothing of a short
//! outage. Synthetic data only.

use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kora_core::{Event, Severity, Source};
use tentacle::keys::DeviceKey;
use tentacle::push::{self, AWAY_MAX_WAIT_MS, AWAY_QUIET_MS, Backoff, PushLog, Step};
use tentacle::spool::{Kind, Spool};

type Answer = Result<(u16, Option<u64>), &'static str>;
type Ids = Arc<Mutex<Vec<String>>>;

/// Answers in turn, and remembers the `batch_id` of every post.
struct Script {
    answers: Mutex<VecDeque<Answer>>,
    ids: Ids,
}

impl push::Transport for Script {
    fn post(
        &self,
        _path: &str,
        body: &[u8],
        _headers: &[(&'static str, String)],
    ) -> Result<push::Response, String> {
        let v: serde_json::Value = serde_json::from_slice(body).unwrap();
        let id = v["batch_id"].as_str().unwrap().to_string();
        self.ids.lock().unwrap().push(id);
        match self.answers.lock().unwrap().pop_front() {
            Some(Ok((status, retry_after_s))) => Ok(push::Response {
                status,
                body: b"{}".to_vec(),
                retry_after_s,
            }),
            Some(Err(why)) => Err(why.into()),
            None => Err("connection failed".into()),
        }
    }
}

fn pusher(answers: Vec<Answer>) -> (push::Pusher, Ids) {
    let ids: Ids = Default::default();
    let script = Script {
        answers: Mutex::new(answers.into()),
        ids: ids.clone(),
    };
    let p = push::Pusher::new(
        Box::new(script),
        DeviceKey::from_seed([3; 32]),
        "DV-13",
        200,
        Duration::from_secs(300),
    );
    (p, ids)
}

fn spool_with(n: usize) -> Mutex<Spool> {
    let mut s = Spool::in_memory(1 << 20);
    for i in 0..n {
        let e = Event::new(
            "DV-13",
            Source::Journal,
            1,
            Severity::Info,
            format!("line {i}"),
        );
        s.push(
            Kind::Event,
            Severity::Info,
            serde_json::to_value(&e).unwrap(),
        )
        .unwrap();
    }
    Mutex::new(s)
}

#[test]
fn an_outage_keeps_the_batch_and_sends_it_again_under_its_id() {
    // no connection, a lost answer, then the proxy answering for her
    let (mut p, ids) = pusher(vec![
        Err("connection failed"),
        Err("timed out"),
        Ok((502, None)),
        Ok((200, None)),
    ]);
    let sp = spool_with(3);
    let mut ev = Vec::new();
    let mut now = 1_000_000;
    for _ in 0..3 {
        assert!(matches!(p.step(&sp, now, &mut ev), Step::Retry(_)));
        assert!(p.away());
        assert_eq!(sp.lock().unwrap().depth(), 3, "nothing is given up");
        now = p.backoff.until_ms;
    }
    assert!(matches!(
        p.step(&sp, now, &mut ev),
        Step::Delivered { items: 3, .. }
    ));
    assert!(!p.away());
    assert_eq!(sp.lock().unwrap().depth(), 0);
    let ids = ids.lock().unwrap();
    assert_eq!(ids.len(), 4);
    assert!(ids.iter().all(|i| *i == ids[0]), "{ids:?}");
    assert!(ev.is_empty());
}

#[test]
fn only_an_unreached_kora_or_a_502_503_504_is_away() {
    for (answer, away) in [
        (Err("connection failed"), true),
        (Err("timed out"), true),
        (Err("TLS error"), false),
        (Ok((502, None)), true),
        (Ok((503, None)), true),
        (Ok((504, None)), true),
        (Ok((400, None)), false),
        (Ok((401, None)), false),
        (Ok((403, None)), false),
        (Ok((413, None)), false),
        (Ok((429, None)), false),
        (Ok((500, None)), false),
    ] {
        let (mut p, _) = pusher(vec![answer]);
        p.step(&spool_with(2), 1000, &mut Vec::new());
        assert_eq!(p.away(), away, "{answer:?}");
    }
}

#[test]
fn a_parked_item_keeps_its_batch_id_when_the_answer_is_lost() {
    // refused alone, so parked; then the answer to its own try is lost
    let (mut p, ids) = pusher(vec![
        Ok((400, None)),
        Err("timed out"),
        Err("timed out"),
        Ok((200, None)),
    ]);
    let sp = spool_with(1);
    let mut ev = Vec::new();
    let mut now = 1_000_000;
    assert!(matches!(p.step(&sp, now, &mut ev), Step::Parked(_)));
    for _ in 0..1000 {
        if sp.lock().unwrap().depth() == 0 {
            break;
        }
        now += 10_000;
        p.step(&sp, now, &mut ev);
    }
    assert_eq!(sp.lock().unwrap().depth(), 0);
    let ids = ids.lock().unwrap();
    assert_eq!(ids.len(), 4, "{ids:?}");
    assert!(ids[1].starts_with("p-"), "{ids:?}");
    assert_eq!(ids[1], ids[2]);
    assert_eq!(ids[1], ids[3]);
    assert!(kora_core::batch::valid_batch_id(&ids[1]), "{ids:?}");
}

#[test]
fn an_away_kora_is_tried_within_half_a_minute_and_not_all_at_once() {
    let mut b = Backoff::new(Duration::from_secs(300));
    let mut now = 1_000_000;
    for _ in 0..12 {
        b.fail_away(now, None);
        let wait = b.until_ms - now;
        assert!(wait > 0 && wait <= AWAY_MAX_WAIT_MS, "{wait}");
        now = b.until_ms;
    }
    // at the longest wait, devices that failed in the same millisecond
    // still spread out
    let waits: BTreeSet<i64> = (0..20)
        .map(|_| {
            b.fail_away(now, None);
            b.until_ms - now
        })
        .collect();
    assert!(waits.len() > 1, "{waits:?}");
    assert!(*waits.first().unwrap() >= AWAY_MAX_WAIT_MS * 3 / 4);
}

#[test]
fn retry_after_is_waited_out() {
    for status in [502, 503, 504] {
        let (mut p, _) = pusher(vec![Ok((status, Some(90)))]);
        p.step(&spool_with(1), 1000, &mut Vec::new());
        let wait = p.backoff.until_ms - 1000;
        assert!((90_000..=112_500).contains(&wait), "{status}: {wait}");
    }
}

#[test]
fn a_short_outage_writes_nothing() {
    let mut log = PushLog::default();
    let mut now = 1_000;
    while now < 1_000 + AWAY_QUIET_MS {
        assert_eq!(log.failed_away(now, "Kora answered HTTP 502"), None);
        now += 5_000;
    }
    assert_eq!(log.delivered(now), None, "nor when it works again");
}

#[test]
fn a_long_outage_writes_one_line_and_one_when_it_ends() {
    let mut log = PushLog::default();
    let lines: Vec<String> = (0..2_000)
        .filter_map(|i| log.failed_away(1_000 + i * 30_000, "connection failed"))
        .collect();
    assert_eq!(lines.len(), 1, "no reminders: {lines:?}");
    assert_eq!(
        lines[0],
        "push to Kora failed for 120s (5 tries): connection failed"
    );
    let back = log.delivered(90_000_000).unwrap();
    assert!(back.contains("works again after 2000"), "{back}");
    assert_eq!(log.delivered(90_001_000), None);
    // the next outage starts afresh
    assert_eq!(log.failed_away(91_000_000, "connection failed"), None);
}

#[test]
fn one_try_before_a_sleep_and_one_after_it_are_not_an_outage() {
    let mut log = PushLog::default();
    assert_eq!(log.failed_away(1_000, "connection failed"), None);
    assert_eq!(log.failed_away(36_000_000, "connection failed"), None);
    assert_eq!(log.delivered(36_010_000), None);
}

#[test]
fn a_refusal_is_said_at_once_even_during_an_outage() {
    let mut log = PushLog::default();
    assert_eq!(log.failed_away(1_000, "connection failed"), None);
    let line = log.failed(3_000, "Kora answered HTTP 401").unwrap();
    assert!(line.ends_with("failed: Kora answered HTTP 401"), "{line}");
    assert!(log.delivered(4_000).is_some());

    // and right after the outage line, not a minute later
    let mut log = PushLog::default();
    for i in 0..5 {
        log.failed_away(1_000 + i * 30_000, "connection failed");
    }
    let line = log.failed(122_000, "Kora answered HTTP 401").unwrap();
    assert!(line.contains("HTTP 401"), "{line}");
    assert_eq!(log.failed(123_000, "Kora answered HTTP 400"), None);
}

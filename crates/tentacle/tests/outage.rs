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
        assert_eq!(log.failed_away(now, "Kora answered HTTP 502", 0), None);
        now += 5_000;
    }
    assert_eq!(log.delivered(now), None, "nor when it works again");
}

#[test]
fn a_long_outage_is_said_once_then_every_ten_minutes() {
    let mut log = PushLog::default();
    // 42 minutes of tries, 30 s apart
    let lines: Vec<String> = (0..=84)
        .filter_map(|i| log.failed_away(1_000 + i * 30_000, "connection failed", 0))
        .collect();
    assert_eq!(lines.len(), 5, "{lines:?}");
    assert_eq!(
        lines[0],
        "push to Kora failed for 120s (5 tries): connection failed"
    );
    assert_eq!(
        lines[1],
        "push to Kora still failing for 720s (25 tries): connection failed"
    );
    let back = log.delivered(1_000 + 85 * 30_000).unwrap();
    assert!(back.contains("works again after 85"), "{back}");
    assert_eq!(log.delivered(3_000_000), None);
    // the next outage starts afresh
    assert_eq!(log.failed_away(9_000_000, "connection failed", 0), None);
}

/// One restart every ten minutes, all day.
#[test]
fn a_deploy_every_ten_minutes_stays_quiet() {
    let mut log = PushLog::default();
    for deploy in 0..30 {
        let from = 1_000 + deploy * 600_000;
        for i in 0..3 {
            let at = from + i * 20_000;
            assert_eq!(log.failed_away(at, "Kora answered HTTP 502", 0), None);
        }
        assert_eq!(log.delivered(from + 60_000), None);
        for i in 2..10 {
            assert_eq!(log.delivered(from + i * 60_000), None);
        }
    }
}

/// Up for a moment every 90 s is never two minutes down, and still said.
#[test]
fn a_server_that_is_mostly_down_is_said() {
    let mut log = PushLog::default();
    let mut lines = Vec::new();
    for cycle in 0..40 {
        let from = 1_000 + cycle * 90_000;
        for i in 0..4 {
            lines.extend(log.failed_away(from + i * 20_000, "connection failed", 0));
        }
        lines.extend(log.delivered(from + 80_000));
    }
    // an hour of it: one line every ten minutes or so, and no "works again"
    assert!((5..=7).contains(&lines.len()), "{lines:?}");
    for l in &lines {
        assert!(l.contains("keeps failing"), "{l}");
    }
}

#[test]
fn tries_before_and_after_a_sleep_are_not_one_outage() {
    let mut log = PushLog::default();
    assert_eq!(log.failed_away(1_000, "connection failed", 0), None);
    // and two just after it woke
    assert_eq!(log.failed_away(36_000_000, "connection failed", 0), None);
    assert_eq!(log.failed_away(36_010_000, "connection failed", 0), None);
    assert_eq!(log.delivered(36_020_000), None);
}

#[test]
fn a_refusal_is_said_at_once_even_during_an_outage() {
    let mut log = PushLog::default();
    assert_eq!(log.failed_away(1_000, "connection failed", 0), None);
    let line = log.failed(3_000, "Kora answered HTTP 401").unwrap();
    assert!(line.ends_with("failed: Kora answered HTTP 401"), "{line}");
    assert!(log.delivered(4_000).is_some());

    // and right after the outage line, not a minute later
    let mut log = PushLog::default();
    for i in 0..5 {
        log.failed_away(1_000 + i * 30_000, "connection failed", 0);
    }
    let line = log.failed(122_000, "Kora answered HTTP 401").unwrap();
    assert!(line.contains("HTTP 401"), "{line}");
    assert_eq!(log.failed(123_000, "Kora answered HTTP 400"), None);
}

#[test]
fn a_long_retry_after_is_not_taken_for_a_sleep() {
    // past 720 s the quarter on top is longer than the gap allowed
    for asked in [300_000, 1_000_000, 3_600_000] {
        let mut log = PushLog::default();
        let apart = asked + asked / 4;
        let lines: Vec<String> = (0..4)
            .filter_map(|i| log.failed_away(1_000 + i * apart, "x", asked))
            .collect();
        assert!(!lines.is_empty(), "{asked}");
    }
}

#[test]
fn a_clock_set_back_leaves_nothing_counted() {
    // flapping, then the clock is set back an hour
    let mut log = PushLog::default();
    let t = 10_000_000;
    for i in 0..3 {
        assert_eq!(log.failed_away(t + i * 60_000, "x", 0), None);
        assert_eq!(log.delivered(t + i * 60_000 + 50_000), None);
    }
    // the same again after it: counted from nothing, so said as late as the
    // first time would be, and no sooner or later
    let t = t - 3_600_000;
    let lines: Vec<String> = (0..4)
        .filter_map(|i| {
            let at = t + i * 60_000;
            let line = log.failed_away(at, "x", 0);
            assert_eq!(log.delivered(at + 50_000), None);
            line
        })
        .collect();
    assert_eq!(lines.len(), 0, "{lines:?}");
    let line = log.failed_away(t + 4 * 60_000, "x", 0).unwrap();
    assert!(line.contains("200s of the last 600s"), "{line}");
}

#[test]
fn a_still_refused_item_does_not_work_again() {
    let mut log = PushLog::default();
    assert!(
        log.failed(1_000, "Kora answered HTTP 500 to a x item")
            .is_some()
    );
    log.still_refused(2_000);
    assert!(log.is_failing());
    assert!(log.delivered(3_000).unwrap().contains("works again"));
    // and a quiet outage that ends in a refusal is forgotten
    assert_eq!(log.failed_away(10_000, "connection failed", 0), None);
    log.still_refused(20_000);
    assert!(!log.is_failing());
}

#[test]
fn items_tried_on_their_own_can_leave_another_way() {
    let (mut p, _) = pusher(vec![Ok((400, None))]);
    let sp = spool_with(1);
    assert!(!push::has_probe_items(&sp.lock().unwrap()));
    assert!(matches!(
        p.step(&sp, 1_000, &mut Vec::new()),
        Step::Parked(_)
    ));
    assert!(push::has_probe_items(&sp.lock().unwrap()));
    let seqs: Vec<u64> = sp.lock().unwrap().parked().map(|i| i.seq).collect();
    sp.lock().unwrap().ack(&seqs).unwrap();
    assert!(!push::has_probe_items(&sp.lock().unwrap()));
}

/// She took an item tried on its own and the answer was lost: it is tried
/// again before another of its shape can get through and unpark it.
#[test]
fn a_lost_answer_is_asked_for_again_before_another_item() {
    let (mut p, ids) = pusher(vec![
        Ok((400, None)), // both
        Ok((400, None)), // one, parked
        Ok((400, None)), // the other, parked
        Err("timed out"),
        Ok((502, None)),
        Ok((200, None)),
        Ok((200, None)),
    ]);
    let sp = spool_with(2);
    let mut now = 1_000_000;
    for _ in 0..1000 {
        if sp.lock().unwrap().depth() == 0 {
            break;
        }
        p.step(&sp, now, &mut Vec::new());
        now += 10_000;
    }
    assert_eq!(sp.lock().unwrap().depth(), 0);
    let ids = ids.lock().unwrap();
    assert!(ids.len() >= 7, "{ids:?}");
    assert!(ids[3].starts_with("p-"), "{ids:?}");
    assert_eq!(ids[4], ids[3], "{ids:?}");
    assert_eq!(ids[5], ids[3], "{ids:?}");
    assert_ne!(ids[6], ids[3], "{ids:?}");
}

/// Never answers a batch with the poisoned line in it; takes all else,
/// unless everything is down.
struct Poisoned {
    down: Arc<Mutex<bool>>,
    posts: Arc<Mutex<Vec<String>>>,
}

impl push::Transport for Poisoned {
    fn post(
        &self,
        _path: &str,
        body: &[u8],
        _headers: &[(&'static str, String)],
    ) -> Result<push::Response, String> {
        let text = String::from_utf8_lossy(body).into_owned();
        self.posts.lock().unwrap().push(text.clone());
        if *self.down.lock().unwrap() || text.contains("poisoned") {
            return Err("timed out".into());
        }
        Ok(push::Response {
            status: 200,
            body: b"{}".to_vec(),
            retry_after_s: None,
        })
    }
}

fn beat(seq: u64) -> kora_core::Heartbeat {
    kora_core::Heartbeat {
        v: kora_core::wire::HEARTBEAT_V,
        device: "DV-13".into(),
        time_ms: 1000,
        seq,
        tentacle_version: tentacle::VERSION.into(),
        interval_ms: 60_000,
        uptime_s: 5,
        spool_depth: 0,
        spool_dropped: 0,
        parked: 0,
        held: 0,
        collectors: Default::default(),
        units: None,
        state: None,
    }
}

/// The same item, this time in the batches: as after a restart, when a
/// success put it back into one.
#[test]
fn a_batch_that_never_gets_an_answer_is_split_down_to_its_item() {
    let posts: Arc<Mutex<Vec<String>>> = Default::default();
    let down = Arc::new(Mutex::new(true));
    let mut p = push::Pusher::new(
        Box::new(Poisoned {
            down: down.clone(),
            posts: posts.clone(),
        }),
        DeviceKey::from_seed([3; 32]),
        "DV-13",
        200,
        Duration::from_secs(2),
    );
    let sp = spool_with(3);
    for line in ["poisoned", "after one", "after two"] {
        let e = Event::new("DV-13", Source::Journal, 1, Severity::Info, line);
        let v = serde_json::to_value(&e).unwrap();
        sp.lock()
            .unwrap()
            .push(Kind::Event, Severity::Info, v)
            .unwrap();
    }
    let mut now = 1_000_000;
    let mut notes = Vec::new();
    // an outage, however long, splits nothing
    for n in 0..100 {
        p.heartbeat(beat(n));
        p.step(&sp, now, &mut Vec::new());
        now += 10_000;
    }
    assert_eq!(sp.lock().unwrap().depth(), 6);
    assert_eq!(sp.lock().unwrap().parked().count(), 0);
    *down.lock().unwrap() = false;
    for n in 0..2000 {
        if n % 4 == 0 {
            p.heartbeat(beat(100 + n));
        }
        p.step(&sp, now, &mut Vec::new());
        notes.extend(p.take_notes());
        now += 500;
    }
    let sp = sp.lock().unwrap();
    let left: Vec<String> = sp
        .peek(usize::MAX)
        .iter()
        .map(|i| i.body.to_string())
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].contains("poisoned"), "{left:?}");
    assert_eq!(sp.parked().count(), 1);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(!notes[0].contains("poisoned"), "{notes:?}");
}

#[test]
fn an_item_that_never_gets_an_answer_does_not_hold_up_the_rest() {
    let down = Arc::new(Mutex::new(true));
    let posts: Arc<Mutex<Vec<String>>> = Default::default();
    let mut p = push::Pusher::new(
        Box::new(Poisoned {
            down: down.clone(),
            posts: posts.clone(),
        }),
        DeviceKey::from_seed([3; 32]),
        "DV-13",
        200,
        Duration::from_secs(2),
    );
    let sp = spool_with(2);
    let other = |line: &str, source: Source| {
        let e = Event::new("DV-13", source, 1, Severity::Info, line);
        sp.lock()
            .unwrap()
            .push(
                Kind::Event,
                Severity::Info,
                serde_json::to_value(&e).unwrap(),
            )
            .unwrap();
    };
    // the newest, so it is tried first
    other("poisoned", Source::Journal);
    let all: Vec<u64> = sp
        .lock()
        .unwrap()
        .peek(usize::MAX)
        .iter()
        .map(|i| i.seq)
        .collect();
    sp.lock().unwrap().set_parked(&all, true);
    let mut now = 1_000_000;
    // an outage, however long, does not use up its turns
    for _ in 0..50 {
        p.step(&sp, now, &mut Vec::new());
        now += 10_000;
    }
    {
        let posts = posts.lock().unwrap();
        assert!(posts.len() > 10, "{}", posts.len());
        assert!(posts.iter().all(|b| b.contains("poisoned")), "{posts:?}");
    }
    *down.lock().unwrap() = false;
    for n in 0..1000 {
        // other pushes get through meanwhile, between its tries
        if n % 3 == 0 {
            other("other traffic", Source::Kmsg);
        }
        p.step(&sp, now, &mut Vec::new());
        now += 500;
    }
    let sp = sp.lock().unwrap();
    let left: Vec<String> = sp
        .peek(usize::MAX)
        .iter()
        .map(|i| i.body.to_string())
        .filter(|b| !b.contains("other traffic"))
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].contains("poisoned"), "{left:?}");
    assert_eq!(sp.parked().count(), 1);
}

#[test]
fn retry_after_zero_is_not_a_busy_loop() {
    for status in [429, 502, 503, 504] {
        let (mut p, ids) = pusher(vec![Ok((status, Some(0))), Ok((200, None))]);
        let sp = spool_with(1);
        p.step(&sp, 1_000_000, &mut Vec::new());
        assert_eq!(
            p.step(&sp, 1_001_499, &mut Vec::new()),
            Step::Waiting,
            "{status}"
        );
        assert_eq!(ids.lock().unwrap().len(), 1, "{status}");
        p.step(&sp, 1_003_000, &mut Vec::new());
        assert_eq!(ids.lock().unwrap().len(), 2, "{status}");
    }
}

#[test]
fn two_items_tried_on_their_own_have_two_ids() {
    let (mut p, ids) = pusher(vec![
        Ok((400, None)), // both
        Ok((400, None)), // the first, parked
        Ok((400, None)), // the second, parked
        Ok((200, None)),
        Ok((200, None)),
    ]);
    // of two shapes, so that one getting through does not unpark the other
    let sp = spool_with(1);
    let e = Event::new("DV-13", Source::Kmsg, 1, Severity::Info, "another");
    sp.lock()
        .unwrap()
        .push(
            Kind::Event,
            Severity::Info,
            serde_json::to_value(&e).unwrap(),
        )
        .unwrap();
    let mut now = 1_000_000;
    for _ in 0..1000 {
        if sp.lock().unwrap().depth() == 0 {
            break;
        }
        p.step(&sp, now, &mut Vec::new());
        now += 10_000;
    }
    assert_eq!(sp.lock().unwrap().depth(), 0);
    let ids = ids.lock().unwrap();
    let probes: BTreeSet<&String> = ids.iter().filter(|i| i.starts_with("p-")).collect();
    assert_eq!(probes.len(), 2, "{ids:?}");
}

/// Answers every post with one status and body.
struct Says(u16, &'static str);

impl push::Transport for Says {
    fn post(
        &self,
        _path: &str,
        _body: &[u8],
        _headers: &[(&'static str, String)],
    ) -> Result<push::Response, String> {
        Ok(push::Response {
            status: self.0,
            body: self.1.as_bytes().to_vec(),
            retry_after_s: None,
        })
    }
}

#[test]
fn koras_own_503_is_a_refusal_and_her_restart_is_not() {
    for (body, away) in [
        ("", true),
        ("<html>503 Service Unavailable</html>", true),
        (r#"{"error":"restarting","retry_after_s":5}"#, true),
        (r#"{"error":"store_unavailable"}"#, false),
    ] {
        let mut p = push::Pusher::new(
            Box::new(Says(503, body)),
            DeviceKey::from_seed([3; 32]),
            "DV-13",
            200,
            Duration::from_secs(300),
        );
        let Step::Retry(why) = p.step(&spool_with(1), 1_000, &mut Vec::new()) else {
            panic!("{body}");
        };
        assert_eq!(p.away(), away, "{body}");
        assert_eq!(why.contains("store_unavailable"), !away, "{why}");
    }
}

/// Takes heartbeats sent on their own; while `broken`, no batch of items
/// gets an answer.
struct NoItems {
    broken: Arc<Mutex<bool>>,
}

impl push::Transport for NoItems {
    fn post(
        &self,
        _path: &str,
        body: &[u8],
        _headers: &[(&'static str, String)],
    ) -> Result<push::Response, String> {
        let v: serde_json::Value = serde_json::from_slice(body).unwrap();
        let alone = v["batch_id"].as_str().unwrap().starts_with("h-");
        if !alone && *self.broken.lock().unwrap() {
            return Err("timed out".into());
        }
        Ok(push::Response {
            status: 200,
            body: b"{}".to_vec(),
            retry_after_s: None,
        })
    }
}

/// Step `steps` times, half a second apart, with a heartbeat now and then.
/// Gives what was noted for the log.
fn keep_pushing(p: &mut push::Pusher, sp: &Mutex<Spool>, now: &mut i64, steps: u64) -> Vec<String> {
    let mut notes = Vec::new();
    for n in 0..steps {
        if n % 4 == 0 {
            p.heartbeat(beat(n));
        }
        p.step(sp, *now, &mut Vec::new());
        notes.extend(p.take_notes());
        *now += 500;
    }
    notes
}

#[test]
fn a_kora_that_answers_no_items_does_not_get_the_whole_spool_parked() {
    let broken = Arc::new(Mutex::new(true));
    let mut p = push::Pusher::new(
        Box::new(NoItems {
            broken: broken.clone(),
        }),
        DeviceKey::from_seed([3; 32]),
        "DV-13",
        200,
        Duration::from_secs(2),
    );
    let sp = spool_with(40);
    let mut now = 1_000_000;
    let notes = keep_pushing(&mut p, &sp, &mut now, 6000);
    assert_eq!(sp.lock().unwrap().depth(), 40);
    let parked = sp.lock().unwrap().parked().count();
    assert_eq!(parked, push::SILENT_LIMIT as usize);
    let said = notes
        .iter()
        .filter(|n| n.contains("path for items"))
        .count();
    assert_eq!(said, 1, "{notes:?}");
    *broken.lock().unwrap() = false;
    keep_pushing(&mut p, &sp, &mut now, 4000);
    assert_eq!(sp.lock().unwrap().depth(), 0);
}

#[test]
fn more_bad_items_than_the_limit_do_not_hold_up_the_rest() {
    let mut p = push::Pusher::new(
        Box::new(Poisoned {
            down: Default::default(),
            posts: Default::default(),
        }),
        DeviceKey::from_seed([3; 32]),
        "DV-13",
        200,
        Duration::from_secs(2),
    );
    let sp = spool_with(0);
    let bad = push::SILENT_LIMIT as usize + 1;
    let lines = std::iter::repeat_n("poisoned", bad).chain(std::iter::repeat_n("good", 5));
    for line in lines {
        let e = Event::new("DV-13", Source::Journal, 1, Severity::Info, line);
        let v = serde_json::to_value(&e).unwrap();
        sp.lock()
            .unwrap()
            .push(Kind::Event, Severity::Info, v)
            .unwrap();
    }
    let mut now = 1_000_000;
    keep_pushing(&mut p, &sp, &mut now, 6000);
    let sp = sp.lock().unwrap();
    assert_eq!(sp.depth(), bad as u64);
    assert!(
        sp.peek(usize::MAX)
            .iter()
            .all(|i| i.body.to_string().contains("poisoned"))
    );
}

#[test]
fn a_batch_split_on_a_503_still_waits_out_her_retry_after() {
    let slow = Ok((503, Some(100)));
    let fine = Ok((200, None));
    let (mut p, ids) = pusher(vec![slow, fine, slow, fine, slow]);
    let sp = spool_with(2);
    p.step(&sp, 1_000_000, &mut Vec::new());
    let mut last = Step::Idle;
    for now in [1_200_000, 1_400_000] {
        // a heartbeat gets through between the tries
        p.heartbeat(beat(1));
        p.step(&sp, now, &mut Vec::new());
        last = p.step(&sp, now, &mut Vec::new());
    }
    assert!(
        matches!(&last, Step::Retry(why) if why.contains("halving")),
        "{last:?}"
    );
    assert_eq!(p.step(&sp, 1_499_000, &mut Vec::new()), Step::Waiting);
    let posted = ids.lock().unwrap().len();
    p.step(&sp, 1_530_000, &mut Vec::new());
    assert_eq!(ids.lock().unwrap().len(), posted + 1);
}

/// What [`Judged`] says to a post with items: None, no answer.
type Says2 = Arc<Mutex<Option<(u16, &'static str)>>>;
type Posts = Arc<Mutex<Vec<(String, String)>>>;

/// Takes heartbeats sent on their own, answers items as told, and keeps
/// every post with items: (`batch_id`, body).
struct Judged {
    items: Says2,
    posts: Posts,
}

impl push::Transport for Judged {
    fn post(
        &self,
        _path: &str,
        body: &[u8],
        _headers: &[(&'static str, String)],
    ) -> Result<push::Response, String> {
        let text = String::from_utf8_lossy(body).into_owned();
        let v: serde_json::Value = serde_json::from_slice(body).unwrap();
        let id = v["batch_id"].as_str().unwrap().to_string();
        let says = if id.starts_with("h-") {
            Some((200, "{}"))
        } else {
            self.posts.lock().unwrap().push((id, text));
            *self.items.lock().unwrap()
        };
        let (status, body) = says.ok_or_else(|| "timed out".to_string())?;
        Ok(push::Response {
            status,
            body: body.as_bytes().to_vec(),
            retry_after_s: None,
        })
    }
}

fn judged_pusher() -> (push::Pusher, Says2, Posts) {
    let items: Says2 = Default::default();
    let posts: Posts = Default::default();
    let p = push::Pusher::new(
        Box::new(Judged {
            items: items.clone(),
            posts: posts.clone(),
        }),
        DeviceKey::from_seed([3; 32]),
        "DV-13",
        200,
        Duration::from_secs(2),
    );
    (p, items, posts)
}

#[test]
fn an_item_sent_alone_without_an_answer_keeps_its_id() {
    let (mut p, items, posts) = judged_pusher();
    let sp = spool_with(40);
    let mut now = 1_000_000;
    keep_pushing(&mut p, &sp, &mut now, 2000);
    *items.lock().unwrap() = Some((200, "{}"));
    keep_pushing(&mut p, &sp, &mut now, 4000);
    assert_eq!(sp.lock().unwrap().depth(), 0);
    let posts = posts.lock().unwrap();
    // the newest was tried alone first: never again in a batch
    let has = |body: &str| body.contains("\"line 39\"");
    let first = posts
        .iter()
        .position(|(id, body)| id.starts_with("p-") && has(body))
        .expect("tried alone");
    let ids: BTreeSet<&String> = posts[first..]
        .iter()
        .filter(|(_, body)| has(body))
        .map(|(id, _)| id)
        .collect();
    assert_eq!(ids.len(), 1, "{ids:?}");
    assert!(posts[first..].iter().filter(|(_, b)| has(b)).count() > 1);
}

#[test]
fn a_bad_newest_item_in_the_batch_does_not_stop_everything() {
    let posts: Arc<Mutex<Vec<String>>> = Default::default();
    let mut p = push::Pusher::new(
        Box::new(Poisoned {
            down: Default::default(),
            posts,
        }),
        DeviceKey::from_seed([3; 32]),
        "DV-13",
        200,
        Duration::from_secs(2),
    );
    let sp = spool_with(0);
    let bad = push::SILENT_LIMIT as usize;
    let lines = std::iter::repeat_n("poisoned", bad).chain(["good", "poisoned"]);
    for line in lines {
        let e = Event::new("DV-13", Source::Journal, 1, Severity::Info, line);
        let v = serde_json::to_value(&e).unwrap();
        sp.lock()
            .unwrap()
            .push(Kind::Event, Severity::Info, v)
            .unwrap();
    }
    // and nothing newer ever comes
    let mut now = 1_000_000;
    keep_pushing(&mut p, &sp, &mut now, 6000);
    let sp = sp.lock().unwrap();
    assert_eq!(sp.depth(), bad as u64 + 1);
    assert!(
        sp.peek(usize::MAX)
            .iter()
            .all(|i| i.body.to_string().contains("poisoned"))
    );
}

#[test]
fn a_junk_newest_item_does_not_stop_the_looking() {
    let (mut p, items, posts) = judged_pusher();
    let sp = spool_with(10);
    let mut now = 1_000_000;
    keep_pushing(&mut p, &sp, &mut now, 2000);
    let junk = serde_json::json!({"x": 1});
    sp.lock()
        .unwrap()
        .push(Kind::Event, Severity::Info, junk)
        .unwrap();
    let before = posts.lock().unwrap().len();
    keep_pushing(&mut p, &sp, &mut now, 2000);
    assert_eq!(sp.lock().unwrap().depth(), 10);
    let posts = posts.lock().unwrap();
    assert!(posts[before..].iter().any(|(id, _)| id.starts_with("p-")));
    drop(posts);
    *items.lock().unwrap() = Some((200, "{}"));
    keep_pushing(&mut p, &sp, &mut now, 4000);
    assert_eq!(sp.lock().unwrap().depth(), 0);
}

#[test]
fn a_403_or_a_clock_refusal_of_an_item_alone_is_said_as_one() {
    for (status, body) in [(403, "{}"), (400, r#"{"error":"clock_skew"}"#)] {
        let (mut p, items, _) = judged_pusher();
        let sp = spool_with(10);
        let mut now = 1_000_000;
        keep_pushing(&mut p, &sp, &mut now, 2000);
        *items.lock().unwrap() = Some((status, body));
        let mut said = false;
        for n in 0..2000 {
            if n % 4 == 0 {
                p.heartbeat(beat(n));
            }
            let step = p.step(&sp, now, &mut Vec::new());
            now += 500;
            match step {
                Step::Refused(_) if status == 403 && p.probed() => said = true,
                Step::Retry(why) if p.probed() => {
                    assert!(!why.contains("HTTP 400"), "{why}");
                    said |= status == 400 && why.contains("clock");
                }
                _ => {}
            }
        }
        assert!(said, "{status}");
        assert_eq!(sp.lock().unwrap().depth(), 10);
    }
}

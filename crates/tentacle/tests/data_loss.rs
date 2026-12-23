//! Nothing is lost: batches kept over an outage (FT-1571), a damaged spool
//! (FT-1578), read positions (FT-1577), and the smaller audit items
//! (FT-1582, FT-1569). Synthetic data only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime};

use kora_core::{Event, Severity, Source};
use tentacle::collectors::mac_system::MacSystem;
use tentacle::collectors::packages::{self, Manager};
use tentacle::collectors::smart::Smart;
use tentacle::collectors::{
    Collector, Poll, Raw, Sink, States, kmsg, mac_metrics, oslog, spawn_with,
};
use tentacle::keys::DeviceKey;
use tentacle::pipeline::{Out, Pipeline, Settings};
use tentacle::push;
use tentacle::spool::{Kind, Spool, prune_damaged};
use tentacle::sys::FsStat;
use tentacle::util::CmdOutput;

const T0: i64 = 1_800_000_000_000;
const HOUR: i64 = 3_600_000;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("tentacle-loss-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn event(msg: &str) -> Event {
    Event::new("DV-13", Source::Journal, T0, Severity::Error, msg)
}

fn put(s: &mut Spool, msg: &str) {
    let body = serde_json::to_value(event(msg)).unwrap();
    s.push(Kind::Event, Severity::Error, body).unwrap();
}

fn messages(s: &Spool) -> Vec<String> {
    s.peek(100)
        .iter()
        .map(|i| i.body["message"].as_str().unwrap().to_string())
        .collect()
}

// ---------- FT-1571: a batch kept over a long outage ----------

struct OneDevice;

impl kora::DeviceDirectory for OneDevice {
    fn device(&self, id: &str) -> Option<kora::DeviceInfo> {
        (id == "DV-13").then(|| kora::DeviceInfo {
            id: id.into(),
            name: "media box".into(),
            ready: true,
        })
    }
}

/// What happens to the next post.
#[derive(Clone, Copy, PartialEq)]
enum Link {
    Down,
    /// Kora gets it; her answer does not come back.
    AnswerLost,
    Up,
}

/// The real Kora behind a link that can fail.
struct Wire {
    kora: Arc<kora::Kora>,
    link: Arc<Mutex<Link>>,
    now: Arc<Mutex<i64>>,
    answers: Arc<Mutex<Vec<(u16, String)>>>,
}

impl push::Transport for Wire {
    fn post(
        &self,
        _path: &str,
        body: &[u8],
        headers: &[(&'static str, String)],
    ) -> Result<push::Response, String> {
        let link = *self.link.lock().unwrap();
        if link == Link::Down {
            return Err("connection failed".into());
        }
        let now = *self.now.lock().unwrap();
        let r = self.kora.ingest(&headers[0].1, &headers[1].1, body, now);
        let text = r.body.to_string();
        self.answers.lock().unwrap().push((r.status, text.clone()));
        if link == Link::AnswerLost {
            return Err("timed out".into());
        }
        Ok(push::Response {
            status: r.status,
            body: text.into_bytes(),
            retry_after_s: None,
        })
    }
}

fn outage(name: &str, first: Link) -> Vec<(u16, String)> {
    let dir = tmp(name);
    let log: kora::Log = Arc::new(|_: kora::Level, _: &str| {});
    let kora = Arc::new(
        kora::Kora::open(
            kora::KoraConfig {
                enabled: true,
                ..kora::KoraConfig::default()
            },
            &dir.join("kora"),
            Arc::new(OneDevice),
            Arc::new(kora::store::utc_day),
            log,
            T0,
        )
        .unwrap(),
    );
    let key = DeviceKey::from_seed([9; 32]);
    let fingerprint = key.fingerprint();
    let link = Arc::new(Mutex::new(Link::Up));
    let now = Arc::new(Mutex::new(T0));
    let answers = Arc::new(Mutex::new(Vec::new()));
    let mut p = push::Pusher::new(
        Box::new(Wire {
            kora: Arc::clone(&kora),
            link: Arc::clone(&link),
            now: Arc::clone(&now),
            answers: Arc::clone(&answers),
        }),
        key,
        "DV-13",
        200,
        Duration::from_secs(300),
    );
    let mut s = Spool::in_memory(1 << 20);
    put(&mut s, "disk gone");
    let spool = Mutex::new(s);
    let mut ev = Vec::new();
    // Kora does not know the key yet; Flynn accepts it.
    assert!(matches!(
        p.step(&spool, T0, &mut ev),
        push::Step::Refused(_)
    ));
    kora.accept("DV-13", &fingerprint[..8], T0).unwrap();
    answers.lock().unwrap().clear();

    *link.lock().unwrap() = first;
    let t1 = T0 + HOUR;
    *now.lock().unwrap() = t1;
    assert!(matches!(p.step(&spool, t1, &mut ev), push::Step::Retry(_)));

    let t2 = t1 + 25 * HOUR;
    *now.lock().unwrap() = t2;
    *link.lock().unwrap() = Link::Up;
    let step = p.step(&spool, t2, &mut ev);
    assert!(
        matches!(step, push::Step::Delivered { items: 1, .. }),
        "{step:?}"
    );
    assert_eq!(spool.lock().unwrap().depth(), 0);
    let _ = std::fs::remove_dir_all(&dir);
    answers.lock().unwrap().clone()
}

#[test]
fn a_batch_kept_for_25_hours_is_sealed_again_and_taken() {
    let answers = outage("late", Link::Down);
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert_eq!(answers[0].0, 200, "{answers:?}");
    assert!(!answers[0].1.contains("duplicate"), "{answers:?}");
}

#[test]
fn a_resealed_batch_that_had_arrived_is_taken_once() {
    let answers = outage("lost-answer", Link::AnswerLost);
    assert_eq!(answers.len(), 2, "{answers:?}");
    assert!(!answers[0].1.contains("duplicate"), "{answers:?}");
    assert_eq!(answers[1].0, 200);
    assert!(answers[1].1.contains("\"duplicate\":true"), "{answers:?}");
}

// ---------- FT-1578: a damaged spool ----------

#[test]
fn a_damaged_line_loses_only_itself() {
    let dir = tmp("badbyte");
    {
        let mut s = Spool::open(&dir, 1 << 20).unwrap();
        put(&mut s, "one");
        put(&mut s, "two");
        put(&mut s, "three");
    }
    let file = dir.join("spool.jsonl");
    let text = std::fs::read(&file).unwrap();
    let mut lines = text.split_inclusive(|b| *b == b'\n');
    let mut damaged = lines.next().unwrap().to_vec();
    damaged.extend_from_slice(b"\xff\xfe not text\n");
    damaged.extend_from_slice(lines.next().unwrap());
    // what a torn sector leaves in front of the next good line
    damaged.extend_from_slice(&[0; 64]);
    damaged.extend_from_slice(lines.next().unwrap());
    std::fs::write(&file, damaged).unwrap();
    let s = Spool::open(&dir, 1 << 20).unwrap();
    assert_eq!(messages(&s), ["one", "two", "three"]);
    // and the rewrite kept them
    drop(s);
    let s = Spool::open(&dir, 1 << 20).unwrap();
    assert_eq!(messages(&s), ["one", "two", "three"]);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- FT-1577: read positions ----------

fn sink(name: &'static str, room: usize) -> (Sink, mpsc::Receiver<Raw>, Arc<AtomicBool>) {
    let (tx, rx) = mpsc::sync_channel(room);
    let stop = Arc::new(AtomicBool::new(false));
    let sink = Sink::new(
        name,
        "DV-0",
        600,
        tx,
        Arc::clone(&stop),
        States::default(),
        Arc::new(AtomicU64::new(0)),
    );
    (sink, rx, stop)
}

#[test]
fn an_event_with_a_position_waits_for_room_instead_of_being_dropped() {
    let (mut s, rx, _) = sink("journal", 1);
    let t = std::thread::spawn(move || {
        for n in 0..3 {
            s.emit_raw(
                event(&format!("line {n}")),
                Some(tentacle::collectors::Cursor::Journal(format!("s={n}"))),
            );
        }
    });
    std::thread::sleep(Duration::from_millis(200));
    let got: Vec<String> = (0..3)
        .map(|_| {
            rx.recv_timeout(Duration::from_secs(10))
                .unwrap()
                .event
                .message
        })
        .collect();
    t.join().unwrap();
    assert_eq!(got, ["line 0", "line 1", "line 2"]);
}

#[test]
fn the_unified_log_position_is_saved_only_for_events_on_disk() {
    let dir = tmp("oslog");
    let log = dir.join("oslog.ndjson");
    let cursor = dir.join("oslog.cursor");
    let line = |m: &str| {
        format!(
            "{{\"eventType\":\"logEvent\",\"eventMessage\":\"{m}\",\"messageType\":\"Error\",\
             \"processImagePath\":\"/usr/libexec/exampled\",\"processID\":1,\
             \"timestamp\":\"2026-12-16 10:00:00.000000-0000\"}}\n"
        )
    };
    std::fs::write(&log, line("synthetic one") + &line("synthetic two")).unwrap();
    let mut c = oslog::Oslog::new(log, Duration::from_millis(50), Some(cursor.clone()));
    let positions = c.positions().expect("the agent saves them");
    let (mut s, rx, stop) = sink("oslog", 16);
    let t = std::thread::spawn(move || c.run(&mut s));
    for _ in 0..2 {
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
    }
    std::thread::sleep(Duration::from_millis(300));
    assert!(!cursor.exists(), "handed over is not yet on disk");
    positions.commit(1);
    assert!(!cursor.exists(), "one of the two is not enough");
    positions.commit(2);
    assert!(cursor.exists());
    stop.store(true, Ordering::Relaxed);
    t.join().unwrap().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- FT-1582 ----------

#[test]
fn a_launchd_job_that_stays_unloaded_is_said_once_a_day() {
    let mut m = MacSystem::new(
        Duration::from_secs(300),
        vec![],
        3,
        Duration::from_secs(600),
    );
    let mut said = |t: i64| {
        let mut out = Vec::new();
        m.launchd_events("DV-0", t, "org.example.gone", None, &mut out);
        out.len()
    };
    assert_eq!(said(T0), 1);
    assert_eq!(said(T0 + 300_000), 0);
    assert_eq!(said(T0 + 23 * HOUR), 0);
    assert_eq!(said(T0 + 24 * HOUR), 1);
}

#[test]
fn a_clock_set_back_starts_the_trend_history_again() {
    let mut p = Pipeline::new(Settings::new("DV-0"), T0).unwrap();
    let disk = |t: i64| {
        Event::new("DV-0", Source::Metrics, t, Severity::Info, "disk sample /")
            .with_field("sample", "disk")
            .with_field("mount", "/")
            .with_field("used_pct", "50")
    };
    p.process(disk(T0), T0);
    let back = T0 - 48 * HOUR;
    let out = p.process(disk(back), back);
    assert!(
        out.iter().any(|o| matches!(o, Out::Event(e)
            if e.message.contains("restarted: the clock went back"))),
        "{out:?}"
    );
    let series = p.state().unwrap().series;
    let times: Vec<i64> = series["disk_used_pct|/"]
        .points
        .iter()
        .map(|x| x.0)
        .collect();
    assert_eq!(times, [back]);
}

#[test]
fn the_kernel_log_follows_a_clock_that_is_set() {
    let dir = tmp("kmsg");
    std::fs::create_dir_all(dir.join("proc")).unwrap();
    let uptime = dir.join("proc/uptime");
    std::fs::write(&uptime, "100.0 0.0\n").unwrap();
    let pipe = dir.join("kmsg");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let (mut s, rx, stop) = sink("kmsg", 16);
    let mut c = kmsg::Kmsg::new(
        pipe.clone(),
        dir.join("proc"),
        None,
        Arc::new(AtomicBool::new(false)),
    );
    let t = std::thread::spawn(move || c.run(&mut s));
    // waits for the reader
    let mut w = std::fs::OpenOptions::new().write(true).open(&pipe).unwrap();
    let mut send = |seq: u64| {
        use std::io::Write;
        w.write_all(format!("3,{seq},5000000,-;synthetic line {seq}\n").as_bytes())
            .unwrap();
        rx.recv_timeout(Duration::from_secs(10))
            .unwrap()
            .event
            .time_ms
    };
    let first = send(1);
    // the same as the wall clock moving an hour forward under one uptime
    std::fs::write(&uptime, "3700.0 0.0\n").unwrap();
    let second = send(2);
    assert!(
        (first - second - 3_600_000).abs() < 60_000,
        "{first} {second}"
    );
    stop.store(true, Ordering::Relaxed);
    t.join().unwrap().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A `smartctl` that answers for `/dev/x` with what `dir/x.json` holds.
#[cfg(unix)]
fn smartctl(dir: &Path) -> String {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join("smartctl");
    let script = format!(
        "#!/bin/sh\nfor a in \"$@\"; do d=\"$a\"; done\ncat \"{}/${{d#/dev/}}.json\"\n",
        dir.display()
    );
    std::fs::write(&p, script).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p.display().to_string()
}

/// The disk `serial` sits at `/dev/name`.
#[cfg(unix)]
fn disk(dir: &Path, name: &str, serial: &str, realloc: u64, cycles: u64) {
    let json = format!(
        "{{\"device\":{{\"name\":\"/dev/{name}\"}},\"model_name\":\"SYNTHETIC\",\
         \"serial_number\":\"{serial}\",\"power_cycle_count\":{cycles},\
         \"smart_status\":{{\"passed\":true}},\
         \"ata_smart_attributes\":{{\"table\":[{{\"id\":5,\"name\":\"Reallocated_Sector_Ct\",\
         \"raw\":{{\"value\":{realloc}}},\"flags\":{{\"prefailure\":true}}}}]}}}}"
    );
    std::fs::write(dir.join(format!("{name}.json")), json).unwrap();
}

/// A new `Smart` over the two disks, as after a restart.
#[cfg(unix)]
fn smart(dir: &Path) -> Smart {
    Smart::new(
        smartctl(dir),
        vec!["/dev/sda".into(), "/dev/sdb".into()],
        Duration::from_secs(60),
    )
    .with_memory(dir.join("smart.json"))
}

/// One poll's messages about changes.
#[cfg(unix)]
fn changes(s: &mut Smart) -> Vec<String> {
    let mut out = Vec::new();
    s.poll("DV-0", T0, &mut out).unwrap();
    out.into_iter()
        .map(|e| e.message)
        .filter(|m| m.contains("changed"))
        .collect()
}

#[cfg(unix)]
#[test]
fn a_smart_counter_that_rose_while_stopped_is_seen() {
    let dir = tmp("smart");
    disk(&dir, "sda", "SYN-A", 0, 1);
    disk(&dir, "sdb", "SYN-B", 0, 1);
    assert!(changes(&mut smart(&dir)).is_empty());
    disk(&dir, "sda", "SYN-A", 8, 1);
    let after = changes(&mut smart(&dir));
    assert_eq!(after.len(), 1, "{after:?}");
    assert!(after[0].contains("changed from 0 to 8"), "{after:?}");
    // the serial number is kept only as a hash
    let kept = std::fs::read_to_string(dir.join("smart.json")).unwrap();
    assert!(!kept.contains("SYN-"), "{kept}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn two_equal_disks_that_swap_names_raise_nothing() {
    let dir = tmp("swap");
    disk(&dir, "sda", "SYN-A", 0, 1);
    disk(&dir, "sdb", "SYN-B", 8, 1);
    let mut running = smart(&dir);
    assert!(changes(&mut running).is_empty());
    disk(&dir, "sda", "SYN-B", 8, 1);
    disk(&dir, "sdb", "SYN-A", 0, 1);
    // while running, and after a restart
    assert!(changes(&mut running).is_empty());
    assert!(changes(&mut smart(&dir)).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_reboot_is_not_a_power_cycle_to_report() {
    let dir = tmp("cycles");
    disk(&dir, "sda", "SYN-A", 0, 5);
    disk(&dir, "sdb", "SYN-B", 0, 5);
    assert!(changes(&mut smart(&dir)).is_empty());
    disk(&dir, "sda", "SYN-A", 0, 6);
    let mut after = smart(&dir);
    assert!(changes(&mut after).is_empty());
    // one that happens while running still is
    disk(&dir, "sda", "SYN-A", 0, 7);
    let seen = changes(&mut after);
    assert_eq!(seen, ["Device: /dev/sda, power cycles changed from 6 to 7"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_dnf_that_failed_is_an_unknown_count_not_none() {
    let failed = CmdOutput {
        code: Some(1),
        stdout: Vec::new(),
        stderr: b"Cache-only enabled but no cache for repository".to_vec(),
    };
    let p = packages::dnf_pending(&failed, Ok(failed.clone()));
    assert!(p.updates_unknown && p.security_unknown);
    let out = packages::events("DV-0", T0, Manager::Dnf, &p, false, false);
    assert_eq!(out[0].fields.get("updates"), None);
    assert_eq!(out[0].fields["updates_known"], "false");
    assert!(
        out.iter()
            .any(|e| e.message.contains("check-update failed (exit 1)")),
        "{out:?}"
    );
    assert!(!out.iter().any(|e| e.message.contains("sync database")));

    let some = CmdOutput {
        code: Some(100),
        stdout: b"example.noarch 1.0-1 updates\n".to_vec(),
        stderr: Vec::new(),
    };
    let p = packages::dnf_pending(&some, Err("timed out".into()));
    assert_eq!(
        (p.updates, p.updates_unknown, p.security_unknown),
        (1, false, true)
    );
    let out = packages::events("DV-0", T0, Manager::Dnf, &p, false, false);
    assert_eq!(out[0].fields.get("security"), None);
}

/// Panics on its first run.
struct PanicsOnce(Arc<AtomicU64>);

impl Collector for PanicsOnce {
    fn name(&self) -> &'static str {
        "metrics"
    }

    fn run(&mut self, sink: &mut Sink) -> Result<(), String> {
        assert!(
            self.0.fetch_add(1, Ordering::Relaxed) > 0,
            "synthetic panic"
        );
        while sink.sleep(Duration::from_millis(50)) {}
        Ok(())
    }
}

#[test]
fn a_panicked_collector_is_started_again_and_said() {
    let runs = Arc::new(AtomicU64::new(0));
    let (s, rx, stop) = sink("metrics", 16);
    let t = spawn_with(
        Box::new(PanicsOnce(Arc::clone(&runs))),
        s,
        Duration::from_millis(20),
    )
    .unwrap();
    let said = rx.recv_timeout(Duration::from_secs(10)).unwrap().event;
    assert_eq!(
        said.message,
        "collector metrics panicked and is started again"
    );
    for _ in 0..200 {
        if runs.load(Ordering::Relaxed) > 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(runs.load(Ordering::Relaxed), 2);
    stop.store(true, Ordering::Relaxed);
    t.join().unwrap();
}

// ---------- FT-1569: the two Mac volumes ----------

#[test]
fn two_mac_volumes_on_one_pool_give_one_disk_sample() {
    let fs = |free: u64| FsStat {
        total: 1_000_000,
        avail: free,
        free,
        inodes_free: 5,
    };
    let mounts = |root: FsStat| {
        let r = mac_metrics::Readings {
            disks: vec![
                ("/".into(), root),
                ("/System/Volumes/Data".into(), fs(20_000)),
            ],
            ..mac_metrics::Readings::default()
        };
        let mut m = mac_metrics::MacMetrics::new(Duration::from_secs(60), vec![]);
        let mut out = Vec::new();
        m.events("DV-0", T0, &r, &mut out);
        let by: BTreeMap<String, bool> = out
            .iter()
            .filter_map(|e| e.fields.get("mount").map(|m| (m.clone(), true)))
            .collect();
        by.into_keys().collect::<Vec<_>>()
    };
    // read a moment apart: a little different, the same pool
    assert_eq!(mounts(fs(20_100)), ["/System/Volumes/Data"]);
    // another story: both are kept, and both judged
    assert_eq!(mounts(fs(900_000)), ["/", "/System/Volumes/Data"]);
}

// ---------- the review round ----------

fn real_kora(dir: &Path) -> (kora::Kora, DeviceKey) {
    let log: kora::Log = Arc::new(|_: kora::Level, _: &str| {});
    let k = kora::Kora::open(
        kora::KoraConfig {
            enabled: true,
            ..kora::KoraConfig::default()
        },
        dir,
        Arc::new(OneDevice),
        Arc::new(kora::store::utc_day),
        log,
        T0,
    )
    .unwrap();
    (k, DeviceKey::from_seed([9; 32]))
}

#[test]
fn a_stuck_spool_is_one_incident_that_running_again_closes() {
    let dir = tmp("stall");
    let (k, key) = real_kora(&dir);
    let post = |id: &str, events: Vec<Event>| {
        let batch = kora_core::batch::Batch {
            v: kora_core::batch::BATCH_V,
            device: "DV-13".into(),
            batch_id: id.into(),
            sent_ms: T0,
            events,
            heartbeats: vec![],
            would_haves: vec![],
        };
        let (body, sig) = push::seal(&batch, &key).unwrap();
        k.ingest(&key.public_hex(), &sig, &body, T0)
    };
    post("b-0", vec![event("hello")]);
    k.accept("DV-13", &key.fingerprint()[..8], T0).unwrap();
    let own = |sev, msg: &str| {
        Event::new("DV-13", Source::App, T0, sev, msg).with_field("component", "tentacle")
    };
    let open = || k.with_real(|e| e.incidents().filter(|r| r.is_open()).count());
    let all = || k.with_real(|e| e.incidents().count());
    let stalled = own(
        Severity::Error,
        "collector spool stalled: cannot be written",
    )
    .with_field("collector", "spool");
    assert_eq!(post("b-1", vec![stalled]).status, 200);
    assert_eq!((all(), open()), (1, 1));
    let over = own(
        Severity::Warning,
        "the spool could not be written for 700 s; reading the logs was paused \
         (0 of the Tentacle's own items lost)",
    );
    let again =
        own(Severity::Notice, "collector spool running again").with_field("collector", "spool");
    assert_eq!(post("b-2", vec![over, again]).status, 200);
    assert_eq!((all(), open()), (1, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn large_lines_cannot_fill_the_queue_past_its_bytes() {
    use tentacle::collectors::{QUEUE_MAX_BYTES, event_bytes};
    let (mut s, rx, _) = sink("metrics", 4096);
    let big = "x".repeat(16 * 1024);
    for _ in 0..600 {
        s.emit(event(&big));
    }
    let queued: Vec<Raw> = rx.try_iter().collect();
    let bytes: usize = queued.iter().map(|r| event_bytes(&r.event)).sum();
    assert!(bytes <= QUEUE_MAX_BYTES, "{bytes}");
    assert!(bytes > QUEUE_MAX_BYTES / 2, "{bytes}");
    assert_eq!(
        s.queue_full.load(Ordering::Relaxed),
        600 - queued.len() as u64
    );
}

#[test]
fn stop_ends_a_reader_that_waits_on_a_full_queue() {
    let (mut s, rx, stop) = sink("journal", 1);
    let done = Arc::new(AtomicBool::new(false));
    let ended = Arc::clone(&done);
    let t = std::thread::spawn(move || {
        for n in 0..3 {
            s.emit_kept(event(&format!("line {n}")));
        }
        ended.store(true, Ordering::Relaxed);
    });
    std::thread::sleep(Duration::from_millis(200));
    assert!(!done.load(Ordering::Relaxed), "it waits");
    stop.store(true, Ordering::Relaxed);
    for _ in 0..40 {
        if done.load(Ordering::Relaxed) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(done.load(Ordering::Relaxed), "stop did not end the wait");
    t.join().unwrap();
    assert_eq!(rx.try_iter().count(), 1);
}

#[test]
fn the_copy_of_a_damaged_spool_is_kept_30_days() {
    let dir = tmp("kept");
    std::fs::write(dir.join("spool.jsonl"), "half a li").unwrap();
    let copy = dir.join("spool.jsonl.damaged");
    let s = Spool::open(&dir, 1 << 20).unwrap();
    let damage = s.damage().expect("noticed");
    assert_eq!((damage.lines, damage.unread, damage.kept), (1, false, true));
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "half a li");
    // nothing wrong the next time
    drop(s);
    assert_eq!(Spool::open(&dir, 1 << 20).unwrap().damage(), None);
    let day = Duration::from_secs(24 * 3600);
    prune_damaged(&dir, SystemTime::now() + day * 29);
    assert!(copy.exists());
    prune_damaged(&dir, SystemTime::now() + day * 31);
    assert!(!copy.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

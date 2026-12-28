//! The whole link over a real TCP socket on the loopback interface, against a
//! fake unit that replays the scrubbed real frames and reacts to one write.

use ecoflow_reader::config::Config;
use ecoflow_reader::crc::crc16;
#[cfg(target_os = "linux")]
use ecoflow_reader::device::MAX_COMMAND_AGE;
use ecoflow_reader::device::testing::Recorder;
use ecoflow_reader::device::{Command, Engine, LinkEnd, Sink, open, run_link, serve};
use ecoflow_reader::fake::FakeUnit;
use ecoflow_reader::frame::{FrameReader, from_hex};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, mpsc::Sender};
use std::thread;
use std::time::{Duration, Instant};

fn fixtures() -> Vec<(String, Vec<u8>)> {
    include_str!("fixtures/delta_pro_frames.txt")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let (n, h) = l.split_once(' ').unwrap();
            (n.to_string(), from_hex(h).unwrap())
        })
        .collect()
}

fn with_crc(mut f: Vec<u8>) -> Vec<u8> {
    let n = f.len();
    let c = crc16(&f[..n - 2]);
    f[n - 2..].copy_from_slice(&c.to_le_bytes());
    f
}

/// Replays the pushed frames every 100 ms. After it sees the AC-output-off
/// write it pushes an inverter frame that reports AC off.
fn fake_unit(listener: TcpListener, serve_frames: bool, wrote: Sender<Vec<u8>>) {
    let (mut s, _) = listener.accept().unwrap();
    s.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
    let frames = fixtures();
    let mut ac_off = false;
    let mut reader = FrameReader::new();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(6) {
        if serve_frames {
            for (name, f) in &frames {
                if name.starts_with("serial") || name == "cpu_id" || name.starts_with("dc_in") {
                    continue;
                }
                let mut f = f.clone();
                if name == "inv" && ac_off {
                    f[16 + 45] = 0;
                    f = with_crc(f);
                }
                if s.write_all(&f).is_err() {
                    return;
                }
            }
        }
        let mut buf = [0u8; 512];
        match s.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                reader.push(&buf[..n]);
                while let Some(f) = reader.next_frame() {
                    if (f.dst, f.cmd_set, f.cmd_id) == (4, 32, 66) && f.payload[0] == 0 {
                        ac_off = true;
                        let _ = wrote.send(f.payload.clone());
                    }
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn cfg(stale: u64) -> Config {
    Config::parse(&format!(
        r#"{{"host": "127.0.0.1", "allow_writes": true, "stale_timeout_s": {stale}, "write_timeout_s": 5}}"#
    ))
    .unwrap()
}

#[test]
fn reads_then_writes_and_confirms_over_tcp() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let (wtx, wrx) = mpsc::channel();
    let unit = thread::spawn(move || fake_unit(l, true, wtx));

    let (ctx, crx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = Arc::clone(&stop);
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(1500));
        ctx.send(Command::new("ac_out", "OFF")).unwrap();
        thread::sleep(Duration::from_millis(2500));
        stop2.store(true, Ordering::Relaxed);
    });

    let mut stream = open("127.0.0.1", port).unwrap();
    let mut engine = Engine::new(
        cfg(20),
        Recorder::default(),
        "homeassistant",
        Instant::now(),
    );
    engine.connected(Instant::now());
    let end = run_link(
        &mut engine,
        &mut stream,
        &crx,
        &AtomicU64::new(1),
        &stop,
        Duration::from_secs(20),
    );
    assert_eq!(end, LinkEnd::Stop);
    let payload = wrx.try_recv().expect("the fake unit saw the write");
    assert_eq!(payload, vec![0, 255, 255, 255, 255, 255, 255]);
    assert!(engine.is_online());
    assert_eq!(engine.pending_writes(), 0);
    assert_eq!(engine.last_write(), "ac_out OFF: confirmed");
    let st = engine
        .sink()
        .last("ecoflow_reader/ecoflow_delta_pro/state")
        .unwrap();
    assert!(st.contains("\"ac_out\":false"), "{st}");
    drop(stream);
    unit.join().unwrap();
}

#[test]
fn a_silent_unit_is_detected_as_stale() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let (wtx, _wrx) = mpsc::channel();
    let unit = thread::spawn(move || fake_unit(l, false, wtx));
    let mut stream = open("127.0.0.1", port).unwrap();
    let mut engine = Engine::new(cfg(5), Recorder::default(), "homeassistant", Instant::now());
    engine.connected(Instant::now());
    let (_ctx, crx) = mpsc::channel();
    let end = run_link(
        &mut engine,
        &mut stream,
        &crx,
        &AtomicU64::new(1),
        &AtomicBool::new(false),
        Duration::from_secs(1),
    );
    assert_eq!(end, LinkEnd::Stale);
    engine.disconnected(&end);
    assert!(!engine.is_online());
    assert_eq!(
        engine.sink().last("ecoflow_reader/ecoflow_delta_pro/link"),
        Some("OFF")
    );
    drop(stream);
    unit.join().unwrap();
}

#[test]
fn a_closed_connection_ends_the_link() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let t = thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        drop(s);
    });
    let mut stream = open("127.0.0.1", port).unwrap();
    t.join().unwrap();
    let mut engine = Engine::new(
        cfg(20),
        Recorder::default(),
        "homeassistant",
        Instant::now(),
    );
    let (_ctx, crx) = mpsc::channel();
    let end = run_link(
        &mut engine,
        &mut stream,
        &crx,
        &AtomicU64::new(1),
        &AtomicBool::new(false),
        Duration::from_secs(20),
    );
    assert!(matches!(end, LinkEnd::Closed | LinkEnd::Io(_)));
}

/// The unit's side stops reading (stalled Wi-Fi). When the reader gives the
/// link up, what was still queued is thrown away and the link is reset, so
/// nothing queued, a command included, can arrive later.
#[test]
fn bytes_still_queued_when_the_link_is_given_up_never_arrive() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let mut s = open("127.0.0.1", port).unwrap();
    let (mut peer, _) = l.accept().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    // Fill the peer's window and then our own send buffer.
    s.set_nonblocking(true).unwrap();
    let chunk = [0u8; 4096];
    let mut queued = 0;
    // Full once: the kernel may still move bytes to the peer and make room.
    // Full for a while: what is left can only go when the peer reads.
    let mut full = 0;
    while full < 20 {
        match s.write(&chunk) {
            Ok(n) => {
                queued += n;
                full = 0;
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                full += 1;
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("{e}"),
        }
        assert!(queued < 256 << 20, "the send buffer never filled");
    }
    drop(s);
    let mut got = 0;
    let mut buf = [0u8; 65536];
    let end = loop {
        match peer.read(&mut buf) {
            Ok(0) => break None,
            Ok(n) => got += n,
            Err(e) => break Some(e.kind()),
        }
    };
    // What counts: the rest never comes, and the peer sees no clean end.
    assert!(got < queued, "{got} of {queued}");
    // A Mac may drop the reset while the peer's window is full, so the peer
    // is not told and its read times out.
    if cfg!(target_os = "macos") {
        assert!(
            matches!(
                end,
                Some(ErrorKind::ConnectionReset | ErrorKind::WouldBlock)
            ),
            "{end:?}"
        );
    } else {
        assert_eq!(end, Some(ErrorKind::ConnectionReset), "{got} of {queued}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn the_socket_gives_up_on_unacknowledged_data_within_the_command_age_limit() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let s = open("127.0.0.1", l.local_addr().unwrap().port()).unwrap();
    let sock = socket2::SockRef::from(&s);
    assert_eq!(sock.tcp_user_timeout().unwrap(), Some(MAX_COMMAND_AGE));
    assert_eq!(sock.linger().unwrap(), Some(Duration::ZERO));
}

/// A recorder that can be read while `serve` runs.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Recorder>>);

impl Sink for Shared {
    fn publish(&mut self, topic: &str, payload: &str, retain: bool) {
        self.0.lock().unwrap().publish(topic, payload, retain);
    }
}

impl Shared {
    /// Wait (30 s at most) until the last message on `topic` contains `text`.
    fn wait_for(&self, topic: &str, text: &str) {
        let until = Instant::now() + Duration::from_secs(30);
        while !self
            .0
            .lock()
            .unwrap()
            .last(topic)
            .is_some_and(|p| p.contains(text))
        {
            assert!(Instant::now() < until, "no {text:?} on {topic}");
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// A unit that takes the power-off frame, closes the link and stays on. Serves
/// one connection after another until `stop`; returns how many power-off frames
/// it got.
fn closes_but_stays_on(l: &TcpListener, stop: &AtomicBool) -> usize {
    let unit = FakeUnit::new();
    let mut offs = 0;
    l.set_nonblocking(true).unwrap();
    while !stop.load(Ordering::Relaxed) {
        let Ok((mut s, _)) = l.accept() else {
            thread::sleep(Duration::from_millis(20));
            continue;
        };
        s.set_nonblocking(false).unwrap();
        s.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let mut reader = FrameReader::new();
        let before = offs;
        while offs == before && !stop.load(Ordering::Relaxed) {
            if unit.pushes().any(|f| s.write_all(f).is_err()) {
                break;
            }
            let mut buf = [0u8; 512];
            match s.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => reader.push(&buf[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
            while let Some(f) = reader.next_frame() {
                if (f.dst, f.cmd_set, f.cmd_id) == (2, 32, 41) {
                    offs += 1;
                }
            }
        }
    }
    offs
}

#[test]
fn a_unit_that_closes_the_link_on_a_power_off_but_stays_on_is_shown_as_on() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut c = cfg(20);
    c.port = l.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let unit = thread::spawn({
        let stop = Arc::clone(&stop);
        move || closes_but_stays_on(&l, &stop)
    });
    let sink = Shared::default();
    let (tx, rx) = mpsc::channel();
    let service = thread::spawn({
        let (sink, stop) = (sink.clone(), Arc::clone(&stop));
        move || {
            let e = Engine::new(c.clone(), sink, "homeassistant", Instant::now());
            serve(e, &c, &rx, &AtomicU64::new(1), &stop);
        }
    });
    let base = "ecoflow_reader/ecoflow_delta_pro";
    sink.wait_for(&format!("{base}/availability"), "online");
    tx.send(Command::new("power_off", "PRESS")).unwrap();
    sink.wait_for(&format!("{base}/availability"), "offline");
    sink.wait_for(
        &format!("{base}/state"),
        "power_off PRESS: NOT confirmed, the unit is on",
    );
    stop.store(true, Ordering::Relaxed);
    service.join().unwrap();
    assert_eq!(unit.join().unwrap(), 1, "the power off is sent only once");
    let rec = sink.0.lock().unwrap();
    assert!(
        !rec.msgs
            .iter()
            .any(|(_, p, _)| p.contains("PRESS: confirmed"))
    );
}

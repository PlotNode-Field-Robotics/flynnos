//! FT-1570: what the agent's own heartbeat says about refused items.

use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use kora_core::{Event, Severity, Source};
use tentacle::agent::{Options, run};
use tentacle::config::{Collectors, Config};
use tentacle::push;
use tentacle::spool::{Kind, Shape, Spool};

/// What a heartbeat said.
#[derive(Debug)]
struct Beat {
    parked: u64,
    held: u64,
    push_ok: bool,
}

/// A Kora on loopback that refuses the items saying so, takes the rest and
/// passes heartbeats on, counting its refusals. While `down`, it hangs up.
fn kora(seen: mpsc::Sender<Beat>, down: Arc<AtomicBool>, refusals: Arc<AtomicU32>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            if down.load(Ordering::Relaxed) {
                continue;
            }
            let Some(req) = kora::http::read_request(&mut stream, push::MAX_BODY) else {
                continue;
            };
            let mut status = 200;
            if let Ok(b) = serde_json::from_slice::<push::Batch>(&req.body) {
                if b.events.iter().any(|e| e.message.starts_with("refused")) {
                    status = 400;
                    refusals.fetch_add(1, Ordering::Relaxed);
                } else {
                    for h in b.heartbeats {
                        let _ = seen.send(Beat {
                            parked: h.parked,
                            held: h.held,
                            push_ok: h.collectors.get("push").is_none_or(|c| c.ok),
                        });
                    }
                }
            }
            let ok = kora::Reply {
                status,
                body: serde_json::json!({}),
            };
            let _ = kora::http::write_reply(&mut stream, &ok);
        }
    });
    url
}

/// Spool `n` items Kora will refuse; their sequence numbers.
fn spool_refused(dir: &Path, n: u32) -> (Spool, Vec<u64>) {
    let mut s = Spool::open(&dir.join("spool"), 1 << 20).unwrap();
    let seqs = (0..n)
        .map(|i| {
            let e = Event::new(
                "DV-13",
                Source::Journal,
                1,
                Severity::Info,
                format!("refused {i}"),
            );
            let body = serde_json::to_value(&e).unwrap();
            s.push(Kind::Event, e.severity, body).unwrap()
        })
        .collect();
    (s, seqs)
}

type Agent = std::thread::JoinHandle<Result<(), String>>;

/// An agent with no collectors, sending a heartbeat a second.
fn start(dir: &Path, url: &str) -> (Arc<AtomicBool>, Agent) {
    let off: String = Collectors::NAMES
        .iter()
        .map(|n| format!("[collectors.{n}]\nenabled = false\n"))
        .collect();
    let path = dir.display();
    let config = Config::parse(&format!(
        "device = \"DV-13\"\nstate_dir = \"{path}\"\nlog_dir = \"{path}\"\n\
         [kora]\nurl = \"{url}\"\nheartbeat_s = 1\n{off}"
    ))
    .unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let agent = std::thread::spawn(move || {
        run(Options {
            config,
            out: None,
            stop: flag,
        })
    });
    (stop, agent)
}

#[test]
fn the_agent_fills_the_parked_and_held_counts_in_its_heartbeat() {
    let dir = std::env::temp_dir().join(format!("tentacle-hbq-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    {
        let (mut s, seqs) = spool_refused(&dir, 2);
        s.set_parked(&seqs, true);
        let held = Shape {
            refused: push::PARK_LIMIT,
            held: true,
        };
        s.set_shape("event/journal", held);
    }
    let (tx, rx) = mpsc::channel();
    let url = kora(tx, Arc::default(), Arc::default());
    let (stop, agent) = start(&dir, &url);
    let beat = rx.recv_timeout(Duration::from_secs(60)).unwrap();
    stop.store(true, Ordering::Relaxed);
    agent.join().unwrap().unwrap();
    assert_eq!((beat.parked, beat.held), (2, 1));
    let _ = std::fs::remove_dir_all(&dir);
}

/// One parked item and nothing but heartbeats after it: Kora's refusals of
/// it are no push failure, a lost connection is.
#[test]
fn a_refused_item_tried_again_is_not_a_push_failure() {
    let dir = std::env::temp_dir().join(format!("tentacle-hbp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    drop(spool_refused(&dir, 1));
    let (tx, rx) = mpsc::channel();
    let down = Arc::new(AtomicBool::new(false));
    let refusals = Arc::new(AtomicU32::new(0));
    let url = kora(tx, Arc::clone(&down), Arc::clone(&refusals));
    let (stop, agent) = start(&dir, &url);
    let next = || rx.recv_timeout(Duration::from_secs(60)).unwrap();
    // beats with it parked until the item was tried again more than once
    // meanwhile (refused: the send that parked it and two tries)
    let mut parked = 0;
    while parked < 5 || refusals.load(Ordering::Relaxed) < 3 {
        assert!(parked < 60, "the parked item was not tried again");
        let beat = next();
        parked += u32::from(beat.parked == 1);
        // the first few may still tell of the search for it
        assert!(parked <= 3 || beat.push_ok, "{beat:?}");
    }
    down.store(true, Ordering::Relaxed);
    std::thread::sleep(Duration::from_secs(3));
    down.store(false, Ordering::Relaxed);
    while next().push_ok {}
    while !next().push_ok {}
    stop.store(true, Ordering::Relaxed);
    agent.join().unwrap().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

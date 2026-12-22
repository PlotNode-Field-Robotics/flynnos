//! FT-1570: the agent's own heartbeat says how many items are parked and held.

use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use kora_core::{Event, Severity, Source};
use tentacle::agent::{Options, run};
use tentacle::config::{Collectors, Config};
use tentacle::push;
use tentacle::spool::{Kind, Shape, Spool};

/// A Kora on loopback that refuses the parked items, takes the rest and
/// passes heartbeats on.
fn kora(seen: mpsc::Sender<(u64, u64)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let Some(req) = kora::http::read_request(&mut stream, push::MAX_BODY) else {
                continue;
            };
            let mut status = 200;
            if let Ok(b) = serde_json::from_slice::<push::Batch>(&req.body) {
                if b.events.iter().any(|e| e.message.starts_with("refused")) {
                    status = 400;
                } else {
                    for h in b.heartbeats {
                        let _ = seen.send((h.parked, h.held));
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

#[test]
fn the_agent_fills_the_parked_and_held_counts_in_its_heartbeat() {
    let dir = std::env::temp_dir().join(format!("tentacle-hbq-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    {
        let mut s = Spool::open(&dir.join("spool"), 1 << 20).unwrap();
        for i in 0..2 {
            let e = Event::new(
                "DV-13",
                Source::Journal,
                1,
                Severity::Info,
                format!("refused {i}"),
            );
            let body = serde_json::to_value(&e).unwrap();
            let seq = s.push(Kind::Event, e.severity, body).unwrap();
            s.set_parked(&[seq], true);
        }
        let held = Shape {
            refused: push::PARK_LIMIT,
            held: true,
        };
        s.set_shape("event/journal", held);
    }
    let (tx, rx) = mpsc::channel();
    let url = kora(tx);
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
    let counts = rx.recv_timeout(Duration::from_secs(60));
    stop.store(true, Ordering::Relaxed);
    agent.join().unwrap().unwrap();
    assert_eq!(counts, Ok((2, 1)));
    let _ = std::fs::remove_dir_all(&dir);
}

//! The Install button on a real socket (FT-310): a stand-in broker accepts the
//! client, records every SUBSCRIBE, then sends the client a series of
//! PUBLISH packets. Only the exact command on the one command topic may start
//! the installer; every other topic and payload, a retained press and a
//! redelivered one are ignored. All names and paths are synthetic.

use flynnos_ha_export::collect::{Collector, Inputs, Paths};
use flynnos_ha_export::config::HaExport;
use flynnos_ha_export::model::SeaCounts;
use flynnos_ha_export::mqtt::{self, Host, Level};
use flynnos_ha_export::update::Installer;
use recognizer::source::NoRunner;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct NoInputs;
impl Inputs for NoInputs {
    fn sea_counts(&self) -> Option<SeaCounts> {
        None
    }
    fn apt_pending(&self) -> Option<u32> {
        None
    }
    fn sea_backup_file_epoch(&self) -> Option<i64> {
        None
    }
    fn uptime_s(&self) -> u64 {
        1
    }
}

#[derive(Default)]
struct TestHost {
    stop: AtomicBool,
    logs: Mutex<Vec<String>>,
}
impl Host for TestHost {
    fn sleep(&self, d: Duration) -> bool {
        std::thread::sleep(d.min(Duration::from_millis(100)));
        self.stop.load(Ordering::SeqCst)
    }
    fn log(&self, _: Level, msg: &str) {
        self.logs.lock().unwrap().push(msg.to_string());
    }
}

struct Count(AtomicU32);
impl Installer for Count {
    fn start(&self) -> Result<(), String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[derive(Default)]
struct Wire {
    subscribed: Vec<String>,
    published: Vec<String>,
}

fn read_packet(s: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut first = [0u8; 1];
    s.read_exact(&mut first).ok()?;
    let (mut len, mut mult) = (0usize, 1usize);
    loop {
        let mut d = [0u8; 1];
        s.read_exact(&mut d).ok()?;
        len += (d[0] & 0x7f) as usize * mult;
        if d[0] & 0x80 == 0 {
            break;
        }
        mult *= 128;
    }
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).ok()?;
    Some((first[0], body))
}

/// A PUBLISH from the broker to the client (QoS 0; every body here is small).
fn push(s: &mut TcpStream, topic: &str, payload: &[u8], retain: bool) {
    let mut body = Vec::new();
    body.extend((topic.len() as u16).to_be_bytes());
    body.extend(topic.as_bytes());
    body.extend(payload);
    assert!(body.len() < 128);
    s.write_all(&[0x30 | u8::from(retain), body.len() as u8])
        .unwrap();
    s.write_all(&body).unwrap();
}

fn serve(
    listener: TcpListener,
    wire: Arc<Mutex<Wire>>,
    go: Arc<AtomicBool>,
    trigger: &str,
    flood: bool,
) {
    let Ok((mut s, _)) = listener.accept() else {
        return;
    };
    s.set_read_timeout(Some(Duration::from_millis(100))).ok();
    let mut pushed = false;
    let mut timeouts = 0;
    loop {
        // once the client has subscribed and published its update state, send
        // the press and every kind of non-press
        if !pushed && go.load(Ordering::SeqCst) {
            pushed = true;
            let t = "flynnos/arcade/update/install";
            push(&mut s, "flynnos/arcade/state", b"INSTALL", false);
            push(&mut s, "flynnos/arcade/update", b"INSTALL", false);
            push(&mut s, "flynnos/arcade/update/install/x", b"INSTALL", false);
            push(&mut s, t, b"install", false);
            push(&mut s, t, b"INSTALL ", false);
            push(&mut s, t, b"{\"install\":1}", false);
            push(&mut s, t, b"", false);
            push(&mut s, t, b"INSTALL", true); // a retained press
            push(&mut s, "homeassistant/status", b"online", false);
            push(&mut s, t, b"INSTALL", false); // the one real press
            if flood {
                for _ in 0..300 {
                    push(&mut s, t, b"INSTALL", false);
                }
            }
        }
        let Some((h, body)) = (match read_packet(&mut s) {
            Some(p) => Some(p),
            None => {
                timeouts += 1;
                if timeouts > 300 {
                    return;
                }
                continue;
            }
        }) else {
            continue;
        };
        match h >> 4 {
            1 => {
                s.write_all(&[0x20, 2, 0, 0]).ok(); // CONNACK
            }
            3 => {
                let qos = (h >> 1) & 3;
                let tl = u16::from_be_bytes([body[0], body[1]]) as usize;
                let topic = String::from_utf8(body[2..2 + tl].to_vec()).unwrap();
                if qos > 0 {
                    s.write_all(&[0x40, 2, body[2 + tl], body[3 + tl]]).ok();
                }
                if topic == trigger {
                    go.store(true, Ordering::SeqCst);
                }
                wire.lock().unwrap().published.push(topic);
            }
            8 => {
                let mut o = 2;
                while o < body.len() {
                    let tl = u16::from_be_bytes([body[o], body[o + 1]]) as usize;
                    let t = String::from_utf8(body[o + 2..o + 2 + tl].to_vec()).unwrap();
                    wire.lock().unwrap().subscribed.push(t);
                    o += 2 + tl + 1;
                }
                s.write_all(&[0x90, 3, body[0], body[1], 1]).ok(); // SUBACK
            }
            12 => {
                s.write_all(&[0xd0, 0]).ok();
            }
            14 => return,
            _ => {}
        }
    }
}

fn run(install_unit: Option<&str>, flood: bool) -> (Arc<Mutex<Wire>>, u32, Vec<String>) {
    let dir = std::env::temp_dir().join(format!(
        "ha-export-wire-{}-{}-{}",
        std::process::id(),
        install_unit.is_some(),
        flood
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (installed, latest) = (dir.join("installed"), dir.join("latest"));
    std::fs::write(&installed, "aaaaaaa1111 1700000000\n").unwrap();
    std::fs::write(&latest, "bbbbbbb2222 1700001000\n").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let wire = Arc::new(Mutex::new(Wire::default()));
    let go = Arc::new(AtomicBool::new(false));
    let broker = {
        let (w, g) = (wire.clone(), go.clone());
        // with the button on, wait for the update state (the gate is armed
        // by then); with it off, push as soon as the first state is out
        let trigger = if install_unit.is_some() {
            "flynnos/arcade/update"
        } else {
            "flynnos/arcade/state"
        };
        std::thread::spawn(move || serve(listener, w, g, trigger, flood))
    };
    let cfg = HaExport {
        enabled: true,
        host: "127.0.0.1".into(),
        port,
        install_unit: install_unit.map(String::from),
        latest_file: Some(latest.clone()),
        ..HaExport::default()
    };
    let collector = Collector::with(
        Box::new(NoRunner),
        Paths {
            reboot_required: dir.join("no-reboot"),
            update_stamp: installed,
        },
        Box::new(NoInputs),
        "0.1.0",
    )
    .with_latest_file(Some(latest));
    let host = Arc::new(TestHost::default());
    let installer = Arc::new(Count(AtomicU32::new(0)));
    let handles = mqtt::start(
        cfg,
        collector,
        "0.1.0",
        host.clone(),
        Some(installer.clone()),
    )
    .unwrap();
    // wait for the connection and the first state
    for _ in 0..200 {
        if wire
            .lock()
            .unwrap()
            .published
            .iter()
            .any(|t| t == "flynnos/arcade/state")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // with the button on, wait for the press to have been processed
    if install_unit.is_some() {
        for _ in 0..200 {
            if installer.0.load(Ordering::SeqCst) > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    } else {
        std::thread::sleep(Duration::from_millis(600));
    }
    // then give any wrong extra start time to show itself
    std::thread::sleep(Duration::from_millis(500));
    let starts = installer.0.load(Ordering::SeqCst);
    host.stop.store(true, Ordering::SeqCst);
    for h in handles {
        h.join().unwrap();
    }
    broker.join().unwrap();
    let logs = host.logs.lock().unwrap().clone();
    let _ = std::fs::remove_dir_all(&dir);
    (wire, starts, logs)
}

#[test]
fn only_the_exact_press_on_the_one_topic_starts_the_install() {
    let (wire, starts, logs) = run(Some("flynnos-update.service"), false);
    let w = wire.lock().unwrap();
    assert_eq!(
        w.subscribed,
        ["flynnos/arcade/update/install"],
        "one subscription, no wildcard, nothing else"
    );
    assert_eq!(starts, 1, "the one real press, and nothing else, {logs:?}");
    assert!(
        logs.iter().any(|l| l.contains("Install pressed")),
        "the press is logged: {logs:?}"
    );
    // exactly one real press was accepted: had a retained or odd press been
    // taken, the real one would have met the cooldown and this would differ
    let started = logs
        .iter()
        .filter(|l| l.contains("the update was started"))
        .count();
    assert_eq!(started, 1, "{logs:?}");
    assert!(
        !logs
            .iter()
            .any(|l| l.contains("too soon") || l.contains("nothing started")),
        "a wrong message was accepted before the real press: {logs:?}"
    );
    // what arrived is never echoed into the log
    for l in &logs {
        assert!(!l.contains("{\"install\""), "{l}");
    }
}

#[test]
fn with_the_button_off_nothing_is_subscribed_to_and_nothing_starts() {
    let (wire, starts, _) = run(None, false);
    assert!(wire.lock().unwrap().subscribed.is_empty());
    assert_eq!(
        starts, 0,
        "a press pushed at a client that never subscribed"
    );
}

#[test]
fn a_flood_of_presses_starts_one_install_and_cannot_flood_the_log() {
    let (_, starts, logs) = run(Some("flynnos-update.service"), true);
    assert_eq!(starts, 1, "{logs:?}");
    let pressed: Vec<&String> = logs
        .iter()
        .filter(|l| l.contains("Install pressed"))
        .collect();
    let started = pressed
        .iter()
        .filter(|l| l.contains("the update was started"))
        .count();
    assert_eq!(started, 1, "{logs:?}");
    // 300 more presses: the refused ones are logged at most once a minute
    assert!(pressed.len() <= 2, "{} lines: {logs:?}", pressed.len());
}

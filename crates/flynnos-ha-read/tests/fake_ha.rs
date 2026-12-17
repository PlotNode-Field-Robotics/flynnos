//! The reader against a fake Home Assistant: a synthetic WebSocket server in
//! this process. Synthetic data only; the token is a made-up string.

use flynnos_ha_read::config::parse;
use flynnos_ha_read::{Host, Level, Link, Tiles, Timing, start_with};
use serde_json::{Value, json};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket, accept};

const TOKEN: &str = "synthetic-token-for-tests";

struct TestHost {
    stop: AtomicBool,
    logs: Mutex<Vec<String>>,
}

impl TestHost {
    fn new() -> Arc<TestHost> {
        Arc::new(TestHost {
            stop: AtomicBool::new(false),
            logs: Mutex::new(Vec::new()),
        })
    }
}

impl Host for TestHost {
    fn sleep(&self, d: Duration) -> bool {
        let end = Instant::now() + d;
        while Instant::now() < end {
            if self.stop.load(Ordering::SeqCst) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.stop.load(Ordering::SeqCst)
    }
    fn stopping(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
    fn now_ms(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    }
    fn log(&self, _l: Level, msg: &str) {
        self.logs.lock().unwrap().push(msg.to_string());
    }
}

fn fast() -> Timing {
    Timing {
        connect: Duration::from_secs(2),
        setup: Duration::from_secs(2),
        poll: Duration::from_millis(30),
        ping_every: Duration::from_millis(200),
        dead_after: Duration::from_secs(5),
        retry_first: Duration::from_millis(40),
        retry_max: Duration::from_millis(100),
        stable_after: Duration::from_secs(60),
    }
}

fn token_file(dir: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).unwrap();
    let p = dir.join("tok");
    std::fs::write(&p, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
    p
}

fn tmp(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("ha-read-{name}-{}", std::process::id()))
}

fn cfg(port: u16, tok: &std::path::Path) -> flynnos_ha_read::HaRead {
    parse(
        format!(
            r#"
enabled = true
host = "127.0.0.1"
port = {port}
token_file = "{}"
[[tile]]
id = "power"
label = "Power"
entities = ["sensor.battery", {{ id = "sensor.solar", label = "Solar" }}]
"#,
            tok.display()
        )
        .parse::<toml::Table>()
        .unwrap(),
    )
    .unwrap()
}

/// What the fake saw from the client.
#[derive(Default)]
struct Seen {
    /// every `type` the client sent, in order
    types: Vec<String>,
    token_ok: Vec<bool>,
    subscribed: Vec<Vec<String>>,
}

type Sock = WebSocket<TcpStream>;

fn read_json(ws: &mut Sock) -> Option<Value> {
    loop {
        match ws.read() {
            Ok(Message::Text(t)) => return serde_json::from_str(t.as_str()).ok(),
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => {}
        }
    }
}

fn put(ws: &mut Sock, v: Value) {
    let _ = ws.send(Message::text(v.to_string()));
}

/// Serve one connection: auth, subscribe, then hold until `release` says
/// drop (or the client goes away). `ok` false answers auth_invalid.
fn serve_one(
    stream: TcpStream,
    seen: &Mutex<Seen>,
    ok: bool,
    first: Value,
    release: Option<&Receiver<()>>,
) -> bool {
    let Ok(mut ws) = accept(stream) else {
        return false;
    };
    put(
        &mut ws,
        json!({"type": "auth_required", "ha_version": "synthetic"}),
    );
    let Some(a) = read_json(&mut ws) else {
        return false;
    };
    {
        let mut s = seen.lock().unwrap();
        s.types.push(a["type"].as_str().unwrap_or("?").into());
        s.token_ok.push(a["access_token"] == TOKEN);
    }
    if !ok {
        put(
            &mut ws,
            json!({"type": "auth_invalid", "message": "synthetic"}),
        );
        return false;
    }
    put(&mut ws, json!({"type": "auth_ok"}));
    let Some(sub) = read_json(&mut ws) else {
        return false;
    };
    {
        let mut s = seen.lock().unwrap();
        s.types.push(sub["type"].as_str().unwrap_or("?").into());
        s.subscribed.push(
            sub["entity_ids"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect(),
        );
    }
    put(
        &mut ws,
        json!({"id": 1, "type": "result", "success": true, "result": null}),
    );
    put(&mut ws, json!({"id": 1, "type": "event", "event": first}));
    // answer pings, until told to drop the connection
    let _ = ws
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(20)));
    loop {
        if let Some(r) = release
            && r.try_recv().is_ok()
        {
            let _ = ws.get_ref().shutdown(std::net::Shutdown::Both);
            return true;
        }
        match ws.read() {
            Ok(Message::Text(t)) => {
                let m: Value = serde_json::from_str(t.as_str()).unwrap();
                seen.lock()
                    .unwrap()
                    .types
                    .push(m["type"].as_str().unwrap_or("?").into());
                if m["type"] == "ping" {
                    put(&mut ws, json!({"id": m["id"], "type": "pong"}));
                }
            }
            Ok(Message::Close(_)) => return true,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return true,
        }
    }
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

fn battery(t: &Tiles) -> Value {
    t.view(TestHost::new().now_ms())["tiles"][0]["entities"][0].clone()
}

fn stop(host: &TestHost, handles: Vec<std::thread::JoinHandle<()>>) {
    host.stop.store(true, Ordering::SeqCst);
    for h in handles {
        h.join().unwrap();
    }
}

#[test]
fn reads_only_the_allowlist_and_sends_only_auth_subscribe_and_ping() {
    let dir = tmp("happy");
    let tok = token_file(&dir);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let (_keep, rel) = channel::<()>();
    let server = {
        let seen = seen.clone();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            serve_one(
                s,
                &seen,
                true,
                json!({"a": {
                    "sensor.battery": {"s": "84", "a": {"unit_of_measurement": "%"}, "lu": 1_799_999_000.0},
                    "sensor.solar": {"s": "1250", "a": {"unit_of_measurement": "W"}},
                    "switch.garage_door": {"s": "on", "a": {}},
                    "lock.front": {"s": "locked", "a": {}}
                }}),
                Some(&rel),
            );
        })
    };
    let c = cfg(port, &tok);
    let tiles = Arc::new(Tiles::new(&c));
    let host = TestHost::new();
    let handles = start_with(&c, tiles.clone(), host.clone(), fast()).unwrap();
    wait_for("a fresh battery value", || {
        battery(&tiles)["status"] == "ok"
    });
    let b = battery(&tiles);
    assert_eq!(b["state"], "84");
    assert_eq!(b["unit"], "%");
    assert_eq!(tiles.view(host.now_ms())["link"], "up");
    // pings go out and are answered, so the link stays fresh
    wait_for("a ping", || {
        seen.lock().unwrap().types.iter().any(|t| t == "ping")
    });
    let text = tiles.view(host.now_ms()).to_string();
    for banned in ["garage", "lock.front", "locked", "switch."] {
        assert!(!text.contains(banned), "{banned} crossed: {text}");
    }
    assert!(!text.contains(TOKEN));
    stop(&host, handles);
    drop(_keep);
    server.join().unwrap();
    let s = seen.lock().unwrap();
    assert_eq!(s.token_ok, vec![true]);
    assert_eq!(
        s.subscribed,
        vec![vec![
            "sensor.battery".to_string(),
            "sensor.solar".to_string()
        ]],
        "the subscription itself is limited to the allowlist"
    );
    // read-only: nothing but these three message types ever went out
    for t in &s.types {
        assert!(
            ["auth", "subscribe_entities", "ping"].contains(&t.as_str()),
            "sent {t}"
        );
    }
    // the log never holds the token
    for l in host.logs.lock().unwrap().iter() {
        assert!(!l.contains(TOKEN));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn survives_a_home_assistant_restart_greying_out_meanwhile() {
    let dir = tmp("restart");
    let tok = token_file(&dir);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let (drop_tx, drop_rx): (Sender<()>, Receiver<()>) = channel();
    let (again_tx, again_rx): (Sender<()>, Receiver<()>) = channel();
    let server = {
        let seen = seen.clone();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            serve_one(
                s,
                &seen,
                true,
                json!({"a": {"sensor.battery": {"s": "84", "a": {"unit_of_measurement": "%"}}}}),
                Some(&drop_rx),
            );
            // "restarting": nobody answers until told to come back
            again_rx.recv().unwrap();
            // connections queued while it was down are stale: skip them
            loop {
                let (s, _) = listener.accept().unwrap();
                if serve_one(
                    s,
                    &seen,
                    true,
                    json!({"a": {"sensor.battery": {"s": "91", "a": {"unit_of_measurement": "%"}}}}),
                    None,
                ) {
                    break;
                }
            }
        })
    };
    let c = cfg(port, &tok);
    let tiles = Arc::new(Tiles::new(&c));
    let host = TestHost::new();
    let handles = start_with(&c, tiles.clone(), host.clone(), fast()).unwrap();
    wait_for("fresh 84", || battery(&tiles)["state"] == "84");
    drop_tx.send(()).unwrap();
    // down: the old value is kept but marked stale, the tile is grey
    wait_for("stale", || {
        let v = tiles.view(host.now_ms());
        v["tiles"][0]["state"] == "stale"
    });
    let v = tiles.view(host.now_ms());
    assert_eq!(v["tiles"][0]["entities"][0]["state"], "84");
    assert_eq!(v["tiles"][0]["entities"][0]["status"], "stale");
    assert!(v["tiles"][0]["age_s"].is_number());
    assert!(matches!(tiles.link(), Link::Down | Link::Connecting));
    // back
    again_tx.send(()).unwrap();
    wait_for("fresh 91", || {
        let b = battery(&tiles);
        b["state"] == "91" && b["status"] == "ok"
    });
    assert_eq!(tiles.view(host.now_ms())["tiles"][0]["state"], "fresh");
    stop(&host, handles);
    server.join().unwrap();
    // two sessions, each: auth then subscribe
    let s = seen.lock().unwrap();
    assert_eq!(s.subscribed.len(), 2);
    assert_eq!(s.token_ok, vec![true, true]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_refused_token_never_subscribes_and_shows_no_value() {
    let dir = tmp("refused");
    let tok = token_file(&dir);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let server = {
        let seen = seen.clone();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            serve_one(s, &seen, false, json!({}), None);
        })
    };
    let c = cfg(port, &tok);
    let tiles = Arc::new(Tiles::new(&c));
    let host = TestHost::new();
    let handles = start_with(&c, tiles.clone(), host.clone(), fast()).unwrap();
    server.join().unwrap();
    wait_for("a log line", || !host.logs.lock().unwrap().is_empty());
    let v = tiles.view(host.now_ms());
    assert_eq!(v["tiles"][0]["state"], "unknown");
    assert!(v["tiles"][0]["entities"][0]["state"].is_null());
    assert_ne!(v["link"], "up");
    stop(&host, handles);
    let s = seen.lock().unwrap();
    assert_eq!(s.types, vec!["auth".to_string()]);
    let logs = host.logs.lock().unwrap().join("\n");
    assert!(logs.contains("refused the token"), "{logs}");
    assert!(!logs.contains(TOKEN));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn with_nothing_allowlisted_nothing_connects() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let c = parse(
        format!(
            "enabled = true\nhost = \"127.0.0.1\"\nport = {port}\ntoken_file = \"/nonexistent\""
        )
        .parse::<toml::Table>()
        .unwrap(),
    )
    .unwrap();
    let tiles = Arc::new(Tiles::new(&c));
    let host = TestHost::new();
    let handles = start_with(&c, tiles.clone(), host, fast()).unwrap();
    assert!(handles.is_empty());
    std::thread::sleep(Duration::from_millis(100));
    assert!(listener.accept().is_err(), "nothing may connect");
    assert_eq!(tiles.view(0)["configured"], false);
}

#[test]
fn an_unreadable_token_file_is_an_error_and_the_tiles_stay_empty() {
    let c = cfg(1, std::path::Path::new("/nonexistent/token"));
    let tiles = Arc::new(Tiles::new(&c));
    let r = start_with(&c, tiles.clone(), TestHost::new(), fast());
    assert!(r.is_err());
    assert_eq!(tiles.link(), Link::Down);
    assert_eq!(tiles.view(0)["tiles"][0]["state"], "unknown");
}

#[test]
fn a_value_the_new_session_does_not_resend_is_not_shown_as_fresh() {
    let dir = tmp("gen");
    let tok = token_file(&dir);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let (drop_tx, drop_rx): (Sender<()>, Receiver<()>) = channel();
    let server = {
        let seen = seen.clone();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            serve_one(
                s,
                &seen,
                true,
                json!({"a": {
                    "sensor.battery": {"s": "84", "a": {"unit_of_measurement": "%"}},
                    "sensor.solar": {"s": "1250", "a": {"unit_of_measurement": "W"}}
                }}),
                Some(&drop_rx),
            );
            // the second session leaves the battery out of its first answer
            loop {
                let (s, _) = listener.accept().unwrap();
                if serve_one(
                    s,
                    &seen,
                    true,
                    json!({"a": {"sensor.solar": {"s": "900", "a": {"unit_of_measurement": "W"}}}}),
                    None,
                ) {
                    break;
                }
            }
        })
    };
    let c = cfg(port, &tok);
    let tiles = Arc::new(Tiles::new(&c));
    let host = TestHost::new();
    let handles = start_with(&c, tiles.clone(), host.clone(), fast()).unwrap();
    wait_for("fresh 84", || battery(&tiles)["state"] == "84");
    drop_tx.send(()).unwrap();
    wait_for("second session solar", || {
        let v = tiles.view(host.now_ms());
        v["tiles"][0]["entities"][1]["state"] == "900"
            && v["tiles"][0]["entities"][1]["status"] == "ok"
    });
    let b = battery(&tiles);
    assert_eq!(b["status"], "unknown", "{b}");
    assert!(b["state"].is_null(), "{b}");
    stop(&host, handles);
    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_chatty_peer_cannot_hold_setup_open_or_block_shutdown() {
    let dir = tmp("chatty");
    let tok = token_file(&dir);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (s, _) = listener.accept().unwrap();
        let mut ws = accept(s).unwrap();
        put(&mut ws, json!({"type": "auth_required"}));
        // never answers the auth: only pings, for as long as the client stays
        while ws.send(Message::Ping(vec![1].into())).is_ok() {
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    let c = cfg(port, &tok);
    let tiles = Arc::new(Tiles::new(&c));
    let host = TestHost::new();
    let mut t = fast();
    t.setup = Duration::from_millis(300);
    let handles = start_with(&c, tiles.clone(), host.clone(), t).unwrap();
    wait_for("the setup deadline", || {
        host.logs
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("setup took too long"))
    });
    assert_ne!(tiles.view(host.now_ms())["link"], "up");
    // and shutdown still ends the thread promptly
    let began = Instant::now();
    stop(&host, handles);
    assert!(began.elapsed() < Duration::from_secs(3));
    let _ = server.join();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_meter_entity_is_subscribed_and_read_and_nothing_new_is_sent() {
    const ENTITY: &str = "sensor.example_runtime";
    let dir = tmp("meter");
    let tok = token_file(&dir);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let (_keep, rel) = channel::<()>();
    let server = {
        let seen = seen.clone();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            serve_one(
                s,
                &seen,
                true,
                json!({"a": {
                    "sensor.example_runtime": {"s": "104.5", "a": {"unit_of_measurement": "h"}},
                    "sensor.other": {"s": "7", "a": {}},
                    "switch.garage_door": {"s": "on", "a": {}}
                }}),
                Some(&rel),
            );
        })
    };
    // a meter and no tile: the meter's entity is the whole allowlist
    let c = parse(
        format!(
            "enabled = true\nhost = \"127.0.0.1\"\nport = {port}\ntoken_file = \"{}\"\n\
             [[meter]]\nentity = \"{ENTITY}\"\nasset = \"AS-1\"\nmeter = \"runtime\"\n",
            tok.display()
        )
        .parse::<toml::Table>()
        .unwrap(),
    )
    .unwrap();
    let tiles = Arc::new(Tiles::new(&c));
    assert!(tiles.configured());
    let host = TestHost::new();
    let handles = start_with(&c, tiles.clone(), host.clone(), fast()).unwrap();
    wait_for("a fresh meter value", || {
        tiles.latest(ENTITY, host.now_ms()).is_some_and(|l| l.fresh)
    });
    let l = tiles.latest(ENTITY, host.now_ms()).unwrap();
    assert_eq!(l.state, "104.5");
    assert_eq!(l.unit.as_deref(), Some("h"));
    // nothing else crossed, and no tile is made for the meter
    assert!(tiles.latest("sensor.other", host.now_ms()).is_none());
    assert!(tiles.latest("switch.garage_door", host.now_ms()).is_none());
    assert_eq!(tiles.view(host.now_ms())["tiles"], json!([]));
    wait_for("a ping", || {
        seen.lock().unwrap().types.iter().any(|t| t == "ping")
    });
    stop(&host, handles);
    drop(_keep);
    server.join().unwrap();
    let s = seen.lock().unwrap();
    assert_eq!(s.token_ok, vec![true]);
    assert_eq!(
        s.subscribed,
        vec![vec![ENTITY.to_string()]],
        "the subscription is the meter's entity and nothing else"
    );
    for t in &s.types {
        assert!(
            ["auth", "subscribe_entities", "ping"].contains(&t.as_str()),
            "sent {t}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

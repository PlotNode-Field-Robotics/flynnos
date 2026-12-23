//! The reader: one WebSocket to Home Assistant's API, subscribed to the
//! allowlisted entities, feeding [`Tiles`].
//!
//! Read-only by construction (RL-62): everything this client can send is the
//! [`Outgoing`] enum, which has exactly three members: `auth`,
//! `subscribe_entities` (with the allowlist as `entity_ids`) and `ping`. There
//! is no way in this file to call a service, fire an event or change anything
//! in Home Assistant. What comes back is filtered again against the allowlist
//! in [`Tiles::apply_event`].
//!
//! Plain `ws://`, like the MQTT export: Home Assistant is on the LAN, and no
//! TLS stack (and no OpenSSL) is pulled into the daemon for it. The token is
//! sent in the `auth` message only, never logged, never in a URL.

use crate::config::{HaRead, Token, read_token};
use crate::store::{Link, Tiles};
use serde_json::{Value, json};
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Error as WsError, HandshakeError, Message, WebSocket};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// What the daemon gives the reader: its shutdown, its clock and its log. Log
/// messages never carry a token or a value.
pub trait Host: Send + Sync {
    /// Sleep up to `d`; true when shutdown was requested meanwhile.
    fn sleep(&self, d: Duration) -> bool;
    /// Has shutdown been requested?
    fn stopping(&self) -> bool;
    /// Milliseconds since the epoch, UTC.
    fn now_ms(&self) -> i64;
    fn log(&self, level: Level, msg: &str);
}

/// The timings, so a test can run in milliseconds.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub connect: Duration,
    /// How long the handshake, the auth and the subscribe may take.
    pub setup: Duration,
    /// The read poll: how soon shutdown and the ping clock are looked at.
    pub poll: Duration,
    pub ping_every: Duration,
    /// No frame at all for this long: the link is dead, reconnect.
    pub dead_after: Duration,
    pub retry_first: Duration,
    pub retry_max: Duration,
    /// A connection that lasted this long resets the retry wait.
    pub stable_after: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            connect: Duration::from_secs(10),
            setup: Duration::from_secs(10),
            poll: Duration::from_secs(1),
            ping_every: Duration::from_secs(30),
            dead_after: Duration::from_secs(75),
            retry_first: Duration::from_secs(1),
            retry_max: Duration::from_secs(60),
            stable_after: Duration::from_secs(60),
        }
    }
}

/// The only messages this client sends.
enum Outgoing<'a> {
    Auth(&'a Token),
    Subscribe { id: u64, entities: &'a [String] },
    Ping { id: u64 },
}

impl Outgoing<'_> {
    fn message(&self) -> Message {
        let v = match self {
            Outgoing::Auth(t) => json!({"type": "auth", "access_token": t.expose()}),
            Outgoing::Subscribe { id, entities } => {
                json!({"id": id, "type": "subscribe_entities", "entity_ids": entities})
            }
            Outgoing::Ping { id } => json!({"id": id, "type": "ping"}),
        };
        Message::text(v.to_string())
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Ended {
    Shutdown,
    Closed,
}

type Ws = WebSocket<TcpStream>;

fn send(ws: &mut Ws, o: Outgoing<'_>) -> Result<(), String> {
    ws.send(o.message())
        .map_err(|e| format!("send failed: {}", why(&e)))
}

/// A short reason that cannot hold a token or a value.
fn why(e: &WsError) -> String {
    match e {
        WsError::Io(e) => format!("io {}", e.kind()),
        WsError::ConnectionClosed | WsError::AlreadyClosed => "closed".into(),
        WsError::Capacity(_) => "message too large".into(),
        WsError::Protocol(_) => "protocol error".into(),
        WsError::Http(r) => format!("http {}", r.status().as_u16()),
        WsError::Utf8(_) => "bad text".into(),
        _ => "websocket error".into(),
    }
}

fn is_timeout(e: &WsError) -> bool {
    matches!(e, WsError::Io(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut))
}

/// Read until a text message arrives. The whole setup (handshake aside) shares
/// one deadline, and shutdown is looked at on every frame, so a peer that
/// keeps sending pings or other frames cannot keep the reader here for ever.
fn read_json(
    ws: &mut Ws,
    host: &dyn Host,
    tiles: &Tiles,
    deadline: Instant,
) -> Result<Value, String> {
    loop {
        if host.stopping() {
            return Err("stopping".into());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("setup took too long".into());
        }
        ws.get_ref()
            .set_read_timeout(Some(left))
            .map_err(|e| format!("socket: {}", e.kind()))?;
        match ws.read() {
            Ok(Message::Text(t)) => {
                tiles.heard(host.now_ms());
                return serde_json::from_str(t.as_str())
                    .map_err(|_| "home assistant sent text that is not JSON".to_string());
            }
            Ok(Message::Close(_)) => return Err("home assistant closed the connection".into()),
            Ok(_) => {}
            Err(e) if is_timeout(&e) => return Err("setup took too long".into()),
            Err(e) => return Err(why(&e)),
        }
    }
}

fn config() -> WebSocketConfig {
    // Small: the allowlist is at most 64 entities.
    WebSocketConfig::default()
        .read_buffer_size(16 * 1024)
        .write_buffer_size(0)
        .max_message_size(Some(1 << 20))
        .max_frame_size(Some(1 << 20))
}

/// The first address that answers, of those on the home network: the token
/// goes nowhere else (as in `flynnos-ha`).
fn connect(
    all: impl IntoIterator<Item = SocketAddr>,
    timeout: Duration,
) -> Result<TcpStream, String> {
    let mut last = "the host has no address".to_string();
    for a in all {
        if !at_home(a.ip()) {
            last = "the host is not an address on the home network".into();
            continue;
        }
        match TcpStream::connect_timeout(&a, timeout) {
            Ok(s) => return Ok(s),
            Err(e) => last = format!("cannot connect: {}", e.kind()),
        }
    }
    Err(last)
}

fn at_home(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_private() || v.is_loopback() || v.is_link_local(),
        IpAddr::V6(v) => v.is_loopback() || v.is_unique_local() || v.is_unicast_link_local(),
    }
}

/// One connection, from connect to close.
fn session(
    host_name: &str,
    port: u16,
    token: &Token,
    entities: &[String],
    tiles: &Tiles,
    host: &dyn Host,
    t: &Timing,
) -> Result<Ended, String> {
    let deadline = Instant::now() + t.setup;
    let all = (host_name, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve the host: {}", e.kind()))?;
    let stream = connect(all, t.connect)?;
    let _ = stream.set_nodelay(true);
    stream
        .set_write_timeout(Some(t.setup))
        .and_then(|_| stream.set_read_timeout(Some(t.setup)))
        .map_err(|e| format!("socket: {}", e.kind()))?;
    let bracketed = if host_name.contains(':') {
        format!("[{host_name}]")
    } else {
        host_name.to_string()
    };
    let url = format!("ws://{bracketed}:{port}/api/websocket");
    let (mut ws, _resp) =
        match tungstenite::client::client_with_config(url.as_str(), stream, Some(config())) {
            Ok(x) => x,
            Err(HandshakeError::Interrupted(_)) => return Err("handshake timed out".into()),
            Err(HandshakeError::Failure(e)) => {
                return Err(format!("handshake failed: {}", why(&e)));
            }
        };

    // Home Assistant speaks first: auth_required.
    let hello = read_json(&mut ws, host, tiles, deadline)?;
    if hello["type"] != "auth_required" {
        return Err("home assistant did not ask for auth first".into());
    }
    send(&mut ws, Outgoing::Auth(token))?;
    let answer = read_json(&mut ws, host, tiles, deadline)?;
    match answer["type"].as_str() {
        Some("auth_ok") => {}
        Some("auth_invalid") => return Err("home assistant refused the token".into()),
        _ => return Err("unexpected answer to auth".into()),
    }
    // A new session starts from what Home Assistant says now: nothing kept
    // from an earlier one may show as fresh if this session's first answer
    // leaves it out (RL-16).
    tiles.clear_values();
    send(&mut ws, Outgoing::Subscribe { id: 1, entities })?;
    // events may arrive before the result; the result is the one with id 1
    loop {
        let m = read_json(&mut ws, host, tiles, deadline)?;
        match m["type"].as_str() {
            Some("result") if m["id"] == 1 => {
                if m["success"] == true {
                    break;
                }
                return Err("home assistant refused the subscription".into());
            }
            Some("event") if m["id"] == 1 => {
                tiles.apply_event(&m["event"]);
            }
            _ => {}
        }
    }
    tiles.set_link(Link::Up);
    tiles.heard(host.now_ms());

    ws.get_ref()
        .set_read_timeout(Some(t.poll))
        .map_err(|e| format!("socket: {}", e.kind()))?;
    let mut next_id = 2u64;
    let mut last_ping = Instant::now();
    loop {
        if host.stopping() {
            let _ = ws.close(None);
            return Ok(Ended::Shutdown);
        }
        if last_ping.elapsed() >= t.ping_every {
            send(&mut ws, Outgoing::Ping { id: next_id })?;
            next_id += 1;
            last_ping = Instant::now();
        }
        if tiles
            .silent_for(host.now_ms())
            .is_some_and(|s| s > t.dead_after.as_millis() as i64)
        {
            return Err("no word from home assistant".into());
        }
        match ws.read() {
            Ok(Message::Text(text)) => {
                tiles.heard(host.now_ms());
                let Ok(m) = serde_json::from_str::<Value>(text.as_str()) else {
                    continue;
                };
                if m["type"] == "event" && m["id"] == 1 {
                    let dropped = tiles.apply_event(&m["event"]);
                    if dropped > 0 {
                        host.log(
                            Level::Warn,
                            &format!(
                                "home assistant read: dropped {dropped} entities that are not on the allowlist"
                            ),
                        );
                    }
                } else if m["type"] == "result" && m["id"] == 1 && m["success"] != true {
                    return Err("home assistant ended the subscription".into());
                }
            }
            Ok(Message::Close(_)) => return Ok(Ended::Closed),
            Ok(_) => tiles.heard(host.now_ms()),
            Err(e) if is_timeout(&e) => {}
            Err(WsError::ConnectionClosed | WsError::AlreadyClosed) => return Ok(Ended::Closed),
            Err(e) => return Err(why(&e)),
        }
    }
}

/// Start the reader. Returns the thread to join at shutdown. Nothing connects
/// unless the section is active (enabled with at least one entity listed); a
/// token file that cannot be read is an error and the tiles say so by staying
/// stale.
pub fn start(
    cfg: &HaRead,
    tiles: Arc<Tiles>,
    host: Arc<dyn Host>,
) -> Result<Vec<JoinHandle<()>>, String> {
    start_with(cfg, tiles, host, Timing::default())
}

pub fn start_with(
    cfg: &HaRead,
    tiles: Arc<Tiles>,
    host: Arc<dyn Host>,
    timing: Timing,
) -> Result<Vec<JoinHandle<()>>, String> {
    if !cfg.active() {
        return Ok(Vec::new());
    }
    let path = cfg
        .token_file
        .as_ref()
        .ok_or("ha_read.token_file is not set")?;
    let token = match read_token(path) {
        Ok(t) => t,
        Err(e) => {
            tiles.set_link(Link::Down);
            return Err(e);
        }
    };
    let port = cfg.port.ok_or("ha_read.port is not set")?;
    let host_name = cfg.host.clone();
    let entities = cfg.entity_ids();
    let handle = std::thread::Builder::new()
        .name("ha-read".into())
        .spawn(move || {
            let mut wait = timing.retry_first;
            let mut noisy = true;
            while !host.stopping() {
                let began = Instant::now();
                let r = session(&host_name, port, &token, &entities, &tiles, &*host, &timing);
                tiles.set_link(Link::Down);
                match r {
                    Ok(Ended::Shutdown) => break,
                    Ok(Ended::Closed) => {
                        host.log(
                            Level::Warn,
                            "home assistant read: connection closed; retrying",
                        );
                    }
                    Err(e) => {
                        // say it once per outage, not once per try
                        if noisy && !host.stopping() {
                            host.log(
                                Level::Warn,
                                &format!("home assistant read: not connected: {e}; retrying"),
                            );
                        }
                        noisy = false;
                    }
                }
                if began.elapsed() >= timing.stable_after {
                    wait = timing.retry_first;
                    noisy = true;
                }
                if host.sleep(wait) {
                    break;
                }
                wait = (wait * 2).min(timing.retry_max);
                tiles.set_link(Link::Connecting);
            }
        })
        .map_err(|e| format!("cannot start the home assistant reader: {e}"))?;
    Ok(vec![handle])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn a_dead_address_is_passed_over_and_a_public_one_is_never_tried() {
        // a port nothing listens on any more
        let dead = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let live = TcpListener::bind("127.0.0.1:0").unwrap();
        let live_addr = live.local_addr().unwrap();
        let s = connect([dead, live_addr], Duration::from_secs(5)).unwrap();
        assert_eq!(s.peer_addr().unwrap(), live_addr);
        // a documentation address, so nothing real is named
        let public: SocketAddr = "203.0.113.7:8123".parse().unwrap();
        let e = connect([public], Duration::from_secs(5)).unwrap_err();
        assert!(e.contains("home network"), "{e}");
    }
}

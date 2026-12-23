//! The connection to Home Assistant, and what its answers look like.

use crate::http;
use flynnos_ha_read::config::{Token, read_token};
use serde_json::{Map, Value, json};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Error as WsError, HandshakeError, Message, WebSocket};

/// Home Assistant OS on a Yellow serves on 80, most others on 8123.
const PORTS: [u16; 2] = [80, 8123];
const CONNECT: Duration = Duration::from_secs(3);
const MAX_MESSAGE: usize = 16 << 20;
/// How long the events of a command that sends some are collected.
const EVENTS_FOR: Duration = Duration::from_secs(3);
const EVENTS_MAX: usize = 100;

/// Why there is no answer. `sent`: the request had left, so a change may
/// have been made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failed {
    pub message: String,
    pub sent: bool,
    /// Home Assistant answered, and said no to this request itself (FT-941):
    /// `not_found`, `invalid_argument` or `not_permitted`. `None`: it could
    /// not be reached or broke, which sending again may fix.
    pub refused: Option<&'static str>,
}

fn early(m: impl Into<String>) -> Failed {
    Failed {
        message: m.into(),
        sent: false,
        refused: None,
    }
}

fn late(m: impl Into<String>) -> Failed {
    Failed {
        message: m.into(),
        sent: true,
        refused: None,
    }
}

/// What an HTTP status says about the request itself (FT-941).
pub fn refused_by_status(status: u16) -> Option<&'static str> {
    match status {
        404 => Some("not_found"),
        401 | 403 => Some("not_permitted"),
        400 | 405 | 409 | 422 => Some("invalid_argument"),
        _ => None,
    }
}

/// What a WebSocket error code says about the request itself (FT-941).
pub fn refused_by_ws_code(code: &str) -> Option<&'static str> {
    match code {
        "not_found" => Some("not_found"),
        "unauthorized" => Some("not_permitted"),
        "invalid_format" | "unknown_command" | "not_supported" | "invalid_info" => {
            Some("invalid_argument")
        }
        _ => None,
    }
}

/// The file beside the key that names the one device the key is for.
fn owner_file(key: &Path) -> PathBuf {
    let mut p = key.as_os_str().to_owned();
    p.push(".device");
    p.into()
}

/// Whether `s` is exactly `DV-` and digits.
fn is_device_id(s: &str) -> bool {
    s.strip_prefix("DV-")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The device id (`DV-6`) the key in `key` is for (FT-1603), `None` when none
/// was kept yet. The file has to be as closed as the key itself. Anything but
/// an id in it is refused, and the error never says what it holds: a key put
/// there by mistake must not get out (FT-1718).
pub fn key_owner(key: &Path) -> Result<Option<String>, String> {
    let p = owner_file(key);
    match std::fs::symlink_metadata(&p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => {
            const RIGHT: &str = "it must hold only a device id: DV- and a number, like DV-6";
            let t = read_token(&p).map_err(|e| format!("{e}; {RIGHT}"))?;
            if !is_device_id(t.expose()) {
                return Err(format!("wrong format in {}: {RIGHT}", p.display()));
            }
            Ok(Some(t.expose().to_owned()))
        }
    }
}

/// Keep `device` as the one the key is for. One kept before stays: then this
/// is an error unless it is the same.
pub fn keep_owner(key: &Path, device: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let p = owner_file(key);
    // written whole under another name first, so that two first calls at once
    // never see half a file; the link fails when there is one already
    let mut new = p.clone().into_os_string();
    new.push(format!(
        ".{}.{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let made = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)
        .and_then(|mut f| f.write_all(device.as_bytes()).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::hard_link(&new, &p));
    let _ = std::fs::remove_file(&new);
    match made {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => match key_owner(key)? {
            Some(d) if d == device => Ok(()),
            _ => Err("the key is kept for another device".into()),
        },
        Err(e) => Err(format!("cannot write {}: {}", p.display(), e.kind())),
    }
}

/// Home Assistant at one address, with the key.
#[derive(Debug)]
pub struct Ha {
    host: String,
    port: u16,
    token: Token,
    /// When the whole call has to be over, all its requests together.
    until: Instant,
}

impl Ha {
    /// The first of `addresses` that answers. The key is read fresh from its
    /// file, so a new one counts at once.
    pub fn open(addresses: &[String], key: &Path, limit: Duration) -> Result<Ha, Failed> {
        Ha::open_on(addresses, &PORTS, key, limit)
    }

    pub fn open_on(
        addresses: &[String],
        ports: &[u16],
        key: &Path,
        limit: Duration,
    ) -> Result<Ha, Failed> {
        let token = read_token(key).map_err(early)?;
        for host in addresses {
            for &port in ports {
                if connect(host, port).is_ok() {
                    return Ok(Ha {
                        host: host.clone(),
                        port,
                        token,
                        until: Instant::now() + limit,
                    });
                }
            }
        }
        Err(early(
            "Home Assistant does not answer: it is off, restarting or has a new address",
        ))
    }

    /// The key, for the masker only.
    pub fn key(&self) -> &str {
        self.token.expose()
    }

    fn left(&self) -> Result<Duration, Failed> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(early("Home Assistant took too long"));
        }
        Ok(left)
    }

    fn at(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    fn send(
        &self,
        method: &str,
        path: &str,
        more: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<http::Answer, Failed> {
        let s = connect(&self.host, self.port).map_err(early)?;
        let auth = format!("Bearer {}", self.token.expose());
        let mut headers = vec![("Authorization", auth.as_str())];
        headers.extend_from_slice(more);
        http::send(s, &self.at(), method, path, &headers, body, self.left()?).map_err(late)
    }

    /// One REST request; `path` starts with `/api/`.
    pub fn rest(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, Failed> {
        let a = self.send(method, path, &[("Accept", "application/json")], body)?;
        let text = String::from_utf8(a.body).map_err(|e| {
            late(format!(
                "the answer is not text ({} bytes)",
                e.as_bytes().len()
            ))
        })?;
        if !(200..300).contains(&a.status) {
            return Err(refused(a.status, &text));
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

    /// One request to Home Assistant's own MCP server: its `result`.
    pub fn mcp(&self, method: &str, params: Value) -> Result<Value, Failed> {
        let accept = ("Accept", "application/json, text/event-stream");
        let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "FlynnOS", "version": env!("CARGO_PKG_VERSION")}}});
        // nothing was asked for yet, so nothing can have been changed
        let no = |f: Failed| early(f.message);
        let a = self
            .send("POST", "/api/mcp", &[accept], Some(&hello))
            .map_err(no)?;
        rpc(&a, 1).map_err(no)?;
        let mut headers = vec![accept, ("MCP-Protocol-Version", "2025-06-18")];
        let session = a.header("mcp-session-id").map(str::to_owned);
        if let Some(s) = &session {
            headers.push(("Mcp-Session-Id", s));
            let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
            self.send("POST", "/api/mcp", &headers, Some(&ready))
                .map_err(no)?;
        }
        let ask = json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params});
        rpc(&self.send("POST", "/api/mcp", &headers, Some(&ask))?, 2)
    }

    /// One WebSocket command: its result, or `{result, events}` for one that
    /// answers with events.
    pub fn ws(&self, kind: &str, args: &Map<String, Value>) -> Result<Value, Failed> {
        let (until, left) = (self.until, self.left()?);
        let stream = connect(&self.host, self.port).map_err(early)?;
        stream
            .set_write_timeout(Some(left))
            .and_then(|()| stream.set_read_timeout(Some(left)))
            .map_err(|e| early(format!("socket: {}", e.kind())))?;
        let cfg = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let url = format!("ws://{}/api/websocket", self.at());
        let (mut ws, _) = tungstenite::client::client_with_config(url.as_str(), stream, Some(cfg))
            .map_err(|e| {
                early(match e {
                    HandshakeError::Interrupted(_) => "the connection took too long".into(),
                    HandshakeError::Failure(e) => why(&e),
                })
            })?;
        hear(&mut ws, until).map_err(early)?;
        say(
            &mut ws,
            &json!({"type": "auth", "access_token": self.token.expose()}),
        )
        .map_err(early)?;
        if hear(&mut ws, until).map_err(early)?["type"] != "auth_ok" {
            return Err(early("Home Assistant refused the key"));
        }
        let mut ask = args.clone();
        ask.insert("id".into(), json!(1));
        ask.insert("type".into(), json!(kind));
        say(&mut ws, &Value::Object(ask)).map_err(late)?;
        let result = loop {
            let m = hear(&mut ws, until).map_err(late)?;
            if m["id"] == 1 && m["type"] == "result" {
                if m["success"] == true {
                    break m["result"].clone();
                }
                let code = m["error"]["code"].as_str().unwrap_or("?");
                return Err(Failed {
                    message: format!(
                        "Home Assistant said no: {} ({code})",
                        m["error"]["message"].as_str().unwrap_or("no reason given"),
                    ),
                    // it broke while it was at it, not before
                    sent: matches!(code, "home_assistant_error" | "unknown_error" | "timeout"),
                    refused: refused_by_ws_code(code),
                });
            }
        };
        let mut out = result;
        if sends_events(kind) {
            let stop = until.min(Instant::now() + EVENTS_FOR);
            let mut events = Vec::new();
            while events.len() < EVENTS_MAX {
                match hear(&mut ws, stop) {
                    Ok(m) if m["type"] == "event" => events.push(m["event"].clone()),
                    Ok(_) => continue,
                    Err(_) => break,
                }
                if kind == "render_template" {
                    break;
                }
            }
            let full = events.len() == EVENTS_MAX;
            out = json!({"result": out, "events": events});
            if full {
                out["more"] = json!("there were more events; only the first are here");
            }
        }
        let _ = ws.close(None);
        Ok(out)
    }
}

/// Commands whose answer comes as events after an empty result.
fn sends_events(kind: &str) -> bool {
    kind.contains("subscribe")
        || kind.ends_with("stream")
        || matches!(kind, "render_template" | "system_health/info")
}

fn refused(status: u16, text: &str) -> Failed {
    let said = serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v["message"].as_str().map(str::to_owned))
        .unwrap_or_else(|| text.to_owned());
    let said: String = said.chars().take(500).collect();
    let m = match status {
        401 => "Home Assistant refused the key".to_owned(),
        _ => format!("Home Assistant answered {status}: {said}"),
    };
    // 5xx: it broke half way, so something may have changed
    Failed {
        message: m,
        sent: status >= 500,
        refused: refused_by_status(status),
    }
}

/// The `result` of JSON-RPC answer `id`, plain or as an event stream.
fn rpc(a: &http::Answer, id: u64) -> Result<Value, Failed> {
    let text = String::from_utf8_lossy(&a.body);
    if !(200..300).contains(&a.status) {
        return Err(refused(a.status, &text));
    }
    let found = serde_json::from_str::<Value>(&text).ok().or_else(|| {
        text.lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
            .find(|m| m["id"] == id)
    });
    let Some(m) = found else {
        return Err(late("Home Assistant's MCP server gave no readable answer"));
    };
    if let Some(e) = m.get("error") {
        return Err(Failed {
            message: format!(
                "Home Assistant said no: {}",
                e["message"].as_str().unwrap_or("no reason given")
            ),
            // no such method, or wrong arguments: it did not start
            sent: !matches!(e["code"].as_i64(), Some(-32602..=-32600)),
            refused: matches!(e["code"].as_i64(), Some(-32602..=-32600))
                .then_some("invalid_argument"),
        });
    }
    Ok(m["result"].clone())
}

fn connect(host: &str, port: u16) -> Result<TcpStream, String> {
    let all = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("no address for {host}: {}", e.kind()))?;
    let mut last = format!("no address for {host}");
    for a in all {
        // the key goes to the home network only, whatever the list says
        if !at_home(a.ip()) {
            last = format!("{host} is not an address on the home network");
            continue;
        }
        match TcpStream::connect_timeout(&a, CONNECT) {
            Ok(s) => return Ok(s),
            Err(e) => last = format!("Home Assistant does not answer: {}", e.kind()),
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

fn why(e: &WsError) -> String {
    match e {
        WsError::Io(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            "no answer in time".into()
        }
        WsError::Io(e) => format!("the connection broke: {}", e.kind()),
        WsError::Capacity(_) => "the answer is too big; ask for less".into(),
        WsError::Http(r) => format!("Home Assistant answered {}", r.status().as_u16()),
        _ => "the connection was closed".into(),
    }
}

fn say(ws: &mut WebSocket<TcpStream>, v: &Value) -> Result<(), String> {
    ws.send(Message::text(v.to_string())).map_err(|e| why(&e))
}

/// The next JSON message before `until`.
fn hear(ws: &mut WebSocket<TcpStream>, until: Instant) -> Result<Value, String> {
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("no answer in time".into());
        }
        ws.get_ref()
            .set_read_timeout(Some(left))
            .map_err(|e| format!("socket: {}", e.kind()))?;
        match ws.read() {
            Ok(Message::Text(t)) => {
                return serde_json::from_str(t.as_str())
                    .map_err(|_| "the answer is not JSON".into());
            }
            Ok(Message::Close(_)) => return Err("Home Assistant closed the connection".into()),
            Ok(_) => {}
            Err(e) => return Err(why(&e)),
        }
    }
}

/// Does this MCP tool only read? Its own word for it, else its name.
pub fn is_read_tool(tool: &Value) -> bool {
    tool["annotations"]["readOnlyHint"]
        .as_bool()
        .unwrap_or_else(|| {
            let name = tool["name"].as_str().unwrap_or("");
            reading_word(name.rsplit("__").next().unwrap_or(name))
        })
}

fn reading_word(w: &str) -> bool {
    let w = w.to_ascii_lowercase();
    ["get", "list", "search", "render", "subscribe", "info"]
        .iter()
        .any(|p| w.starts_with(p))
}

/// Does this WebSocket command only read? Unknown ones count as changes.
pub fn is_read_ws(kind: &str, args: &Map<String, Value>) -> bool {
    if kind == "supervisor/api" {
        return args
            .get("method")
            .and_then(Value::as_str)
            .is_some_and(|m| m.eq_ignore_ascii_case("get"));
    }
    matches!(
        kind,
        // FT-786: reads whose last word is not a reading word
        "network/url"
            | "network"
            | "auth/current_user"
            | "config/core/detect"
            | "ping"
            | "validate_config"
            | "extract_from_target"
            | "search/related"
            | "lovelace/config"
            | "lovelace/resources"
            | "entity/source"
            | "recorder/statistics_during_period"
            | "history/history_during_period"
            | "history/stream"
            | "logbook/event_stream"
    ) || reading_word(kind.rsplit('/').next().unwrap_or(kind))
}

/// The path of a REST request (without its query) as Home Assistant's web
/// server will see it: percent-decoded once (FT-1537). `None` for one that
/// could be read in two ways: a broken escape, an escaped `/`, `.`, `%`, `?`,
/// `#`, `\\` or control character, a backslash, or an empty, `.` or `..`
/// segment (one `/` at the end is fine).
pub fn normal_path(path: &str) -> Option<String> {
    let path = path.split('?').next()?;
    let mut out = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let mut hex = || char::from(bytes.next()?).to_digit(16);
        let c = u8::try_from(hex()? * 16 + hex()?).ok()?;
        if b"/.%?#".contains(&c) {
            return None;
        }
        out.push(c);
    }
    let out = String::from_utf8(out).ok()?;
    if out.contains(|c: char| c == '\\' || c.is_control()) {
        return None;
    }
    let inner = out.strip_prefix('/')?;
    inner
        .strip_suffix('/')
        .unwrap_or(inner)
        .split('/')
        .all(|s| !matches!(s, "" | "." | ".."))
        .then_some(out)
}

/// Does this REST request only read? Judged on the path as Home Assistant
/// will see it; one that does not normalise counts as a change.
pub fn is_read_rest(method: &str, path: &str) -> bool {
    let Some(seen) = normal_path(path) else {
        return false;
    };
    // a webhook can start an automation with a GET
    let mut parts = seen.split('/').skip(1);
    let webhook = parts.next().is_some_and(|p| p.eq_ignore_ascii_case("api"))
        && parts
            .next()
            .is_some_and(|p| p.eq_ignore_ascii_case("webhook"));
    // these two as they are written only: an escaped form stays a change
    (method == "GET" && !webhook)
        || matches!(path, "/api/template" | "/api/config/core/check_config")
}

/// An answer made ready to hand on: values under names like `password` are
/// hidden, then with `only`, lists keep the entries that hold that text.
pub fn tidy(v: Value, only: Option<&str>) -> Value {
    let v = hide(v, false);
    match only.map(str::to_lowercase) {
        Some(o) if !o.is_empty() => pick(v, &o),
        _ => v,
    }
}

/// What was sent, for the record: codes and pins are hidden too.
pub fn for_record(v: Value) -> Value {
    hide(v, true)
}

fn has(v: &Value, o: &str) -> bool {
    match v {
        Value::String(s) => s.to_lowercase().contains(o),
        Value::Array(a) => a.iter().any(|x| has(x, o)),
        Value::Object(m) => m
            .iter()
            .any(|(k, x)| k.to_lowercase().contains(o) || has(x, o)),
        other => other.to_string().contains(o),
    }
}

fn pick(v: Value, o: &str) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.into_iter().filter(|x| has(x, o)).collect()),
        // `{"result": [..]}`, or a table by name as get_services gives
        Value::Object(m) => Value::Object(
            m.into_iter()
                .filter_map(|(k, x)| {
                    if k.to_lowercase().contains(o) {
                        return Some((k, x));
                    }
                    has(&x, o).then(|| (k, if x.is_array() { pick(x, o) } else { x }))
                })
                .collect(),
        ),
        other => other,
    }
}

fn hide(v: Value, record: bool) -> Value {
    hide_under(v, record, false)
}

/// `under`: some key above is secret-named, so every text and number in here
/// is hidden, whatever its own key is called (FT-1545).
fn hide_under(v: Value, record: bool, under: bool) -> Value {
    match v {
        Value::String(s) if under && !s.is_empty() => json!(HIDDEN),
        Value::Number(_) if under => json!(HIDDEN),
        Value::Array(a) => Value::Array(
            a.into_iter()
                .map(|x| hide_under(x, record, under))
                .collect(),
        ),
        Value::Object(m) => Value::Object(
            m.into_iter()
                .map(|(k, x)| {
                    let low = k.to_ascii_lowercase();
                    let secret = [
                        "password",
                        "passwd",
                        "passphrase",
                        "secret",
                        "token",
                        "api_key",
                        "psk",
                        "credential",
                        "authorization",
                    ]
                    .iter()
                    .any(|s| low.contains(s))
                        || (record && matches!(low.as_str(), "code" | "pin"));
                    let x = match x {
                        Value::String(s) if secret && !s.is_empty() => json!(HIDDEN),
                        Value::Number(_) if secret && record => json!(HIDDEN),
                        x @ (Value::Array(_) | Value::Object(_)) => {
                            hide_under(x, record, under || secret)
                        }
                        x => hide_under(x, record, under),
                    };
                    (k, x)
                })
                .collect(),
        ),
        other => other,
    }
}

/// What a hidden value becomes (the masker's word too).
const HIDDEN: &str = "[masked]";

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const KEY: &str = "synthetic-key-for-tests";

    fn key_file(name: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = std::env::temp_dir().join(format!("ha-{name}-{}", std::process::id()));
        std::fs::write(&p, KEY).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        p
    }

    /// A Home Assistant that gives each HTTP request the next answer and
    /// sends back what it was asked.
    fn fake(answers: Vec<&'static str>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let mut asked = Vec::new();
            let mut answers = answers.into_iter();
            let mut next = answers.next();
            while let Some(a) = next {
                let (mut s, _) = l.accept().unwrap();
                let mut got = Vec::new();
                let mut b = [0u8; 4096];
                loop {
                    let n = s.read(&mut b).unwrap();
                    got.extend_from_slice(&b[..n]);
                    let t = String::from_utf8_lossy(&got).into_owned();
                    let whole = t.split_once("\r\n\r\n").is_some_and(|(h, body)| {
                        h.lines()
                            .find_map(|l| l.strip_prefix("Content-Length: "))
                            .is_none_or(|n| body.len() >= n.parse().unwrap())
                    });
                    if n == 0 || whole {
                        break;
                    }
                }
                // `open` only looks whether somebody answers
                if got.is_empty() {
                    continue;
                }
                asked.push(String::from_utf8(got).unwrap());
                s.write_all(a.as_bytes()).unwrap();
                next = answers.next();
            }
            asked
        });
        (port, h)
    }

    fn open(port: u16, name: &str) -> Ha {
        Ha::open_on(
            &["127.0.0.1".into()],
            &[port],
            &key_file(name),
            Duration::from_secs(5),
        )
        .unwrap()
    }

    #[test]
    fn rest_sends_the_key_and_reads_the_answer() {
        let (port, h) = fake(vec![
            "HTTP/1.1 200 OK\r\n\r\n{\"result\":\"ok\"}",
            "HTTP/1.1 400 Bad Request\r\n\r\n{\"message\":\"no such action\"}",
            "HTTP/1.1 500 Oops\r\n\r\nbroken",
        ]);
        let ha = open(port, "rest");
        let body = json!({"alias": "test"});
        let p = "/api/config/automation/config/1";
        assert_eq!(ha.rest("POST", p, Some(&body)), Ok(json!({"result": "ok"})));
        let f = ha.rest("GET", "/api/x", None).unwrap_err();
        assert!(f.message.contains("no such action") && !f.sent, "{f:?}");
        assert!(ha.rest("POST", p, Some(&body)).unwrap_err().sent);
        let asked = h.join().unwrap();
        assert!(asked[0].starts_with("POST /api/config/automation/config/1 HTTP/1.1"));
        assert!(asked[0].contains(&format!("Authorization: Bearer {KEY}")));
        assert!(asked[0].ends_with(r#"{"alias":"test"}"#));
        assert!(!format!("{ha:?}").contains(KEY));
    }

    #[test]
    fn mcp_says_hello_keeps_the_session_and_reads_both_answer_forms() {
        let (port, h) = fake(vec![
            "HTTP/1.1 200 OK\r\nMcp-Session-Id: s1\r\n\r\n{\"id\":1,\"result\":{}}",
            "HTTP/1.1 202 Accepted\r\n\r\n",
            "HTTP/1.1 200 OK\r\n\r\nevent: message\r\ndata: {\"id\":2,\"result\":{\"tools\":[]}}\r\n\r\n",
            "HTTP/1.1 200 OK\r\n\r\n{\"id\":1,\"result\":{}}",
            "HTTP/1.1 200 OK\r\n\r\n{\"id\":2,\"error\":{\"message\":\"unknown tool\"}}",
        ]);
        let ha = open(port, "mcp");
        assert_eq!(ha.mcp("tools/list", json!({})), Ok(json!({"tools": []})));
        let f = ha.mcp("tools/call", json!({"name": "x"})).unwrap_err();
        assert!(f.message.contains("unknown tool"), "{f:?}");
        let asked = h.join().unwrap();
        assert!(asked[2].contains("Mcp-Session-Id: s1"));
        assert!(asked[2].contains("tools/list"));
    }

    #[test]
    fn ws_logs_in_asks_once_and_collects_events() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            drop(l.accept().unwrap());
            let mut asked = Vec::new();
            for _ in 0..2 {
                let mut ws = tungstenite::accept(l.accept().unwrap().0).unwrap();
                let tell = |ws: &mut WebSocket<TcpStream>, v: Value| {
                    ws.send(Message::text(v.to_string())).unwrap();
                };
                tell(&mut ws, json!({"type": "auth_required"}));
                assert!(ws.read().unwrap().to_string().contains(KEY));
                tell(&mut ws, json!({"type": "auth_ok"}));
                let m: Value = serde_json::from_str(&ws.read().unwrap().to_string()).unwrap();
                if m["type"] == "render_template" {
                    tell(
                        &mut ws,
                        json!({"id": 1, "type": "result", "success": true, "result": null}),
                    );
                    tell(
                        &mut ws,
                        json!({"id": 1, "type": "event", "event": {"result": "on"}}),
                    );
                } else {
                    tell(
                        &mut ws,
                        json!({"id": 1, "type": "result", "success": false,
                        "error": {"code": "unknown_command", "message": "Unknown command."}}),
                    );
                }
                asked.push(m);
                let _ = ws.read();
            }
            asked
        });
        let ha = open(port, "ws");
        let args = json!({"template": "{{ 1 }}", "id": 9});
        let got = ha.ws("render_template", args.as_object().unwrap()).unwrap();
        assert_eq!(got["events"][0]["result"], "on");
        let f = ha.ws("nope", &Map::new()).unwrap_err();
        assert!(f.message.contains("Unknown command") && !f.sent, "{f:?}");
        let asked = h.join().unwrap();
        assert_eq!(
            asked[0],
            json!({"id": 1, "type": "render_template", "template": "{{ 1 }}"})
        );
    }

    #[test]
    fn nobody_there_and_no_key_are_said_plainly() {
        let p = key_file("none");
        let free = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let to = ["127.0.0.1".to_owned()];
        let f = Ha::open_on(&to, &[free], &p, CONNECT).unwrap_err();
        assert!(f.message.contains("does not answer") && !f.sent);
        let f = Ha::open_on(&to, &[free], Path::new("/no/such/key"), CONNECT).unwrap_err();
        assert!(f.message.contains("/no/such/key"), "{f:?}");
    }

    #[test]
    fn the_key_stays_on_the_home_network() {
        for (ip, home) in [
            ("192.168.1.2", true),
            ("10.0.0.1", true),
            ("fd00::1", true),
            ("203.0.113.7", false),
            ("2001:db8::1", false),
        ] {
            assert_eq!(at_home(ip.parse().unwrap()), home, "{ip}");
        }
        assert!(
            connect("203.0.113.7", 80)
                .unwrap_err()
                .contains("home network")
        );
    }

    #[test]
    fn a_refusal_says_whose_it_is() {
        // FT-941: Home Assistant's no is not "unavailable"
        let f = refused(404, r#"{"message":"Entity not found."}"#);
        assert_eq!(f.refused, Some("not_found"));
        assert!(f.message.contains("Entity not found"), "{}", f.message);
        assert!(!f.sent);
        assert_eq!(refused(400, "bad").refused, Some("invalid_argument"));
        assert_eq!(refused(403, "no").refused, Some("not_permitted"));
        assert_eq!(refused(502, "gateway").refused, None);
        assert_eq!(refused_by_ws_code("not_found"), Some("not_found"));
        assert_eq!(
            refused_by_ws_code("unknown_command"),
            Some("invalid_argument")
        );
        assert_eq!(refused_by_ws_code("home_assistant_error"), None);
        assert_eq!(early("x").refused, None);
    }

    #[test]
    fn reads_and_changes_are_told_apart() {
        let none = Map::new();
        for k in [
            "get_states",
            "config/area_registry/list",
            "lovelace/config",
            "backup/info",
            "search/related",
            "network/url",
            "auth/current_user",
        ] {
            assert!(is_read_ws(k, &none), "{k}");
        }
        for k in [
            "call_service",
            "lovelace/config/save",
            "backup/generate",
            "new/thing",
        ] {
            assert!(!is_read_ws(k, &none), "{k}");
        }
        assert!(!is_read_ws("supervisor/api", &none));
        assert!(!is_read_rest("GET", "/api/webhook/x"));
        let get = json!({"method": "get"});
        assert!(is_read_ws("supervisor/api", get.as_object().unwrap()));
        let post = json!({"method": "post"});
        assert!(!is_read_ws("supervisor/api", post.as_object().unwrap()));
        assert!(is_read_rest("GET", "/api/states") && !is_read_rest("DELETE", "/api/states/x"));
        assert!(is_read_tool(&json!({"name": "history__get_history"})));
        assert!(!is_read_tool(&json!({"name": "config__create_area"})));
        assert!(!is_read_tool(
            &json!({"name": "a__get_x", "annotations": {"readOnlyHint": false}})
        ));
    }

    #[test]
    fn a_webhook_path_written_in_another_way_is_never_a_read() {
        // (path, does it normalise): FT-1537
        for (path, clean) in [
            ("/api/webhook/synthetic", true),
            ("/api/webhook", true),
            ("/api/webhook/synthetic?a=1", true),
            ("/api/%77ebhook/synthetic", true),
            ("/api/%77%65%62%68%6f%6F%6b/synthetic", true),
            ("/%61pi/webhook/synthetic", true),
            ("/api/WebHook/synthetic", true),
            ("/api/%57ebhook/synthetic", true),
            // encoded twice
            ("/api/%2577ebhook/synthetic", false),
            ("/api/%25%37%37ebhook/synthetic", false),
            // dot and empty segments, plain and encoded
            ("/api/./webhook/synthetic", false),
            ("/api//webhook/synthetic", false),
            ("//api/webhook/synthetic", false),
            ("/api/states/../webhook/synthetic", false),
            ("/api/%2e/webhook/synthetic", false),
            ("/api/states/%2E%2e/webhook/synthetic", false),
            ("/api/states/.%2E/webhook/synthetic", false),
            // an encoded or turned slash
            ("/api/webhook%2Fsynthetic", false),
            ("/api%2fwebhook/synthetic", false),
            ("/api\\webhook\\synthetic", false),
            ("/api/%5cwebhook/synthetic", false),
            // broken escapes, control characters, not text
            ("/api/%7/webhook", false),
            ("/api/%zzwebhook/synthetic", false),
            ("/api/webhook/%", false),
            ("/api/web%00hook/synthetic", false),
            ("/api/webhook%0a/synthetic", false),
            ("/api/%ff/webhook", false),
            ("/api/%3Fx/webhook", false),
            ("/api/%23/webhook", false),
        ] {
            assert!(!is_read_rest("GET", path), "{path} is no read");
            assert_eq!(normal_path(path).is_some(), clean, "{path}");
        }
    }

    #[test]
    fn plain_reads_stay_reads_and_an_escaped_post_stays_a_change() {
        for path in [
            "/api/",
            "/api/states",
            "/api/states/sensor.webhook",
            "/api/history/period/2026-01-01T00%3A00%3A00?filter_entity_id=sensor.a",
            "/api/calendars/calendar.caf%C3%A9",
            "/api/states?next=//x/./y",
        ] {
            assert!(is_read_rest("GET", path), "{path}");
        }
        assert!(is_read_rest("POST", "/api/template"));
        for path in ["/api/%74emplate", "/api/template/", "/api/./template"] {
            assert!(!is_read_rest("POST", path), "{path}");
        }
    }

    #[test]
    fn the_key_is_kept_for_one_device_and_never_moves_to_another() {
        use std::os::unix::fs::PermissionsExt;
        let key = key_file("owner");
        let file = owner_file(&key);
        let _ = std::fs::remove_file(&file);
        assert_eq!(key_owner(&key), Ok(None));
        keep_owner(&key, "DV-6").unwrap();
        keep_owner(&key, "DV-6").unwrap();
        assert!(keep_owner(&key, "DV-7").is_err());
        assert_eq!(key_owner(&key), Ok(Some("DV-6".into())));
        // a file that others can write, or an empty one, names nobody
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(key_owner(&key).is_err());
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(&file, "").unwrap();
        assert!(key_owner(&key).is_err());
        assert!(keep_owner(&key, "DV-6").is_err());
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_pin_file_with_anything_but_a_device_id_is_refused_unsaid() {
        let key = key_file("owner-format");
        let file = owner_file(&key);
        let _ = std::fs::remove_file(&file);
        keep_owner(&key, "DV-6").unwrap();
        // a hand edit may end in a newline
        std::fs::write(&file, "DV-12\n").unwrap();
        assert_eq!(key_owner(&key), Ok(Some("DV-12".into())));
        for wrong in [
            "synthetic-key-SYNTHETIC0000",
            "synthetic key SYNTHETIC0000",
            "DV-6synthetic",
            "DV-6/SYNTHETIC",
            "synthetic-DV-6",
            "DV-",
            "dv-6",
            "DV-+6",
            "DV-\u{0666}",
        ] {
            std::fs::write(&file, wrong).unwrap();
            for said in [
                key_owner(&key).unwrap_err(),
                keep_owner(&key, "DV-6").unwrap_err(),
            ] {
                assert!(said.contains("like DV-6"), "{said}");
                // "DV-" itself is part of the words that say what is right
                if wrong != "DV-" {
                    assert!(!said.contains(wrong), "{said}");
                }
                assert!(!said.to_lowercase().contains("synthetic key"), "{said}");
                assert!(!said.contains("SYNTHETIC"), "{said}");
            }
        }
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn answers_are_filtered_and_secrets_hidden() {
        let v = json!([{"entity_id": "light.porch"}, {"entity_id": "light.shed", "n": 1}]);
        assert_eq!(
            tidy(v, Some("SHED")),
            json!([{"entity_id": "light.shed", "n": 1}])
        );
        let v = json!({"options": {"mqtt_password": "abc", "port": 1883, "token": ""}});
        assert_eq!(
            tidy(v, None),
            json!({"options": {"mqtt_password": "[masked]", "port": 1883, "token": ""}})
        );
        // a hidden value cannot be found by its text
        assert_eq!(tidy(json!([{"password": "abc"}]), Some("abc")), json!([]));
        // and everything nested under a secret-named key
        let v = json!({"credentials": {"user": "a", "pass": ["b", 7]}, "tokens": ["c"]});
        assert_eq!(
            tidy(v, None),
            json!({
                "credentials": {"user": "[masked]", "pass": ["[masked]", "[masked]"]},
                "tokens": ["[masked]"]
            })
        );
        let v = json!({"code": "1234", "pin": 5});
        assert_eq!(tidy(v.clone(), None), v);
        assert_eq!(
            for_record(v),
            json!({"code": "[masked]", "pin": "[masked]"})
        );
    }
}

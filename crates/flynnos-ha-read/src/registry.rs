//! Home Assistant's registries, read once: devices, areas and floors
//! (Portal stage 10: registry-suggested links and the places import).
//!
//! Flynn allowed FlynnOS to read what it needs from Home Assistant, so the
//! registries are read. RL-62's other parts stand: this file can send exactly
//! [`Outgoing`], which is `auth` and three `*/list` reads, and nothing that
//! calls a service, fires an event or changes anything.
//!
//! Everything that comes back is outside data (RL-52): names are trimmed,
//! stripped of control characters and cut to a length before anything else
//! sees them. The registry list commands need an administrator's token in
//! Home Assistant, so the token file here may differ from the tiles' one.

use crate::client::{Host, Timing};
use crate::config::{Token, read_token};
use serde_json::{Value, json};
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::Instant;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Error as WsError, HandshakeError, Message, WebSocket};

/// Most devices, areas and floors taken from one read.
pub const MAX_DEVICES: usize = 2000;
pub const MAX_AREAS: usize = 200;
pub const MAX_FLOORS: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// Home Assistant's device id (a hex string).
    pub id: String,
    /// The name the owner gave it in Home Assistant, else the maker's.
    pub name: String,
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    /// The firmware or software version.
    pub firmware: Option<String>,
    pub area_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Area {
    pub id: String,
    pub name: String,
    pub floor_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Floor {
    pub id: String,
    pub name: String,
    pub level: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Registry {
    pub devices: Vec<Device>,
    pub areas: Vec<Area>,
    pub floors: Vec<Floor>,
}

impl Registry {
    pub fn area(&self, id: &str) -> Option<&Area> {
        self.areas.iter().find(|a| a.id == id)
    }
}

/// Clean one outside string: no control characters, trimmed, at most `max`
/// characters. None when nothing is left.
pub fn clean(v: &Value, max: usize) -> Option<String> {
    let s = v.as_str()?;
    // controls, and the characters that reorder or hide text (bidi marks and
    // overrides, zero-width, line/paragraph separators, BOM) which could
    // spoof a name in the swipe stack
    let s: String = s
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(*c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
        })
        .collect();
    let s: String = s.trim().chars().take(max).collect();
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// An id as Home Assistant spells them: short, no spaces or controls.
fn id_of(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    (!s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
    .then(|| s.to_owned())
}

/// Parse the three `*/list` results. Entries that are disabled, or are
/// services rather than things, are left out of the devices; an entry that
/// does not parse is skipped, never guessed at.
pub fn parse(devices: &Value, areas: &Value, floors: &Value) -> Registry {
    let mut r = Registry::default();
    for f in floors.as_array().into_iter().flatten().take(MAX_FLOORS) {
        if let (Some(id), Some(name)) = (id_of(&f["floor_id"]), clean(&f["name"], 80)) {
            r.floors.push(Floor {
                id,
                name,
                level: f["level"].as_i64(),
            });
        }
    }
    for a in areas.as_array().into_iter().flatten().take(MAX_AREAS) {
        if let (Some(id), Some(name)) = (id_of(&a["area_id"]), clean(&a["name"], 80)) {
            r.areas.push(Area {
                id,
                name,
                floor_id: id_of(&a["floor_id"]),
            });
        }
    }
    for d in devices.as_array().into_iter().flatten().take(MAX_DEVICES) {
        let Some(id) = id_of(&d["id"]) else { continue };
        if !d["disabled_by"].is_null() || d["entry_type"].as_str() == Some("service") {
            continue;
        }
        let model = clean(&d["model"], 100);
        let Some(name) = clean(&d["name_by_user"], 120)
            .or_else(|| clean(&d["name"], 120))
            .or_else(|| model.clone())
        else {
            continue;
        };
        r.devices.push(Device {
            id,
            name,
            manufacturer: clean(&d["manufacturer"], 100),
            model,
            firmware: clean(&d["sw_version"], 100),
            area_id: id_of(&d["area_id"]),
        });
    }
    r
}

/// The Home Assistant page of a device, for a link. Plain `http`, the same
/// LAN address the read path uses.
pub fn device_page(host: &str, port: u16, device_id: &str) -> Option<String> {
    id_of(&json!(device_id))?;
    let h = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    Some(format!(
        "http://{h}:{port}/config/devices/device/{device_id}"
    ))
}

/// The only messages this reader sends.
enum Outgoing<'a> {
    Auth(&'a Token),
    List { id: u64, what: &'static str },
}

/// The three reads, by their Home Assistant command type.
const LISTS: [&str; 3] = [
    "config/device_registry/list",
    "config/area_registry/list",
    "config/floor_registry/list",
];

impl Outgoing<'_> {
    fn message(&self) -> Message {
        let v = match self {
            Outgoing::Auth(t) => json!({"type": "auth", "access_token": t.expose()}),
            Outgoing::List { id, what } => json!({"id": id, "type": what}),
        };
        Message::text(v.to_string())
    }
}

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

type Ws = WebSocket<TcpStream>;

fn read_json(ws: &mut Ws, host: &dyn Host, deadline: Instant) -> Result<Value, String> {
    loop {
        if host.stopping() {
            return Err("stopping".into());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("took too long".into());
        }
        ws.get_ref()
            .set_read_timeout(Some(left))
            .map_err(|e| format!("socket: {}", e.kind()))?;
        match ws.read() {
            Ok(Message::Text(t)) => {
                return serde_json::from_str(t.as_str())
                    .map_err(|_| "home assistant sent text that is not JSON".to_string());
            }
            Ok(Message::Close(_)) => return Err("home assistant closed the connection".into()),
            Ok(_) => {}
            Err(WsError::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                return Err("took too long".into());
            }
            Err(e) => return Err(why(&e)),
        }
    }
}

/// Read the registries once: connect, auth, three list commands, close. The
/// error text never holds the token or a value.
pub fn fetch(
    host_name: &str,
    port: u16,
    token_file: &Path,
    host: &dyn Host,
    t: &Timing,
) -> Result<Registry, String> {
    let token = read_token(token_file)?;
    // The lists can be large; the whole read shares one deadline.
    let deadline = Instant::now() + t.setup * 3;
    let addr = (host_name, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve the host: {}", e.kind()))?
        .next()
        .ok_or("the host has no address")?;
    let stream = TcpStream::connect_timeout(&addr, t.connect)
        .map_err(|e| format!("cannot connect: {}", e.kind()))?;
    stream
        .set_write_timeout(Some(t.setup))
        .and_then(|()| stream.set_read_timeout(Some(t.setup)))
        .map_err(|e| format!("socket: {}", e.kind()))?;
    let bracketed = if host_name.contains(':') {
        format!("[{host_name}]")
    } else {
        host_name.to_string()
    };
    let url = format!("ws://{bracketed}:{port}/api/websocket");
    // registry lists are bigger than the tiles' frames
    let cfg = WebSocketConfig::default()
        .max_message_size(Some(8 << 20))
        .max_frame_size(Some(8 << 20));
    let (mut ws, _) = match tungstenite::client::client_with_config(url.as_str(), stream, Some(cfg))
    {
        Ok(x) => x,
        Err(HandshakeError::Interrupted(_)) => return Err("handshake timed out".into()),
        Err(HandshakeError::Failure(e)) => return Err(format!("handshake failed: {}", why(&e))),
    };
    let send = |ws: &mut Ws, o: Outgoing<'_>| {
        ws.send(o.message())
            .map_err(|e| format!("send failed: {}", why(&e)))
    };
    let hello = read_json(&mut ws, host, deadline)?;
    if hello["type"] != "auth_required" {
        return Err("home assistant did not ask for auth first".into());
    }
    send(&mut ws, Outgoing::Auth(&token))?;
    match read_json(&mut ws, host, deadline)?["type"].as_str() {
        Some("auth_ok") => {}
        Some("auth_invalid") => return Err("home assistant refused the token".into()),
        _ => return Err("unexpected answer to auth".into()),
    }
    let mut got: [Value; 3] = [Value::Null, Value::Null, Value::Null];
    for (i, what) in LISTS.iter().enumerate() {
        let id = i as u64 + 1;
        send(&mut ws, Outgoing::List { id, what })?;
        loop {
            let m = read_json(&mut ws, host, deadline)?;
            if m["type"] == "result" && m["id"] == id {
                if m["success"] != true {
                    return Err(format!(
                        "home assistant refused {what} (the token needs an administrator's rights)"
                    ));
                }
                got[i] = m["result"].clone();
                break;
            }
        }
    }
    let _ = ws.close(None);
    Ok(parse(&got[0], &got[1], &got[2]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_drops_text_spoofing_characters_and_trims_after_the_cut() {
        let v = json!("a\u{202E}b\u{200B}c\u{2066}d\u{FEFF}e\u{2028}f");
        assert_eq!(clean(&v, 80).as_deref(), Some("abcdef"));
        assert_eq!(clean(&json!("ab cd"), 3).as_deref(), Some("ab"));
        assert_eq!(clean(&json!("\u{202E}\u{200F}"), 80), None);
    }

    fn sample() -> Registry {
        parse(
            &json!([
                {"id": "d1", "name": "Test Inverter", "name_by_user": null, "manufacturer": "Acme",
                 "model": "X-1", "sw_version": "1.2.3", "area_id": "garage",
                 "disabled_by": null, "entry_type": null},
                {"id": "d2", "name": "Cloud", "entry_type": "service", "disabled_by": null},
                {"id": "d3", "name": "Off", "disabled_by": "user"},
                {"id": "d4", "name": "x", "name_by_user": "  Shed\u{7} light  ", "disabled_by": null},
                {"id": "bad id", "name": "x"},
                {"id": "d5", "disabled_by": null},
                {"id": "d6", "model": "Only Model", "disabled_by": null}
            ]),
            &json!([
                {"area_id": "garage", "name": "Garage", "floor_id": "ground"},
                {"area_id": "yard", "name": "Yard", "floor_id": null},
                {"area_id": "", "name": "No id"}
            ]),
            &json!([{"floor_id": "ground", "name": "Ground floor", "level": 0}]),
        )
    }

    #[test]
    fn parse_keeps_real_devices_and_drops_the_rest() {
        let r = sample();
        let ids: Vec<&str> = r.devices.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, ["d1", "d4", "d6"]);
        assert_eq!(r.devices[0].firmware.as_deref(), Some("1.2.3"));
        assert_eq!(r.devices[0].area_id.as_deref(), Some("garage"));
        assert_eq!(r.devices[1].name, "Shed light");
        assert_eq!(r.devices[2].name, "Only Model");
        assert_eq!(r.areas.len(), 2);
        assert_eq!(
            r.area("garage").unwrap().floor_id.as_deref(),
            Some("ground")
        );
        assert_eq!(r.floors[0].level, Some(0));
    }

    #[test]
    fn long_and_hostile_names_are_cut() {
        let long = "a".repeat(500);
        let r = parse(
            &json!([{"id": "d1", "name": long, "disabled_by": null}]),
            &json!([]),
            &json!([]),
        );
        assert_eq!(r.devices[0].name.chars().count(), 120);
        assert_eq!(
            parse(&json!("nope"), &json!(null), &json!(5)),
            Registry::default()
        );
    }

    #[test]
    fn device_page_is_a_link_for_good_ids_only() {
        assert_eq!(
            device_page("192.0.2.7", 80, "abc123").as_deref(),
            Some("http://192.0.2.7:80/config/devices/device/abc123")
        );
        assert_eq!(
            device_page("2001:db8::1", 8123, "d1").as_deref(),
            Some("http://[2001:db8::1]:8123/config/devices/device/d1")
        );
        assert_eq!(device_page("192.0.2.7", 80, "../x"), None);
    }
}

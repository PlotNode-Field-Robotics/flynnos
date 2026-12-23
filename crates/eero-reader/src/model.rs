//! What we keep from eero's replies. Parsing is tolerant on purpose: eero's API
//! is unofficial, so a missing or odd field becomes `None`, never an error.
//! Which keys are confirmed is in `docs/design/eero-api.md`.

use crate::api::id_from_link;
use serde_json::Value;

fn at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut cur = v;
    for k in path {
        cur = cur.get(*k)?;
    }
    (!cur.is_null()).then_some(cur)
}

pub fn text(v: &Value, path: &[&str]) -> Option<String> {
    at(v, path)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn flag(v: &Value, path: &[&str]) -> Option<bool> {
    at(v, path).and_then(Value::as_bool)
}

fn num(v: &Value, path: &[&str]) -> Option<f64> {
    at(v, path).and_then(|x| {
        x.as_f64()
            .or_else(|| x.as_str().and_then(|s| s.trim().parse().ok()))
    })
}

/// Megabits per second from a value and its unit text.
fn to_mbps(value: f64, unit: Option<&str>) -> f64 {
    match unit.map(str::to_ascii_lowercase).as_deref() {
        Some("gbps") => value * 1000.0,
        Some("kbps") => value / 1000.0,
        Some("bps") => value / 1_000_000.0,
        _ => value,
    }
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// `"-52 dBm"` gives `-52`.
fn leading_int(s: &str) -> Option<i32> {
    s.split_whitespace().next()?.parse().ok()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Speed {
    pub date: Option<String>,
    pub down_mbps: Option<f64>,
    pub up_mbps: Option<f64>,
    /// Not seen in any client's reply; read if eero ever sends it.
    pub latency_ms: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: String,
    pub location: String,
    pub model: String,
    pub status: String,
    pub gateway: bool,
    pub wired: Option<bool>,
    /// `wired`, `wireless` or `unknown`.
    pub backhaul: String,
    pub mesh_bars: Option<u8>,
    pub firmware: Option<String>,
    pub update_available: Option<bool>,
    pub clients: Option<u32>,
    /// Link text of an upstream node, if eero ever sends one (not seen yet).
    pub upstream_link: Option<String>,
    // matched against a client's `source`
    pub url: Option<String>,
    pub serial: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Client {
    pub mac: String,
    pub nickname: Option<String>,
    pub hostname: Option<String>,
    pub display_name: Option<String>,
    pub ip: Option<String>,
    pub maker: Option<String>,
    pub device_type: Option<String>,
    /// `None` when eero does not say: not the same as away.
    pub connected: Option<bool>,
    pub wireless: Option<bool>,
    /// `wired`, `wireless` or `unknown`.
    pub connection: String,
    pub source_url: Option<String>,
    pub source_serial: Option<String>,
    pub source_location: Option<String>,
    /// For example `5 GHz`.
    pub band: Option<String>,
    pub signal_dbm: Option<i32>,
    pub signal_bars: Option<u8>,
    pub last_active: Option<String>,
    pub usage_down_mbps: Option<f64>,
    pub usage_up_mbps: Option<f64>,
    pub paused: Option<bool>,
    pub profile: Option<String>,
    pub is_guest: Option<bool>,
}

impl Client {
    /// The best human name: nickname, display name, hostname, then the MAC.
    pub fn name(&self) -> String {
        self.nickname
            .clone()
            .or_else(|| self.display_name.clone())
            .or_else(|| self.hostname.clone())
            .unwrap_or_else(|| self.mac.clone())
    }
    /// True when the client has a name a person gave or its own hostname.
    pub fn is_named(&self) -> bool {
        self.nickname.is_some() || self.display_name.is_some() || self.hostname.is_some()
    }
    /// 12 hex digits, lowercase: the id used in topics and unique ids.
    pub fn mac_id(&self) -> String {
        mac_id(&self.mac)
    }
}

pub fn mac_id(mac: &str) -> String {
    mac.chars()
        .filter(char::is_ascii_hexdigit)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Network {
    pub id: String,
    pub name: String,
    pub status: Option<String>,
    pub internet_status: Option<String>,
    pub isp_up: Option<bool>,
    pub mesh_status: Option<String>,
    pub premium: Option<String>,
    pub speed: Option<Speed>,
    pub clients_count: u32,
    pub nodes: Vec<Node>,
    pub clients: Vec<Client>,
    /// The reply held the node list and the device list. A list that is
    /// missing is not an empty one: nothing may be removed on its account.
    pub has_nodes: bool,
    pub has_clients: bool,
}

pub fn parse_node(v: &Value) -> Option<Node> {
    let url = text(v, &["url"]);
    // The id goes into MQTT topics and unique ids: from the link only (never
    // the serial, which is not published), and topic-safe characters only.
    let id = url.as_deref().and_then(id_from_link).filter(|i| {
        i.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    })?;
    let wired = flag(v, &["wired"]);
    let backhaul = match text(v, &["connection_type"]).map(|s| s.to_ascii_lowercase()) {
        Some(t) if t == "wired" || t == "wireless" => t,
        _ => match wired {
            Some(true) => "wired".into(),
            Some(false) => "wireless".into(),
            None => "unknown".into(),
        },
    };
    let gateway = flag(v, &["gateway"])
        .or_else(|| flag(v, &["is_primary_node"]))
        .unwrap_or(false);
    Some(Node {
        id,
        location: text(v, &["location"]).unwrap_or_else(|| "eero".into()),
        model: text(v, &["model"]).unwrap_or_else(|| "eero".into()),
        status: text(v, &["status"])
            .or_else(|| text(v, &["state"]))
            .unwrap_or_else(|| "unknown".into()),
        gateway,
        wired,
        backhaul,
        mesh_bars: num(v, &["mesh_quality_bars"]).map(|b| b.clamp(0.0, 5.0) as u8),
        firmware: text(v, &["os_version"]),
        update_available: flag(v, &["update_available"]),
        clients: num(v, &["connected_clients_count"]).map(|n| n.max(0.0) as u32),
        upstream_link: text(v, &["source", "url"]).or_else(|| text(v, &["parent", "url"])),
        url,
        serial: text(v, &["serial"]),
    })
}

fn band_of(v: &Value) -> Option<String> {
    if let Some(f) = text(v, &["interface", "frequency"])
        .or_else(|| num(v, &["interface", "frequency"]).map(|n| format!("{n}")))
    {
        let unit = text(v, &["interface", "frequency_unit"]).unwrap_or_else(|| "GHz".into());
        return Some(format!("{f} {unit}"));
    }
    // connectivity.frequency is the channel centre in MHz
    let mhz = num(v, &["connectivity", "frequency"])?;
    Some(
        match mhz as u32 {
            2400..=2500 => "2.4 GHz",
            5000..=5900 => "5 GHz",
            5925..=7200 => "6 GHz",
            _ => return None,
        }
        .to_string(),
    )
}

pub fn parse_client(v: &Value) -> Option<Client> {
    let mac = text(v, &["mac"])?.to_ascii_lowercase();
    if mac_id(&mac).len() != 12 {
        return None;
    }
    let wireless = flag(v, &["wireless"]);
    let connection = match text(v, &["connection_type"]).map(|s| s.to_ascii_lowercase()) {
        Some(t) if t == "wired" || t == "wireless" => t,
        _ => match wireless {
            Some(true) => "wireless".into(),
            Some(false) => "wired".into(),
            None => "unknown".into(),
        },
    };
    let signal_dbm = text(v, &["connectivity", "signal"])
        .and_then(|s| leading_int(&s))
        .or_else(|| num(v, &["connectivity", "signal"]).map(|n| n as i32));
    // usage: HA reads {down_mbps, up_mbps}; eero-go reads {download, upload, units}
    let units = text(v, &["usage", "units"]);
    let usage_down = num(v, &["usage", "down_mbps"])
        .or_else(|| num(v, &["usage", "download"]).map(|d| to_mbps(d, units.as_deref())));
    let usage_up = num(v, &["usage", "up_mbps"])
        .or_else(|| num(v, &["usage", "upload"]).map(|d| to_mbps(d, units.as_deref())));
    Some(Client {
        mac,
        nickname: text(v, &["nickname"]),
        hostname: text(v, &["hostname"]),
        display_name: text(v, &["display_name"]),
        ip: text(v, &["ip"]).or_else(|| text(v, &["ipv4"])),
        maker: text(v, &["manufacturer"]),
        device_type: text(v, &["device_type"]),
        connected: flag(v, &["connected"]),
        wireless,
        connection,
        source_url: text(v, &["source", "url"]),
        source_serial: text(v, &["source", "serial_number"]),
        source_location: text(v, &["source", "location"]),
        band: band_of(v),
        signal_dbm,
        signal_bars: num(v, &["connectivity", "score_bars"]).map(|b| b.clamp(0.0, 5.0) as u8),
        last_active: text(v, &["last_active"]),
        usage_down_mbps: usage_down.map(round1),
        usage_up_mbps: usage_up.map(round1),
        paused: flag(v, &["paused"]),
        profile: text(v, &["profile", "name"]),
        is_guest: flag(v, &["is_guest"]),
    })
}

pub fn parse_speed(v: &Value) -> Option<Speed> {
    let s = at(v, &["speed"])?;
    let side = |k: &str| {
        num(s, &[k, "value"]).map(|n| round1(to_mbps(n, text(s, &[k, "units"]).as_deref())))
    };
    let sp = Speed {
        date: text(s, &["date"]),
        down_mbps: side("down"),
        up_mbps: side("up"),
        latency_ms: num(s, &["latency"])
            .or_else(|| num(s, &["latency_ms"]))
            .or_else(|| num(s, &["latency", "value"])),
    };
    (sp.down_mbps.is_some() || sp.up_mbps.is_some()).then_some(sp)
}

/// Build the network from the `/networks/<id>` data, its node list (embedded
/// `eeros.data`, or the separate `/eeros` reply) and the `/devices` list.
pub fn parse_network(link: &str, net: &Value, eeros: Option<&Value>, devices: &Value) -> Network {
    let node_list = eeros
        .and_then(Value::as_array)
        .or_else(|| at(net, &["eeros", "data"]).and_then(Value::as_array));
    let has_nodes = node_list.is_some();
    let nodes: Vec<Node> = node_list
        .map(|l| l.iter().filter_map(parse_node).collect())
        .unwrap_or_default();
    let client_list = devices
        .as_array()
        .or_else(|| devices.get("data").and_then(Value::as_array));
    let has_clients = client_list.is_some();
    let clients: Vec<Client> = client_list
        .map(|l| l.iter().filter_map(parse_client).collect())
        .unwrap_or_default();
    let counted = clients.iter().filter(|c| c.connected == Some(true)).count() as u32;
    Network {
        id: id_from_link(link).unwrap_or_else(|| "net".into()),
        name: text(net, &["name"]).unwrap_or_else(|| "eero".into()),
        status: text(net, &["status"]),
        internet_status: text(net, &["health", "internet", "status"]),
        isp_up: flag(net, &["health", "internet", "isp_up"]),
        mesh_status: text(net, &["health", "eero_network", "status"]),
        premium: text(net, &["premium_status"]),
        speed: parse_speed(net),
        clients_count: counted,
        nodes,
        clients,
        has_nodes,
        has_clients,
    }
}

#[cfg(test)]
pub mod fixtures {
    //! Synthetic replies shaped like eero's. Names, MACs and addresses are made
    //! up: MACs in the documentation range 00:00:5e:00:53:xx (RFC 7042), IPs in
    //! 192.0.2.0/24 (RFC 5737).

    /// The parsed sample network.
    pub fn sample() -> super::Network {
        let net: serde_json::Value = serde_json::from_str(NETWORK).unwrap();
        let dev: serde_json::Value = serde_json::from_str(DEVICES).unwrap();
        super::parse_network("/2.2/networks/1001", &net, None, &dev)
    }

    pub const NETWORK: &str = r#"{
      "url": "/2.2/networks/1001",
      "name": "Test Mesh",
      "status": "connected",
      "premium_status": "inactive",
      "health": {"internet": {"status": "connected", "isp_up": true},
                 "eero_network": {"status": "connected"}},
      "speed": {"status": "complete", "date": "2026-12-01T03:00:00+00:00",
                "up": {"value": 38.4, "units": "Mbps"},
                "down": {"value": 0.91, "units": "Gbps"}},
      "eeros": {"count": 3, "data": [
        {"url": "/2.2/eeros/501", "serial": "SYNTH0501", "location": "Hall Test",
         "model": "eero Test 6", "status": "green", "gateway": true, "wired": true,
         "connection_type": "wired", "mesh_quality_bars": 5, "os_version": "v9.9.9-1",
         "update_available": false, "connected_clients_count": 3},
        {"url": "/2.2/eeros/502", "serial": "SYNTH0502", "location": "Shed Test",
         "model": "eero Test 6", "status": "green", "gateway": false, "wired": false,
         "connection_type": "wireless", "mesh_quality_bars": 3, "os_version": "v9.9.9-1",
         "update_available": true, "connected_clients_count": 1},
        {"url": "/2.2/eeros/503", "serial": "SYNTH0503", "location": "Office Test",
         "model": "eero Test Pro", "status": "green", "gateway": false, "wired": true,
         "mesh_quality_bars": 5, "os_version": "v9.9.9-1", "connected_clients_count": 0}
      ]}
    }"#;

    pub const DEVICES: &str = r#"[
      {"url": "/2.2/networks/1001/devices/00005e005301", "mac": "00:00:5E:00:53:01",
       "nickname": "Test Laptop", "hostname": "test-laptop", "manufacturer": "Synthetic Co",
       "ip": "192.0.2.21", "connected": true, "wireless": true, "connection_type": "wireless",
       "device_type": "laptop_computer",
       "source": {"location": "Hall Test", "url": "/2.2/eeros/501", "serial_number": "SYNTH0501", "is_gateway": true},
       "connectivity": {"signal": "-52 dBm", "score_bars": 4, "frequency": 5180},
       "interface": {"frequency": "5", "frequency_unit": "GHz"},
       "last_active": "2026-12-07T10:00:00+00:00",
       "usage": {"down_mbps": 12.34, "up_mbps": 0.5},
       "paused": false, "profile": {"name": "Test Profile", "url": "/2.2/networks/1001/profiles/1"}},
      {"url": "/2.2/networks/1001/devices/00005e005302", "mac": "00:00:5E:00:53:02",
       "hostname": "test-cam", "manufacturer": "Synthetic Co", "ip": "192.0.2.22",
       "connected": true, "wireless": true, "connection_type": "wireless",
       "source": {"location": "Shed Test", "url": "/2.2/eeros/502"},
       "connectivity": {"signal": "-71 dBm", "score_bars": 2, "frequency": 2437},
       "usage": {"download": 2.0, "upload": 512.0, "units": "kbps"},
       "last_active": "2026-12-07T10:00:05+00:00"},
      {"url": "/2.2/networks/1001/devices/00005e005303", "mac": "00:00:5E:00:53:03",
       "nickname": "Test Desktop", "ip": "192.0.2.23", "connected": true, "wireless": false,
       "connection_type": "wired", "source": {"location": "Hall Test", "serial_number": "SYNTH0501"},
       "last_active": "2026-12-07T10:00:09+00:00"},
      {"url": "/2.2/networks/1001/devices/00005e005304", "mac": "00:00:5E:00:53:04",
       "nickname": "Test Phone", "ip": null, "connected": false, "wireless": true,
       "source": {"location": "Shed Test"}, "last_active": "2026-12-05T08:00:00+00:00"},
      {"url": "/2.2/networks/1001/devices/00005e005305", "mac": "00:00:5E:00:53:05",
       "hostname": "test-plug", "ip": "192.0.2.25", "connected": true, "wireless": true,
       "source": {"location": "Garage Test"}, "connectivity": {"signal": "-60 dBm"}},
      {"mac": "not-a-mac", "connected": true}
    ]"#;
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    fn network() -> Network {
        sample()
    }

    #[test]
    fn parses_the_network_and_speed() {
        let n = network();
        assert_eq!(n.id, "1001");
        assert_eq!(n.name, "Test Mesh");
        assert_eq!(n.internet_status.as_deref(), Some("connected"));
        assert_eq!(n.isp_up, Some(true));
        let s = n.speed.unwrap();
        assert_eq!(s.down_mbps, Some(910.0)); // 0.91 Gbps
        assert_eq!(s.up_mbps, Some(38.4));
        assert_eq!(s.latency_ms, None);
        assert_eq!(n.clients_count, 4);
    }

    #[test]
    fn parses_nodes() {
        let n = network();
        assert_eq!(n.nodes.len(), 3);
        let gw = &n.nodes[0];
        assert!(gw.gateway && gw.backhaul == "wired" && gw.mesh_bars == Some(5));
        let sat = &n.nodes[1];
        assert_eq!(sat.backhaul, "wireless");
        assert_eq!(sat.update_available, Some(true));
        assert_eq!(sat.clients, Some(1));
        // no connection_type: falls back to the `wired` flag
        assert_eq!(n.nodes[2].backhaul, "wired");
        assert_eq!(n.nodes[2].upstream_link, None);
    }

    #[test]
    fn parses_clients_and_skips_bad_macs() {
        let n = network();
        assert_eq!(n.clients.len(), 5); // the bad MAC is dropped
        let lap = &n.clients[0];
        assert_eq!(lap.mac, "00:00:5e:00:53:01");
        assert_eq!(lap.mac_id(), "00005e005301");
        assert_eq!(lap.name(), "Test Laptop");
        assert_eq!(lap.signal_dbm, Some(-52));
        assert_eq!(lap.signal_bars, Some(4));
        assert_eq!(lap.band.as_deref(), Some("5 GHz"));
        assert_eq!(lap.usage_down_mbps, Some(12.3));
        assert_eq!(lap.profile.as_deref(), Some("Test Profile"));
        assert_eq!(lap.source_url.as_deref(), Some("/2.2/eeros/501"));
    }

    #[test]
    fn both_usage_shapes_and_band_from_mhz() {
        let n = network();
        let cam = &n.clients[1];
        assert_eq!(cam.name(), "test-cam");
        assert_eq!(cam.band.as_deref(), Some("2.4 GHz")); // from 2437 MHz
        assert_eq!(cam.usage_down_mbps, Some(0.0)); // 2 kbps
        assert_eq!(cam.usage_up_mbps, Some(0.5)); // 512 kbps
        let desk = &n.clients[2];
        assert_eq!(desk.connection, "wired");
        assert_eq!(desk.signal_dbm, None);
        assert_eq!(desk.usage_down_mbps, None);
    }

    #[test]
    fn offline_client_has_no_ip_and_is_not_counted() {
        let n = network();
        let phone = &n.clients[3];
        assert!(phone.connected == Some(false) && phone.ip.is_none());
    }

    #[test]
    fn node_ids_come_from_the_link_only() {
        let ok = serde_json::json!({"url": "/2.2/eeros/77", "serial": "SYNTH0077"});
        assert_eq!(parse_node(&ok).unwrap().id, "77");
        // no link: the serial is never used as the (published) id
        assert!(parse_node(&serde_json::json!({"serial": "SYNTH0077"})).is_none());
        // characters that would break an MQTT topic
        for bad in ["/2.2/eeros/a+b", "/2.2/eeros/a#", "/2.2/eeros/a b"] {
            assert!(
                parse_node(&serde_json::json!({ "url": bad })).is_none(),
                "{bad}"
            );
        }
    }

    #[test]
    fn junk_does_not_panic() {
        for s in [
            "null",
            "[]",
            "{}",
            "{\"eeros\":5}",
            "\"x\"",
            "[1,2,{\"mac\":5}]",
        ] {
            let v: Value = serde_json::from_str(s).unwrap();
            let n = parse_network("/2.2/networks/9", &v, None, &v);
            assert!(n.nodes.is_empty() && n.clients.is_empty());
        }
    }
}

//! A fake of eero's cloud API: just the three reads eero-reader makes, with
//! synthetic JSON (documentation-range addresses, MACs from the IEEE
//! documentation block 00:00:5E:00:53:xx, made-up serials and names).
//! Anything but a GET with the right session cookie is refused, and every
//! request is logged so the checker can prove the reader only reads.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

pub const ACCOUNT: &str = r#"{"meta":{"code":200},"data":{"networks":{"data":[{"url":"/2.2/networks/1001","name":"Test Mesh"}]}}}"#;

pub const NETWORK: &str = r#"{"meta":{"code":200},"data":{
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
}}"#;

pub const DEVICES: &str = r#"{"meta":{"code":200},"data":[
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
]}"#;

/// `(status, body)` for one request. `cookie` is the raw Cookie header value.
pub fn respond(method: &str, path: &str, cookie: Option<&str>, token: &str) -> (u16, String) {
    let ok = cookie.is_some_and(|c| c.split(';').any(|p| p.trim() == format!("s={token}")));
    if !ok {
        return (
            401,
            r#"{"meta":{"code":401,"error":"error.session.invalid"}}"#.into(),
        );
    }
    if method != "GET" {
        return (
            405,
            r#"{"meta":{"code":405,"error":"error.method_not_allowed"}}"#.into(),
        );
    }
    match path {
        "/2.2/account" => (200, ACCOUNT.into()),
        "/2.2/networks/1001" => (200, NETWORK.into()),
        "/2.2/networks/1001/devices" => (200, DEVICES.into()),
        _ => (
            404,
            r#"{"meta":{"code":404,"error":"error.not_found"}}"#.into(),
        ),
    }
}

fn handle(mut s: TcpStream, token: &str, log: &Mutex<std::fs::File>) {
    let mut r = BufReader::new(s.try_clone().expect("clone"));
    let mut line = String::new();
    if r.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = line.split_whitespace();
    let (method, path) = (
        parts.next().unwrap_or("").to_string(),
        parts.next().unwrap_or("").to_string(),
    );
    let mut cookie = None;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':')
            && k.eq_ignore_ascii_case("cookie")
        {
            cookie = Some(v.trim().to_string());
        }
    }
    let (code, body) = respond(&method, &path, cookie.as_deref(), token);
    if let Ok(mut f) = log.lock() {
        let _ = writeln!(f, "{method} {path} {code}");
    }
    let reason = match code {
        200 => "OK",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "Error",
    };
    let _ = write!(
        s,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// Serve forever on `listener`. The token is the only session it accepts.
pub fn serve(listener: TcpListener, token: String, log_path: &str) {
    let log = Arc::new(Mutex::new(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)
            .expect("open log"),
    ));
    for conn in listener.incoming().flatten() {
        let (token, log) = (token.clone(), Arc::clone(&log));
        std::thread::spawn(move || handle(conn, &token, &log));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_the_cookie_and_only_reads() {
        assert_eq!(respond("GET", "/2.2/account", None, "t").0, 401);
        assert_eq!(respond("GET", "/2.2/account", Some("s=x"), "t").0, 401);
        assert_eq!(respond("GET", "/2.2/account", Some("s=t"), "t").0, 200);
        assert_eq!(respond("POST", "/2.2/account", Some("s=t"), "t").0, 405);
        assert_eq!(respond("GET", "/2.2/nope", Some("s=t"), "t").0, 404);
    }

    #[test]
    fn the_json_is_json() {
        for j in [ACCOUNT, NETWORK, DEVICES] {
            serde_json::from_str::<serde_json::Value>(j).unwrap();
        }
    }
}

//! A fake Home Assistant Supervisor for the Tentacle app (FT-821 H4).
//!
//! It answers like the real Supervisor does for an app with
//! `hassio_role: default`: a `GET` of an `info` endpoint with the app's
//! token gets `{"result":"ok","data":{...}}`, any other path or method gets
//! 403, and a missing or wrong token gets 401. The replies are synthetic
//! (invented versions and slugs) and chosen so every kind of Supervisor
//! event the Tentacle knows shows up once: Core and OS updates, an app in
//! the `error` state, an "unhealthy" reason, a Supervisor issue and an old
//! backup.
//!
//! Every request is logged as one JSON line: method, path, status, and
//! whether the token matched. The token itself is never logged.

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The Tentacle's allowlist, copied here (not imported from the crate) so a
/// change on either side shows up as a failed check instead of passing
/// silently.
pub const ALLOWLIST: [&str; 7] = [
    "/info",
    "/host/info",
    "/os/info",
    "/core/info",
    "/supervisor/info",
    "/resolution/info",
    "/backups/info",
];

/// What the Supervisor lets the `default` role read: the `info`
/// endpoints, `GET` only.
pub fn default_role_allows(method: &str, path: &str) -> bool {
    method == "GET" && (path == "/info" || path.ends_with("/info")) && !path.contains("..")
}

fn ok(data: &str) -> String {
    format!(r#"{{"result":"ok","data":{data}}}"#)
}

/// The synthetic reply for an allowed path.
pub fn reply(path: &str) -> Option<String> {
    let data = match path {
        "/info" => r#"{"state":"running","supported":true,"arch":"amd64","channel":"stable"}"#,
        "/host/info" => {
            r#"{"disk_total":58.0,"disk_used":14.5,"disk_free":43.5,"kernel":"6.12.0-testbench","boot_timestamp":1765000000000000,"hostname":"testbench-host"}"#
        }
        "/os/info" => {
            r#"{"version":"18.5","version_latest":"18.6","update_available":true,"board":"testbench"}"#
        }
        "/core/info" => {
            r#"{"version":"2026.12.0","version_latest":"2026.12.2","update_available":true}"#
        }
        "/supervisor/info" => {
            r#"{"version":"2026.12.2","version_latest":"2026.12.2","update_available":false,"healthy":false,"addons":[
              {"slug":"tb_example_app","name":"Example","state":"error","version":"1.0.0","version_latest":"1.0.0","update_available":false},
              {"slug":"tb_other_app","name":"Other","state":"started","version":"2.0.0","version_latest":"2.1.0","update_available":true},
              {"slug":"flynnos_tentacle","name":"FlynnOS Tentacle","state":"started","version":"0.1.0","version_latest":"0.1.0","update_available":false}]}"#
        }
        "/resolution/info" => {
            r#"{"unsupported":[],"unhealthy":["docker"],"suggestions":[],"issues":[
              {"type":"free_space","context":"system","reference":null,"uuid":"00000000000000000000000000000001"}],"checks":[]}"#
        }
        "/backups/info" => {
            r#"{"backups":[{"slug":"tb000001","name":"Synthetic","date":"2026-01-02T03:04:05.000000+00:00","type":"full"}],"days_until_stale":30}"#
        }
        _ => return None,
    };
    Some(ok(data))
}

/// How a request's token compared with the app's token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Auth {
    /// `Authorization: Bearer <the token>`.
    Ok,
    /// Some other value.
    Wrong,
    /// No `Authorization` header.
    Missing,
}

impl Auth {
    pub fn as_str(self) -> &'static str {
        match self {
            Auth::Ok => "ok",
            Auth::Wrong => "wrong",
            Auth::Missing => "missing",
        }
    }
}

/// Compare the header with the token (the header value is never kept).
pub fn auth(header: Option<&str>, token: &str) -> Auth {
    match header {
        None => Auth::Missing,
        Some(h) if !token.is_empty() && h.trim() == format!("Bearer {token}") => Auth::Ok,
        Some(_) => Auth::Wrong,
    }
}

/// `(status, body)` for one request, as the Supervisor answers the
/// `default` role.
pub fn respond(method: &str, path: &str, a: Auth) -> (u16, String) {
    if a != Auth::Ok {
        return (401, r#"{"result":"error","message":"Unauthorized"}"#.into());
    }
    if !default_role_allows(method, path) {
        return (403, r#"{"result":"error","message":"Forbidden"}"#.into());
    }
    match reply(path) {
        Some(b) => (200, b),
        None => (404, r#"{"result":"error","message":"Not found"}"#.into()),
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn handle(mut s: TcpStream, token: &str, log: &Mutex<std::fs::File>) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    let Some(req) = kora::http::read_request(&mut s, 0) else {
        if let Ok(mut f) = log.lock() {
            let _ = writeln!(
                f,
                "{}",
                serde_json::json!({"time_ms": now_ms(), "error": "unreadable request"})
            );
        }
        return;
    };
    let a = auth(req.one("authorization"), token);
    let (code, body) = respond(&req.method, &req.target, a);
    if let Ok(mut f) = log.lock() {
        let _ = writeln!(
            f,
            "{}",
            serde_json::json!({
                "time_ms": now_ms(),
                "method": req.method,
                "path": req.target,
                "status": code,
                "auth": a.as_str(),
            })
        );
    }
    let reason = match code {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Error",
    };
    let _ = write!(
        s,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// Serve forever on `listener`; `token` is the app's token.
pub fn serve(listener: TcpListener, token: String, log_path: &str) -> Result<(), String> {
    let log = Arc::new(Mutex::new(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)
            .map_err(|e| format!("{log_path}: {e}"))?,
    ));
    for conn in listener.incoming().flatten() {
        let (token, log) = (token.clone(), Arc::clone(&log));
        std::thread::spawn(move || handle(conn, &token, &log));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_role_reads_info_only() {
        for p in ALLOWLIST {
            assert!(default_role_allows("GET", p), "{p}");
            assert_eq!(respond("GET", p, Auth::Ok).0, 200, "{p}");
        }
        assert_eq!(respond("POST", "/core/info", Auth::Ok).0, 403);
        assert_eq!(respond("GET", "/core/logs", Auth::Ok).0, 403);
        assert_eq!(respond("POST", "/addons/x/stop", Auth::Ok).0, 403);
        assert_eq!(respond("GET", "/core/info", Auth::Missing).0, 401);
        assert_eq!(respond("GET", "/core/info", Auth::Wrong).0, 401);
        assert_eq!(respond("GET", "/network/info", Auth::Ok).0, 404);
    }

    #[test]
    fn the_token_must_match_exactly() {
        assert_eq!(auth(Some("Bearer abc"), "abc"), Auth::Ok);
        assert_eq!(auth(Some("Bearer abcd"), "abc"), Auth::Wrong);
        assert_eq!(auth(Some("abc"), "abc"), Auth::Wrong);
        assert_eq!(auth(Some("Bearer "), ""), Auth::Wrong);
        assert_eq!(auth(None, "abc"), Auth::Missing);
    }

    #[test]
    fn every_reply_is_the_supervisor_envelope() {
        for p in ALLOWLIST {
            let v: serde_json::Value = serde_json::from_str(&reply(p).unwrap()).unwrap();
            assert_eq!(v["result"], "ok", "{p}");
            assert!(v["data"].is_object(), "{p}");
        }
    }
}

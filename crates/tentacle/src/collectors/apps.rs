//! Optional local app checks, over loopback HTTP only:
//!
//! * **Jellyfin**: active sessions (`GET /Sessions`), to know whether
//!   someone is watching. The API key is read from the file the config
//!   names, sent only in the `X-Emby-Token` header, and never logged.
//! * **Gluetun**: the VPN status from its control server
//!   (`GET /v1/vpn/status`, or `/v1/openvpn/status` on older versions).
//!   The public IP endpoint is never asked.
//! * **qBittorrent**: whether its web UI answers (`GET /api/v2/app/version`).
//!
//! Messages match the starter playbooks: `jellyfin http check failed`,
//! `vpn check failed`.

use std::path::PathBuf;
use std::time::Duration;

use kora_core::{Event, Severity, Source};
use serde::Deserialize;

use super::{Poll, cut};
use crate::util::Edge;

/// A GET over loopback HTTP, behind a trait for tests.
pub trait Get: Send {
    /// GET `url` with `headers`: (status, body). Err carries no secret.
    fn get(&self, url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String>;
}

/// The real client: ureq, short time limits, no redirects.
pub struct Http {
    agent: ureq::Agent,
}

impl Default for Http {
    fn default() -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(5)))
            .http_status_as_error(false)
            .max_redirects(0)
            .user_agent(concat!("tentacle/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Http { agent }
    }
}

impl Get for Http {
    fn get(&self, url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String> {
        let mut r = self.agent.get(url).header("Accept", "application/json");
        for (k, v) in headers {
            r = r.header(*k, v.as_str());
        }
        let mut resp = r.call().map_err(|e| match e {
            ureq::Error::Timeout(_) => "timed out".to_string(),
            ureq::Error::ConnectionFailed => "connection failed".to_string(),
            ureq::Error::Io(e) => format!("network error ({:?})", e.kind()),
            _ => "request failed".to_string(),
        })?;
        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .with_config()
            .limit(4 * 1024 * 1024)
            .read_to_string()
            .map_err(|_| "reply unreadable".to_string())?;
        Ok((status, body))
    }
}

#[derive(Deserialize)]
struct PlayState {
    #[serde(rename = "IsPaused", default)]
    is_paused: bool,
}

#[derive(Deserialize)]
struct Session {
    #[serde(rename = "NowPlayingItem")]
    now_playing: Option<serde_json::Value>,
    #[serde(rename = "PlayState")]
    play_state: Option<PlayState>,
}

/// Parse Jellyfin's `/Sessions`: (sessions, playing now).
pub fn parse_sessions(json: &str) -> Result<(usize, usize), String> {
    let s: Vec<Session> =
        serde_json::from_str(json).map_err(|_| "jellyfin sessions: not JSON".to_string())?;
    let playing = s
        .iter()
        .filter(|x| x.now_playing.as_ref().is_some_and(|v| !v.is_null()))
        .filter(|x| !x.play_state.as_ref().is_some_and(|p| p.is_paused))
        .count();
    Ok((s.len(), playing))
}

/// Parse Gluetun's status reply (`{"status":"running"}`).
pub fn parse_vpn(json: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct S {
        status: String,
    }
    let s: S = serde_json::from_str(json).map_err(|_| "gluetun: not JSON".to_string())?;
    Ok(s.status.chars().take(32).collect())
}

fn read_secret(path: &Option<PathBuf>) -> Result<Option<String>, String> {
    match path {
        None => Ok(None),
        Some(p) => std::fs::read_to_string(p)
            .map(|s| Some(s.trim().to_string()))
            .map_err(|e| format!("cannot read the key file: {}", e.kind())),
    }
}

/// The app poller.
pub struct Apps {
    interval: Duration,
    jellyfin_url: Option<String>,
    jellyfin_key_file: Option<PathBuf>,
    gluetun_url: Option<String>,
    gluetun_key_file: Option<PathBuf>,
    qbittorrent_url: Option<String>,
    http: Box<dyn Get>,
    jf_edge: Edge,
    vpn_edge: Edge,
}

const REMIND_MS: i64 = 30 * 60 * 1000;

impl Apps {
    /// A poller.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        interval: Duration,
        jellyfin_url: Option<String>,
        jellyfin_key_file: Option<PathBuf>,
        gluetun_url: Option<String>,
        gluetun_key_file: Option<PathBuf>,
        qbittorrent_url: Option<String>,
        http: Box<dyn Get>,
    ) -> Apps {
        Apps {
            interval,
            jellyfin_url,
            jellyfin_key_file,
            gluetun_url,
            gluetun_key_file,
            qbittorrent_url,
            http,
            jf_edge: Edge::default(),
            vpn_edge: Edge::default(),
        }
    }

    fn jellyfin(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        let Some(base) = &self.jellyfin_url else {
            return Ok(());
        };
        let key = read_secret(&self.jellyfin_key_file)?;
        let mut headers = Vec::new();
        if let Some(k) = key {
            headers.push(("X-Emby-Token", k));
        }
        let url = format!(
            "{}/Sessions?ActiveWithinSeconds=960",
            base.trim_end_matches('/')
        );
        let res = self.http.get(&url, &headers).and_then(|(status, body)| {
            if status == 200 {
                parse_sessions(&body)
            } else {
                Err(format!("HTTP {status}"))
            }
        });
        match res {
            Ok((sessions, playing)) => {
                if self.jf_edge.good() {
                    out.push(Event::new(
                        device,
                        Source::App,
                        now_ms,
                        Severity::Notice,
                        "jellyfin http check ok again",
                    ));
                }
                out.push(
                    Event::new(
                        device,
                        Source::App,
                        now_ms,
                        Severity::Info,
                        format!("jellyfin sessions: {playing} playing"),
                    )
                    .with_field("sample", "jellyfin")
                    .with_field("sessions", sessions.to_string())
                    .with_field("playing", playing.to_string()),
                );
            }
            Err(why) => {
                if self.jf_edge.bad(now_ms, REMIND_MS) {
                    out.push(
                        Event::new(
                            device,
                            Source::App,
                            now_ms,
                            Severity::Error,
                            format!("jellyfin http check failed: {}", cut(&why, 100)),
                        )
                        .with_field("app", "jellyfin"),
                    );
                }
            }
        }
        Ok(())
    }

    fn vpn(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        let qb_up = self.qbittorrent_url.as_ref().map(|u| {
            let url = format!("{}/api/v2/app/version", u.trim_end_matches('/'));
            // 403 means it answers but wants a login: it runs.
            self.http
                .get(&url, &[])
                .is_ok_and(|(s, _)| s == 200 || s == 403)
        });
        let Some(base) = &self.gluetun_url else {
            if let Some(up) = qb_up {
                out.push(
                    Event::new(
                        device,
                        Source::App,
                        now_ms,
                        Severity::Info,
                        "qbittorrent sample",
                    )
                    .with_field("sample", "qbittorrent")
                    .with_field("qbittorrent_up", up.to_string()),
                );
            }
            return Ok(());
        };
        let key = read_secret(&self.gluetun_key_file)?;
        let mut headers = Vec::new();
        if let Some(k) = key {
            headers.push(("X-API-Key", k));
        }
        let base = base.trim_end_matches('/');
        let mut status = self
            .http
            .get(&format!("{base}/v1/vpn/status"), &headers)
            .and_then(|(s, b)| {
                if s == 200 {
                    parse_vpn(&b)
                } else {
                    Err(format!("HTTP {s}"))
                }
            });
        if status.is_err() {
            status = self
                .http
                .get(&format!("{base}/v1/openvpn/status"), &headers)
                .and_then(|(s, b)| {
                    if s == 200 {
                        parse_vpn(&b)
                    } else {
                        Err(format!("HTTP {s}"))
                    }
                });
        }
        let mut sample = Event::new(device, Source::App, now_ms, Severity::Info, "vpn sample")
            .with_field("sample", "vpn");
        if let Some(up) = qb_up {
            sample = sample.with_field("qbittorrent_up", up.to_string());
        }
        let failed = match &status {
            Ok(s) => {
                sample = sample.with_field("vpn_status", s.clone());
                (s != "running").then(|| format!("status {s}"))
            }
            Err(_) => Some("control server unreachable".to_string()),
        };
        out.push(sample);
        match failed {
            Some(why) => {
                if self.vpn_edge.bad(now_ms, REMIND_MS) {
                    let sev = if qb_up == Some(true) {
                        Severity::Critical
                    } else {
                        Severity::Warning
                    };
                    let mut e = Event::new(
                        device,
                        Source::App,
                        now_ms,
                        sev,
                        format!("vpn check failed: {why}"),
                    )
                    .with_field("app", "gluetun");
                    if let Some(up) = qb_up {
                        e = e.with_field("qbittorrent_up", up.to_string());
                    }
                    out.push(e);
                }
            }
            None => {
                if self.vpn_edge.good() {
                    out.push(Event::new(
                        device,
                        Source::App,
                        now_ms,
                        Severity::Notice,
                        "vpn check ok again",
                    ));
                }
            }
        }
        Ok(())
    }
}

impl Poll for Apps {
    fn name(&self) -> &'static str {
        "apps"
    }

    fn interval(&self) -> Duration {
        self.interval
    }

    fn poll(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        let a = self.jellyfin(device, now_ms, out);
        let b = self.vpn(device, now_ms, out);
        a.and(b)
    }
}

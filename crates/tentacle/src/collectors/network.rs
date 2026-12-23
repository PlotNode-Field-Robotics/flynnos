//! Network: is the default gateway answering, does DNS resolve, and is the
//! clock in sync (chrony's offset; when chrony is absent, the kernel's own
//! sync flag through a read-only `adjtimex`, then systemd-timesyncd's
//! flag file, and only then `timedatectl`, at most every 30 minutes).
//!
//! `timedatectl` asks systemd-timedated over D-Bus, which starts the
//! service for each call and stops it again seconds later: five journal
//! lines a poll on every box (FT-838). So it is the last resort.
//!
//! The gateway is probed with a TCP connect to a few ports: an answer of
//! any kind, a refusal included, means it is up. No raw sockets, so no
//! extra privilege. Addresses never go into an event's text.

use std::net::{Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::Duration;

use kora_core::{Event, Severity, Source};

use super::{Poll, cut};
use crate::util::{Edge, run_cmd};

/// The default IPv4 gateway from /proc/net/route.
pub fn parse_route(text: &str) -> Option<Ipv4Addr> {
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 || cols[1] != "00000000" {
            continue;
        }
        let flags = u32::from_str_radix(cols[3], 16).ok()?;
        // RTF_UP | RTF_GATEWAY
        if flags & 0x3 != 0x3 {
            continue;
        }
        let g = u32::from_str_radix(cols[2], 16).ok()?;
        // The kernel prints the address's in-memory (network order) bytes
        // as a native integer, so the native bytes are the address.
        return Some(Ipv4Addr::from(g.to_ne_bytes()));
    }
    None
}

/// The system clock offset in seconds from `chronyc -c tracking`.
pub fn parse_chrony(text: &str) -> Option<f64> {
    let line = text.lines().next()?;
    let cols: Vec<&str> = line.split(',').collect();
    if cols.len() < 5 {
        return None;
    }
    cols[4].trim().parse().ok()
}

/// Is a TCP endpoint answering (connected or refused)?
pub fn answers(addr: SocketAddr, timeout: Duration) -> bool {
    match TcpStream::connect_timeout(&addr, timeout) {
        Ok(_) => true,
        Err(e) => e.kind() == std::io::ErrorKind::ConnectionRefused,
    }
}

/// The network poller.
pub struct Network {
    proc_root: PathBuf,
    interval: Duration,
    dns_names: Vec<String>,
    gateway_ports: Vec<u16>,
    clock_max_ms: u64,
    gw_edge: Edge,
    dns_edges: Vec<Edge>,
    clock_edge: Edge,
    timesync_flag: PathBuf,
    timedatectl: Option<(i64, Option<bool>)>,
}

/// systemd-timesyncd touches this file once the clock is synchronized.
pub const TIMESYNC_FLAG: &str = "/run/systemd/timesync/synchronized";

/// `timedatectl` (which starts systemd-timedated) at most this often.
pub const TIMEDATECTL_EVERY_MS: i64 = 30 * 60 * 1000;

impl Network {
    /// A poller.
    pub fn new(
        proc_root: PathBuf,
        interval: Duration,
        dns_names: Vec<String>,
        gateway_ports: Vec<u16>,
        clock_max_ms: u64,
    ) -> Network {
        let n = dns_names.len();
        Network {
            proc_root,
            interval,
            dns_names,
            gateway_ports,
            clock_max_ms,
            gw_edge: Edge::default(),
            dns_edges: vec![Edge::default(); n],
            clock_edge: Edge::default(),
            timesync_flag: PathBuf::from(TIMESYNC_FLAG),
            timedatectl: None,
        }
    }

    /// Use another timesyncd flag file (tests).
    pub fn with_timesync_flag(mut self, path: PathBuf) -> Network {
        self.timesync_flag = path;
        self
    }

    /// Is the clock synchronized? The kernel's flag, else timesyncd's flag
    /// file, else `timedatectl` (cached for [`TIMEDATECTL_EVERY_MS`]).
    /// None when nothing could say.
    pub fn clock_synced(&mut self, now_ms: i64, kernel: Option<bool>) -> Option<bool> {
        if let Some(k) = kernel {
            return Some(k);
        }
        if self.timesync_flag.exists() {
            return Some(true);
        }
        if let Some((at, v)) = self.timedatectl
            && now_ms >= at
            && now_ms - at < TIMEDATECTL_EVERY_MS
        {
            return v;
        }
        let v = run_cmd(
            &[
                "timedatectl".into(),
                "show".into(),
                "--property=NTPSynchronized".into(),
                "--value".into(),
            ],
            Duration::from_secs(10),
        )
        .ok()
        .and_then(|o| match String::from_utf8_lossy(&o.stdout).trim() {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        });
        self.timedatectl = Some((now_ms, v));
        v
    }
}

const REMIND_MS: i64 = 30 * 60 * 1000;

impl Poll for Network {
    fn name(&self) -> &'static str {
        "network"
    }

    fn interval(&self) -> Duration {
        self.interval
    }

    fn poll(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        let mut sample = Event::new(
            device,
            Source::Network,
            now_ms,
            Severity::Info,
            "network sample",
        )
        .with_field("sample", "network");
        // Gateway.
        let mut gateway = None;
        let route = std::fs::read_to_string(self.proc_root.join("net/route")).unwrap_or_default();
        if let Some(gw) = parse_route(&route) {
            let ok = self
                .gateway_ports
                .iter()
                .take(4)
                .any(|p| answers(SocketAddr::from((gw, *p)), Duration::from_secs(2)));
            sample = sample.with_field("gateway_ok", ok.to_string());
            gateway = Some(ok);
            if ok {
                if self.gw_edge.good() {
                    out.push(Event::new(
                        device,
                        Source::Network,
                        now_ms,
                        Severity::Notice,
                        "gateway answers again",
                    ));
                }
            } else if self.gw_edge.bad(now_ms, REMIND_MS) {
                out.push(Event::new(
                    device,
                    Source::Network,
                    now_ms,
                    Severity::Error,
                    "gateway probe failed: no answer",
                ));
            }
        }
        // DNS.
        let mut all_ok = true;
        for (i, name) in self.dns_names.iter().enumerate().take(8) {
            let ok = (name.as_str(), 443)
                .to_socket_addrs()
                .is_ok_and(|mut a| a.next().is_some());
            all_ok &= ok;
            let edge = &mut self.dns_edges[i];
            if ok {
                if edge.good() {
                    out.push(
                        Event::new(
                            device,
                            Source::Network,
                            now_ms,
                            Severity::Notice,
                            format!("dns resolves {name} again"),
                        )
                        .with_field("name", cut(name, 128)),
                    );
                }
            } else if edge.bad(now_ms, REMIND_MS) {
                let mut e = Event::new(
                    device,
                    Source::Network,
                    now_ms,
                    Severity::Error,
                    format!("dns probe failed for {name}"),
                )
                .with_field("name", cut(name, 128));
                // known only where there is a gateway to ask
                if let Some(g) = gateway {
                    e = e.with_field("gateway_ok", g.to_string());
                }
                out.push(e);
            }
        }
        if !self.dns_names.is_empty() {
            sample = sample.with_field("dns_ok", all_ok.to_string());
        }
        // Clock.
        let t = Duration::from_secs(10);
        let offset_ms = run_cmd(&["chronyc".into(), "-c".into(), "tracking".into()], t)
            .ok()
            .filter(|o| o.code == Some(0))
            .and_then(|o| parse_chrony(&String::from_utf8_lossy(&o.stdout)))
            .map(|s| (s * 1000.0).round() as i64);
        match offset_ms {
            Some(ms) => {
                sample = sample.with_field("clock_offset_ms", ms.to_string());
                if ms.unsigned_abs() > self.clock_max_ms {
                    if self.clock_edge.bad(now_ms, REMIND_MS) {
                        out.push(
                            Event::new(
                                device,
                                Source::Network,
                                now_ms,
                                Severity::Warning,
                                format!("clock offset {ms}ms exceeds {}ms", self.clock_max_ms),
                            )
                            .with_field("offset_ms", ms.to_string()),
                        );
                    }
                } else {
                    self.clock_edge.good();
                }
            }
            None => {
                if let Some(synced) = self.clock_synced(now_ms, crate::sys::kernel_clock_synced()) {
                    sample = sample.with_field("ntp_synced", synced.to_string());
                    if !synced {
                        if self.clock_edge.bad(now_ms, REMIND_MS) {
                            out.push(Event::new(
                                device,
                                Source::Network,
                                now_ms,
                                Severity::Warning,
                                "clock is not synchronized",
                            ));
                        }
                    } else {
                        self.clock_edge.good();
                    }
                }
            }
        }
        out.push(sample);
        Ok(())
    }
}

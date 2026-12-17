//! udev device events, read from the kernel's uevent netlink socket
//! (`NETLINK_KOBJECT_UEVENT`, group 1): drives plugged or unplugged, USB
//! devices coming and going, network links. No libudev.
//!
//! A kernel uevent is `action@devpath` followed by NUL-separated
//! `KEY=value` pairs. Messages re-broadcast by udevd start with `libudev`
//! and carry a binary header; they are ignored.

use std::collections::BTreeMap;

use kora_core::{Event, Severity, Source};

use super::{Collector, Sink, cut};
use crate::util::now_ms;

/// A parsed uevent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uevent {
    /// `add`, `remove`, `change`, `bind`...
    pub action: String,
    /// The device path under /sys.
    pub devpath: String,
    /// The keys.
    pub env: BTreeMap<String, String>,
}

/// Parse one netlink message.
pub fn parse(buf: &[u8]) -> Option<Uevent> {
    if buf.starts_with(b"libudev") {
        return None;
    }
    let mut parts = buf.split(|b| *b == 0).filter(|p| !p.is_empty());
    let head = String::from_utf8_lossy(parts.next()?).into_owned();
    let (action, devpath) = head.split_once('@')?;
    let mut env = BTreeMap::new();
    for p in parts.take(64) {
        let s = String::from_utf8_lossy(p);
        if let Some((k, v)) = s.split_once('=') {
            env.insert(k.to_string(), cut(v, 256).to_string());
        }
    }
    Some(Uevent {
        action: action.to_string(),
        devpath: devpath.to_string(),
        env,
    })
}

/// Turn a uevent into an event, if its subsystem is wanted. USB
/// interfaces are skipped (each device has several); only whole USB
/// devices are reported.
pub fn to_event(device: &str, u: &Uevent, subsystems: &[String], time_ms: i64) -> Option<Event> {
    let subsystem = u.env.get("SUBSYSTEM")?;
    if !subsystems.iter().any(|s| s == subsystem) {
        return None;
    }
    let devtype = u.env.get("DEVTYPE").map(String::as_str).unwrap_or("");
    if subsystem == "usb" && devtype != "usb_device" {
        return None;
    }
    let name = u
        .env
        .get("DEVNAME")
        .or_else(|| u.env.get("INTERFACE"))
        .cloned()
        .unwrap_or_else(|| u.devpath.rsplit('/').next().unwrap_or("").to_string());
    let sev = match (u.action.as_str(), subsystem.as_str()) {
        ("remove", "block" | "usb" | "scsi") => Severity::Warning,
        ("remove" | "offline", _) => Severity::Notice,
        _ => Severity::Info,
    };
    let mut e = Event::new(
        device,
        Source::Udev,
        time_ms,
        sev,
        format!("udev {} {} {}", u.action, subsystem, name),
    )
    .with_field("action", cut(&u.action, 32))
    .with_field("subsystem", cut(subsystem, 32))
    .with_field("devname", cut(&name, 128));
    if !devtype.is_empty() {
        e = e.with_field("devtype", cut(devtype, 32));
    }
    for (k, f) in [
        ("ID_FS_UUID", "uuid"),
        ("ID_FS_LABEL", "label"),
        ("ID_MODEL", "model"),
        ("SEQNUM", "seqnum"),
    ] {
        if let Some(v) = u.env.get(k) {
            e = e.with_field(f, cut(v, 128));
        }
    }
    Some(e)
}

/// The udev collector.
pub struct Udev {
    subsystems: Vec<String>,
}

impl Udev {
    /// A collector for these subsystems.
    pub fn new(subsystems: Vec<String>) -> Udev {
        Udev { subsystems }
    }
}

impl Collector for Udev {
    fn name(&self) -> &'static str {
        "udev"
    }

    #[cfg(target_os = "linux")]
    fn run(&mut self, sink: &mut Sink) -> Result<(), String> {
        let sock = crate::sys::Uevents::open(std::time::Duration::from_secs(1))?;
        sink.set_ok();
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            if sink.stopped() {
                return Ok(());
            }
            let Some(n) = sock.recv(&mut buf)? else {
                continue;
            };
            if let Some(u) = parse(&buf[..n])
                && let Some(e) = to_event(sink.device(), &u, &self.subsystems, now_ms())
            {
                sink.emit(e);
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn run(&mut self, sink: &mut Sink) -> Result<(), String> {
        let _ = (&self.subsystems, now_ms());
        sink.set_idle("udev netlink needs Linux");
        // Stay idle instead of restarting in a loop.
        while sink.sleep(std::time::Duration::from_secs(3600)) {}
        Ok(())
    }
}

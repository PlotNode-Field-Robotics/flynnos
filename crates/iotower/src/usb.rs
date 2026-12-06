//! USB hot-plug as a source (feature `usb`, Linux).
//!
//! Polls the device list (`/sys/bus/usb/devices` through a [`Lister`], so
//! tests use a fake) and logs what was added or removed under `usb`. Only the
//! port path, vendor and product ids and the product name are read; serial
//! numbers are never read.

use crate::bus::LogBus;
use crate::entry::{Level, Record, Source};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The default sysfs directory.
pub const SYSFS: &str = "/sys/bus/usb/devices";

/// One device, as far as the feed shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Device {
    /// `idVendor`, 4 hex digits.
    pub vendor: String,
    /// `idProduct`, 4 hex digits.
    pub product: String,
    /// The `product` string the device reports, if any.
    pub name: Option<String>,
}

/// Lists the connected devices by port path (`1-1.2`).
pub trait Lister {
    fn list(&self) -> io::Result<BTreeMap<String, Device>>;
}

/// Reads sysfs.
#[derive(Clone, Debug)]
pub struct SysfsLister {
    pub root: PathBuf,
}

impl Default for SysfsLister {
    fn default() -> Self {
        SysfsLister {
            root: PathBuf::from(SYSFS),
        }
    }
}

fn hex4(s: &str) -> Option<String> {
    let s = s.trim();
    (s.len() == 4 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase())
}

fn read_small(p: &Path) -> Option<String> {
    let s = std::fs::read_to_string(p).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.chars().take(64).collect())
}

/// Is this sysfs name a device (not a root hub `usb1`, not an interface
/// `1-1:1.0`)?
pub fn is_device_name(n: &str) -> bool {
    !n.starts_with("usb")
        && !n.contains(':')
        && n.bytes()
            .all(|b| b.is_ascii_digit() || b == b'-' || b == b'.')
        && n.bytes().next().is_some_and(|b| b.is_ascii_digit())
}

impl Lister for SysfsLister {
    fn list(&self) -> io::Result<BTreeMap<String, Device>> {
        let mut out = BTreeMap::new();
        for e in std::fs::read_dir(&self.root)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            if !is_device_name(&name) {
                continue;
            }
            let d = e.path();
            let (Some(vendor), Some(product)) = (
                read_small(&d.join("idVendor")).and_then(|s| hex4(&s)),
                read_small(&d.join("idProduct")).and_then(|s| hex4(&s)),
            ) else {
                continue;
            };
            out.insert(
                name,
                Device {
                    vendor,
                    product,
                    name: read_small(&d.join("product")),
                },
            );
        }
        Ok(out)
    }
}

fn record(level: Level, msg: &str, port: &str, d: &Device) -> Record {
    let mut r = Record::new(Source::sanitize("usb"), level, msg)
        .field("port", port)
        .field("id", format!("{}:{}", d.vendor, d.product));
    if let Some(n) = &d.name {
        r = r.field("product", n.clone());
    }
    r
}

/// What changed between two listings, as records.
pub fn diff(old: &BTreeMap<String, Device>, new: &BTreeMap<String, Device>) -> Vec<Record> {
    let mut out = Vec::new();
    for (port, d) in old {
        match new.get(port) {
            None => out.push(record(Level::Info, "usb device removed", port, d)),
            Some(n) if n != d => {
                out.push(record(Level::Info, "usb device removed", port, d));
                out.push(record(Level::Info, "usb device added", port, n));
            }
            Some(_) => {}
        }
    }
    for (port, d) in new {
        if !old.contains_key(port) {
            out.push(record(Level::Info, "usb device added", port, d));
        }
    }
    out
}

/// The watcher: remembers the last listing.
pub struct Watch<L: Lister> {
    lister: L,
    last: Option<BTreeMap<String, Device>>,
}

impl<L: Lister> Watch<L> {
    pub fn new(lister: L) -> Self {
        Watch { lister, last: None }
    }

    /// List once and log the difference. The first poll logs one line with
    /// how many devices are present. Returns the records sent.
    pub fn poll(&mut self, bus: &LogBus) -> usize {
        match self.lister.list() {
            Err(e) => {
                bus.log(
                    "usb",
                    Level::Warn,
                    "usb device list unreadable",
                    &[("error", &e.kind().to_string())],
                );
                1
            }
            Ok(now) => {
                let recs = match &self.last {
                    None => vec![
                        Record::new(Source::sanitize("usb"), Level::Info, "usb devices present")
                            .field("count", now.len().to_string()),
                    ],
                    Some(old) => diff(old, &now),
                };
                let n = recs.len();
                for r in recs {
                    bus.ingest(r);
                }
                self.last = Some(now);
                n
            }
        }
    }

    /// Poll every `every` until `sleep` says stop (it returns true when the
    /// service is stopping, like `Shutdown::sleep`).
    pub fn run(mut self, bus: &LogBus, every: Duration, mut sleep: impl FnMut(Duration) -> bool) {
        loop {
            self.poll(bus);
            if sleep(every) {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ManualClock;
    use crate::feed::{Config, Filter};
    use std::cell::RefCell;
    use std::sync::Arc;

    struct Fake(RefCell<Vec<io::Result<BTreeMap<String, Device>>>>);
    impl Lister for Fake {
        fn list(&self) -> io::Result<BTreeMap<String, Device>> {
            self.0.borrow_mut().remove(0)
        }
    }

    fn dev(v: &str, p: &str, n: Option<&str>) -> Device {
        Device {
            vendor: v.into(),
            product: p.into(),
            name: n.map(str::to_owned),
        }
    }

    #[test]
    fn diff_reports_added_removed_and_replaced() {
        let a: BTreeMap<_, _> = [
            ("1-1".to_string(), dev("2341", "0043", Some("Uno"))),
            ("1-2".to_string(), dev("0403", "6001", None)),
        ]
        .into();
        let mut b = a.clone();
        b.remove("1-2");
        b.insert("1-3".into(), dev("1209", "0001", None));
        b.insert("1-1".into(), dev("2341", "0042", None));
        let msgs: Vec<(String, String)> = diff(&a, &b)
            .into_iter()
            .map(|r| (r.message, r.fields["port"].clone()))
            .collect();
        assert_eq!(
            msgs,
            [
                ("usb device removed".to_string(), "1-1".to_string()),
                ("usb device added".into(), "1-1".into()),
                ("usb device removed".into(), "1-2".into()),
                ("usb device added".into(), "1-3".into()),
            ]
        );
        assert!(diff(&a, &a).is_empty());
    }

    #[test]
    fn the_watch_logs_a_baseline_then_changes_then_errors() {
        let bus = LogBus::new(Config::default(), Arc::new(ManualClock::new(0)));
        let one: BTreeMap<_, _> = [("1-1".to_string(), dev("2341", "0043", Some("Uno")))].into();
        let mut w = Watch::new(Fake(RefCell::new(vec![
            Ok(BTreeMap::new()),
            Ok(one.clone()),
            Ok(one),
            Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            Ok(BTreeMap::new()),
        ])));
        assert_eq!(w.poll(&bus), 1);
        assert_eq!(w.poll(&bus), 1);
        assert_eq!(w.poll(&bus), 0);
        assert_eq!(w.poll(&bus), 1);
        assert_eq!(w.poll(&bus), 1);
        let t = bus.tail(&Filter::default(), None, 10);
        let msgs: Vec<&str> = t.entries.iter().map(|e| e.message.as_str()).collect();
        assert_eq!(
            msgs,
            [
                "usb devices present",
                "usb device added",
                "usb device list unreadable",
                "usb device removed"
            ]
        );
        assert_eq!(t.entries[1].fields["id"], "2341:0043");
        assert_eq!(t.entries[1].fields["product"], "Uno");
    }

    #[test]
    fn run_stops_when_sleep_says_so() {
        let bus = LogBus::new(Config::default(), Arc::new(ManualClock::new(0)));
        let w = Watch::new(Fake(RefCell::new(vec![
            Ok(BTreeMap::new()),
            Ok(BTreeMap::new()),
        ])));
        let mut n = 0;
        w.run(&bus, Duration::from_millis(1), |_| {
            n += 1;
            n == 2
        });
        assert_eq!(n, 2);
    }

    #[test]
    fn sysfs_lister_reads_devices_and_skips_hubs_interfaces_and_bad_ids() {
        let root = std::env::temp_dir().join(format!("iotower-usb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mk = |n: &str, files: &[(&str, &str)]| {
            let d = root.join(n);
            std::fs::create_dir_all(&d).unwrap();
            for (f, v) in files {
                std::fs::write(d.join(f), v).unwrap();
            }
        };
        mk(
            "1-1",
            &[
                ("idVendor", "2341\n"),
                ("idProduct", "0043\n"),
                ("product", "Uno\n"),
                ("serial", "SECRET\n"),
            ],
        );
        mk("usb1", &[("idVendor", "1d6b\n"), ("idProduct", "0002\n")]);
        mk(
            "1-1:1.0",
            &[("idVendor", "2341\n"), ("idProduct", "0043\n")],
        );
        mk("1-2", &[("idVendor", "zzzz\n"), ("idProduct", "0043\n")]);
        let got = SysfsLister { root: root.clone() }.list().unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(got.len(), 1);
        assert_eq!(got["1-1"], dev("2341", "0043", Some("Uno")));
        assert!(
            SysfsLister {
                root: root.join("nope")
            }
            .list()
            .is_err()
        );
        assert!(is_device_name("3-1.4.2") && !is_device_name("usb2") && !is_device_name("1-1:1.0"));
    }
}

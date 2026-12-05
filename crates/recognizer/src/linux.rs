//! Linux (and Raspberry Pi OS on arm64): `/proc`, `/sys`, `/etc/os-release`,
//! statvfs, and three optional commands by absolute path through the
//! injected [`Runner`]: `vcgencmd get_throttled` (Pi only), `systemctl
//! --failed` and `timedatectl`. A machine without a command just reports
//! None for it. Names are redacted by the collector ([`crate::redact`]).
//!
//! Every path is relative to [`Paths`], so tests point the source at a
//! directory of synthetic files.

use crate::model::{CpuTimes, Disk, Memory, NetIf, OsInfo};
use crate::parse;
use crate::source::{Cmd, Runner, Source, disk_usage};
use crate::throttle::Throttle;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Paths {
    /// Where `proc`, `sys` and `etc` are found (`/` on a real machine).
    pub root: PathBuf,
    /// The file system whose usage is reported.
    pub disk: String,
}

impl Default for Paths {
    fn default() -> Self {
        Paths {
            root: PathBuf::from("/"),
            disk: "/".into(),
        }
    }
}

pub struct LinuxSource {
    paths: Paths,
    runner: Box<dyn Runner>,
    vcgencmd: Cmd,
    systemctl: Cmd,
    timedatectl: Cmd,
}

impl LinuxSource {
    pub fn new(paths: Paths, runner: Box<dyn Runner>) -> Self {
        LinuxSource {
            paths,
            runner,
            vcgencmd: Cmd::new(
                &["/usr/bin/vcgencmd", "/opt/vc/bin/vcgencmd"],
                &["get_throttled"],
            ),
            systemctl: Cmd::new(
                &["/usr/bin/systemctl", "/bin/systemctl"],
                &["--failed", "--plain", "--no-legend", "--no-pager"],
            ),
            timedatectl: Cmd::new(
                &["/usr/bin/timedatectl", "/bin/timedatectl"],
                &["show", "-p", "NTPSynchronized", "--value"],
            ),
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.paths.root.join(rel)
    }

    fn read(&self, rel: &str) -> Option<String> {
        read_small(&self.path(rel))
    }
}

/// Read a small text file (proc and sys files are a few KB at most).
fn read_small(p: &Path) -> Option<String> {
    use std::io::Read;
    let f = std::fs::File::open(p).ok()?;
    let mut s = String::new();
    f.take(256 * 1024).read_to_string(&mut s).ok()?;
    Some(s)
}

impl Source for LinuxSource {
    fn kind(&self) -> &'static str {
        "linux"
    }

    fn cpu_times(&mut self) -> Option<CpuTimes> {
        parse::proc_stat_cpu(&self.read("proc/stat")?)
    }

    fn load(&mut self) -> Option<[f64; 3]> {
        parse::loadavg(&self.read("proc/loadavg")?)
    }

    fn memory(&mut self) -> Option<Memory> {
        parse::meminfo(&self.read("proc/meminfo")?)
    }

    fn disk(&mut self) -> Option<Disk> {
        disk_usage(&self.paths.disk)
    }

    /// The thermal zone whose type names the CPU or SoC (`cpu-thermal` on a
    /// Pi, `x86_pkg_temp` on a PC), else the first zone that reads.
    fn temp_c(&mut self) -> Option<f64> {
        let dir = self.path("sys/class/thermal");
        let mut zones: Vec<PathBuf> = std::fs::read_dir(&dir)
            .ok()?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("thermal_zone"))
            })
            .collect();
        zones.sort();
        let ty = |z: &Path| read_small(&z.join("type")).unwrap_or_default();
        let preferred = zones.iter().find(|z| {
            let t = ty(z);
            ["cpu", "soc", "x86_pkg"].iter().any(|k| t.contains(k))
        });
        preferred
            .into_iter()
            .chain(zones.iter())
            .find_map(|z| parse::milli_celsius(&read_small(&z.join("temp"))?))
    }

    fn power(&mut self) -> Option<Throttle> {
        Throttle::parse(&self.vcgencmd.run(&*self.runner)?)
    }

    fn uptime_s(&mut self) -> Option<u64> {
        parse::proc_uptime(&self.read("proc/uptime")?)
    }

    fn os(&mut self) -> Option<OsInfo> {
        let name = self
            .read("etc/os-release")
            .or_else(|| self.read("usr/lib/os-release"))
            .and_then(|t| parse::os_release_name(&t));
        let kernel = self
            .read("proc/sys/kernel/osrelease")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Some(OsInfo {
            name,
            kernel,
            arch: std::env::consts::ARCH.into(),
        })
    }

    /// Physical and wireless links: every interface with a device behind it
    /// (virtual ones such as lo, docker0 and veth* have none). Names and
    /// link state only; no addresses.
    fn net(&mut self) -> Option<Vec<NetIf>> {
        let dir = self.path("sys/class/net");
        let mut out: Vec<NetIf> = std::fs::read_dir(&dir)
            .ok()?
            .filter_map(|e| e.ok())
            .filter(|e| e.path().join("device").exists())
            .filter_map(|e| {
                let name = e.file_name().to_str()?.to_string();
                let up = read_small(&e.path().join("operstate"))
                    .is_some_and(|s| parse::operstate_up(&s));
                Some(NetIf { name, up })
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Some(out)
    }

    fn failed_units(&mut self) -> Option<Vec<String>> {
        Some(parse::failed_units(&self.systemctl.run(&*self.runner)?))
    }

    fn clock_synced(&mut self) -> Option<bool> {
        if let Some(s) = self.timedatectl.run(&*self.runner) {
            return parse::yes_no(&s);
        }
        // systemd-timesyncd leaves this file once the clock is synchronized.
        self.path("run/systemd/timesync/synchronized")
            .exists()
            .then_some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{RunError, base_name};
    use std::fs;

    /// Answers from a fixed table; anything else is not installed.
    struct Table(Vec<(&'static str, &'static str)>);
    impl Runner for Table {
        fn run(&self, program: &str, _: &[&str]) -> Result<String, RunError> {
            self.0
                .iter()
                .find(|(p, _)| *p == base_name(program))
                .map(|(_, out)| out.to_string())
                .ok_or(RunError::NotFound)
        }
    }

    fn write(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }

    fn fixture(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("recognizer-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        write(&root, "proc/stat", "cpu  100 0 100 800 0 0 0 0 0 0\n");
        write(&root, "proc/loadavg", "0.50 0.40 0.30 1/200 999\n");
        write(
            &root,
            "proc/meminfo",
            "MemTotal: 8000000 kB\nMemAvailable: 6000000 kB\n",
        );
        write(&root, "proc/uptime", "1051200.00 1.00\n");
        write(&root, "proc/sys/kernel/osrelease", "6.12.0-test\n");
        write(
            &root,
            "etc/os-release",
            "PRETTY_NAME=\"Test OS 13 (sample)\"\n",
        );
        write(&root, "sys/class/thermal/thermal_zone0/type", "acpitz\n");
        write(&root, "sys/class/thermal/thermal_zone0/temp", "40000\n");
        write(
            &root,
            "sys/class/thermal/thermal_zone1/type",
            "cpu-thermal\n",
        );
        write(&root, "sys/class/thermal/thermal_zone1/temp", "58000\n");
        write(&root, "sys/class/net/eth0/operstate", "up\n");
        write(&root, "sys/class/net/eth0/device/vendor", "0x0000\n");
        write(&root, "sys/class/net/wlan0/operstate", "down\n");
        write(&root, "sys/class/net/wlan0/device/vendor", "0x0000\n");
        write(&root, "sys/class/net/lo/operstate", "unknown\n");
        write(&root, "sys/class/net/enx0a1b2c3d4e5f/operstate", "up\n");
        write(
            &root,
            "sys/class/net/enx0a1b2c3d4e5f/device/vendor",
            "0x0000\n",
        );
        root
    }

    #[test]
    fn usb_adapter_mac_never_leaves() {
        use crate::Collector;
        use crate::schedule::Schedule;
        let root = fixture("enx");
        let runner = Table(vec![(
            "systemctl",
            "media-alice-USBSTICK.mount loaded failed failed Stick\n",
        )]);
        let src = LinuxSource::new(
            Paths {
                root: root.clone(),
                disk: "/".into(),
            },
            Box::new(runner),
        );
        let mut c = Collector::new(Box::new(src), Schedule::default());
        c.tick(0);
        let j = c.json(false);
        let names: Vec<&str> = j["net"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["eth (usb)", "eth0", "wlan0"]);
        assert_eq!(j["failed_units"]["names"][0], "*.mount");
        let text = j.to_string();
        assert!(
            !text.contains("0a1b2c3d4e5f") && !text.contains("alice"),
            "{text}"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reads_a_synthetic_tree() {
        let root = fixture("tree");
        let runner = Table(vec![
            ("vcgencmd", "throttled=0x50000\n"),
            ("systemctl", "backup.service loaded failed failed Backup\n"),
            ("timedatectl", "yes\n"),
        ]);
        let mut s = LinuxSource::new(
            Paths {
                root: root.clone(),
                disk: "/".into(),
            },
            Box::new(runner),
        );
        assert_eq!(
            s.cpu_times(),
            Some(CpuTimes {
                busy: 200,
                total: 1000
            })
        );
        assert_eq!(s.load(), Some([0.5, 0.4, 0.3]));
        assert_eq!(s.memory().unwrap().used_bytes, 2_000_000 * 1024);
        assert_eq!(s.temp_c(), Some(58.0), "the cpu zone wins over zone0");
        assert_eq!(s.uptime_s(), Some(1_051_200));
        let os = s.os().unwrap();
        assert_eq!(os.name.as_deref(), Some("Test OS 13 (sample)"));
        assert_eq!(os.kernel.as_deref(), Some("6.12.0-test"));
        assert_eq!(
            s.net().unwrap(),
            [
                NetIf {
                    name: "enx0a1b2c3d4e5f".into(),
                    up: true
                },
                NetIf {
                    name: "eth0".into(),
                    up: true
                },
                NetIf {
                    name: "wlan0".into(),
                    up: false
                }
            ]
        );
        let p = s.power().unwrap();
        assert!(p.ok_now() && p.since_boot.under_voltage);
        assert_eq!(s.failed_units().unwrap(), ["backup.service"]);
        assert_eq!(s.clock_synced(), Some(true));
        assert!(s.disk().is_some());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn missing_everything_is_none_not_a_panic() {
        let root = std::env::temp_dir().join(format!("recognizer-empty-{}", std::process::id()));
        let mut s = LinuxSource::new(
            Paths {
                root,
                disk: "/no/such/fs".into(),
            },
            Box::new(Table(vec![])),
        );
        assert_eq!(s.cpu_times(), None);
        assert_eq!(s.memory(), None);
        assert_eq!(s.temp_c(), None);
        assert_eq!(s.power(), None);
        assert_eq!(s.net(), None);
        assert_eq!(s.failed_units(), None);
        assert_eq!(s.clock_synced(), None);
        assert_eq!(s.disk(), None);
        let os = s.os().unwrap();
        assert_eq!(os.name, None);
        assert_eq!(os.arch, std::env::consts::ARCH);
    }
}

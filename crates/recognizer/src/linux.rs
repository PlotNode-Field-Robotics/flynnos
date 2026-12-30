//! Linux (and Raspberry Pi OS on arm64): `/proc`, `/sys`, `/etc/os-release`,
//! statvfs, and three optional commands by absolute path through the
//! injected [`Runner`]: `vcgencmd get_throttled` (Pi only), `systemctl
//! --failed` and `timedatectl`. A machine without a command just reports
//! None for it. Names are redacted by the collector ([`crate::redact`]).
//!
//! Every path is relative to [`Paths`], so tests point the source at a
//! directory of synthetic files.

use crate::limits::ServiceLimits;
use crate::model::{Backup, CpuTimes, Disk, Memory, NetIf, OsInfo, ProcRow, TopProcs};
use crate::parse;
use crate::source::{Cmd, RunError, Runner, Source, disk_usage, page_size};
use crate::throttle::Throttle;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Paths {
    /// Where `proc`, `sys` and `etc` are found (`/` on a real machine).
    pub root: PathBuf,
    /// The file system whose usage is reported.
    pub disk: String,
    /// Where ARCADE writes the nightly Sea backups, under `root`.
    pub backup_dir: String,
}

impl Default for Paths {
    fn default() -> Self {
        Paths {
            root: PathBuf::from("/"),
            disk: "/".into(),
            backup_dir: BACKUP_DIR.into(),
        }
    }
}

/// The default of [`Paths::backup_dir`] (relative to [`Paths::root`]).
pub const BACKUP_DIR: &str = "var/backups/flynnos";

/// Clock ticks per second in `/proc/<pid>/stat` (USER_HZ is 100 on every
/// Linux the project runs on).
const USER_HZ: u64 = 100;

/// The package manager's dry run: nothing is installed, no lock is taken.
const APT_GET: &str = "/usr/bin/apt-get";
const APT_ARGS: &[&str] = &["-s", "-q", "-o", "Debug::NoLocking=1", "upgrade"];
/// How long the dry run may take, how long its answer is good for, and when
/// a failed run is tried again. (The runner keeps at most 64 KB of the
/// output, far more than a long upgrade list needs: one short line per
/// package.)
const APT_LIMIT: Duration = Duration::from_secs(25);
const APT_EVERY: Duration = Duration::from_secs(3600);
const APT_RETRY: Duration = Duration::from_secs(300);

/// What the dry-run thread leaves for `updates()` to read.
#[derive(Default)]
struct AptState {
    /// The last good answer.
    pending: Option<u32>,
    /// A run is in flight.
    running: bool,
    /// When the next run may start (`None`: now).
    next_run: Option<Instant>,
    /// There is no `apt-get` here; never ask again.
    missing: bool,
}

/// The most processes one sample looks at (a runaway box must not make the
/// read slow).
const MAX_PROCS: usize = 4096;

pub struct LinuxSource {
    paths: Paths,
    runner: Arc<dyn Runner>,
    vcgencmd: Cmd,
    systemctl: Cmd,
    timedatectl: Cmd,
    /// The package dry run, on its own thread: it can take many seconds on a
    /// small board and a tick must not wait for it.
    apt: Arc<Mutex<AptState>>,
    now_ms: u64,
    /// The last process sample: pid -> CPU ticks, and when it was taken.
    prev_procs: Option<(u64, HashMap<u32, u64>)>,
}

impl LinuxSource {
    pub fn new(paths: Paths, runner: Box<dyn Runner>) -> Self {
        LinuxSource {
            paths,
            runner: Arc::from(runner),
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
            apt: Arc::default(),
            now_ms: 0,
            prev_procs: None,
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

    fn begin(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
    }

    fn cpu_times(&mut self) -> Option<CpuTimes> {
        parse::proc_stat_cpu(&self.read("proc/stat")?)
    }

    /// One `/proc/<pid>/stat` read per process; CPU is the ticks used since
    /// the last sample over the time between the samples. Names are the
    /// kernel's short command name, never the command line.
    fn top_processes(&mut self) -> Option<TopProcs> {
        let dir = self.path("proc");
        let mut seen: Vec<(u32, String, u64, u64)> = Vec::new();
        for e in std::fs::read_dir(&dir).ok()?.filter_map(|e| e.ok()) {
            let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            if seen.len() >= MAX_PROCS {
                break;
            }
            // a process may exit between the listing and the read
            let Some(text) = read_small(&e.path().join("stat")) else {
                continue;
            };
            if let Some((name, ticks, rss)) = parse::proc_pid_stat(&text) {
                seen.push((pid, name, ticks, rss));
            }
        }
        if seen.is_empty() {
            return None;
        }
        let pages = page_size();
        let elapsed_ms = self
            .prev_procs
            .as_ref()
            .map(|(t, _)| self.now_ms.saturating_sub(*t))
            .filter(|ms| *ms > 0);
        let rows: Vec<ProcRow> = seen
            .iter()
            .map(|(pid, name, ticks, rss)| {
                let cpu = match (&self.prev_procs, elapsed_ms) {
                    (Some((_, prev)), Some(ms)) => prev.get(pid).map_or(0.0, |p| {
                        // ticks -> seconds of CPU, over seconds elapsed
                        let used = ticks.saturating_sub(*p) as f64 / USER_HZ as f64;
                        used * 100.0 / (ms as f64 / 1000.0)
                    }),
                    _ => 0.0,
                };
                ProcRow {
                    name: name.clone(),
                    cpu_pct: cpu,
                    rss_bytes: rss.saturating_mul(pages),
                }
            })
            .collect();
        let with_cpu = elapsed_ms.is_some();
        self.prev_procs = Some((
            self.now_ms,
            seen.into_iter().map(|(pid, _, t, _)| (pid, t)).collect(),
        ));
        Some(parse::top_procs(rows, with_cpu))
    }

    /// A dry run of the upgrade (lists what it would upgrade, changes
    /// nothing, takes no lock). It runs on its own thread and writes its
    /// answer into shared state; every call just reads that state, so a slow
    /// board never stalls the other readings and the answer shows up as soon
    /// as the run ends. A new run starts only when the last answer is more
    /// than an hour old (a failed run is retried after five minutes).
    fn updates(&mut self) -> Option<u32> {
        let mut st = self.apt.lock().unwrap_or_else(|e| e.into_inner());
        if st.missing {
            return None;
        }
        let due = !st.running && st.next_run.is_none_or(|t| Instant::now() >= t);
        if due {
            st.running = true;
            let state = Arc::clone(&self.apt);
            let runner = Arc::clone(&self.runner);
            std::thread::spawn(move || {
                let r = runner
                    .run_for(APT_GET, APT_ARGS, APT_LIMIT)
                    .map(|out| parse::apt_pending(&out));
                let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                st.running = false;
                let wait = match r {
                    Ok(n) => {
                        st.pending = Some(n);
                        APT_EVERY
                    }
                    Err(RunError::NotFound) => {
                        st.missing = true;
                        APT_EVERY
                    }
                    Err(RunError::Failed(_)) => APT_RETRY,
                };
                st.next_run = Some(Instant::now() + wait);
            });
        }
        st.pending
    }

    /// The newest `sea-YYYY-MM-DD.flynnosx` regular file in the backup
    /// folder: its name's date and its modified time. Only names and
    /// metadata are read, never a file's contents, and nothing is followed
    /// through a link.
    fn backup(&mut self) -> Option<Backup> {
        let dir = std::fs::read_dir(self.path(&self.paths.backup_dir)).ok()?;
        let mut newest: Option<(String, Option<u64>)> = None;
        for e in dir.filter_map(|e| e.ok()) {
            let Some(date) = e.file_name().to_str().and_then(parse::sea_backup_date) else {
                continue;
            };
            let Ok(md) = std::fs::symlink_metadata(e.path()) else {
                continue;
            };
            if !md.is_file() {
                continue;
            }
            let ms = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64);
            // the date in the name orders the files (YYYY-MM-DD sorts)
            if newest.as_ref().is_none_or(|(d, _)| date > *d) {
                newest = Some((date, ms));
            }
        }
        Some(match newest {
            Some((date, ms)) => Backup {
                date: Some(date),
                modified_ms: ms,
            },
            None => Backup {
                date: None,
                modified_ms: None,
            },
        })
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

    fn service_limits(&mut self) -> Option<ServiceLimits> {
        crate::limits::read(&self.paths.root, read_small)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::page_size;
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
                ..Paths::default()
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
                ..Paths::default()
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

    fn pid_stat(name: &str, ticks: u64, rss_pages: u64) -> String {
        // pid (name) state ppid ... utime(14) stime(15) ... rss(24)
        format!(
            "1 ({name}) S 1 1 1 0 -1 0 0 0 0 0 {ticks} 0 0 0 20 0 1 0 100 1000 {rss_pages} 18446744073709551615"
        )
    }

    #[test]
    fn top_processes_by_cpu_and_memory() {
        let root = fixture("procs");
        write(&root, "proc/10/stat", &pid_stat("busy", 1_000, 50));
        write(&root, "proc/11/stat", &pid_stat("big", 100, 5_000));
        write(&root, "proc/12/stat", &pid_stat("idle", 5, 10));
        // not processes: ignored
        write(&root, "proc/self/stat", &pid_stat("nope", 1, 1));
        let mut s = LinuxSource::new(
            Paths {
                root: root.clone(),
                disk: "/".into(),
                ..Paths::default()
            },
            Box::new(Table(vec![])),
        );
        s.begin(10_000);
        let first = s.top_processes().unwrap();
        assert_eq!(first.total, 3);
        assert!(first.by_cpu.is_empty(), "CPU needs a second sample");
        assert_eq!(first.by_mem[0].name, "big");
        assert_eq!(first.by_mem[0].rss_bytes, 5_000 * page_size());
        // 2 s later: busy used 150 ticks (1.5 s) = 75 % of a core
        write(&root, "proc/10/stat", &pid_stat("busy", 1_150, 50));
        write(&root, "proc/12/stat", &pid_stat("idle", 5, 10));
        s.begin(12_000);
        let second = s.top_processes().unwrap();
        assert_eq!(second.by_cpu.len(), 1, "only processes that used CPU");
        assert_eq!(second.by_cpu[0].name, "busy");
        assert!((second.by_cpu[0].cpu_pct - 75.0).abs() < 0.01);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn newest_sea_backup_only() {
        let root = fixture("backup");
        assert_eq!(
            LinuxSource::new(
                Paths {
                    root: root.clone(),
                    disk: "/".into(),
                    ..Paths::default()
                },
                Box::new(Table(vec![]))
            )
            .backup(),
            None,
            "no folder: not available, not 'never'"
        );
        write(&root, "var/backups/flynnos/readme.txt", "x");
        let mut s = LinuxSource::new(
            Paths {
                root: root.clone(),
                disk: "/".into(),
                ..Paths::default()
            },
            Box::new(Table(vec![])),
        );
        let b = s.backup().unwrap();
        assert_eq!((b.date, b.modified_ms), (None, None), "a folder with none");
        write(&root, "var/backups/flynnos/sea-2026-12-03.flynnosx", "old");
        write(&root, "var/backups/flynnos/sea-2026-12-05.flynnosx", "new");
        write(
            &root,
            "var/backups/flynnos/sea-2026-12-09.flynnosx.part",
            "x",
        );
        write(&root, "var/backups/flynnos/other-2027-01-01.flynnosx", "x");
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            "/etc/hostname",
            root.join("var/backups/flynnos/sea-2026-12-08.flynnosx"),
        )
        .unwrap();
        let b = s.backup().unwrap();
        assert_eq!(b.date.as_deref(), Some("2026-12-05"), "no link, no partial");
        assert!(b.modified_ms.is_some_and(|m| m > 0));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn pending_updates_arrive_from_the_dry_run_thread() {
        let root = fixture("apt");
        let runner = Table(vec![(
            "apt-get",
            "Reading package lists...\nInst libfoo [1.0] (1.1 Debian:stable)\nInst bar (2 Debian:stable)\nConf bar (2)\n",
        )]);
        let mut s = LinuxSource::new(
            Paths {
                root: root.clone(),
                disk: "/".into(),
                ..Paths::default()
            },
            Box::new(runner),
        );
        // the first call starts the run; the answer is picked up by a later
        // call as soon as the thread is done, with no hour to wait
        let mut got = s.updates();
        for _ in 0..200 {
            if got.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            got = s.updates();
        }
        assert_eq!(got, Some(2));
        assert_eq!(s.updates(), Some(2), "and it stays, without a new run");
        let mut none = LinuxSource::new(
            Paths {
                root: root.clone(),
                disk: "/".into(),
                ..Paths::default()
            },
            Box::new(Table(vec![])),
        );
        for _ in 0..50 {
            assert_eq!(none.updates(), None, "no apt-get here");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            none.apt.lock().unwrap().missing,
            "and it is not asked again"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn missing_everything_is_none_not_a_panic() {
        let root = std::env::temp_dir().join(format!("recognizer-empty-{}", std::process::id()));
        let mut s = LinuxSource::new(
            Paths {
                root,
                disk: "/no/such/fs".into(),
                ..Paths::default()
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

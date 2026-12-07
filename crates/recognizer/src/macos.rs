//! macOS (the dev Macs): a conservative subset through fixed commands
//! by absolute path (`/usr/sbin/sysctl`, `/usr/bin/vm_stat`, `/usr/bin/sw_vers`)
//! and statvfs on the data volume. No new dependency and no
//! Mach FFI. CPU busy time, temperature, Pi flags, network links, failed
//! units and clock sync are not collected here and report None; load average
//! stands in for CPU.

use crate::model::{CpuTimes, Disk, Memory, NetIf, OsInfo, TopProcs};
use crate::parse;
use crate::source::{Cmd, Runner, Source, disk_usage};
use crate::throttle::Throttle;

/// The volume that holds the user's data on macOS (the root volume is the
/// sealed, read-only system snapshot, so its usage says little).
pub const DATA_VOLUME: &str = "/System/Volumes/Data";

pub struct MacSource {
    disk: String,
    runner: Box<dyn Runner>,
    memsize: Cmd,
    vm_stat: Cmd,
    boottime: Cmd,
    loadavg: Cmd,
    sw_vers: Cmd,
    osrelease: Cmd,
    ps: Cmd,
    /// Set by `begin`: the wall clock of the tick, for uptime.
    now_ms: u64,
}

const SYSCTL: &[&str] = &["/usr/sbin/sysctl"];

impl MacSource {
    pub fn new(disk: &str, runner: Box<dyn Runner>) -> Self {
        MacSource {
            disk: disk.into(),
            runner,
            memsize: Cmd::new(SYSCTL, &["-n", "hw.memsize"]),
            vm_stat: Cmd::new(&["/usr/bin/vm_stat"], &[]),
            boottime: Cmd::new(SYSCTL, &["-n", "kern.boottime"]),
            loadavg: Cmd::new(SYSCTL, &["-n", "vm.loadavg"]),
            sw_vers: Cmd::new(&["/usr/bin/sw_vers"], &["-productVersion"]),
            osrelease: Cmd::new(SYSCTL, &["-n", "kern.osrelease"]),
            ps: Cmd::new(&["/bin/ps"], &["-Ao", "pcpu=,rss=,comm="]),
            now_ms: 0,
        }
    }
}

impl Source for MacSource {
    fn kind(&self) -> &'static str {
        "macos"
    }

    fn begin(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
    }

    fn cpu_times(&mut self) -> Option<CpuTimes> {
        None
    }

    /// `ps` gives each process's recent CPU share and resident size.
    fn top_processes(&mut self) -> Option<TopProcs> {
        let rows = parse::mac_ps(&self.ps.run(&*self.runner)?);
        (!rows.is_empty()).then(|| parse::top_procs(rows, true))
    }

    fn load(&mut self) -> Option<[f64; 3]> {
        parse::loadavg(&self.loadavg.run(&*self.runner)?)
    }

    fn memory(&mut self) -> Option<Memory> {
        let total = self.memsize.run(&*self.runner)?;
        let vm = self.vm_stat.run(&*self.runner)?;
        parse::mac_memory(&vm, &total)
    }

    /// The data volume, or `/` on a system without one.
    fn disk(&mut self) -> Option<Disk> {
        disk_usage(&self.disk).or_else(|| disk_usage("/"))
    }

    fn temp_c(&mut self) -> Option<f64> {
        None
    }

    fn power(&mut self) -> Option<Throttle> {
        None
    }

    fn uptime_s(&mut self) -> Option<u64> {
        let boot = parse::mac_boottime(&self.boottime.run(&*self.runner)?)?;
        (self.now_ms / 1000).checked_sub(boot)
    }

    fn os(&mut self) -> Option<OsInfo> {
        let name = self
            .sw_vers
            .run(&*self.runner)
            .map(|v| format!("macOS {}", v.trim()));
        let kernel = self
            .osrelease
            .run(&*self.runner)
            .map(|v| format!("Darwin {}", v.trim()));
        Some(OsInfo {
            name,
            kernel,
            arch: std::env::consts::ARCH.into(),
        })
    }

    fn net(&mut self) -> Option<Vec<NetIf>> {
        None
    }

    fn failed_units(&mut self) -> Option<Vec<String>> {
        None
    }

    fn clock_synced(&mut self) -> Option<bool> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{RunError, base_name};

    struct Mac;
    impl Runner for Mac {
        fn run(&self, program: &str, args: &[&str]) -> Result<String, RunError> {
            let out = match (base_name(program), args.last().copied()) {
                ("sysctl", Some("hw.memsize")) => "17179869184\n",
                ("sysctl", Some("kern.boottime")) => "{ sec = 1000000, usec = 0 } Mon\n",
                ("sysctl", Some("vm.loadavg")) => "{ 2.00 1.50 1.00 }\n",
                ("sysctl", Some("kern.osrelease")) => "25.1.0\n",
                ("sw_vers", _) => "26.1\n",
                ("vm_stat", _) => {
                    "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free: 100000.\nPages inactive: 0.\n"
                }
                _ => return Err(RunError::NotFound),
            };
            Ok(out.into())
        }
    }

    #[test]
    fn subset_from_commands() {
        let mut s = MacSource::new("/no/such/volume", Box::new(Mac));
        s.begin(1_003_600_000);
        assert_eq!(s.uptime_s(), Some(3600));
        assert_eq!(s.load(), Some([2.0, 1.5, 1.0]));
        let m = s.memory().unwrap();
        assert_eq!(m.used_bytes, 17_179_869_184 - 100_000 * 16384);
        let os = s.os().unwrap();
        assert_eq!(os.name.as_deref(), Some("macOS 26.1"));
        assert_eq!(os.kernel.as_deref(), Some("Darwin 25.1.0"));
        assert_eq!(s.cpu_times(), None);
        assert_eq!(s.power(), None);
        assert_eq!(s.temp_c(), None);
        // The data volume is missing here: falls back to "/".
        #[cfg(unix)]
        assert_eq!(s.disk().unwrap().path, "/");
    }
}

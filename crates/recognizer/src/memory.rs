//! This process's own memory (FT-1913): what `/proc` says about it, and what
//! the C allocator says about its heap. It needs no cgroup, so it works on a
//! machine whose memory controller is off. A value that was not read is
//! `None`, never zero.

use serde_json::{Value, json};
use std::path::Path;

/// Sizes in bytes from `/proc/self/status` and `/proc/self/smaps_rollup`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessMemory {
    pub resident: Option<u64>,
    /// The highest `resident` has been since the process started.
    pub peak_resident: Option<u64>,
    /// Heap, stacks and other memory no file stands behind.
    pub anon: Option<u64>,
    /// The program and other mapped files.
    pub file: Option<u64>,
    pub shmem: Option<u64>,
    pub swap: Option<u64>,
    /// Resident memory shared with others counted by share (`Pss`).
    pub proportional: Option<u64>,
    pub private_dirty: Option<u64>,
    pub threads: Option<u64>,
}

/// The number on the `name:` line of a `/proc` status file, as written.
fn field(text: &str, name: &str) -> Option<u64> {
    text.lines().find_map(|l| {
        let rest = l.strip_prefix(name)?.strip_prefix(':')?;
        rest.split_whitespace().next()?.parse().ok()
    })
}

impl ProcessMemory {
    /// Read them under `root` (`/` on a real machine). `None` when there is
    /// no `proc/self/status` with a memory line.
    pub(crate) fn read(
        root: &Path,
        read: impl Fn(&Path) -> Option<String>,
    ) -> Option<ProcessMemory> {
        let status = read(&root.join("proc/self/status"))?;
        let rollup = read(&root.join("proc/self/smaps_rollup")).unwrap_or_default();
        // both files count in KiB
        let kib = |t: &str, n: &str| field(t, n).map(|v| v.saturating_mul(1024));
        let m = ProcessMemory {
            resident: Some(kib(&status, "VmRSS")?),
            peak_resident: kib(&status, "VmHWM"),
            anon: kib(&status, "RssAnon"),
            file: kib(&status, "RssFile"),
            shmem: kib(&status, "RssShmem"),
            swap: kib(&status, "VmSwap"),
            proportional: kib(&rollup, "Pss"),
            private_dirty: kib(&rollup, "Private_Dirty"),
            threads: field(&status, "Threads"),
        };
        Some(m)
    }

    /// This process, on this machine. `None` where there is no `/proc`.
    pub fn of_this_process() -> Option<ProcessMemory> {
        ProcessMemory::read(Path::new("/"), |p| std::fs::read_to_string(p).ok())
    }

    pub fn json(&self) -> Value {
        json!({
            "resident_bytes": self.resident,
            "peak_resident_bytes": self.peak_resident,
            "anon_bytes": self.anon,
            "file_bytes": self.file,
            "shmem_bytes": self.shmem,
            "swap_bytes": self.swap,
            "proportional_bytes": self.proportional,
            "private_dirty_bytes": self.private_dirty,
            "threads": self.threads,
        })
    }
}

/// The names of this process's threads (`/proc/self/task/*/comm`). `None`
/// where there is no `/proc`.
pub fn thread_names() -> Option<Vec<String>> {
    let tasks = std::fs::read_dir("/proc/self/task").ok()?;
    Some(
        tasks
            .filter_map(|t| std::fs::read_to_string(t.ok()?.path().join("comm")).ok())
            .map(|n| n.trim_end().to_owned())
            .collect(),
    )
}

/// What glibc's allocator holds, over all its arenas (`mallinfo2`): bytes
/// taken from the system, in use, free but kept, and in separate mappings.
/// `None` with another C library. It takes each arena's lock once.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[allow(unsafe_code)]
pub fn allocator() -> Option<Value> {
    // SAFETY: mallinfo2 takes nothing and returns a struct by value.
    let m = unsafe { libc::mallinfo2() };
    Some(json!({
        "arena_bytes": m.arena,
        "in_use_bytes": m.uordblks,
        "free_kept_bytes": m.fordblks,
        "mapped_bytes": m.hblkhd,
    }))
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn allocator() -> Option<Value> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = "Name:\texample\nVmPeak:\t 9000 kB\nVmHWM:\t    700 kB\n\
        VmRSS:\t    600 kB\nRssAnon:\t    500 kB\nRssFile:\t    100 kB\nRssShmem:\t  0 kB\n\
        VmSwap:\t      4 kB\nThreads:\t7\n";

    #[test]
    fn reads_status_and_rollup_in_bytes() {
        let m = ProcessMemory::read(Path::new("/x"), |p| match p.to_str()? {
            "/x/proc/self/status" => Some(STATUS.into()),
            "/x/proc/self/smaps_rollup" => {
                Some("Rss:  600 kB\nPss:  550 kB\nPrivate_Dirty:  480 kB\n".into())
            }
            _ => None,
        })
        .unwrap();
        assert_eq!(m.resident, Some(600 * 1024));
        assert_eq!(m.peak_resident, Some(700 * 1024));
        assert_eq!(m.anon, Some(500 * 1024));
        assert_eq!(m.file, Some(100 * 1024));
        assert_eq!(m.shmem, Some(0));
        assert_eq!(m.swap, Some(4096));
        assert_eq!(m.proportional, Some(550 * 1024));
        assert_eq!(m.private_dirty, Some(480 * 1024));
        assert_eq!(m.threads, Some(7));
    }

    #[test]
    fn what_was_not_read_is_null() {
        let m = ProcessMemory::read(Path::new("/x"), |p| {
            p.ends_with("status").then(|| "VmRSS: 8 kB\n".into())
        })
        .unwrap();
        let j = m.json();
        assert_eq!(j["resident_bytes"], 8192);
        assert!(j["swap_bytes"].is_null() && j["proportional_bytes"].is_null());
        assert!(ProcessMemory::read(Path::new("/x"), |_| None).is_none());
    }
}

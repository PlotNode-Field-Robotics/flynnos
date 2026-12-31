//! Has glibc's allocator give freed memory back to the system (FT-1913).
//!
//! glibc keeps what a program frees, and does not hand a page inside its heap
//! back by itself: after half of many small blocks are freed, the process
//! stays as large as before. Two things change that, and both are done here:
//!
//! - `malloc_trim(0)`, now and then ([`trim_periodically`]): it releases every
//!   page that is wholly free, in every arena. Without it nothing measured was
//!   given back, whatever else was set.
//! - at most [`ARENAS`] arenas, so what one thread freed is used again by
//!   another before new pages are taken. By default glibc may make eight per
//!   core.
//!
//! A page that still holds one live block is not released by either. The
//! `M_MMAP_THRESHOLD` and `M_TRIM_THRESHOLD` settings are left alone: they
//! touch only large blocks and the top of the heap, and in the measurements
//! they left more resident, not less.
//!
//! It costs CPU: threads wait for each other more with two arenas, a trim
//! holds each arena's lock while it works, and released pages are faulted in
//! again when reused. `examples/alloc_churn.rs` measures it.
//!
//! Done in the program, not in the service file, so an update brings it to a
//! machine that was installed before.
//!
//! The trim can be switched off and its interval set (`[memory]` in
//! `flynnosd.toml`); the arena cap stays. Each trim is measured: the figures
//! of the last one are kept ([`last_trim`], shown by `get @system`), and the
//! caller is told about the first and about later ones only when resident
//! memory has moved by [`NOTABLE`] since the last it was told about.

use serde_json::{Value, json};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The most arenas the allocator may make.
pub const ARENAS: i32 = 2;
/// The first trim, after start-up's passing copies are freed.
pub const FIRST_TRIM: Duration = Duration::from_secs(60);
/// A change of resident memory worth another log line. Above the few MiB a
/// quiet service wobbles by, and small beside the hundreds it holds, so a
/// steady service says nothing and a real gain or loss is seen.
pub const NOTABLE: u64 = 16 * 1024 * 1024;

/// The environment variables by which someone may have chosen the arenas. Then
/// they are left as chosen.
const ARENA_MAX: &str = "MALLOC_ARENA_MAX";
const TUNABLES: &str = "GLIBC_TUNABLES";

/// What [`keep_memory_small`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The arenas are capped.
    Set,
    /// This variable is set in the environment, so nothing was changed.
    Environment(&'static str),
    /// glibc refused the setting.
    Refused,
    /// Another C library: there is nothing to set.
    Unsupported,
}

/// Whether a `GLIBC_TUNABLES` value (`name=value:name=value`) sets the number
/// of arenas. Any other tunable says nothing about them.
fn tunables_set_arenas(value: &str) -> bool {
    value.split(':').any(|t| {
        t.split_once('=').is_some_and(|(name, v)| {
            name == "glibc.malloc.arena_max"
                && v != "0"
                && v.starts_with(|c: char| c.is_ascii_digit())
        })
    })
}

fn set_by_operator(var: impl Fn(&str) -> Option<String>) -> Option<&'static str> {
    if var(ARENA_MAX).is_some() {
        return Some(ARENA_MAX);
    }
    var(TUNABLES)
        .is_some_and(|v| tunables_set_arenas(&v))
        .then_some(TUNABLES)
}

/// Cap the arenas. Call it first in `main`, before any thread exists. Anything
/// but success is said on stderr.
pub fn keep_memory_small() -> Outcome {
    let out =
        match set_by_operator(|v| std::env::var_os(v).map(|x| x.to_string_lossy().into_owned())) {
            Some(var) => Outcome::Environment(var),
            None => cap_arenas(),
        };
    match out {
        Outcome::Environment(var) => {
            eprintln!("allocator: arenas not capped, {var} is set in the environment");
        }
        Outcome::Refused => {
            eprintln!("allocator: ERROR: glibc refused M_ARENA_MAX={ARENAS}; arenas not capped");
        }
        Outcome::Set | Outcome::Unsupported => {}
    }
    out
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[allow(unsafe_code)]
fn cap_arenas() -> Outcome {
    // SAFETY: mallopt takes two ints; it returns 1 when it took the value.
    match unsafe { libc::mallopt(libc::M_ARENA_MAX, ARENAS) } {
        1 => Outcome::Set,
        _ => Outcome::Refused,
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn cap_arenas() -> Outcome {
    Outcome::Unsupported
}

/// Release the free pages of every arena to the system now. `true` when glibc
/// says some were released.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[allow(unsafe_code)]
pub fn give_back() -> bool {
    // SAFETY: malloc_trim takes the bytes to keep at the top of the heap and
    // is safe to call from any thread.
    unsafe { libc::malloc_trim(0) == 1 }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn give_back() -> bool {
    false
}

/// The process's resident memory, from `/proc/self/status`, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resident {
    /// `VmRSS`: everything resident.
    pub total: u64,
    /// `RssAnon`: the part that is not backed by a file, which holds the heap.
    pub anon: Option<u64>,
}

impl Resident {
    fn parse(status: &str) -> Option<Resident> {
        let bytes = |name: &str| {
            let rest = status.lines().find_map(|l| l.strip_prefix(name))?;
            let kib: u64 = rest.trim().strip_suffix("kB")?.trim().parse().ok()?;
            kib.checked_mul(1024)
        };
        Some(Resident {
            total: bytes("VmRSS:")?,
            anon: bytes("RssAnon:"),
        })
    }

    fn read() -> Option<Resident> {
        Resident::parse(&std::fs::read_to_string("/proc/self/status").ok()?)
    }
}

/// One trim as measured. A figure that was not read is `None`, never zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trim {
    /// When it ended, epoch milliseconds.
    pub at_ms: u64,
    pub before: Option<Resident>,
    pub after: Option<Resident>,
    /// How long [`give_back`] took, in milliseconds.
    pub ms: u64,
}

impl Trim {
    /// [`give_back`], with what was resident before and after.
    fn measure() -> Trim {
        let before = Resident::read();
        let start = Instant::now();
        give_back();
        let ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        let after = Resident::read();
        let at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        Trim {
            at_ms,
            before,
            after,
            ms,
        }
    }

    /// The `last_trim` block of `@system`.
    pub(crate) fn json(&self) -> Value {
        json!({
            "at_ms": self.at_ms,
            "before_bytes": self.before.map(|r| r.total),
            "after_bytes": self.after.map(|r| r.total),
            "anon_before_bytes": self.before.and_then(|r| r.anon),
            "anon_after_bytes": self.after.and_then(|r| r.anon),
            "ms": self.ms,
        })
    }
}

static LAST: Mutex<Option<Trim>> = Mutex::new(None);

/// The last periodic trim of this process. `None` before the first one, and
/// where none are made.
pub fn last_trim() -> Option<Trim> {
    *LAST.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a trim is worth telling: the first one (`told` is `None`), and then
/// one that left resident memory [`NOTABLE`] away from what was last told.
/// Measured against the last told, not the last trim, so slow growth is seen
/// and the same rise and fall every few minutes is not.
fn notable(told: Option<Option<u64>>, now: Option<u64>) -> bool {
    match (told, now) {
        (None, _) => true,
        (Some(Some(then)), Some(now)) => then.abs_diff(now) >= NOTABLE,
        (Some(then), now) => then.is_none() && now.is_some(),
    }
}

/// Call [`give_back`] on a thread of its own, after [`FIRST_TRIM`] and then
/// every `every`, for as long as the process lives. For a service. `tell` gets
/// the first trim and then each one that changed something ([`notable`]).
/// Nothing is started under another C library, where a trim does nothing.
///
/// # Errors
///
/// The thread cannot be started.
pub fn trim_periodically(
    every: Duration,
    tell: impl Fn(&Trim) + Send + 'static,
) -> std::io::Result<()> {
    if !cfg!(all(target_os = "linux", target_env = "gnu")) {
        return Ok(());
    }
    std::thread::Builder::new()
        .name("mem-trim".into())
        .spawn(move || {
            std::thread::sleep(FIRST_TRIM);
            let mut told = None;
            loop {
                let trim = Trim::measure();
                *LAST.lock().unwrap_or_else(PoisonError::into_inner) = Some(trim);
                let now = trim.after.map(|r| r.total);
                if notable(told, now) {
                    tell(&trim);
                    told = Some(now);
                }
                std::thread::sleep(every);
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regression_ft_1913_the_arena_cap_is_taken_by_glibc() {
        let env = |name: &'static str, value: &'static str| {
            set_by_operator(move |v| (v == name).then(|| value.to_string()))
        };
        assert_eq!(set_by_operator(|_| None), None);
        // the thresholds someone may have set do not stop the arena cap
        assert_eq!(env("MALLOC_TRIM_THRESHOLD_", "1"), None);
        assert_eq!(env(ARENA_MAX, "8"), Some(ARENA_MAX));
        assert_eq!(env(TUNABLES, "glibc.malloc.arena_max=4"), Some(TUNABLES));
        let want = if cfg!(all(target_os = "linux", target_env = "gnu")) {
            Outcome::Set
        } else {
            Outcome::Unsupported
        };
        assert_eq!(cap_arenas(), want);
    }

    #[test]
    fn regression_ft_1913_only_an_arena_tunable_stops_the_cap() {
        assert!(tunables_set_arenas("glibc.malloc.arena_max=1"));
        assert!(tunables_set_arenas(
            "glibc.pthread.rseq=0:glibc.malloc.arena_max=4"
        ));
        for other in [
            "",
            "glibc.pthread.rseq=0",
            "glibc.malloc.arena_test=2",
            "glibc.malloc.trim_threshold=131072:glibc.malloc.tcache_count=0",
            "glibc.malloc.arena_max",
            "glibc.malloc.arena_max=",
            "glibc.malloc.arena_max=0",
            "glibc.malloc.arena_max=many",
        ] {
            assert!(!tunables_set_arenas(other), "{other}");
        }
    }

    #[test]
    fn regression_ft_1913_a_trim_runs_and_is_measured() {
        // glibc says whether pages went back; off glibc there is nothing to do
        let released = give_back();
        if !cfg!(all(target_os = "linux", target_env = "gnu")) {
            assert!(!released);
        }
        let t = Trim::measure();
        assert!(t.at_ms > 0);
        if cfg!(target_os = "linux") {
            assert!(t.before.is_some_and(|r| r.total > 0));
            assert!(t.after.is_some_and(|r| r.total > 0));
        }
        assert_eq!(t.json()["ms"], t.ms);
    }

    #[test]
    fn resident_memory_is_read_from_the_status_file() {
        let text = "Name:\tx\nVmRSS:\t    2048 kB\nRssAnon:\t    1024 kB\n";
        assert_eq!(
            Resident::parse(text),
            Some(Resident {
                total: 2 << 20,
                anon: Some(1 << 20),
            })
        );
        assert_eq!(
            Resident::parse("VmRSS:\t4 kB\n").map(|r| r.anon),
            Some(None)
        );
        assert_eq!(Resident::parse("Name:\tx\n"), None);
    }

    #[test]
    fn a_trim_is_told_first_and_then_only_on_a_real_change() {
        let mib = |n: u64| Some(n << 20);
        assert!(notable(None, mib(200)));
        assert!(notable(None, None));
        assert!(!notable(Some(mib(200)), mib(215)));
        assert!(notable(Some(mib(200)), mib(216)));
        assert!(notable(Some(mib(200)), mib(184)));
        assert!(!notable(Some(mib(200)), None));
        assert!(!notable(Some(None), None));
        assert!(notable(Some(None), mib(200)));
    }
}

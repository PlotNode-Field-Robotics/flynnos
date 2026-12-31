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

use std::time::Duration;

/// The most arenas the allocator may make.
pub const ARENAS: i32 = 2;
/// The first trim, after start-up's passing copies are freed.
pub const FIRST_TRIM: Duration = Duration::from_secs(60);
/// The time between later trims.
pub const TRIM_EVERY: Duration = Duration::from_secs(5 * 60);

/// Environment variables by which someone has already chosen the arenas. Then
/// they are left as chosen.
const OPERATOR: [&str; 2] = ["MALLOC_ARENA_MAX", "GLIBC_TUNABLES"];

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

fn set_by_operator(has: impl Fn(&str) -> bool) -> Option<&'static str> {
    OPERATOR.into_iter().find(|v| has(v))
}

/// Cap the arenas. Call it first in `main`, before any thread exists. Anything
/// but success is said on stderr.
pub fn keep_memory_small() -> Outcome {
    let out = match set_by_operator(|v| std::env::var_os(v).is_some()) {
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

/// Call [`give_back`] on a thread of its own, after [`FIRST_TRIM`] and then
/// every [`TRIM_EVERY`], for as long as the process lives. For a service. A
/// thread that cannot be started is said on stderr.
pub fn trim_periodically() {
    let started = std::thread::Builder::new()
        .name("mem-trim".into())
        .spawn(|| {
            std::thread::sleep(FIRST_TRIM);
            loop {
                give_back();
                std::thread::sleep(TRIM_EVERY);
            }
        });
    if let Err(e) = started {
        eprintln!("allocator: ERROR: no trim thread, freed memory stays resident: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regression_ft_1913_the_arena_cap_is_taken_by_glibc() {
        assert_eq!(set_by_operator(|_| false), None);
        // the thresholds someone may have set do not stop the arena cap
        assert_eq!(set_by_operator(|v| v == "MALLOC_TRIM_THRESHOLD_"), None);
        for var in OPERATOR {
            assert_eq!(set_by_operator(|v| v == var), Some(var));
        }
        let want = if cfg!(all(target_os = "linux", target_env = "gnu")) {
            Outcome::Set
        } else {
            Outcome::Unsupported
        };
        assert_eq!(cap_arenas(), want);
    }
}

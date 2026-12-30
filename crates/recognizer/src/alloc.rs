//! Tells glibc's allocator to give freed memory back (FT-1913).
//!
//! By default glibc may make eight arenas per core, each keeping what was
//! freed in it, and it raises the size from which a block gets its own
//! mapping as the program frees large blocks. With the service's 40 threads
//! that leaves hundreds of MB resident that nothing uses.
//!
//! This sets, before any thread is started:
//!
//! - at most [`ARENAS`] arenas,
//! - blocks of [`THRESHOLD`] bytes or more in mappings of their own, which go
//!   back to the system when freed (a fixed value also stops glibc raising it),
//! - the free top of the heap given back above [`THRESHOLD`] bytes.
//!
//! It costs CPU: threads wait for each other more with few arenas, and every
//! large block is mapped, faulted in and unmapped. `examples/alloc_churn.rs`
//! measures both sides.
//!
//! Done in the program, not in the service file, so an update brings it to a
//! machine that was installed before. A glibc variable already set in the
//! environment wins: then nothing is changed.

/// The most arenas the allocator may make.
pub const ARENAS: i32 = 2;
/// The mapping and trimming threshold, in bytes (glibc's own starting value).
pub const THRESHOLD: i32 = 128 * 1024;

/// Environment variables by which someone has already set the allocator.
const OPERATOR: [&str; 4] = [
    "MALLOC_ARENA_MAX",
    "MALLOC_MMAP_THRESHOLD_",
    "MALLOC_TRIM_THRESHOLD_",
    "GLIBC_TUNABLES",
];

fn set_by_operator(has: impl Fn(&str) -> bool) -> bool {
    OPERATOR.iter().any(|v| has(v))
}

/// Apply the settings. Call it first in `main`. `false` when nothing was
/// changed: another C library, or the environment already sets them.
pub fn keep_memory_small() -> bool {
    if set_by_operator(|v| std::env::var_os(v).is_some()) {
        return false;
    }
    apply()
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[allow(unsafe_code)]
fn apply() -> bool {
    [
        (libc::M_ARENA_MAX, ARENAS),
        (libc::M_MMAP_THRESHOLD, THRESHOLD),
        (libc::M_TRIM_THRESHOLD, THRESHOLD),
    ]
    .into_iter()
    // SAFETY: mallopt takes two ints; it returns 1 when it took the value.
    .all(|(what, value)| unsafe { libc::mallopt(what, value) } == 1)
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn apply() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regression_ft_1913_the_settings_are_taken_by_glibc() {
        assert!(!set_by_operator(|_| false));
        for var in OPERATOR {
            assert!(set_by_operator(|v| v == var), "{var}");
        }
        assert_eq!(apply(), cfg!(all(target_os = "linux", target_env = "gnu")));
    }
}

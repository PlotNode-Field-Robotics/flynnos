//! The worker's jail, applied by the worker to itself after it has opened
//! everything it needs (the blob on stdin, libpdfium) and closed every other
//! descriptor, and before it reads a single byte of the untrusted input.
//!
//! **Fail closed.** On Linux the worker refuses to run (exit 3) unless the
//! seccomp allow list is in force; on every other OS [`apply`] fails, so no
//! decoder runs unjailed (the macOS App Sandbox helper is not built yet).
//! The caller also refuses any answer whose jail report falls short
//! ([`Applied::meets_policy`]).
//!
//! Layers, on Linux:
//!
//! - **seccomp allow list** (the main wall; it needs no LSM, so it holds on
//!   a kernel without landlock, such as ARCADE's): reads and seeks on fd 0
//!   only, writes on fds 1 and 2 only, memory calls without `PROT_EXEC`
//!   (anonymous, or the blob mapped read-only and private),
//!   futex, signals to itself only, clocks, `getrandom`, exit. Everything
//!   else (every `open*`, `stat*`, socket, `clone`/`fork`, `exec`, `kill`
//!   of another process, `pidfd_*`, `ptrace`, `setsid`/`setpgid`, `unlink`,
//!   `rename`) returns `EPERM`. Applied to all threads (TSYNC).
//! - **landlock** (where the kernel has it, best effort, ABI up to 6): every
//!   file-system right handled and none granted, TCP bind/connect, and the
//!   signal and abstract-UNIX-socket scopes.
//! - **rlimits**: address space, CPU seconds, no core, no file writes
//!   (`RLIMIT_FSIZE` 0, `SIGXFSZ` ignored so a write fails with `EFBIG`),
//!   few descriptors.
//!
//! The separate user (a systemd unit with `DynamicUser=`, private network
//! and so on) is the next layer, in a later change.

use serde_json::{Value, json};

/// What the worker may use.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Address-space cap in bytes (Linux).
    pub mem_bytes: u64,
    /// CPU time cap in seconds (the kernel kills the worker past it).
    pub cpu_secs: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            mem_bytes: 768 * 1024 * 1024,
            cpu_secs: 20,
        }
    }
}

/// What was applied, for the report the worker sends back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    pub rlimits: bool,
    /// `full`, `partial`, `none` (kernel without landlock) or `off` (the
    /// debug-build test hook).
    pub landlock: &'static str,
    /// `allowlist` when the allow list is in force.
    pub seccomp: &'static str,
}

impl Applied {
    pub fn to_json(&self) -> Value {
        json!({"rlimits": self.rlimits, "landlock": self.landlock, "seccomp": self.seccomp})
    }

    /// The caller's policy: rlimits and the seccomp allow list, always.
    /// Landlock is a second layer and may be missing (ARCADE has none).
    pub fn meets_policy(report: &Value) -> bool {
        crate::validate::jail_ok(report)
    }
}

/// How the jail is applied.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    pub limits: Limits,
    /// Skip landlock, as on a kernel without it (honoured in debug builds
    /// only; the tests use it to prove the allow list holds alone).
    pub no_landlock: bool,
}

/// Apply every layer. An error means the worker must not go on.
#[cfg(all(target_os = "linux", feature = "worker"))]
pub fn apply(o: &Options) -> Result<Applied, String> {
    rlimits(&o.limits)?;
    let landlock = if o.no_landlock && cfg!(debug_assertions) {
        "off"
    } else {
        linux::landlock()?
    };
    linux::seccomp()?;
    Ok(Applied {
        rlimits: true,
        landlock,
        seccomp: "allowlist",
    })
}

/// Not Linux: refuse, until this OS has a sandbox of its own.
#[cfg(not(all(target_os = "linux", feature = "worker")))]
pub fn apply(_: &Options) -> Result<Applied, String> {
    Err("no sandbox for preview workers on this OS yet; previews are made on Linux".into())
}

/// Close every descriptor above stderr (before the jail, after pdfium is
/// loaded): the worker keeps only the blob, its answer and its errors.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub fn close_others() -> Result<(), String> {
    // SAFETY: close_range(3, ~0, 0) closes descriptors this process owns;
    // nothing in the worker holds one of them across this call.
    let r = unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) };
    if r == 0 {
        Ok(())
    } else {
        Err(format!("close_range: {}", std::io::Error::last_os_error()))
    }
}

#[cfg(not(target_os = "linux"))]
pub fn close_others() -> Result<(), String> {
    Ok(())
}

#[cfg(all(target_os = "linux", feature = "worker"))]
#[allow(unsafe_code)]
fn set(res: libc::__rlimit_resource_t, v: u64) -> Result<(), String> {
    let lim = libc::rlimit {
        rlim_cur: v as libc::rlim_t,
        rlim_max: v as libc::rlim_t,
    };
    // SAFETY: setrlimit reads one valid, initialised rlimit struct; it only
    // ever lowers this process's own limits here.
    if unsafe { libc::setrlimit(res, &lim) } == 0 {
        Ok(())
    } else {
        Err(format!(
            "setrlimit({res}) failed: {}",
            std::io::Error::last_os_error()
        ))
    }
}

#[cfg(all(target_os = "linux", feature = "worker"))]
#[allow(unsafe_code)]
fn rlimits(l: &Limits) -> Result<(), String> {
    // SAFETY: sets one signal's disposition to SIG_IGN; no handler runs and
    // the worker is single-threaded here.
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
    }
    set(libc::RLIMIT_CORE, 0)?;
    set(libc::RLIMIT_FSIZE, 0)?;
    set(libc::RLIMIT_CPU, l.cpu_secs.max(1))?;
    set(libc::RLIMIT_NOFILE, 16)?;
    set(libc::RLIMIT_AS, l.mem_bytes)?;
    Ok(())
}

#[cfg(all(target_os = "linux", feature = "worker"))]
mod linux {
    use seccompiler::{
        SeccompAction, SeccompCmpArgLen as Len, SeccompCmpOp as Op, SeccompCondition as Cond,
        SeccompFilter, SeccompRule, TargetArch,
    };
    use std::collections::BTreeMap;

    pub(super) fn landlock() -> Result<&'static str, String> {
        use landlock::{
            ABI, Access, AccessFs, AccessNet, Ruleset, RulesetAttr, RulesetStatus, Scope,
        };
        let abi = ABI::V6;
        let st = Ruleset::default()
            .handle_access(AccessFs::from_all(abi))
            .and_then(|r| r.handle_access(AccessNet::from_all(abi)))
            .and_then(|r| r.scope(Scope::from_all(abi)))
            .and_then(|r| r.create())
            .and_then(|r| r.restrict_self())
            .map_err(|e| format!("landlock: {e}"))?;
        Ok(match st.ruleset {
            RulesetStatus::FullyEnforced => "full",
            RulesetStatus::PartiallyEnforced => "partial",
            RulesetStatus::NotEnforced => "none",
        })
    }

    fn arg_eq(i: u8, v: u64) -> Cond {
        Cond::new(i, Len::Qword, Op::Eq, v).expect("valid condition")
    }

    fn no_exec(i: u8) -> Cond {
        Cond::new(i, Len::Qword, Op::MaskedEq(libc::PROT_EXEC as u64), 0).expect("valid condition")
    }

    fn when(conds: Vec<Cond>) -> SeccompRule {
        SeccompRule::new(conds).expect("valid rule")
    }

    /// The allow list. A call with an empty rule list is allowed with any
    /// arguments; the others only when one of their rules matches.
    pub(super) fn rules() -> BTreeMap<i64, Vec<SeccompRule>> {
        let me = u64::from(std::process::id());
        let mut m: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
        // the blob is fd 0; the answer fd 1, errors fd 2
        for n in [libc::SYS_read, libc::SYS_pread64, libc::SYS_lseek] {
            m.insert(n, vec![when(vec![arg_eq(0, 0)])]);
        }
        for n in [libc::SYS_write, libc::SYS_writev] {
            m.insert(n, vec![when(vec![arg_eq(0, 1)]), when(vec![arg_eq(0, 2)])]);
        }
        // memory, never executable
        // anonymous memory, never executable; a mapping of the blob (fd 0)
        // only read-only and private
        let anon = Cond::new(
            3,
            Len::Dword,
            Op::MaskedEq(libc::MAP_ANONYMOUS as u64),
            libc::MAP_ANONYMOUS as u64,
        )
        .expect("valid condition");
        let blob_fd = Cond::new(4, Len::Dword, Op::Eq, 0).expect("valid condition");
        let read_only = Cond::new(
            2,
            Len::Qword,
            Op::MaskedEq((libc::PROT_WRITE | libc::PROT_EXEC) as u64),
            0,
        )
        .expect("valid condition");
        let private = Cond::new(3, Len::Dword, Op::MaskedEq(libc::MAP_SHARED as u64), 0)
            .expect("valid condition");
        m.insert(
            libc::SYS_mmap,
            vec![
                when(vec![anon, no_exec(2)]),
                when(vec![blob_fd, read_only, private]),
            ],
        );
        m.insert(libc::SYS_mprotect, vec![when(vec![no_exec(2)])]);
        // signals only to itself (an abort raises SIGABRT on itself)
        m.insert(libc::SYS_kill, vec![when(vec![arg_eq(0, me)])]);
        m.insert(libc::SYS_tgkill, vec![when(vec![arg_eq(0, me)])]);
        for n in [
            libc::SYS_close,
            libc::SYS_munmap,
            libc::SYS_mremap,
            libc::SYS_brk,
            libc::SYS_madvise,
            libc::SYS_futex,
            libc::SYS_rt_sigaction,
            libc::SYS_rt_sigprocmask,
            libc::SYS_rt_sigreturn,
            libc::SYS_sigaltstack,
            libc::SYS_getrandom,
            libc::SYS_clock_gettime,
            libc::SYS_clock_getres,
            libc::SYS_gettimeofday,
            libc::SYS_clock_nanosleep,
            libc::SYS_nanosleep,
            libc::SYS_sched_yield,
            libc::SYS_getpid,
            libc::SYS_gettid,
            libc::SYS_exit,
            libc::SYS_exit_group,
        ] {
            m.insert(n, Vec::new());
        }
        m
    }

    pub(super) fn seccomp() -> Result<(), String> {
        let arch =
            TargetArch::try_from(std::env::consts::ARCH).map_err(|e| format!("seccomp: {e:?}"))?;
        let filter = SeccompFilter::new(
            rules(),
            SeccompAction::Errno(libc::EPERM as u32),
            SeccompAction::Allow,
            arch,
        )
        .map_err(|e| format!("seccomp: {e}"))?;
        let prog: seccompiler::BpfProgram =
            filter.try_into().map_err(|e| format!("seccomp: {e:?}"))?;
        // sets no_new_privs, then the filter on every thread (TSYNC)
        seccompiler::apply_filter_all_threads(&prog).map_err(|e| format!("seccomp: {e}"))
    }
}

//! The worker's jail, applied by the worker to itself after it has opened
//! everything it needs (the blob on stdin, libpdfium) and before it reads a
//! single byte of the untrusted input.
//!
//! - **rlimits** (Unix): address space (Linux; macOS does not enforce it),
//!   CPU seconds, no core dumps, no file writes (`RLIMIT_FSIZE` 0), few
//!   open files.
//! - **landlock** (Linux 5.13+): every file-system access right is handled
//!   and none is granted, so no path can be opened, read, written or listed;
//!   on kernels with landlock ABI 4, TCP bind and connect are denied too.
//!   Best effort: an older kernel enforces what it can and the report says
//!   so.
//! - **seccomp** (Linux): sockets, exec, ptrace and the other calls a
//!   decoder never needs return `EPERM`. This is the "no network" guarantee
//!   on every Linux kernel, with or without landlock.
//!
//! macOS has rlimits only here; the App Sandbox / XPC helper the viewer
//! research names is PORTAL's job (docs/research/viewer/viewer.md §4).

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
    /// `full`, `partial`, `none` (kernel without landlock) or `unsupported`
    /// (not Linux).
    pub landlock: &'static str,
    pub seccomp: bool,
}

impl Applied {
    pub fn to_json(&self) -> Value {
        json!({"rlimits": self.rlimits, "landlock": self.landlock, "seccomp": self.seccomp})
    }
}

/// Apply every layer available on this OS. An error means the worker must
/// not go on (a layer that should have worked failed).
pub fn apply(l: &Limits) -> Result<Applied, String> {
    let mut a = Applied {
        rlimits: false,
        landlock: "unsupported",
        seccomp: false,
    };
    #[cfg(unix)]
    {
        rlimits(l)?;
        a.rlimits = true;
    }
    #[cfg(target_os = "linux")]
    {
        a.landlock = linux::landlock()?;
        linux::seccomp()?;
        a.seccomp = true;
    }
    let _ = l;
    Ok(a)
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn set(res: libc::c_int, v: u64) -> Result<(), String> {
    let lim = libc::rlimit {
        rlim_cur: v as libc::rlim_t,
        rlim_max: v as libc::rlim_t,
    };
    // SAFETY: setrlimit reads one valid, initialised rlimit struct; it only
    // ever lowers this process's own limits here.
    let r = unsafe { libc::setrlimit(res as _, &lim) };
    if r == 0 {
        Ok(())
    } else {
        Err(format!(
            "setrlimit({res}) failed: {}",
            std::io::Error::last_os_error()
        ))
    }
}

/// A write past RLIMIT_FSIZE then fails with EFBIG instead of killing the
/// worker with SIGXFSZ (so a decoder that tries to write gets an error).
#[cfg(unix)]
#[allow(unsafe_code)]
fn ignore_sigxfsz() {
    // SAFETY: sets the disposition of one signal to SIG_IGN; no handler code
    // runs, and the worker is single-threaded at this point.
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
    }
}

#[cfg(unix)]
fn rlimits(l: &Limits) -> Result<(), String> {
    ignore_sigxfsz();
    set(libc::RLIMIT_CORE as _, 0)?;
    set(libc::RLIMIT_FSIZE as _, 0)?;
    set(libc::RLIMIT_CPU as _, l.cpu_secs.max(1))?;
    set(libc::RLIMIT_NOFILE as _, 64)?;
    // macOS accepts RLIMIT_AS but does not enforce it, and refuses values
    // below what is mapped already; there it is left alone.
    #[cfg(target_os = "linux")]
    set(libc::RLIMIT_AS as _, l.mem_bytes)?;
    Ok(())
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::BTreeMap;

    pub(super) fn landlock() -> Result<&'static str, String> {
        use landlock::{ABI, Access, AccessFs, AccessNet, Ruleset, RulesetAttr, RulesetStatus};
        let abi = ABI::V4;
        let st = Ruleset::default()
            .handle_access(AccessFs::from_all(abi))
            .and_then(|r| r.handle_access(AccessNet::from_all(abi)))
            .and_then(|r| r.create())
            .and_then(|r| r.restrict_self())
            .map_err(|e| format!("landlock: {e}"))?;
        Ok(match st.ruleset {
            RulesetStatus::FullyEnforced => "full",
            RulesetStatus::PartiallyEnforced => "partial",
            RulesetStatus::NotEnforced => "none",
        })
    }

    /// The calls refused with EPERM. Everything else is allowed: a deny
    /// list, because the decoders (and pdfium) need the usual memory,
    /// thread and I/O calls, which differ between libc versions.
    pub(super) const DENIED: &[i64] = &[
        libc::SYS_socket,
        libc::SYS_socketpair,
        libc::SYS_connect,
        libc::SYS_bind,
        libc::SYS_listen,
        libc::SYS_accept,
        libc::SYS_accept4,
        libc::SYS_sendto,
        libc::SYS_sendmsg,
        libc::SYS_sendmmsg,
        libc::SYS_recvfrom,
        libc::SYS_recvmsg,
        libc::SYS_recvmmsg,
        libc::SYS_execve,
        libc::SYS_execveat,
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_pivot_root,
        libc::SYS_chroot,
        libc::SYS_unshare,
        libc::SYS_setns,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        libc::SYS_userfaultfd,
        libc::SYS_init_module,
        libc::SYS_finit_module,
        libc::SYS_kexec_load,
        libc::SYS_reboot,
        libc::SYS_swapon,
        libc::SYS_swapoff,
        libc::SYS_io_uring_setup,
    ];

    pub(super) fn seccomp() -> Result<(), String> {
        use seccompiler::{BpfProgram, SeccompAction, SeccompFilter, TargetArch};
        let arch =
            TargetArch::try_from(std::env::consts::ARCH).map_err(|e| format!("seccomp: {e:?}"))?;
        let rules: BTreeMap<i64, Vec<seccompiler::SeccompRule>> =
            DENIED.iter().map(|n| (*n, Vec::new())).collect();
        let filter = SeccompFilter::new(
            rules,
            SeccompAction::Allow,
            SeccompAction::Errno(libc::EPERM as u32),
            arch,
        )
        .map_err(|e| format!("seccomp: {e}"))?;
        let prog: BpfProgram = filter.try_into().map_err(|e| format!("seccomp: {e:?}"))?;
        // also sets no_new_privs
        seccompiler::apply_filter(&prog).map_err(|e| format!("seccomp: {e}"))
    }
}

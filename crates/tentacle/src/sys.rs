//! The only `unsafe` in the Tentacle: `statvfs` for disk fill, `adjtimex`
//! (read only) for clock sync, and the
//! kernel's uevent netlink socket for udev. Each call is a plain libc
//! binding with its buffers owned here.

#![allow(unsafe_code)]

use std::ffi::CString;
use std::path::Path;

/// File system size and free space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FsStat {
    /// Total bytes.
    pub total: u64,
    /// Bytes free for unprivileged users.
    pub avail: u64,
    /// Bytes free in all.
    pub free: u64,
    /// Free inodes.
    pub inodes_free: u64,
}

/// `statvfs(2)` on a path.
#[cfg(unix)]
pub fn statvfs(path: &Path) -> Result<FsStat, String> {
    use std::os::unix::ffi::OsStrExt;
    let c =
        CString::new(path.as_os_str().as_bytes()).map_err(|_| "path has a NUL byte".to_string())?;
    // SAFETY: `st` is a plain C struct that statvfs fills in; zeroed is a
    // valid value for it, and `c` is a NUL-terminated string that outlives
    // the call.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c.as_ptr(), &raw mut st) };
    if rc != 0 {
        return Err(format!(
            "statvfs: {}",
            std::io::Error::last_os_error().kind()
        ));
    }
    #[allow(clippy::unnecessary_cast, clippy::useless_conversion)]
    let frsize = u64::from(st.f_frsize as u64).max(1);
    #[allow(clippy::unnecessary_cast)]
    Ok(FsStat {
        total: (st.f_blocks as u64).saturating_mul(frsize),
        avail: (st.f_bavail as u64).saturating_mul(frsize),
        free: (st.f_bfree as u64).saturating_mul(frsize),
        inodes_free: st.f_ffree as u64,
    })
}

/// `statvfs` is not available here.
#[cfg(not(unix))]
pub fn statvfs(_path: &Path) -> Result<FsStat, String> {
    Err("statvfs is not available on this system".into())
}

/// The kernel's uevent netlink socket (Linux only).
#[cfg(target_os = "linux")]
pub struct Uevents {
    fd: std::os::fd::OwnedFd,
}

#[cfg(target_os = "linux")]
impl Uevents {
    /// Open and bind to the kernel's uevent multicast group, with a read
    /// time limit so the caller can check its stop flag.
    pub fn open(timeout: std::time::Duration) -> Result<Uevents, String> {
        use std::os::fd::{FromRawFd, OwnedFd};
        // SAFETY: plain socket(2); the result is checked before use and
        // owned by OwnedFd from here on.
        let raw = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_DGRAM | libc::SOCK_CLOEXEC,
                libc::NETLINK_KOBJECT_UEVENT,
            )
        };
        if raw < 0 {
            return Err(format!(
                "netlink socket: {}",
                std::io::Error::last_os_error().kind()
            ));
        }
        // SAFETY: `raw` is a fresh, valid descriptor nobody else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        use std::os::fd::AsRawFd;
        // SAFETY: sockaddr_nl is plain data; zeroed is valid.
        let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        addr.nl_pid = 0;
        // Group 1: the kernel's own uevents (group 2 is udevd's re-broadcast).
        addr.nl_groups = 1;
        // SAFETY: `addr` lives across the call and its size is passed.
        let rc = unsafe {
            libc::bind(
                fd.as_raw_fd(),
                (&raw const addr).cast::<libc::sockaddr>(),
                std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
            )
        };
        if rc != 0 {
            return Err(format!(
                "netlink bind: {}",
                std::io::Error::last_os_error().kind()
            ));
        }
        let tv = libc::timeval {
            tv_sec: libc::time_t::try_from(timeout.as_secs()).unwrap_or(1),
            tv_usec: 0,
        };
        // SAFETY: `tv` lives across the call and its size is passed.
        let rc = unsafe {
            libc::setsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                (&raw const tv).cast::<libc::c_void>(),
                std::mem::size_of::<libc::timeval>() as libc::socklen_t,
            )
        };
        if rc != 0 {
            return Err(format!(
                "netlink timeout: {}",
                std::io::Error::last_os_error().kind()
            ));
        }
        Ok(Uevents { fd })
    }

    /// Receive one message into `buf`. `Ok(None)` on the read time limit.
    pub fn recv(&self, buf: &mut [u8]) -> Result<Option<usize>, String> {
        use std::os::fd::AsRawFd;
        // SAFETY: `buf` is valid for `buf.len()` bytes for the whole call.
        let n = unsafe {
            libc::recv(
                self.fd.as_raw_fd(),
                buf.as_mut_ptr().cast::<libc::c_void>(),
                buf.len(),
                0,
            )
        };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            return match e.kind() {
                std::io::ErrorKind::WouldBlock
                | std::io::ErrorKind::TimedOut
                | std::io::ErrorKind::Interrupted => Ok(None),
                // The kernel dropped messages for us (ENOBUFS); carry on.
                _ if e.raw_os_error() == Some(libc::ENOBUFS) => Ok(None),
                k => Err(format!("netlink recv: {k}")),
            };
        }
        Ok(Some(usize::try_from(n).unwrap_or(0)))
    }
}

/// The effective user id of this process (who owns the files it makes).
#[cfg(unix)]
pub fn euid() -> u32 {
    // SAFETY: geteuid(2) takes no arguments and always succeeds.
    unsafe { libc::geteuid() }
}

/// Is the kernel clock synchronized (`adjtimex(2)` read only, `modes` 0:
/// no `STA_UNSYNC`)? The same answer `timedatectl`'s NTPSynchronized gives,
/// without a D-Bus call that starts systemd-timedated (FT-838). None when
/// the call is refused (a seccomp clock filter) or off Linux.
#[cfg(target_os = "linux")]
pub fn kernel_clock_synced() -> Option<bool> {
    // SAFETY: `tx` is a plain C struct the kernel fills in; zeroed is valid
    // for it, and modes = 0 asks only to read, never to change the clock.
    let mut tx: libc::timex = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::adjtimex(&raw mut tx) };
    if rc < 0 {
        return None;
    }
    Some(rc != libc::TIME_ERROR && tx.status & libc::STA_UNSYNC == 0)
}

/// Not available off Linux.
#[cfg(not(target_os = "linux"))]
pub fn kernel_clock_synced() -> Option<bool> {
    None
}

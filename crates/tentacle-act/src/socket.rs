//! The connection the order arrives on (FT-815).
//!
//! Socket activation hands `tentacle-act` the accepted connection as stdin
//! and stdout. Two things keep one peer from tying it up:
//!
//! * [`peer_uid`] reads `SO_PEERCRED` on that connection, and only root and
//!   the Tentacle's own user ([`TENTACLE_USER`]) are served; anyone else in
//!   the `tentacle` group who connects is refused before anything is read;
//! * [`read_with_deadline`] reads the order with an overall deadline
//!   ([`READ_DEADLINE`]): a peer that connects and never finishes sending
//!   is refused, so it cannot hold one of the socket's two connections.
//!
//! When stdin is not a socket (someone ran the binary by hand), there is no
//! peer to check: the process then has only its caller's own rights.

use std::io::Read;
use std::time::Duration;

/// The user the Tentacle runs as (`User=tentacle` in its unit).
pub const TENTACLE_USER: &str = "tentacle";
/// The longest the whole order may take to arrive.
pub const READ_DEADLINE: Duration = Duration::from_secs(10);

/// The uid of `name` in `/etc/passwd`-style text.
pub fn uid_in_passwd(passwd: &str, name: &str) -> Option<u32> {
    passwd.lines().find_map(|l| {
        let mut f = l.split(':');
        if f.next()? != name {
            return None;
        }
        f.nth(1)?.trim().parse().ok()
    })
}

/// The Tentacle's uid on this system, from `/etc/passwd`.
pub fn tentacle_uid() -> Option<u32> {
    let text = std::fs::read_to_string("/etc/passwd").ok()?;
    uid_in_passwd(&text, TENTACLE_USER)
}

/// May a peer with this uid hand over an order? Root, or the Tentacle.
pub fn peer_allowed(peer: u32, tentacle: Option<u32>) -> bool {
    peer == 0 || Some(peer) == tentacle
}

/// The uid on the other end of `fd`, when it is a Unix socket; `Ok(None)`
/// when it is not a socket at all (a pipe or a file: run by hand).
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub fn peer_uid(fd: std::os::fd::BorrowedFd<'_>) -> Result<Option<u32>, String> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
    };
    let mut len = libc::socklen_t::try_from(std::mem::size_of::<libc::ucred>())
        .map_err(|_| "ucred size".to_string())?;
    // SAFETY: getsockopt writes at most `len` bytes into `cred`, a live,
    // properly sized and aligned `ucred`; `len` is updated in place. The
    // fd is borrowed, so it stays open for the call.
    let rc = unsafe {
        libc::getsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            std::ptr::addr_of_mut!(cred).cast(),
            &mut len,
        )
    };
    if rc != 0 {
        let e = std::io::Error::last_os_error();
        return if e.raw_os_error() == Some(libc::ENOTSOCK) {
            Ok(None)
        } else {
            Err(format!("cannot read the peer's credentials: {}", e.kind()))
        };
    }
    if usize::try_from(len).ok() != Some(std::mem::size_of::<libc::ucred>()) {
        return Err("cannot read the peer's credentials".into());
    }
    Ok(Some(cred.uid))
}

/// Other systems: no `SO_PEERCRED`; only `--dry-run` runs there anyway.
#[cfg(not(target_os = "linux"))]
pub fn peer_uid<T>(_fd: T) -> Result<Option<u32>, String> {
    Ok(None)
}

/// Read at most `max` bytes from `r` until it ends, giving up after
/// `deadline` in all. The read runs on its own thread; on a timeout that
/// thread is left blocked and goes when the process exits.
pub fn read_with_deadline<R: Read + Send + 'static>(
    r: R,
    max: u64,
    deadline: Duration,
) -> Result<Vec<u8>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("order-read".into())
        .spawn(move || {
            let mut b = Vec::new();
            let res = r.take(max).read_to_end(&mut b).map(|_| b);
            let _ = tx.send(res);
        })
        .map_err(|_| "cannot start the reader".to_string())?;
    match rx.recv_timeout(deadline) {
        Ok(Ok(b)) => Ok(b),
        Ok(Err(_)) => Err("cannot read stdin".into()),
        Err(_) => Err(format!(
            "the order did not arrive within {}s",
            deadline.as_secs()
        )),
    }
}

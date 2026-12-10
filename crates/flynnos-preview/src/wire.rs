//! The preview service's wire: a Unix stream socket, one request and one
//! answer per connection, each one JSON line. A `preview` request carries
//! the blob as an open, read-only file descriptor (`SCM_RIGHTS`), so the
//! service (another user) never opens a path of flynnosd's.
//!
//! ```text
//! -> {"v":1,"op":"hello"}
//! <- {"v":1,"pdfium_id":"…"|null,"deriver_version":3}
//! -> {"v":1,"op":"preview","media":"image/png"}   + fd
//! <- {"v":1,"result":{…},"jail":{…}}               (or result.kind "failed")
//! ```
//!
//! New ops (the viewer's page renders) are added as new `op` values; the
//! version stays 1 while every old op keeps its meaning.

#![allow(unsafe_code)]

use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;

/// Wire version.
pub const V: u64 = 1;
/// Longest request line.
pub const MAX_REQUEST: usize = 4096;

/// Send `line` (with its newline) and the descriptors (a request carries
/// one at most; more is for tests), in one `sendmsg`.
pub fn send(s: &UnixStream, line: &[u8], fds: &[RawFd]) -> io::Result<()> {
    let mut iov = libc::iovec {
        iov_base: line.as_ptr() as *mut libc::c_void,
        iov_len: line.len(),
    };
    // room for the ints, aligned as the kernel wants
    let bytes = std::mem::size_of_val(fds) as u32;
    let space = unsafe { libc::CMSG_SPACE(bytes) } as usize;
    let mut cbuf = vec![0u8; space];
    // SAFETY: msghdr is plain data; every pointer in it points at a live
    // local (iov, cbuf) for the duration of the sendmsg call.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    if !fds.is_empty() {
        msg.msg_control = cbuf.as_mut_ptr() as *mut libc::c_void;
        msg.msg_controllen = space as _;
        // SAFETY: msg_control points at `space` bytes, enough for one
        // header carrying the ints (CMSG_SPACE above).
        unsafe {
            let c = libc::CMSG_FIRSTHDR(&msg);
            (*c).cmsg_level = libc::SOL_SOCKET;
            (*c).cmsg_type = libc::SCM_RIGHTS;
            (*c).cmsg_len = libc::CMSG_LEN(bytes) as _;
            let d = libc::CMSG_DATA(c) as *mut RawFd;
            for (i, fd) in fds.iter().enumerate() {
                std::ptr::write_unaligned(d.add(i), *fd);
            }
        }
    }
    let mut sent = 0;
    while sent < line.len() {
        // SAFETY: as above; the descriptor travels with the first part only.
        let n = unsafe { libc::sendmsg(s.as_raw_fd(), &msg, 0) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        sent += n as usize;
        if sent < line.len() {
            // the rest, plainly
            (&*s).write_all(&line[sent..])?;
            break;
        }
    }
    Ok(())
}

/// What came with a request.
pub struct Request {
    pub line: Vec<u8>,
    /// The one descriptor sent, if any.
    pub fd: Option<OwnedFd>,
    /// More than one descriptor was sent (all were closed but the first,
    /// and the request must be refused).
    pub extra_fds: bool,
}

/// Read one request line (at most [`MAX_REQUEST`] bytes) and the descriptor
/// that came with it, by `deadline` at the latest. Extra descriptors are
/// closed and reported; truncated control data is an error.
pub fn recv(s: &UnixStream, deadline: std::time::Instant) -> io::Result<Request> {
    let mut buf = vec![0u8; MAX_REQUEST];
    let mut got = 0usize;
    let mut fd: Option<OwnedFd> = None;
    let mut extra_fds = false;
    let space = unsafe { libc::CMSG_SPACE((4 * std::mem::size_of::<RawFd>()) as u32) } as usize;
    while got < buf.len() && !buf[..got].contains(&b'\n') {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "request too slow"));
        }
        s.set_read_timeout(Some(left))?;
        let mut cbuf = vec![0u8; space];
        let mut iov = libc::iovec {
            iov_base: buf[got..].as_mut_ptr() as *mut libc::c_void,
            iov_len: buf.len() - got,
        };
        // SAFETY: as in `send`; buffers are live locals.
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cbuf.as_mut_ptr() as *mut libc::c_void;
        msg.msg_controllen = space as _;
        #[cfg(target_os = "linux")]
        let flags = libc::MSG_CMSG_CLOEXEC;
        #[cfg(not(target_os = "linux"))]
        let flags = 0;
        // SAFETY: recvmsg writes into the iov and control buffers only.
        let n = unsafe { libc::recvmsg(s.as_raw_fd(), &mut msg, flags) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if n == 0 {
            break;
        }
        got += n as usize;
        // SAFETY: walks the control messages the kernel just wrote, within
        // msg_controllen; each SCM_RIGHTS int is a descriptor now ours.
        unsafe {
            let mut c = libc::CMSG_FIRSTHDR(&msg);
            while !c.is_null() {
                if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                    let data = libc::CMSG_DATA(c) as *const RawFd;
                    let len = (*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                    for i in 0..len / std::mem::size_of::<RawFd>() {
                        let f = OwnedFd::from_raw_fd(std::ptr::read_unaligned(data.add(i)));
                        if fd.is_none() {
                            fd = Some(f);
                        } else {
                            // closed here, and the request refused
                            extra_fds = true;
                            drop(f);
                        }
                    }
                }
                c = libc::CMSG_NXTHDR(&msg, c);
            }
        }
        if msg.msg_flags & libc::MSG_CTRUNC != 0 {
            return Err(io::Error::other("too many descriptors sent"));
        }
    }
    let end = buf[..got]
        .iter()
        .position(|b| *b == b'\n')
        .ok_or_else(|| io::Error::other("request too long or not a line"))?;
    buf.truncate(end);
    Ok(Request {
        line: buf,
        fd,
        extra_fds,
    })
}

/// Read one answer line, at most `max` bytes, all of it by `deadline` (one
/// deadline for the whole answer, not a timeout per read).
pub fn read_answer(
    s: &UnixStream,
    max: usize,
    deadline: std::time::Instant,
) -> io::Result<Vec<u8>> {
    let mut b = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the answer took too long",
            ));
        }
        s.set_read_timeout(Some(left))?;
        let n = match (&*s).read(&mut chunk) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if n == 0 {
            break;
        }
        b.extend_from_slice(&chunk[..n]);
        if b.len() > max {
            return Err(io::Error::other(format!("answer over {max} bytes")));
        }
    }
    while b.last() == Some(&b'\n') {
        b.pop();
    }
    Ok(b)
}

//! A pseudo-terminal pair: the master end is ours (the fake slave reads and
//! writes it); the slave end is a device path that eg4-reader opens like a
//! serial port. Rust over libc, so no socat is needed.

use std::ffi::CStr;
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd};
use std::time::Duration;

pub struct Pty {
    pub master: File,
    /// Path of the slave end, for example `/dev/pts/3`.
    pub slave_path: String,
}

fn last(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

impl Pty {
    pub fn open() -> Result<Pty, String> {
        // SAFETY: plain libc calls on a descriptor we own; `ptsname` returns a
        // pointer into static storage that we copy at once (single-threaded use:
        // callers open their ptys one after another).
        unsafe {
            let fd = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
            if fd < 0 {
                return Err(last("posix_openpt"));
            }
            let master = File::from_raw_fd(fd);
            if libc::grantpt(fd) != 0 {
                return Err(last("grantpt"));
            }
            if libc::unlockpt(fd) != 0 {
                return Err(last("unlockpt"));
            }
            let p = libc::ptsname(fd);
            if p.is_null() {
                return Err(last("ptsname"));
            }
            let slave_path = CStr::from_ptr(p).to_string_lossy().into_owned();
            // Raw on the master side too: no echo, no CR/LF mangling.
            let mut tio: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(fd, &mut tio) == 0 {
                libc::cfmakeraw(&mut tio);
                libc::tcsetattr(fd, libc::TCSANOW, &tio);
            }
            Ok(Pty { master, slave_path })
        }
    }

    /// Wait up to `timeout` for bytes from the reader. `Ok(0)`: nothing yet.
    /// Err when the other side is gone for good.
    pub fn read(&self, buf: &mut [u8], timeout: Duration) -> Result<usize, String> {
        let mut p = libc::pollfd {
            fd: self.master.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = timeout.as_millis().min(i32::MAX as u128) as libc::c_int;
        // SAFETY: `p` is a valid pollfd, count 1.
        let n = unsafe { libc::poll(&mut p, 1, ms) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            return if e.kind() == std::io::ErrorKind::Interrupted {
                Ok(0)
            } else {
                Err(e.to_string())
            };
        }
        if n == 0 || p.revents & libc::POLLIN == 0 {
            // POLLHUP with no data: nobody has the slave open (yet, or any more).
            // Linux reports that continuously; sleep so we do not spin.
            if p.revents & libc::POLLHUP != 0 {
                std::thread::sleep(Duration::from_millis(50));
            }
            return Ok(0);
        }
        // SAFETY: `buf` is valid for `buf.len()` bytes and the fd is open.
        let r = unsafe { libc::read(self.master.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        if r < 0 {
            let e = std::io::Error::last_os_error();
            // EIO: the slave was closed; it may be opened again.
            if e.raw_os_error() == Some(libc::EIO) {
                std::thread::sleep(Duration::from_millis(50));
                return Ok(0);
            }
            return Err(e.to_string());
        }
        Ok(r as usize)
    }

    pub fn write_all(&self, data: &[u8]) -> Result<(), String> {
        use std::io::Write;
        (&self.master).write_all(data).map_err(|e| e.to_string())
    }
}

// Linux only: poll() on a pty master is not reliable on macOS, and the testbench
// itself runs on Linux runners.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn bytes_cross_the_pair_both_ways() {
        let pty = Pty::open().unwrap();
        let mut slave = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&pty.slave_path)
            .unwrap();
        // raw mode on the slave so the line discipline leaves bytes alone
        // SAFETY: valid fd, zeroed termios filled by tcgetattr.
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            libc::tcgetattr(slave.as_raw_fd(), &mut t);
            libc::cfmakeraw(&mut t);
            libc::tcsetattr(slave.as_raw_fd(), libc::TCSANOW, &t);
        }
        slave.write_all(&[1, 3, 0x0D, 0x0A, 0xFF]).unwrap();
        let mut b = [0u8; 16];
        let mut got = Vec::new();
        for _ in 0..20 {
            let n = pty.read(&mut b, Duration::from_millis(100)).unwrap();
            got.extend_from_slice(&b[..n]);
            if got.len() >= 5 {
                break;
            }
        }
        assert_eq!(got, [1, 3, 0x0D, 0x0A, 0xFF]);
        pty.write_all(&[9, 8, 7]).unwrap();
        let mut r = [0u8; 3];
        slave.read_exact(&mut r).unwrap();
        assert_eq!(r, [9, 8, 7]);
    }
}

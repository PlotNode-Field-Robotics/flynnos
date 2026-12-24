//! A minimal serial port for Linux and macOS: 9600 8N1, raw, no flow control,
//! read with a deadline. Written on `libc` termios because the `serialport` and
//! `tokio-serial` crates are MPL-2.0, which deny.toml does not allow. This is
//! the only file in the crate with unsafe code.
#![allow(unsafe_code)]

use crate::modbus::{Error, Transport};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::time::Duration;

pub struct Serial {
    file: File,
}

fn io(what: &str, e: impl std::fmt::Display) -> Error {
    Error::Io(format!("{what}: {e}"))
}

/// One process talks on the line at a time, or their frames interleave
/// (FT-1545). Fails closed: a port that cannot be locked is not used at all.
fn lock(file: &File) -> Result<(), Error> {
    // SAFETY: the descriptor is valid while `file` is borrowed.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(());
    }
    let e = std::io::Error::last_os_error();
    if e.kind() == std::io::ErrorKind::WouldBlock {
        return Err(Error::Io(
            "port in use by another eg4-reader (stop the service or the other command first)"
                .into(),
        ));
    }
    Err(io("cannot lock the port", e))
}

impl Serial {
    /// Open `path` at 9600 8N1. The path is not echoed in errors beyond the OS message.
    pub fn open(path: &str) -> Result<Serial, Error> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
            .open(path)
            .map_err(|e| io("open", e))?;
        // Before the line is touched: the flush below would cut another
        // process's transaction in two.
        lock(&file)?;
        let fd = file.as_raw_fd();
        // SAFETY: `fd` is a valid open descriptor owned by `file` for this whole
        // block, and `tio` is a plain C struct that tcgetattr fully initialises.
        unsafe {
            let mut tio: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(fd, &mut tio) != 0 {
                return Err(io("tcgetattr", std::io::Error::last_os_error()));
            }
            libc::cfmakeraw(&mut tio);
            // cfmakeraw clears IXON only; no software flow control either way.
            tio.c_iflag &= !(libc::IXOFF | libc::IXANY);
            if libc::cfsetispeed(&mut tio, libc::B9600) != 0
                || libc::cfsetospeed(&mut tio, libc::B9600) != 0
            {
                return Err(io("set speed", std::io::Error::last_os_error()));
            }
            tio.c_cflag |= libc::CLOCAL | libc::CREAD;
            tio.c_cflag &= !(libc::PARENB | libc::CSTOPB | libc::CSIZE | libc::CRTSCTS);
            tio.c_cflag |= libc::CS8;
            tio.c_cc[libc::VMIN] = 0;
            tio.c_cc[libc::VTIME] = 0;
            if libc::tcsetattr(fd, libc::TCSANOW, &tio) != 0 {
                return Err(io("tcsetattr", std::io::Error::last_os_error()));
            }
            libc::tcflush(fd, libc::TCIOFLUSH);
        }
        Ok(Serial { file })
    }

    fn wait(&self, events: libc::c_short, timeout: Duration) -> Result<bool, Error> {
        let mut p = libc::pollfd {
            fd: self.file.as_raw_fd(),
            events,
            revents: 0,
        };
        let ms = timeout.as_millis().min(i32::MAX as u128) as libc::c_int;
        loop {
            // SAFETY: `p` is a valid pollfd and we pass a count of 1.
            let n = unsafe { libc::poll(&mut p, 1, ms) };
            if n < 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(io("poll", e));
            }
            if p.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                return Err(Error::Io("line error or device removed".into()));
            }
            return Ok(n > 0);
        }
    }
}

impl Transport for Serial {
    fn release(&mut self) {
        // SAFETY: the descriptor is valid while `self.file` is open.
        unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
    }

    // every transaction starts here, so a released lock is taken back first
    fn discard_input(&mut self) -> Result<(), Error> {
        lock(&self.file)?;
        // SAFETY: the descriptor is valid while `self.file` is open.
        if unsafe { libc::tcflush(self.file.as_raw_fd(), libc::TCIFLUSH) } != 0 {
            return Err(io("tcflush", std::io::Error::last_os_error()));
        }
        Ok(())
    }

    fn ready_to_write(&mut self) -> Result<(), Error> {
        if !self.wait(libc::POLLOUT, Duration::from_millis(500))? {
            return Err(Error::Timeout);
        }
        Ok(())
    }

    fn write_all(&mut self, data: &[u8]) -> Result<(), Error> {
        let mut off = 0;
        while off < data.len() {
            if !self.wait(libc::POLLOUT, Duration::from_millis(500))? {
                return Err(Error::Timeout);
            }
            match self.file.write(&data[off..]) {
                Ok(n) => off += n,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(io("write", e)),
            }
        }
        // SAFETY: the descriptor is valid while `self.file` is open.
        if unsafe { libc::tcdrain(self.file.as_raw_fd()) } != 0 {
            return Err(io("tcdrain", std::io::Error::last_os_error()));
        }
        Ok(())
    }

    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, Error> {
        if !self.wait(libc::POLLIN, timeout)? {
            return Ok(0);
        }
        match self.file.read(buf) {
            Ok(n) => Ok(n),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) =>
            {
                Ok(0)
            }
            Err(e) => Err(io("read", e)),
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// A pseudo-terminal: the master (kept open) and the slave's path.
    fn pty() -> (File, String) {
        let master = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY)
            .open("/dev/ptmx")
            .unwrap();
        let mut name = [0 as libc::c_char; 64];
        // SAFETY: `master` is open, and `name` is as long as the size passed.
        let path = unsafe {
            assert_eq!(libc::grantpt(master.as_raw_fd()), 0);
            assert_eq!(libc::unlockpt(master.as_raw_fd()), 0);
            assert_eq!(
                libc::ptsname_r(master.as_raw_fd(), name.as_mut_ptr(), name.len()),
                0
            );
            std::ffi::CStr::from_ptr(name.as_ptr())
        };
        (master, path.to_str().unwrap().to_string())
    }

    #[test]
    fn any_lock_error_refuses_the_port() {
        // flock on an O_PATH descriptor fails with "bad descriptor", not "busy"
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH)
            .open("/dev/null")
            .unwrap();
        let e = lock(&file).unwrap_err().to_string();
        assert!(e.contains("cannot lock the port"), "{e}");
    }

    #[test]
    fn a_second_open_of_the_port_is_refused_until_the_first_lets_go() {
        let (_master, path) = pty();
        let mut first = Serial::open(&path).unwrap();
        let refused = Serial::open(&path).err().unwrap().to_string();
        assert!(refused.contains("port in use"), "{refused}");
        first.release();
        let second = Serial::open(&path).unwrap();
        let refused = first.discard_input().unwrap_err().to_string();
        assert!(refused.contains("port in use"), "{refused}");
        drop(second);
        first.discard_input().unwrap();
    }
}

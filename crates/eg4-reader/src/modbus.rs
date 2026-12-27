//! Modbus RTU framing and a client.
//!
//! Reads use function 03 (holding registers) or 04 (input registers) and are
//! built by [`build_request`], which takes a [`ReadFn`]. Writes are off by
//! default: [`build_write_single`] (function 06) and [`build_write_multiple`]
//! (function 16) refuse to build a frame unless the caller passes
//! `allowed = true`, and [`Client`] passes its `allow_writes` option. No other
//! function (05, 0F, 17, ...) can be built at all.

use crate::clock::Stamp;
use crate::crc::crc16;
use std::fmt;
use std::time::{Duration, Instant};

/// The only functions this crate can send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFn {
    /// 03, read holding registers (what the EG4 uses for everything we read).
    Holding,
    /// 04, read input registers.
    Input,
}

impl ReadFn {
    pub fn code(self) -> u8 {
        match self {
            ReadFn::Holding => 0x03,
            ReadFn::Input => 0x04,
        }
    }

    /// The read function with this code, if it is one. Every other code (05, 06,
    /// 0F, 10, 16 and the rest) is `None`.
    pub fn from_code(code: u8) -> Option<ReadFn> {
        match code {
            0x03 => Some(ReadFn::Holding),
            0x04 => Some(ReadFn::Input),
            _ => None,
        }
    }
}

/// The write functions. Only these two exist; both need `allow_writes`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteFn {
    /// 06, write single register.
    Single,
    /// 16 (0x10), write multiple registers.
    Multiple,
}

impl WriteFn {
    pub fn code(self) -> u8 {
        match self {
            WriteFn::Single => 0x06,
            WriteFn::Multiple => 0x10,
        }
    }
}

/// Most registers one read may ask for (the Modbus limit is 125).
pub const MAX_REGISTERS: u16 = 125;

/// Errors from a read. Nothing in this crate panics on bad input or a bad line.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Count of 0 or more than [`MAX_REGISTERS`].
    BadCount(u16),
    /// No (or not enough) bytes before the deadline.
    Timeout,
    /// The CRC did not match.
    Crc,
    /// The reply came from another slave id.
    WrongSlave { expected: u8, got: u8 },
    /// The reply is for another function.
    WrongFunction { expected: u8, got: u8 },
    /// The byte count is not twice the registers asked for.
    ByteCount { expected: usize, got: usize },
    /// The device answered with a Modbus exception code.
    Exception(u8),
    /// Too short to be a frame.
    Short,
    /// A write was attempted while `allow_writes` is false.
    WritesDisabled,
    /// The device's reply to a write did not echo what was sent.
    EchoMismatch,
    /// The serial line failed (the message has no device data).
    Io(String),
    /// A write's deadline passed, so it was not sent (again). With `sent`, a
    /// frame had already gone out and the result is unknown.
    Expired { sent: bool },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadCount(n) => write!(f, "bad register count {n}"),
            Error::Timeout => write!(f, "timeout"),
            Error::Crc => write!(f, "crc mismatch"),
            Error::WrongSlave { expected, got } => {
                write!(f, "wrong slave id (expected {expected}, got {got})")
            }
            Error::WrongFunction { expected, got } => {
                write!(
                    f,
                    "wrong function (expected {expected:#04x}, got {got:#04x})"
                )
            }
            Error::ByteCount { expected, got } => {
                write!(f, "wrong byte count (expected {expected}, got {got})")
            }
            Error::Exception(c) => write!(f, "modbus exception {c:#04x}"),
            Error::Short => write!(f, "short frame"),
            Error::WritesDisabled => write!(f, "writes are disabled (allow_writes is false)"),
            Error::EchoMismatch => write!(f, "write reply did not match the request"),
            Error::Io(m) => write!(f, "serial error: {m}"),
            Error::Expired { sent: false } => write!(f, "too old, not sent"),
            Error::Expired { sent: true } => {
                write!(f, "no good reply and too old to send again, result unknown")
            }
        }
    }
}

impl std::error::Error for Error {}

/// Build a read request: slave, function, start, count, CRC (low byte first).
pub fn build_request(slave: u8, func: ReadFn, start: u16, count: u16) -> Result<[u8; 8], Error> {
    if count == 0 || count > MAX_REGISTERS {
        return Err(Error::BadCount(count));
    }
    let mut f = [0u8; 8];
    f[0] = slave;
    f[1] = func.code();
    f[2..4].copy_from_slice(&start.to_be_bytes());
    f[4..6].copy_from_slice(&count.to_be_bytes());
    let crc = crc16(&f[..6]);
    f[6..8].copy_from_slice(&crc.to_le_bytes());
    Ok(f)
}

/// Build a write-single-register frame (function 06). Refused unless `allowed`.
pub fn build_write_single(
    slave: u8,
    reg: u16,
    value: u16,
    allowed: bool,
) -> Result<[u8; 8], Error> {
    if !allowed {
        return Err(Error::WritesDisabled);
    }
    let mut f = [0u8; 8];
    f[0] = slave;
    f[1] = WriteFn::Single.code();
    f[2..4].copy_from_slice(&reg.to_be_bytes());
    f[4..6].copy_from_slice(&value.to_be_bytes());
    let crc = crc16(&f[..6]);
    f[6..8].copy_from_slice(&crc.to_le_bytes());
    Ok(f)
}

/// Build a write-multiple-registers frame (function 16). Refused unless `allowed`.
pub fn build_write_multiple(
    slave: u8,
    start: u16,
    values: &[u16],
    allowed: bool,
) -> Result<Vec<u8>, Error> {
    if !allowed {
        return Err(Error::WritesDisabled);
    }
    if values.is_empty() || values.len() > 123 {
        return Err(Error::BadCount(
            values.len().min(usize::from(u16::MAX)) as u16
        ));
    }
    let mut f = Vec::with_capacity(9 + 2 * values.len());
    f.push(slave);
    f.push(WriteFn::Multiple.code());
    f.extend_from_slice(&start.to_be_bytes());
    f.extend_from_slice(&(values.len() as u16).to_be_bytes());
    f.push((values.len() * 2) as u8);
    for v in values {
        f.extend_from_slice(&v.to_be_bytes());
    }
    let crc = crc16(&f);
    f.extend_from_slice(&crc.to_le_bytes());
    Ok(f)
}

/// Check the reply to a write: a function 06 reply echoes the request; a
/// function 16 reply echoes slave, function, start and count.
pub fn parse_write_response(frame: &[u8], request: &[u8]) -> Result<(), Error> {
    if frame.len() < 5 || request.len() < 8 {
        return Err(Error::Short);
    }
    let (body, crc_bytes) = frame.split_at(frame.len() - 2);
    if crc16(body).to_le_bytes() != [crc_bytes[0], crc_bytes[1]] {
        return Err(Error::Crc);
    }
    if frame[0] != request[0] {
        return Err(Error::WrongSlave {
            expected: request[0],
            got: frame[0],
        });
    }
    if frame[1] == request[1] | 0x80 {
        return Err(Error::Exception(frame[2]));
    }
    if frame[1] != request[1] {
        return Err(Error::WrongFunction {
            expected: request[1],
            got: frame[1],
        });
    }
    // Bytes 2..6 (register and value, or start and count) are echoed in both.
    if frame.len() != 8 || frame[2..6] != request[2..6] {
        return Err(Error::EchoMismatch);
    }
    Ok(())
}

/// Total length of the reply to a read of `count` registers: 3 header bytes,
/// 2 per register, 2 CRC.
pub fn response_len(count: u16) -> usize {
    3 + 2 * usize::from(count) + 2
}

/// Check and decode a complete reply to a read of `count` registers.
pub fn parse_response(
    frame: &[u8],
    slave: u8,
    func: ReadFn,
    count: u16,
) -> Result<Vec<u16>, Error> {
    // An exception reply is 5 bytes: slave, func|0x80, code, crc.
    if frame.len() < 5 {
        return Err(Error::Short);
    }
    let (body, crc_bytes) = frame.split_at(frame.len() - 2);
    let want = crc16(body);
    if want.to_le_bytes() != [crc_bytes[0], crc_bytes[1]] {
        return Err(Error::Crc);
    }
    if frame[0] != slave {
        return Err(Error::WrongSlave {
            expected: slave,
            got: frame[0],
        });
    }
    if frame[1] == func.code() | 0x80 {
        return Err(Error::Exception(frame[2]));
    }
    if frame[1] != func.code() {
        return Err(Error::WrongFunction {
            expected: func.code(),
            got: frame[1],
        });
    }
    let expected = 2 * usize::from(count);
    let got = usize::from(frame[2]);
    if got != expected || body.len() != 3 + expected {
        return Err(Error::ByteCount { expected, got });
    }
    Ok(body[3..]
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .collect())
}

/// A byte pipe with a deadline. The serial port implements it; tests use a mock.
pub trait Transport {
    /// Drop anything waiting to be read.
    fn discard_input(&mut self) -> Result<(), Error>;
    fn write_all(&mut self, data: &[u8]) -> Result<(), Error>;
    /// Wait until the line takes bytes, so that a write's deadline can be
    /// checked after the wait and not before it.
    fn ready_to_write(&mut self) -> Result<(), Error> {
        Ok(())
    }
    /// Read up to `buf.len()` bytes, waiting at most `timeout` for the first
    /// byte. `Ok(0)` means nothing arrived in time.
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, Error>;
    /// Give up any claim on the line, so that a new handle can take it. The
    /// next use of this one claims it again.
    fn release(&mut self) {}
}

/// Retry and timing settings for a client.
#[derive(Clone, Debug)]
pub struct ClientOptions {
    pub slave: u8,
    /// Time allowed for a whole reply.
    pub timeout: Duration,
    /// Writes are refused unless this is true.
    pub allow_writes: bool,
    /// Which write function to use (06 unless the device needs 16).
    pub write_fn: WriteFn,
    /// Attempts per read (1 = no retry).
    pub attempts: u32,
    /// First wait between attempts; doubles each time.
    pub backoff: Duration,
}

impl Default for ClientOptions {
    fn default() -> Self {
        ClientOptions {
            slave: 1,
            timeout: Duration::from_millis(1000),
            allow_writes: false,
            write_fn: WriteFn::Single,
            attempts: 3,
            backoff: Duration::from_millis(200),
        }
    }
}

/// A read-only Modbus RTU client over any [`Transport`].
pub struct Client<T: Transport> {
    transport: T,
    opts: ClientOptions,
    /// See [`Client::write_may_have_landed`].
    maybe_written: bool,
}

impl<T: Transport> Client<T> {
    pub fn new(transport: T, opts: ClientOptions) -> Self {
        Client {
            transport,
            opts,
            maybe_written: false,
        }
    }

    pub fn into_transport(self) -> T {
        self.transport
    }

    /// See [`Transport::release`].
    pub fn release_transport(&mut self) {
        self.transport.release();
    }

    /// Swap in a fresh transport (for example after the USB cable was replugged).
    pub fn replace_transport(&mut self, transport: T) {
        self.transport = transport;
    }

    /// Read holding registers (function 03), with retry and backoff.
    pub fn read_holding(&mut self, start: u16, count: u16) -> Result<Vec<u16>, Error> {
        self.read(ReadFn::Holding, start, count)
    }

    /// One read with up to `attempts` tries. Bad arguments are not retried.
    pub fn read(&mut self, func: ReadFn, start: u16, count: u16) -> Result<Vec<u16>, Error> {
        let req = build_request(self.opts.slave, func, start, count)?;
        let mut wait = self.opts.backoff;
        let mut last = Error::Timeout;
        for attempt in 0..self.opts.attempts.max(1) {
            if attempt > 0 {
                std::thread::sleep(wait);
                wait = wait.saturating_mul(2);
            }
            match self.once(&req, func, count) {
                Ok(v) => return Ok(v),
                // The device understood and refused: asking again will not help.
                Err(e @ Error::Exception(_)) => return Err(e),
                // A dead line will not get better in 200 ms, but the next poll
                // retries anyway; keep this simple and retry everything else.
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Write one register (function 06, or 16 when configured), with retry.
    /// Setting the same value twice is harmless, so a retry is safe. The caller
    /// validates the value and reads it back; this only moves the frame.
    pub fn write_register(&mut self, reg: u16, value: u16) -> Result<(), Error> {
        self.write_register_by(reg, value, None)
    }

    /// True when the last write sent a frame and the inverter may have taken
    /// it, whatever the call returned. Only exception 1, 2 or 3 in answer to
    /// the one frame sent rules that out.
    pub fn write_may_have_landed(&self) -> bool {
        self.maybe_written
    }

    /// [`Client::write_register`], with no frame sent after `not_after`.
    pub fn write_register_by(
        &mut self,
        reg: u16,
        value: u16,
        not_after: Option<Stamp>,
    ) -> Result<(), Error> {
        self.maybe_written = false;
        let req: Vec<u8> = match self.opts.write_fn {
            WriteFn::Single => {
                build_write_single(self.opts.slave, reg, value, self.opts.allow_writes)?.to_vec()
            }
            WriteFn::Multiple => {
                build_write_multiple(self.opts.slave, reg, &[value], self.opts.allow_writes)?
            }
        };
        let mut wait = self.opts.backoff;
        let mut last = Error::Timeout;
        for attempt in 0..self.opts.attempts.max(1) {
            if attempt > 0 {
                std::thread::sleep(wait);
                wait = wait.saturating_mul(2);
            }
            let earlier = self.maybe_written;
            match self.write_once(&req, not_after) {
                Ok(()) => return Ok(()),
                Err(e @ Error::Expired { .. }) => return Err(e),
                // No exception is retried. 1, 2 and 3 (illegal function,
                // address, value) say this frame changed nothing, though not
                // that an earlier one did not. Others (4 failed while doing
                // it, 5 still working on it) say neither.
                Err(e @ Error::Exception(code)) => {
                    if matches!(code, 1..=3) {
                        self.maybe_written = earlier;
                    }
                    return Err(e);
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn write_once(&mut self, req: &[u8], not_after: Option<Stamp>) -> Result<(), Error> {
        self.transport.discard_input()?;
        self.transport.ready_to_write()?;
        // Right before the send: nothing that takes time may come in between.
        if not_after.is_some_and(|t| t.passed()) {
            return Err(Error::Expired {
                sent: self.maybe_written,
            });
        }
        // Part of a frame may go out even if this fails.
        self.maybe_written = true;
        self.transport.write_all(req)?;
        let mut frame = Vec::with_capacity(8);
        let deadline = Instant::now() + self.opts.timeout;
        self.fill(&mut frame, 3, deadline)?;
        // Exception replies are 5 bytes, everything else we accept is 8.
        let total = if frame[1] & 0x80 != 0 { 5 } else { 8 };
        self.fill(&mut frame, total, deadline)?;
        parse_write_response(&frame, req)
    }

    fn once(&mut self, req: &[u8; 8], func: ReadFn, count: u16) -> Result<Vec<u16>, Error> {
        self.transport.discard_input()?;
        self.transport.write_all(req)?;
        let mut frame = Vec::with_capacity(response_len(count));
        let deadline = Instant::now() + self.opts.timeout;
        // Read the 3 header bytes first, to learn whether this is an exception
        // (5 bytes) or a data reply, and how long it is.
        self.fill(&mut frame, 3, deadline)?;
        let total = if frame[1] & 0x80 != 0 {
            5
        } else {
            3 + usize::from(frame[2]) + 2
        };
        // A byte count that would run past the largest legal reply is junk:
        // stop at the longest we would ever accept.
        let total = total.min(response_len(MAX_REGISTERS));
        self.fill(&mut frame, total, deadline)?;
        parse_response(&frame, self.opts.slave, func, count)
    }

    fn fill(&mut self, frame: &mut Vec<u8>, want: usize, deadline: Instant) -> Result<(), Error> {
        let mut buf = [0u8; 256];
        while frame.len() < want {
            let now = Instant::now();
            if now >= deadline {
                return Err(Error::Timeout);
            }
            let room = (want - frame.len()).min(buf.len());
            let n = self.transport.read(&mut buf[..room], deadline - now)?;
            if n == 0 {
                return Err(Error::Timeout);
            }
            frame.extend_from_slice(&buf[..n]);
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod mock {
    use super::*;
    use std::collections::VecDeque;

    /// A scripted transport: each write pops the next reply.
    pub struct Mock {
        pub replies: VecDeque<Vec<u8>>,
        pub pending: VecDeque<u8>,
        pub written: Vec<Vec<u8>>,
        /// How long the line takes to accept bytes.
        pub busy: Duration,
    }

    impl Mock {
        pub fn new(replies: Vec<Vec<u8>>) -> Mock {
            Mock {
                replies: replies.into(),
                pending: VecDeque::new(),
                written: Vec::new(),
                busy: Duration::ZERO,
            }
        }
    }

    impl Transport for Mock {
        fn ready_to_write(&mut self) -> Result<(), Error> {
            std::thread::sleep(self.busy);
            Ok(())
        }
        fn discard_input(&mut self) -> Result<(), Error> {
            self.pending.clear();
            Ok(())
        }
        fn write_all(&mut self, data: &[u8]) -> Result<(), Error> {
            self.written.push(data.to_vec());
            if let Some(r) = self.replies.pop_front() {
                self.pending.extend(r);
            }
            Ok(())
        }
        fn read(&mut self, buf: &mut [u8], _t: Duration) -> Result<usize, Error> {
            let mut n = 0;
            while n < buf.len() {
                match self.pending.pop_front() {
                    Some(b) => {
                        buf[n] = b;
                        n += 1;
                    }
                    None => break,
                }
            }
            Ok(n)
        }
    }

    /// Build a valid reply for `regs` from `slave`.
    pub fn reply(slave: u8, func: u8, regs: &[u16]) -> Vec<u8> {
        let mut f = vec![slave, func, (regs.len() * 2) as u8];
        for r in regs {
            f.extend_from_slice(&r.to_be_bytes());
        }
        let crc = crc16(&f);
        f.extend_from_slice(&crc.to_le_bytes());
        f
    }
}

#[cfg(test)]
mod tests {
    use super::mock::*;
    use super::*;

    fn fast() -> ClientOptions {
        ClientOptions {
            backoff: Duration::from_millis(1),
            timeout: Duration::from_millis(50),
            ..ClientOptions::default()
        }
    }

    #[test]
    fn real_request_frame() {
        let f = build_request(1, ReadFn::Holding, 200, 50).unwrap();
        assert_eq!(f, [0x01, 0x03, 0x00, 0xc8, 0x00, 0x32, 0x45, 0xe1]);
    }

    #[test]
    fn read_functions_are_only_03_and_04() {
        for code in 0u8..=255 {
            match ReadFn::from_code(code) {
                Some(f) => {
                    assert!(code == 0x03 || code == 0x04);
                    assert_eq!(build_request(1, f, 0, 1).unwrap()[1], code);
                }
                None => assert!(code != 0x03 && code != 0x04),
            }
        }
    }

    #[test]
    fn write_frames_refused_when_disabled() {
        assert_eq!(
            build_write_single(1, 335, 600, false),
            Err(Error::WritesDisabled)
        );
        assert_eq!(
            build_write_multiple(1, 335, &[600], false),
            Err(Error::WritesDisabled)
        );
    }

    #[test]
    fn write_frames_when_enabled_are_06_and_16_only() {
        let f = build_write_single(1, 335, 600, true).unwrap();
        // 335 = 0x014F, 600 = 0x0258.
        assert_eq!(f[..6], [0x01, 0x06, 0x01, 0x4F, 0x02, 0x58]);
        assert_eq!(crc16(&f[..6]).to_le_bytes(), [f[6], f[7]]);
        let m = build_write_multiple(1, 335, &[600, 7], true).unwrap();
        assert_eq!(m[..7], [0x01, 0x10, 0x01, 0x4F, 0x00, 0x02, 0x04]);
        assert_eq!(m.len(), 7 + 4 + 2);
        let (body, crc) = m.split_at(m.len() - 2);
        assert_eq!(crc16(body).to_le_bytes(), [crc[0], crc[1]]);
        assert_eq!(
            build_write_multiple(1, 0, &[], true),
            Err(Error::BadCount(0))
        );
    }

    #[test]
    fn client_refuses_writes_and_sends_nothing_when_disabled() {
        let mut c = Client::new(Mock::new(vec![]), fast());
        assert_eq!(c.write_register(335, 600), Err(Error::WritesDisabled));
        assert!(c.into_transport().written.is_empty());
    }

    fn writer() -> ClientOptions {
        ClientOptions {
            allow_writes: true,
            ..fast()
        }
    }

    #[test]
    fn client_writes_single_and_checks_echo() {
        let req = build_write_single(1, 335, 600, true).unwrap().to_vec();
        let mut c = Client::new(Mock::new(vec![req.clone()]), writer());
        c.write_register(335, 600).unwrap();
        assert_eq!(c.into_transport().written, vec![req]);
    }

    #[test]
    fn client_writes_multiple() {
        let req = build_write_multiple(1, 335, &[600], true).unwrap();
        let mut ack = vec![1, 0x10, 0x01, 0x4F, 0x00, 0x01];
        let crc = crc16(&ack);
        ack.extend_from_slice(&crc.to_le_bytes());
        let opts = ClientOptions {
            write_fn: WriteFn::Multiple,
            ..writer()
        };
        let mut c = Client::new(Mock::new(vec![ack]), opts);
        c.write_register(335, 600).unwrap();
        assert_eq!(c.into_transport().written, vec![req]);
    }

    #[test]
    fn write_echo_mismatch_and_exception() {
        let wrong = build_write_single(1, 335, 601, true).unwrap().to_vec();
        let mut c = Client::new(
            Mock::new(vec![wrong.clone(), wrong.clone(), wrong]),
            writer(),
        );
        assert_eq!(c.write_register(335, 600), Err(Error::EchoMismatch));
        let mut ex = vec![1, 0x86, 0x03];
        let crc = crc16(&ex);
        ex.extend_from_slice(&crc.to_le_bytes());
        let mut c = Client::new(Mock::new(vec![ex.clone(), ex.clone(), ex]), writer());
        assert_eq!(c.write_register(335, 600), Err(Error::Exception(3)));
        assert_eq!(
            c.into_transport().written.len(),
            1,
            "exceptions are not retried"
        );
    }

    #[test]
    fn a_write_is_not_sent_again_after_its_deadline() {
        let opts = ClientOptions {
            backoff: Duration::from_millis(300),
            ..writer()
        };
        // No reply: the retry would come 300 ms later, past the deadline.
        let mut c = Client::new(Mock::new(vec![]), opts);
        let not_after = Stamp::now() + Duration::from_millis(200);
        assert_eq!(
            c.write_register_by(335, 600, Some(not_after)),
            Err(Error::Expired { sent: true })
        );
        assert_eq!(c.into_transport().written.len(), 1);
        // Already too old: not sent at all.
        let mut c = Client::new(Mock::new(vec![]), writer());
        let past = Stamp::now();
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(
            c.write_register_by(335, 600, Some(past)),
            Err(Error::Expired { sent: false })
        );
        assert!(c.into_transport().written.is_empty());
    }

    #[test]
    fn a_deadline_that_passes_while_the_line_is_busy_sends_nothing() {
        let mut mock = Mock::new(vec![]);
        mock.busy = Duration::from_millis(100);
        let mut c = Client::new(mock, writer());
        let not_after = Stamp::now() + Duration::from_millis(50);
        assert_eq!(
            c.write_register_by(335, 600, Some(not_after)),
            Err(Error::Expired { sent: false })
        );
        assert!(!c.write_may_have_landed());
        assert!(c.into_transport().written.is_empty());
    }

    #[test]
    fn client_only_ever_writes_known_frames() {
        let mut c = Client::new(
            Mock::new(vec![reply(1, 3, &[7]), reply(1, 4, &[8])]),
            fast(),
        );
        c.read_holding(10, 1).unwrap();
        c.read(ReadFn::Input, 11, 1).unwrap();
        for w in c.into_transport().written {
            assert_eq!(w.len(), 8);
            assert!(w[1] == 0x03 || w[1] == 0x04);
        }
    }

    #[test]
    fn bad_counts() {
        assert_eq!(
            build_request(1, ReadFn::Holding, 0, 0),
            Err(Error::BadCount(0))
        );
        assert_eq!(
            build_request(1, ReadFn::Holding, 0, 126),
            Err(Error::BadCount(126))
        );
        assert!(build_request(1, ReadFn::Holding, 0, 125).is_ok());
    }

    #[test]
    fn parse_good_reply() {
        let r = reply(1, 3, &[0x0001, 0xFFFE, 538]);
        assert_eq!(
            parse_response(&r, 1, ReadFn::Holding, 3).unwrap(),
            vec![1, 0xFFFE, 538]
        );
    }

    #[test]
    fn parse_rejects_bad_frames() {
        let good = reply(1, 3, &[1, 2]);
        let mut bad_crc = good.clone();
        let last = bad_crc.len() - 1;
        bad_crc[last] ^= 0xFF;
        assert_eq!(
            parse_response(&bad_crc, 1, ReadFn::Holding, 2),
            Err(Error::Crc)
        );
        assert_eq!(
            parse_response(&reply(2, 3, &[1, 2]), 1, ReadFn::Holding, 2),
            Err(Error::WrongSlave {
                expected: 1,
                got: 2
            })
        );
        assert_eq!(
            parse_response(&reply(1, 4, &[1, 2]), 1, ReadFn::Holding, 2),
            Err(Error::WrongFunction {
                expected: 3,
                got: 4
            })
        );
        assert_eq!(
            parse_response(&reply(1, 3, &[1]), 1, ReadFn::Holding, 2),
            Err(Error::ByteCount {
                expected: 4,
                got: 2
            })
        );
        assert_eq!(
            parse_response(&[1, 3], 1, ReadFn::Holding, 2),
            Err(Error::Short)
        );
        assert_eq!(
            parse_response(&[], 1, ReadFn::Holding, 2),
            Err(Error::Short)
        );
    }

    #[test]
    fn parse_exception() {
        let mut f = vec![1, 0x83, 0x02];
        let crc = crc16(&f);
        f.extend_from_slice(&crc.to_le_bytes());
        assert_eq!(
            parse_response(&f, 1, ReadFn::Holding, 2),
            Err(Error::Exception(2))
        );
    }

    #[test]
    fn client_reads_and_retries() {
        // First try: garbage CRC. Second try: nothing (timeout). Third: good.
        let mut bad = reply(1, 3, &[5]);
        let n = bad.len();
        bad[n - 1] ^= 1;
        let mut c = Client::new(Mock::new(vec![bad, vec![], reply(1, 3, &[5])]), fast());
        assert_eq!(c.read_holding(200, 1).unwrap(), vec![5]);
        assert_eq!(c.into_transport().written.len(), 3);
    }

    #[test]
    fn client_gives_up_without_panic() {
        let mut c = Client::new(Mock::new(vec![]), fast());
        assert_eq!(c.read_holding(200, 1), Err(Error::Timeout));
        assert_eq!(c.into_transport().written.len(), 3);
    }

    #[test]
    fn client_survives_garbage_length() {
        // A header claiming 255 data bytes, then silence: a timeout, not a panic.
        let mut c = Client::new(Mock::new(vec![vec![1, 3, 255, 0, 0]]), fast());
        assert_eq!(c.read_holding(200, 2), Err(Error::Timeout));
    }

    #[test]
    fn client_reports_exception() {
        let mut f = vec![1, 0x83, 0x02];
        let crc = crc16(&f);
        f.extend_from_slice(&crc.to_le_bytes());
        let mut c = Client::new(Mock::new(vec![f.clone(), f.clone(), f]), fast());
        assert_eq!(c.read_holding(200, 1), Err(Error::Exception(2)));
        assert_eq!(c.into_transport().written.len(), 1);
    }
}

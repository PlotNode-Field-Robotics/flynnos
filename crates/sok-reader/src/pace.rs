//! The PACE battery computer's ASCII protocol: requests, reply checks, decoding.
//!
//! A frame is `~`, then hex text: version, address, device type (46), command
//! or result, length, data, checksum, and a carriage return.

use eg4_reader::modbus::Transport;
use std::fmt;
use std::time::{Duration, Instant};

/// The only requests that exist here. Both are reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Query {
    /// Cells, temperatures, current, voltage, capacity.
    Analog,
    /// Warnings, protections, switches, balancing.
    Status,
}

impl Query {
    fn code(self) -> &'static str {
        match self {
            Query::Analog => "42",
            Query::Status => "44",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Nothing, or not a whole frame, before the deadline.
    Timeout,
    /// The frame is damaged.
    Frame(&'static str),
    /// The battery answered with an error code.
    Refused(u8),
    /// The data does not have the expected shape.
    Data(&'static str),
    /// The serial line failed.
    Line(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Timeout => write!(f, "no answer"),
            Error::Frame(w) => write!(f, "damaged answer ({w})"),
            Error::Refused(c) => write!(f, "the battery refused the request (code {c:02X})"),
            Error::Data(w) => write!(f, "unexpected data ({w})"),
            Error::Line(e) => write!(f, "{e}"),
        }
    }
}

fn checksum(body: &[u8]) -> u16 {
    let sum = body.iter().fold(0u16, |a, b| a.wrapping_add(u16::from(*b)));
    sum.wrapping_neg()
}

/// The length field: a check digit, then the count of data characters.
fn length_field(chars: u16) -> u16 {
    let sum = (chars & 0xF) + (chars >> 4 & 0xF) + (chars >> 8 & 0xF);
    (sum.wrapping_neg() & 0xF) << 12 | (chars & 0xFFF)
}

/// A request to the battery at `address`, for every pack behind it (`FF`).
pub fn request(address: u8, query: Query) -> Vec<u8> {
    let body = format!("25{address:02X}46{}{:04X}FF", query.code(), length_field(2));
    let mut out = format!("~{body}").into_bytes();
    out.extend_from_slice(format!("{:04X}\r", checksum(body.as_bytes())).as_bytes());
    out
}

fn hex_u16(b: &[u8]) -> Option<u16> {
    let s = std::str::from_utf8(b).ok()?;
    if !b.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    u16::from_str_radix(s, 16).ok()
}

/// Check a whole reply and return its data bytes.
pub fn payload(frame: &[u8]) -> Result<Vec<u8>, Error> {
    let body = frame
        .strip_prefix(b"~")
        .and_then(|f| f.strip_suffix(b"\r"))
        .ok_or(Error::Frame("start or end"))?;
    if body.len() < 16 {
        return Err(Error::Frame("too short"));
    }
    let (body, sum) = body.split_at(body.len() - 4);
    if hex_u16(sum) != Some(checksum(body)) {
        return Err(Error::Frame("checksum"));
    }
    if &body[4..6] != b"46" {
        return Err(Error::Frame("device type"));
    }
    let code = hex_u16(&body[6..8]).ok_or(Error::Frame("result code"))?;
    if code != 0 {
        return Err(Error::Refused(code as u8));
    }
    let info = &body[12..];
    let len = hex_u16(&body[8..12]).ok_or(Error::Frame("length"))?;
    if usize::from(len & 0xFFF) != info.len() || length_field(len & 0xFFF) != len {
        return Err(Error::Frame("length"));
    }
    info.chunks(2)
        .map(|c| {
            (c.len() == 2)
                .then(|| hex_u16(c))
                .flatten()
                .map(|v| v as u8)
        })
        .collect::<Option<Vec<u8>>>()
        .ok_or(Error::Frame("data"))
}

/// Longest reply accepted: well above the 142 characters a pack sends.
const MAX_REPLY: usize = 1024;

/// Send one read request and return the checked data bytes.
pub fn ask<T: Transport>(
    line: &mut T,
    address: u8,
    query: Query,
    timeout: Duration,
) -> Result<Vec<u8>, Error> {
    let io = |e: eg4_reader::modbus::Error| Error::Line(e.to_string());
    line.discard_input().map_err(io)?;
    line.write_all(&request(address, query)).map_err(io)?;
    let end = Instant::now() + timeout;
    let mut got = Vec::new();
    let mut buf = [0u8; 256];
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Error::Timeout);
        }
        let n = line.read(&mut buf, left).map_err(io)?;
        got.extend_from_slice(&buf[..n]);
        // noise before the start of the frame is dropped
        match got.iter().position(|b| *b == b'~') {
            Some(0) => {}
            Some(at) => drop(got.drain(..at)),
            None => got.clear(),
        }
        if let Some(at) = got.iter().position(|b| *b == b'\r') {
            return payload(&got[..=at]);
        }
        if got.len() > MAX_REPLY {
            return Err(Error::Frame("too long"));
        }
    }
}

struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn u8(&mut self) -> Result<u8, Error> {
        let (first, rest) = self.0.split_first().ok_or(Error::Data("too short"))?;
        self.0 = rest;
        Ok(*first)
    }
    fn u16(&mut self) -> Result<u16, Error> {
        Ok(u16::from(self.u8()?) << 8 | u16::from(self.u8()?))
    }
}

/// The start of every pack reply: one pack, and its cell count.
fn head(b: &mut Bytes<'_>) -> Result<usize, Error> {
    b.u8()?; // information flag
    if b.u8()? != 1 {
        return Err(Error::Data("more than one battery on this cable"));
    }
    match b.u8()? {
        n @ 1..=16 => Ok(usize::from(n)),
        _ => Err(Error::Data("cell count")),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Analog {
    pub cells_mv: Vec<u16>,
    /// Four cell sensors, the circuit board, the air inside.
    pub temps_c: Vec<f64>,
    /// Positive while charging.
    pub current_a: f64,
    pub voltage_v: f64,
    pub remaining_ah: f64,
    pub full_ah: f64,
    pub cycles: u16,
}

impl Analog {
    pub fn decode(info: &[u8]) -> Result<Analog, Error> {
        let mut b = Bytes(info);
        let n = head(&mut b)?;
        let cells_mv = (0..n).map(|_| b.u16()).collect::<Result<Vec<_>, _>>()?;
        let t = b.u8()?;
        if t > 8 {
            return Err(Error::Data("temperature count"));
        }
        let temps_c = (0..t)
            .map(|_| Ok((f64::from(b.u16()?) - 2731.0) / 10.0))
            .collect::<Result<Vec<_>, _>>()?;
        let current_a = f64::from(b.u16()? as i16) / 100.0;
        let voltage_v = f64::from(b.u16()?) / 1000.0;
        let remaining_ah = f64::from(b.u16()?) / 100.0;
        b.u8()?; // count of the maker's own fields
        let full_ah = f64::from(b.u16()?) / 100.0;
        let cycles = b.u16()?;
        // a pack that measures itself agrees with its own cells
        let sum = cells_mv.iter().map(|c| f64::from(*c)).sum::<f64>() / 1000.0;
        if (sum - voltage_v).abs() > 1.0 {
            return Err(Error::Data("cells and pack voltage disagree"));
        }
        Ok(Analog {
            cells_mv,
            temps_c,
            current_a,
            voltage_v,
            remaining_ah,
            full_ah,
            cycles,
        })
    }

    /// Charge in percent, from the battery's own capacity figures.
    pub fn charge_percent(&self) -> Option<f64> {
        (self.full_ah > 0.0).then(|| (self.remaining_ah / self.full_ah * 100.0).clamp(0.0, 100.0))
    }

    /// (number, millivolts) of the highest and the lowest cell; cells count from 1.
    pub fn extremes(&self) -> Option<((usize, u16), (usize, u16))> {
        let mut it = self.cells_mv.iter().copied().enumerate();
        let first = it.next()?;
        let (hi, lo) = it.fold((first, first), |(hi, lo), c| {
            (
                if c.1 > hi.1 { c } else { hi },
                if c.1 < lo.1 { c } else { lo },
            )
        });
        Some(((hi.0 + 1, hi.1), (lo.0 + 1, lo.1)))
    }
}

const PROTECT_1: [&str; 7] = [
    "Cell voltage too high",
    "Cell voltage too low",
    "Battery voltage too high",
    "Battery voltage too low",
    "Charge current too high",
    "Discharge current too high",
    "Short circuit",
];
const PROTECT_2: [&str; 7] = [
    "Too hot to charge",
    "Too hot to discharge",
    "Too cold to charge",
    "Too cold to discharge",
    "Circuit board too hot",
    "Surroundings too hot",
    "Surroundings too cold",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    protect: [u8; 2],
    switches: u8,
    fault: u8,
    /// Bit 0 is cell 1.
    balancing: u16,
}

impl Status {
    pub fn decode(info: &[u8]) -> Result<Status, Error> {
        let mut b = Bytes(info);
        for _ in 0..head(&mut b)? {
            b.u8()?; // one warning byte per cell
        }
        for _ in 0..b.u8()? {
            b.u8()?; // one per temperature sensor
        }
        for _ in 0..3 {
            b.u8()?; // charge current, battery voltage, discharge current
        }
        let protect = [b.u8()?, b.u8()?];
        let switches = b.u8()?;
        b.u8()?; // control flags (buzzer and so on)
        let fault = b.u8()?;
        let balancing = u16::from(b.u8()?) | u16::from(b.u8()?) << 8;
        Ok(Status {
            protect,
            switches,
            fault,
            balancing,
        })
    }

    /// The protections that are on now, in words.
    pub fn protections(&self) -> Vec<&'static str> {
        let on = |bits: u8, names: &'static [&'static str; 7]| {
            names
                .iter()
                .enumerate()
                .filter(move |(i, _)| bits >> i & 1 == 1)
                .map(|(_, n)| *n)
        };
        on(self.protect[0], &PROTECT_1)
            .chain(on(self.protect[1], &PROTECT_2))
            .collect()
    }

    /// The battery marks itself full. Not a protection.
    pub fn full(&self) -> bool {
        self.protect[1] & 0x80 != 0
    }
    pub fn charging_allowed(&self) -> bool {
        self.switches & 0x02 != 0
    }
    pub fn discharging_allowed(&self) -> bool {
        self.switches & 0x04 != 0
    }
    /// Raw hardware fault bits; 0 is good.
    pub fn fault(&self) -> u8 {
        self.fault
    }
    pub fn balancing_cells(&self) -> Vec<u8> {
        (0..16u8)
            .filter(|i| self.balancing >> i & 1 == 1)
            .map(|i| i + 1)
            .collect()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// Replies of the shape a resting, full pack sends (no serial numbers in them).
    pub const ANALOG: &[u8] = b"~250F4600D07C0001100D210D310D350D230D3E0D260D260D300D290D2E0D320D280D2F0D2F0D260D1D060B2D0B380B280B230B640B670000D2B628E80228F001CF271063E2BF\r";
    pub const STATUS: &[u8] = b"~250F4600E04E000110000000000000000000000000000000000600000000000000000001800400000000000000EEB6\r";

    pub struct Fake {
        pub replies: VecDeque<Vec<u8>>,
        pub sent: Vec<Vec<u8>>,
    }
    impl Transport for Fake {
        fn discard_input(&mut self) -> Result<(), eg4_reader::modbus::Error> {
            Ok(())
        }
        fn write_all(&mut self, data: &[u8]) -> Result<(), eg4_reader::modbus::Error> {
            self.sent.push(data.to_vec());
            Ok(())
        }
        fn read(
            &mut self,
            buf: &mut [u8],
            timeout: Duration,
        ) -> Result<usize, eg4_reader::modbus::Error> {
            let Some(r) = self.replies.pop_front() else {
                std::thread::sleep(timeout);
                return Ok(0);
            };
            buf[..r.len()].copy_from_slice(&r);
            Ok(r.len())
        }
    }
    pub fn fake(replies: &[&[u8]]) -> Fake {
        Fake {
            replies: replies.iter().map(|r| r.to_vec()).collect(),
            sent: Vec::new(),
        }
    }

    #[test]
    fn requests_are_the_published_read_frames() {
        assert_eq!(request(1, Query::Analog), b"~25014642E002FFFD05\r");
        assert_eq!(request(15, Query::Status), b"~250F4644E002FFFCEE\r");
    }

    #[test]
    fn decodes_the_cells_and_capacity() {
        let a = Analog::decode(&payload(ANALOG).unwrap()).unwrap();
        assert_eq!(a.cells_mv.len(), 16);
        assert_eq!(a.extremes(), Some(((5, 3390), (16, 3357))));
        assert_eq!(a.temps_c, [13.0, 14.1, 12.5, 12.0, 18.5, 18.8]);
        assert_eq!((a.voltage_v, a.current_a), (53.942, 0.0));
        assert_eq!((a.remaining_ah, a.full_ah, a.cycles), (104.72, 104.8, 463));
        assert!((a.charge_percent().unwrap() - 99.92).abs() < 0.01);
    }

    #[test]
    fn current_is_signed() {
        let mut info = payload(ANALOG).unwrap();
        let at = 3 + 32 + 1 + 12;
        info[at..at + 2].copy_from_slice(&(-1234i16).to_be_bytes());
        assert_eq!(Analog::decode(&info).unwrap().current_a, -12.34);
    }

    #[test]
    fn decodes_the_protection_and_the_switches() {
        let s = Status::decode(&payload(STATUS).unwrap()).unwrap();
        assert_eq!(s.protections(), ["Cell voltage too high"]);
        assert!(s.full() && !s.charging_allowed() && s.discharging_allowed());
        assert_eq!((s.fault(), s.balancing_cells()), (0, vec![]));
    }

    #[test]
    fn balancing_bits_count_from_cell_one() {
        let mut info = payload(STATUS).unwrap();
        let at = 3 + 16 + 1 + 6 + 3 + 5;
        info[at] = 0b0001_0001;
        info[at + 1] = 0b1000_0000;
        assert_eq!(Status::decode(&info).unwrap().balancing_cells(), [1, 5, 16]);
    }

    #[test]
    fn any_damaged_byte_is_refused() {
        for frame in [ANALOG, STATUS] {
            for i in 0..frame.len() {
                let mut f = frame.to_vec();
                f[i] ^= 0x01;
                assert!(payload(&f).is_err(), "byte {i}");
                assert!(payload(&frame[..i]).is_err(), "cut at {i}");
            }
        }
    }

    #[test]
    fn short_or_wrong_data_never_panics() {
        for frame in [ANALOG, STATUS] {
            let info = payload(frame).unwrap();
            for i in 0..info.len() {
                let _ = Analog::decode(&info[..i]);
                let _ = Status::decode(&info[..i]);
            }
        }
        let mut two = payload(ANALOG).unwrap();
        two[1] = 2;
        assert!(Analog::decode(&two).is_err());
        let mut wrong = payload(ANALOG).unwrap();
        wrong[3] = 0; // cell 1 near 0 V while the pack reads 53.9 V
        assert!(Analog::decode(&wrong).is_err());
    }

    #[test]
    fn a_refusal_is_reported() {
        assert_eq!(payload(b"~250F4604C0040000FCBE\r"), Err(Error::Refused(4)));
    }

    #[test]
    fn a_reply_in_pieces_after_noise_is_read() {
        let mut f = fake(&[b"\x00\xff", &ANALOG[..60], &ANALOG[60..]]);
        let t = Duration::from_secs(1);
        assert!(ask(&mut f, 15, Query::Analog, t).is_ok());
        assert_eq!(f.sent, [request(15, Query::Analog)]);
        let t = Duration::from_millis(20);
        assert_eq!(ask(&mut f, 15, Query::Status, t), Err(Error::Timeout));
    }
}

//! A tiny Modbus RTU slave: the frame logic only, no I/O. Function codes 03 and
//! 04 (read), 06 and 16 (write). Written independently of eg4-reader's client.

pub const SIZE: usize = 1000;

pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= u16::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xA001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

fn with_crc(mut f: Vec<u8>) -> Vec<u8> {
    let c = crc16(&f);
    f.push((c & 0xFF) as u8);
    f.push((c >> 8) as u8);
    f
}

/// How many bytes the request starting `buf` needs, once the function code is
/// known. `None`: not enough bytes yet to tell.
pub fn request_len(buf: &[u8]) -> Option<usize> {
    let func = *buf.get(1)?;
    match func {
        0x03 | 0x04 | 0x06 => Some(8),
        0x10 => Some(9 + usize::from(*buf.get(6)?)),
        _ => Some(8), // unknown function: take 8 and answer with an exception
    }
}

/// What the slave did with one request, for the log.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Read {
        func: u8,
        start: u16,
        count: u16,
    },
    Write {
        func: u8,
        start: u16,
        values: Vec<u16>,
    },
    Refused {
        func: u8,
        start: u16,
    },
    BadCrc,
    OtherSlave,
}

impl std::fmt::Display for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Event::Read { func, start, count } => write!(f, "R{func:02} {start} {count}"),
            Event::Write {
                func,
                start,
                values,
            } => {
                let v: Vec<String> = values.iter().map(u16::to_string).collect();
                write!(f, "W{func:02} {start} {}", v.join(","))
            }
            Event::Refused { func, start } => write!(f, "X{func:02} {start}"),
            Event::BadCrc => write!(f, "BADCRC"),
            Event::OtherSlave => write!(f, "OTHERSLAVE"),
        }
    }
}

pub struct Slave {
    pub id: u8,
    pub regs: Vec<u16>,
}

fn writable(addr: usize) -> bool {
    (300..=337).contains(&addr) || (406..=426).contains(&addr)
}

impl Slave {
    pub fn new(id: u8) -> Slave {
        Slave {
            id,
            regs: vec![0; SIZE],
        }
    }

    fn exception(&self, func: u8, code: u8) -> Vec<u8> {
        with_crc(vec![self.id, func | 0x80, code])
    }

    /// One complete request frame in, `(reply, event)` out. No reply for a
    /// frame addressed to another slave or with a bad CRC (like real hardware).
    pub fn handle(&mut self, frame: &[u8]) -> (Option<Vec<u8>>, Event) {
        if frame.len() < 4 {
            return (None, Event::BadCrc);
        }
        let n = frame.len();
        let want = crc16(&frame[..n - 2]);
        if frame[n - 2] != (want & 0xFF) as u8 || frame[n - 1] != (want >> 8) as u8 {
            return (None, Event::BadCrc);
        }
        if frame[0] != self.id {
            return (None, Event::OtherSlave);
        }
        let func = frame[1];
        let be = |i: usize| u16::from_be_bytes([frame[i], frame[i + 1]]);
        match func {
            0x03 | 0x04 if n == 8 => {
                let (start, count) = (be(2), be(4));
                let ev = Event::Read { func, start, count };
                if count == 0 || count > 125 {
                    return (Some(self.exception(func, 3)), ev);
                }
                let (s, c) = (usize::from(start), usize::from(count));
                if s + c > SIZE {
                    return (Some(self.exception(func, 2)), ev);
                }
                let mut out = vec![self.id, func, (c * 2) as u8];
                for r in &self.regs[s..s + c] {
                    out.extend_from_slice(&r.to_be_bytes());
                }
                (Some(with_crc(out)), ev)
            }
            0x06 if n == 8 => {
                let (addr, val) = (be(2), be(4));
                if !writable(usize::from(addr)) {
                    return (
                        Some(self.exception(func, 2)),
                        Event::Refused { func, start: addr },
                    );
                }
                self.regs[usize::from(addr)] = val;
                (
                    Some(with_crc(frame[..6].to_vec())),
                    Event::Write {
                        func,
                        start: addr,
                        values: vec![val],
                    },
                )
            }
            0x10 if n >= 11 => {
                let (start, count) = (be(2), usize::from(be(4)));
                let bytes = usize::from(frame[6]);
                if bytes != count * 2 || n != 9 + bytes || count == 0 {
                    return (
                        Some(self.exception(func, 3)),
                        Event::Refused { func, start },
                    );
                }
                let s = usize::from(start);
                if (s..s + count).any(|a| !writable(a)) {
                    return (
                        Some(self.exception(func, 2)),
                        Event::Refused { func, start },
                    );
                }
                let mut values = Vec::new();
                for i in 0..count {
                    let v = be(7 + 2 * i);
                    self.regs[s + i] = v;
                    values.push(v);
                }
                (
                    Some(with_crc(frame[..6].to_vec())),
                    Event::Write {
                        func,
                        start,
                        values,
                    },
                )
            }
            _ => (
                Some(self.exception(func, 1)),
                Event::Refused { func, start: 0 },
            ),
        }
    }
}

/// The synthetic inverter, as raw registers. `profile` `a` is an off-grid unit
/// at midday with some PV; `b` is the same model in the evening on battery.
/// All numbers are made up. The serial is a synthetic string.
pub fn inverter(profile: char) -> Slave {
    let mut s = Slave::new(1);
    let neg = |v: i16| v as u16;
    let (serial, mode, vbat, ibat, pbat, pvv, pvi, pvp, pvchg, pvchi, out_p, load) = match profile {
        'a' => (
            "SYNTHEG40001",
            3u16,
            538u16,
            neg(-125),
            neg(-673),
            1450u16,
            80u16,
            1160u16,
            1100u16,
            205u16,
            612u16,
            21u16,
        ),
        _ => (
            "SYNTHEG40002",
            3,
            529,
            neg(-94),
            neg(-498),
            0,
            0,
            0,
            0,
            0,
            498,
            17,
        ),
    };
    // serial, registers 186..197, two ASCII characters each
    for (i, ch) in serial.as_bytes().chunks(2).enumerate() {
        s.regs[186 + i] = u16::from_be_bytes([ch[0], *ch.get(1).unwrap_or(&0)]);
    }
    let live: &[(usize, u16)] = &[
        (201, mode),
        (202, 0),
        (203, 0),
        (204, 0),
        (205, 1200),
        (206, 52),
        (207, 6000),
        (208, out_p + 12),
        (209, 0),
        (210, 1200),
        (211, 52),
        (212, 6000),
        (213, out_p),
        (214, out_p + 28),
        (215, vbat),
        (216, ibat),
        (217, pbat),
        (219, pvv),
        (220, pvi),
        (223, pvp),
        (224, pvchg),
        (225, load),
        (226, 41),
        (227, 38),
        (229, 0),
        (232, ibat),
        (233, 0),
        (234, pvchi),
    ];
    for (a, v) in live {
        s.regs[*a] = *v;
    }
    // flags: no faults; warning bit 0 "Mains zero crossing lost" (off-grid)
    s.regs[108] = 0;
    s.regs[109] = 1;
    // settings
    s.regs[301] = 2; // output priority PV-Battery-Utility
    s.regs[335] = 30; // equalization time, minutes
    s.regs[406] = 0;
    s.regs[420] = 1;
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use eg4_reader::decode;

    fn req(id: u8, func: u8, a: u16, b: u16) -> Vec<u8> {
        let mut f = vec![id, func];
        f.extend_from_slice(&a.to_be_bytes());
        f.extend_from_slice(&b.to_be_bytes());
        with_crc(f)
    }

    #[test]
    fn crc_matches_the_real_reader() {
        for data in [&b"\x01\x03\x00\xc8\x00\x32"[..], b"123456789", b""] {
            assert_eq!(crc16(data), eg4_reader::crc::crc16(data));
        }
    }

    #[test]
    fn read_write_and_exceptions() {
        let mut s = inverter('a');
        let (r, e) = s.handle(&req(1, 3, 200, 35));
        assert_eq!(
            e,
            Event::Read {
                func: 3,
                start: 200,
                count: 35
            }
        );
        let r = r.unwrap();
        assert_eq!(r.len(), 3 + 70 + 2);
        // write then read back
        let (r, e) = s.handle(&req(1, 6, 335, 600));
        assert!(matches!(e, Event::Write { .. }));
        assert_eq!(r.unwrap().len(), 8);
        assert_eq!(s.regs[335], 600);
        // read-only register refused, nothing stored
        let (r, e) = s.handle(&req(1, 6, 215, 1));
        assert!(matches!(e, Event::Refused { .. }));
        assert_eq!(r.unwrap()[1], 0x86);
        assert_eq!(s.regs[215], 538);
        // other slave, bad crc
        assert_eq!(s.handle(&req(2, 3, 200, 1)).1, Event::OtherSlave);
        let mut bad = req(1, 3, 200, 1);
        bad[7] ^= 1;
        assert_eq!(s.handle(&bad).1, Event::BadCrc);
        // too far
        assert_eq!(s.handle(&req(1, 3, 990, 20)).0.unwrap()[2], 2);
    }

    #[test]
    fn framing_lengths() {
        assert_eq!(request_len(&[1, 3]), Some(8));
        assert_eq!(request_len(&[1, 0x10, 0, 0, 0, 2, 4]), Some(13));
        assert_eq!(request_len(&[1]), None);
    }

    /// The register map decodes to the numbers the HA assertions expect.
    #[test]
    fn map_decodes_with_the_real_decoder() {
        let s = inverter('a');
        let live = decode::decode_live(&s.regs[200..235]).unwrap();
        assert_eq!(live.battery_voltage, 53.8);
        assert_eq!(live.battery_current, -12.5);
        assert_eq!(live.pv_power, 1160.0);
        assert_eq!(live.output_frequency, 60.0);
        assert_eq!(decode::working_mode_name(live.working_mode), "Off-Grid");
        assert_eq!(
            decode::decode_serial(&s.regs[186..198]).as_deref(),
            Some("SYNTHEG40001")
        );
        assert_eq!(decode::flags32(s.regs[108], s.regs[109]), 1);
    }
}

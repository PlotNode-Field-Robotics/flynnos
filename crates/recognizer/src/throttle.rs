//! Raspberry Pi power and thermal flags from `vcgencmd get_throttled`.
//!
//! The firmware returns a bit field, e.g. `throttled=0x50005`:
//!
//! | bit | now | bit | since boot |
//! |---|---|---|---|
//! | 0 | under-voltage | 16 | under-voltage has occurred |
//! | 1 | ARM frequency capped | 17 | frequency capping has occurred |
//! | 2 | currently throttled | 18 | throttling has occurred |
//! | 3 | soft temperature limit active | 19 | soft temperature limit has occurred |
//!
//! Other bits are kept in `raw` but not named.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Flags {
    pub under_voltage: bool,
    pub freq_capped: bool,
    pub throttled: bool,
    pub soft_temp_limit: bool,
}

impl Flags {
    fn from_nibble(n: u32) -> Flags {
        Flags {
            under_voltage: n & 0b0001 != 0,
            freq_capped: n & 0b0010 != 0,
            throttled: n & 0b0100 != 0,
            soft_temp_limit: n & 0b1000 != 0,
        }
    }

    pub fn any(&self) -> bool {
        self.under_voltage || self.freq_capped || self.throttled || self.soft_temp_limit
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Throttle {
    pub raw: u32,
    /// Bits 0-3.
    pub now: Flags,
    /// Bits 16-19.
    pub since_boot: Flags,
}

impl Throttle {
    pub fn decode(raw: u32) -> Throttle {
        Throttle {
            raw,
            now: Flags::from_nibble(raw & 0xF),
            since_boot: Flags::from_nibble((raw >> 16) & 0xF),
        }
    }

    /// Parse the output of `vcgencmd get_throttled` (`throttled=0x50005`).
    /// Hex with a `0x` prefix only (the firmware always prints that); the
    /// `throttled=` label is optional.
    pub fn parse(out: &str) -> Option<Throttle> {
        let s = out.trim();
        let s = s.strip_prefix("throttled=").unwrap_or(s).trim();
        let h = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))?;
        if h.is_empty() || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        Some(Throttle::decode(u32::from_str_radix(h, 16).ok()?))
    }

    /// Nothing wrong now (the panel's "power ok").
    pub fn ok_now(&self) -> bool {
        !self.now.any()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_every_named_bit() {
        let names = |f: Flags| {
            [
                f.under_voltage,
                f.freq_capped,
                f.throttled,
                f.soft_temp_limit,
            ]
        };
        for i in 0..4 {
            let t = Throttle::decode(1 << i);
            let mut want = [false; 4];
            want[i] = true;
            assert_eq!(names(t.now), want, "bit {i}");
            assert!(!t.since_boot.any());
            let t = Throttle::decode(1 << (16 + i));
            assert_eq!(names(t.since_boot), want, "bit {}", 16 + i);
            assert!(!t.now.any());
            assert!(t.ok_now());
        }
    }

    #[test]
    fn parses_vcgencmd_output() {
        assert_eq!(
            Throttle::parse("throttled=0x0\n").unwrap(),
            Throttle::default()
        );
        // Under-voltage now and throttled now, both also since boot.
        let t = Throttle::parse("throttled=0x50005").unwrap();
        assert_eq!(t.raw, 0x50005);
        assert!(t.now.under_voltage && t.now.throttled);
        assert!(!t.now.freq_capped && !t.now.soft_temp_limit);
        assert!(t.since_boot.under_voltage && t.since_boot.throttled);
        assert!(!t.ok_now());
        // Under-voltage since boot only: the panel's "ok, undervolt since boot".
        let t = Throttle::parse("throttled=0x50000").unwrap();
        assert!(t.ok_now() && t.since_boot.under_voltage);
        // Unnamed bits are kept in raw and ignored otherwise.
        let t = Throttle::parse("0xF0F0").unwrap();
        assert_eq!(t.raw, 0xF0F0);
        assert!(!t.now.any() && !t.since_boot.any());
        assert!(Throttle::parse("80000").is_none(), "hex only");
        assert!(Throttle::parse("0x").is_none());
        assert!(Throttle::parse("0x+5").is_none());
        assert!(Throttle::parse("throttled=").is_none());
        assert!(Throttle::parse("error=1 error_msg=\"Command not registered\"").is_none());
        assert!(Throttle::parse("throttled=0x1FFFFFFFF").is_none());
    }
}

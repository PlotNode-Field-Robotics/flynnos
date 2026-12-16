//! Durations written the way playbooks write them: `30s`, `15m`, `1h`,
//! `3d`, `2w`, or a plain number of seconds.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A duration in whole seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Hash)]
pub struct Dur(pub u64);

/// The longest duration accepted: one year. Anything longer is a typo.
pub const MAX_SECS: u64 = 366 * 24 * 3600;

impl Dur {
    /// Parse `30s`, `15m`, `1h`, `3d`, `2w` or `90` (seconds).
    pub fn parse(s: &str) -> Result<Dur, String> {
        let s = s.trim();
        if s.is_empty() || s.len() > 16 {
            return Err(format!("bad duration {s:?}"));
        }
        let (num, unit) = match s.char_indices().find(|(_, c)| !c.is_ascii_digit()) {
            Some((i, _)) => (&s[..i], &s[i..]),
            None => (s, "s"),
        };
        let n: u64 = num.parse().map_err(|_| format!("bad duration {s:?}"))?;
        let mult = match unit {
            "s" => 1,
            "m" => 60,
            "h" => 3600,
            "d" => 86_400,
            "w" => 7 * 86_400,
            _ => return Err(format!("bad duration unit in {s:?} (use s, m, h, d or w)")),
        };
        let secs = n
            .checked_mul(mult)
            .filter(|v| *v <= MAX_SECS)
            .ok_or_else(|| format!("duration {s:?} is longer than a year"))?;
        Ok(Dur(secs))
    }

    /// Whole seconds.
    pub fn secs(self) -> u64 {
        self.0
    }

    /// Milliseconds, for comparing with event times.
    pub fn ms(self) -> i64 {
        // The field is public, so a `Dur` may hold more than `MAX_SECS`;
        // saturate instead of wrapping.
        i64::try_from(self.0)
            .unwrap_or(i64::MAX)
            .saturating_mul(1000)
    }
}

impl std::fmt::Display for Dur {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = self.0;
        if s == 0 {
            write!(f, "0s")
        } else if s.is_multiple_of(7 * 86_400) {
            write!(f, "{}w", s / (7 * 86_400))
        } else if s.is_multiple_of(86_400) {
            write!(f, "{}d", s / 86_400)
        } else if s.is_multiple_of(3600) {
            write!(f, "{}h", s / 3600)
        } else if s.is_multiple_of(60) {
            write!(f, "{}m", s / 60)
        } else {
            write!(f, "{s}s")
        }
    }
}

impl Serialize for Dur {
    fn serialize<S: Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        ser.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Dur {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Dur, D::Error> {
        let s = String::deserialize(de)?;
        Dur::parse(&s).map_err(serde::de::Error::custom)
    }
}

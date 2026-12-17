//! Home Assistant run-time counters as maintenance meter readings ("hours
//! nobody typed", Portal stage 10). This file is the pure part: [`decide`]
//! looks at one sample of one entity and says whether to write a reading or
//! why not. It reads no clock, no ledger and no `Tiles`; the caller passes
//! everything in and does the writing (flynnosd's `ha_meters`).
//!
//! The rules, all of them about not writing something untrue to a ledger
//! from outside data (RL-16, RL-52):
//!
//! * a value that is not fresh is never recorded (the link says stale), nor
//!   is one that is missing, `unavailable`, `unknown`, not a number, not
//!   finite, negative or absurdly large;
//! * the value is Home Assistant's number times `scale`, never anything
//!   made up: no interpolation, no carrying a value forward;
//! * a value lower than the last reading is never recorded as a normal
//!   reading: a counter reset or a glitch. Resets are a person's decision, so
//!   the answer is [`Reason::WentDown`];
//! * a rise smaller than `step` is not worth a reading, and at most one
//!   reading is written per `every_min`;
//! * the first sample after a start only seeds the state. It records
//!   something only if the ledger has no reading for the meter yet, so a
//!   restart never writes the same reading twice.

use crate::config::MeterCfg;
use serde_json::{Value, json};

/// The largest value (after `scale`) that is believed. A counter beyond this
/// is a glitch or a wrong `scale`, not a reading.
pub const MAX_VALUE: f64 = 1e9;

/// Values are kept to this many decimals, so `scale` multiplication noise
/// (`7.500000000000001`) never reaches the ledger.
const DECIMALS: f64 = 1e6;

/// Slack for comparing two readings that were rounded the same way.
const EPS: f64 = 1e-9;

/// What the caller knows about the ledger and about this meter since it
/// started. Make one per configured meter with [`MeterState::default`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeterState {
    /// The latest reading of the meter in the ledger (value, and when it was
    /// taken in ms). The caller sets it before each [`decide`]; it is `None`
    /// while the meter has no reading yet.
    pub ledger_last: Option<LedgerLast>,
    /// A first numeric sample has been seen since the start.
    pub seeded: bool,
    /// The last numeric, fresh value seen (after `scale`).
    pub last_seen: Option<f64>,
    /// When this run last wrote a reading (ms).
    pub last_recorded_at: Option<i64>,
}

/// The latest reading in the ledger for a meter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LedgerLast {
    pub value: f64,
    /// When it was taken, ms since the epoch.
    pub at_ms: i64,
}

/// One look at an entity: what `Tiles` holds for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample<'a> {
    /// The state text as Home Assistant sent it; `None` when it has no value.
    pub state: Option<&'a str>,
    /// The link says the value is still true (not stale).
    pub fresh: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The value is not fresh: the link is down or silent.
    Stale,
    /// No value yet.
    Unknown,
    /// Home Assistant says `unavailable` or `unknown`.
    Unavailable,
    /// Not a number, or not a finite one.
    NotNumeric,
    /// Below zero.
    Negative,
    /// Above [`MAX_VALUE`] once scaled.
    OutOfRange,
    /// Lower than the last reading: a reset or a glitch, left to a person.
    WentDown,
    /// The first sample since the start; it only seeds.
    Seeding,
    /// A reading was written less than `every_min` ago.
    TooSoon,
    /// The rise over the last reading is less than `step`.
    BelowStep,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Stale => "stale",
            Reason::Unknown => "unknown",
            Reason::Unavailable => "unavailable",
            Reason::NotNumeric => "not a number",
            Reason::Negative => "negative",
            Reason::OutOfRange => "out of range",
            Reason::WentDown => "went down",
            Reason::Seeding => "seeding",
            Reason::TooSoon => "too soon",
            Reason::BelowStep => "below step",
        }
    }

    /// A reason a person should hear about (once, not every minute). The
    /// rest are the normal weather of a sensor.
    pub fn worth_a_log_line(self) -> bool {
        matches!(
            self,
            Reason::WentDown | Reason::NotNumeric | Reason::Negative | Reason::OutOfRange
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Decision {
    /// Write a reading of this value (already scaled).
    Record {
        value: f64,
    },
    Skip(Reason),
}

fn round(v: f64) -> f64 {
    let r = (v * DECIMALS).round() / DECIMALS;
    // no negative zero in a ledger
    if r == 0.0 { 0.0 } else { r }
}

/// The scaled value of a sample, or why it is not usable. Staleness comes
/// before the text: a number (or a word) from a stale link is not looked at.
pub fn value_of(sample: Sample<'_>, cfg: &MeterCfg) -> Result<f64, Reason> {
    let Some(text) = sample.state else {
        return Err(Reason::Unknown);
    };
    if !sample.fresh {
        return Err(Reason::Stale);
    }
    let text = text.trim();
    if text == "unavailable" || text == "unknown" {
        return Err(Reason::Unavailable);
    }
    let raw: f64 = text.parse().map_err(|_| Reason::NotNumeric)?;
    if !raw.is_finite() {
        return Err(Reason::NotNumeric);
    }
    let v = raw * cfg.scale;
    if !v.is_finite() {
        return Err(Reason::OutOfRange);
    }
    if v < 0.0 {
        return Err(Reason::Negative);
    }
    if v > MAX_VALUE {
        return Err(Reason::OutOfRange);
    }
    Ok(round(v))
}

/// Should this sample become a reading? Pure: `state` is not changed (see
/// [`step`] and [`MeterState::recorded`]).
pub fn decide(state: &MeterState, sample: Sample<'_>, now: i64, cfg: &MeterCfg) -> Decision {
    let value = match value_of(sample, cfg) {
        Ok(v) => v,
        Err(r) => return Decision::Skip(r),
    };
    if let Some(l) = state.ledger_last
        && value < l.value - EPS
    {
        return Decision::Skip(Reason::WentDown);
    }
    if !state.seeded {
        return if state.ledger_last.is_none() {
            Decision::Record { value }
        } else {
            Decision::Skip(Reason::Seeding)
        };
    }
    let last_at = [state.last_recorded_at, state.ledger_last.map(|l| l.at_ms)]
        .into_iter()
        .flatten()
        .max();
    if let Some(at) = last_at
        && now.saturating_sub(at) < i64::from(cfg.every_min) * 60_000
    {
        return Decision::Skip(Reason::TooSoon);
    }
    match state.ledger_last {
        // nothing in the ledger (yet): the first reading, whatever it is
        None => Decision::Record { value },
        Some(l) if value - l.value >= cfg.step - EPS => Decision::Record { value },
        Some(_) => Decision::Skip(Reason::BelowStep),
    }
}

impl MeterState {
    /// A reading of `value` was written at `now`.
    pub fn recorded(&mut self, value: f64, now: i64) {
        self.ledger_last = Some(LedgerLast { value, at_ms: now });
        self.last_recorded_at = Some(now);
    }
}

/// [`decide`], then note the sample: a usable one seeds the state.
pub fn step(state: &mut MeterState, sample: Sample<'_>, now: i64, cfg: &MeterCfg) -> Decision {
    let d = decide(state, sample, now, cfg);
    if let Ok(v) = value_of(sample, cfg) {
        state.seeded = true;
        state.last_seen = Some(v);
    }
    d
}

/// The JSON number of a reading. A whole value is an integer: the ledger
/// refuses `5.0`, so readings hash the same everywhere.
pub fn json_value(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() < 9.0e15 {
        json!(v as i64)
    } else {
        json!(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;
    /// 2027-01-15 08:00 UTC; any instant will do.
    const T0: i64 = 1_800_000_000_000;

    fn cfg() -> MeterCfg {
        MeterCfg {
            entity: "sensor.example_runtime".into(),
            asset: "AS-1".into(),
            meter: "runtime".into(),
            unit: Some("h".into()),
            step: 1.0,
            every_min: 60,
            scale: 1.0,
        }
    }

    fn fresh(s: &str) -> Sample<'_> {
        Sample {
            state: Some(s),
            fresh: true,
        }
    }

    /// Pump A's meter: 100 h in the ledger, taken at `T0`, and a run that has
    /// already seen a sample.
    fn running() -> MeterState {
        MeterState {
            ledger_last: Some(LedgerLast {
                value: 100.0,
                at_ms: T0,
            }),
            seeded: true,
            last_seen: Some(100.0),
            last_recorded_at: None,
        }
    }

    fn rec(value: f64) -> Decision {
        Decision::Record { value }
    }

    fn skip(r: Reason) -> Decision {
        Decision::Skip(r)
    }

    #[test]
    fn a_rise_is_recorded_only_from_the_step_up() {
        let c = cfg();
        let st = running();
        let later = T0 + 61 * MIN;
        assert_eq!(
            decide(&st, fresh("100"), later, &c),
            skip(Reason::BelowStep)
        );
        assert_eq!(
            decide(&st, fresh("100.5"), later, &c),
            skip(Reason::BelowStep)
        );
        assert_eq!(
            decide(&st, fresh("100.999"), later, &c),
            skip(Reason::BelowStep)
        );
        // exactly the step records, and so does more
        assert_eq!(decide(&st, fresh("101"), later, &c), rec(101.0));
        assert_eq!(decide(&st, fresh("101.5"), later, &c), rec(101.5));
        assert_eq!(decide(&st, fresh("160"), later, &c), rec(160.0));
        // a bigger step moves the line
        let c5 = MeterCfg { step: 5.0, ..cfg() };
        assert_eq!(
            decide(&st, fresh("104.9"), later, &c5),
            skip(Reason::BelowStep)
        );
        assert_eq!(decide(&st, fresh("105"), later, &c5), rec(105.0));
        // a step like 0.1 is not lost to float noise
        let c01 = MeterCfg { step: 0.1, ..cfg() };
        let st = MeterState {
            ledger_last: Some(LedgerLast {
                value: 0.2,
                at_ms: T0,
            }),
            ..running()
        };
        assert_eq!(decide(&st, fresh("0.3"), later, &c01), rec(0.3));
    }

    #[test]
    fn at_most_one_reading_per_window() {
        let c = cfg();
        let st = running();
        // a fast second sample, even with a big rise
        assert_eq!(
            decide(&st, fresh("150"), T0 + 10 * MIN, &c),
            skip(Reason::TooSoon)
        );
        assert_eq!(
            decide(&st, fresh("150"), T0 + 59 * MIN, &c),
            skip(Reason::TooSoon)
        );
        assert_eq!(decide(&st, fresh("150"), T0 + 60 * MIN, &c), rec(150.0));
        // the window counts from this run's own last write too
        let mut st = running();
        st.recorded(101.0, T0 + 61 * MIN);
        assert_eq!(
            decide(&st, fresh("120"), T0 + 100 * MIN, &c),
            skip(Reason::TooSoon)
        );
        assert_eq!(decide(&st, fresh("120"), T0 + 121 * MIN, &c), rec(120.0));
        // and every_min is the config's
        let c15 = MeterCfg {
            every_min: 15,
            ..cfg()
        };
        assert_eq!(
            decide(&running(), fresh("150"), T0 + 15 * MIN, &c15),
            rec(150.0)
        );
        assert_eq!(
            decide(&running(), fresh("150"), T0 + 14 * MIN, &c15),
            skip(Reason::TooSoon)
        );
    }

    #[test]
    fn a_lower_value_is_never_a_reading() {
        let c = cfg();
        let st = running();
        let later = T0 + 600 * MIN;
        assert_eq!(decide(&st, fresh("99"), later, &c), skip(Reason::WentDown));
        assert_eq!(decide(&st, fresh("0"), later, &c), skip(Reason::WentDown));
        assert_eq!(
            decide(&st, fresh("99.999"), later, &c),
            skip(Reason::WentDown)
        );
        // also as the very first sample after a start, and inside the window
        let first = MeterState {
            seeded: false,
            ..running()
        };
        assert_eq!(
            decide(&first, fresh("3"), later, &c),
            skip(Reason::WentDown)
        );
        assert_eq!(
            decide(&st, fresh("3"), T0 + MIN, &c),
            skip(Reason::WentDown)
        );
        // going down is not the same as staying put
        assert_eq!(
            decide(&st, fresh("100"), later, &c),
            skip(Reason::BelowStep)
        );
    }

    #[test]
    fn stale_unknown_and_unusable_values_are_never_recorded() {
        let c = cfg();
        let st = running();
        let later = T0 + 600 * MIN;
        // a number, but the link is stale
        let stale = Sample {
            state: Some("500"),
            fresh: false,
        };
        assert_eq!(decide(&st, stale, later, &c), skip(Reason::Stale));
        // stale beats every other reason, and holds with an empty ledger too
        let empty = MeterState::default();
        assert_eq!(decide(&empty, stale, later, &c), skip(Reason::Stale));
        let stale_text = Sample {
            state: Some("unavailable"),
            fresh: false,
        };
        assert_eq!(decide(&st, stale_text, later, &c), skip(Reason::Stale));
        // no value at all
        let none = Sample {
            state: None,
            fresh: true,
        };
        assert_eq!(decide(&st, none, later, &c), skip(Reason::Unknown));
        assert_eq!(decide(&empty, none, later, &c), skip(Reason::Unknown));
        // no value is "unknown" whether or not the link is fresh
        let none_stale = Sample {
            state: None,
            fresh: false,
        };
        assert_eq!(decide(&st, none_stale, later, &c), skip(Reason::Unknown));
        // Home Assistant's own words
        for s in ["unavailable", "unknown", " unavailable "] {
            assert_eq!(
                decide(&st, fresh(s), later, &c),
                skip(Reason::Unavailable),
                "{s}"
            );
            assert_eq!(
                decide(&empty, fresh(s), later, &c),
                skip(Reason::Unavailable),
                "{s}"
            );
        }
        // not numbers
        for s in [
            "", "on", "abc", "12 h", "1,5", "NaN", "nan", "inf", "-inf", "infinity",
        ] {
            assert_eq!(
                decide(&st, fresh(s), later, &c),
                skip(Reason::NotNumeric),
                "{s:?}"
            );
            assert_eq!(
                decide(&empty, fresh(s), later, &c),
                skip(Reason::NotNumeric),
                "{s:?}"
            );
        }
        // negative, and huge
        for s in ["-1", "-0.001", "-1e9"] {
            assert_eq!(
                decide(&empty, fresh(s), later, &c),
                skip(Reason::Negative),
                "{s}"
            );
        }
        for s in ["1000000001", "1e300", "1e999"] {
            let want = if s == "1e999" {
                Reason::NotNumeric
            } else {
                Reason::OutOfRange
            };
            assert_eq!(decide(&empty, fresh(s), later, &c), skip(want), "{s}");
        }
        // the largest believed value still records
        assert_eq!(decide(&empty, fresh("1000000000"), later, &c), rec(1e9));
        // a scale that pushes a sane number out of range is out of range
        let big = MeterCfg {
            scale: 1e9,
            ..cfg()
        };
        assert_eq!(
            decide(&empty, fresh("5"), later, &big),
            skip(Reason::OutOfRange)
        );
        // an unlucky scale cannot make a negative or NaN either
        assert_eq!(decide(&empty, fresh("0"), later, &c), rec(0.0));
    }

    #[test]
    fn the_first_sample_after_a_start_only_seeds_unless_the_ledger_is_empty() {
        let c = cfg();
        // the ledger already has a reading: nothing is written
        let mut st = MeterState {
            seeded: false,
            last_seen: None,
            ..running()
        };
        let later = T0 + 600 * MIN;
        assert_eq!(decide(&st, fresh("150"), later, &c), skip(Reason::Seeding));
        assert_eq!(
            step(&mut st, fresh("150"), later, &c),
            skip(Reason::Seeding)
        );
        assert!(st.seeded);
        assert_eq!(st.last_seen, Some(150.0));
        // the next sample is judged by the rules: a rise over the ledger
        assert_eq!(decide(&st, fresh("150"), later + MIN, &c), rec(150.0));

        // no reading in the ledger yet: the first one is written, whatever it is
        let mut empty = MeterState::default();
        assert_eq!(decide(&empty, fresh("0"), T0, &c), rec(0.0));
        assert_eq!(step(&mut empty, fresh("4321.5"), T0, &c), rec(4321.5));
        // an unusable first sample does not seed
        let mut st = MeterState {
            seeded: false,
            last_seen: None,
            ..running()
        };
        step(&mut st, fresh("unavailable"), later, &c);
        step(
            &mut st,
            Sample {
                state: Some("150"),
                fresh: false,
            },
            later,
            &c,
        );
        assert!(!st.seeded && st.last_seen.is_none());
        assert_eq!(decide(&st, fresh("150"), later, &c), skip(Reason::Seeding));
    }

    #[test]
    fn a_restart_does_not_write_the_same_reading_twice() {
        let c = cfg();
        let mut st = MeterState::default();
        // first run: empty ledger, one reading
        let d = step(&mut st, fresh("100"), T0, &c);
        assert_eq!(d, rec(100.0));
        st.recorded(100.0, T0);
        // later in the same run: no change, no new reading
        assert_eq!(
            step(&mut st, fresh("100"), T0 + 61 * MIN, &c),
            skip(Reason::BelowStep)
        );
        // restart: a new state, the ledger value passed in
        let mut st = MeterState {
            ledger_last: Some(LedgerLast {
                value: 100.0,
                at_ms: T0,
            }),
            ..MeterState::default()
        };
        assert_eq!(
            step(&mut st, fresh("100"), T0 + 2 * MIN, &c),
            skip(Reason::Seeding)
        );
        assert_eq!(
            step(&mut st, fresh("100"), T0 + 3 * MIN, &c),
            skip(Reason::TooSoon)
        );
        assert_eq!(
            step(&mut st, fresh("100"), T0 + 70 * MIN, &c),
            skip(Reason::BelowStep)
        );
        // and a rise after that is written once
        assert_eq!(step(&mut st, fresh("102"), T0 + 71 * MIN, &c), rec(102.0));
        st.recorded(102.0, T0 + 71 * MIN);
        assert_eq!(
            step(&mut st, fresh("102"), T0 + 72 * MIN, &c),
            skip(Reason::TooSoon)
        );
    }

    #[test]
    fn scale_turns_home_assistants_number_into_the_meters_unit() {
        let seconds_to_hours = MeterCfg {
            scale: 0.000277778,
            ..cfg()
        };
        let st = MeterState::default();
        let Decision::Record { value } = decide(&st, fresh("36000"), T0, &seconds_to_hours) else {
            panic!("an empty ledger takes the first reading")
        };
        assert!((value - 10.000008).abs() < 1e-9, "{value}");
        // a decimal that is exact stays exact (Wh to kWh)
        let kwh = MeterCfg {
            scale: 0.001,
            ..cfg()
        };
        assert_eq!(decide(&st, fresh("12345"), T0, &kwh), rec(12.345));
        let double = MeterCfg {
            scale: 2.0,
            ..cfg()
        };
        assert_eq!(decide(&st, fresh("5"), T0, &double), rec(10.0));
        // the step is in the meter's unit, after the scale
        let st = running();
        let later = T0 + 61 * MIN;
        let mins = MeterCfg {
            scale: 1.0 / 60.0,
            ..cfg()
        };
        assert_eq!(
            decide(&st, fresh("6059"), later, &mins),
            skip(Reason::BelowStep)
        );
        assert_eq!(decide(&st, fresh("6060"), later, &mins), rec(101.0));
        // the going-down check is after the scale too
        assert_eq!(
            decide(&st, fresh("5999"), later, &mins),
            skip(Reason::WentDown)
        );
    }

    #[test]
    fn decide_is_pure() {
        let c = cfg();
        let st = running();
        let before = st.clone();
        for s in ["150", "x", "50"] {
            let a = decide(&st, fresh(s), T0 + 600 * MIN, &c);
            let b = decide(&st, fresh(s), T0 + 600 * MIN, &c);
            assert_eq!(a, b);
        }
        assert_eq!(st, before);
    }

    #[test]
    fn a_whole_value_is_an_integer_in_json_and_a_decimal_stays_one() {
        assert_eq!(json_value(5.0).to_string(), "5");
        assert_eq!(json_value(0.0).to_string(), "0");
        assert_eq!(json_value(104230.0).to_string(), "104230");
        assert_eq!(json_value(12.345).to_string(), "12.345");
        assert_eq!(json_value(1e9).to_string(), "1000000000");
    }

    #[test]
    fn only_the_loud_reasons_are_worth_a_log_line() {
        for r in [
            Reason::WentDown,
            Reason::NotNumeric,
            Reason::Negative,
            Reason::OutOfRange,
        ] {
            assert!(r.worth_a_log_line(), "{r:?}");
        }
        for r in [
            Reason::Stale,
            Reason::Unknown,
            Reason::Unavailable,
            Reason::Seeding,
            Reason::TooSoon,
            Reason::BelowStep,
        ] {
            assert!(!r.worth_a_log_line(), "{r:?}");
        }
    }
}

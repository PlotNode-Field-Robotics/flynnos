//! Plain data types for series, triggers and results.

use jiff::Timestamp;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

/// Day of the week. Weeks start on Monday.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Weekday {
    #[cfg_attr(feature = "serde", serde(rename = "MO"))]
    Mon,
    #[cfg_attr(feature = "serde", serde(rename = "TU"))]
    Tue,
    #[cfg_attr(feature = "serde", serde(rename = "WE"))]
    Wed,
    #[cfg_attr(feature = "serde", serde(rename = "TH"))]
    Thu,
    #[cfg_attr(feature = "serde", serde(rename = "FR"))]
    Fri,
    #[cfg_attr(feature = "serde", serde(rename = "SA"))]
    Sat,
    #[cfg_attr(feature = "serde", serde(rename = "SU"))]
    Sun,
}

impl Weekday {
    /// 0 for Monday up to 6 for Sunday.
    pub fn index(self) -> i64 {
        self as i64
    }
}

/// A weekday with an optional position in the month.
///
/// `nth: None` means every such weekday. `Some(1)` is the first, `Some(-1)` the
/// last. Positions only make sense for monthly and yearly rules. Stored as an
/// RRULE string: `"SA"`, `"1SA"`, `"-1FR"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByDay {
    pub nth: Option<i8>,
    pub weekday: Weekday,
}

impl ByDay {
    pub fn every(weekday: Weekday) -> Self {
        Self { nth: None, weekday }
    }
    pub fn nth(nth: i8, weekday: Weekday) -> Self {
        Self {
            nth: Some(nth),
            weekday,
        }
    }
}

/// A day of the month. A month without that day (the 31st in April) has no
/// occurrence; use `Last` for "the last day". Stored as 1 to 31, or -1 for the
/// last day (RRULE `BYMONTHDAY=-1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonthDay {
    /// 1 to 31.
    Day(u8),
    /// The last day of the month.
    Last,
}

/// Base unit of a calendar rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Freq {
    #[cfg_attr(feature = "serde", serde(rename = "daily"))]
    Day,
    #[cfg_attr(feature = "serde", serde(rename = "weekly"))]
    Week,
    #[cfg_attr(feature = "serde", serde(rename = "monthly"))]
    Month,
    #[cfg_attr(feature = "serde", serde(rename = "yearly"))]
    Year,
}

/// Wall-clock time of day for calendar occurrences. Stored as `"HH:MM"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeOfDay {
    pub hour: u8,
    pub minute: u8,
}

/// A calendar rule, an RRULE-like subset.
///
/// Every `interval` days, weeks, months or years, counted from the series start
/// date. With no `by_*` list, the rule follows the start date: the same weekday
/// (weekly), the same day of month (monthly) or the same month and day
/// (yearly). Those start-derived days clamp to month end, since the owner never
/// typed them (Jan 31 monthly gives Feb 28; Feb 29 yearly gives Feb 28 in common
/// years). Days typed in `by_month_day` are never clamped: a month without that
/// day is skipped, and a day that no chosen month has (Feb 30) is rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct CalendarRule {
    pub freq: Freq,
    /// At least 1.
    #[cfg_attr(feature = "serde", serde(default = "one"))]
    pub interval: u32,
    /// Weekly: the days of the week. Monthly and yearly: weekdays in the month,
    /// optionally the nth one. Not allowed for daily rules.
    #[cfg_attr(feature = "serde", serde(default))]
    pub by_day: Vec<ByDay>,
    /// Monthly and yearly: days of the month. With `by_weekday` too, only days
    /// that are also one of those weekdays are kept (Friday the 13th).
    #[cfg_attr(feature = "serde", serde(default))]
    pub by_month_day: Vec<MonthDay>,
    /// Yearly only: months, 1 to 12.
    #[cfg_attr(feature = "serde", serde(default))]
    pub by_month: Vec<u8>,
    /// Local time of each occurrence. A time skipped by a DST jump moves
    /// forward by the length of the jump; a repeated time uses the first one.
    #[cfg_attr(feature = "serde", serde(default = "nine"))]
    pub time: TimeOfDay,
    /// Where this rule's interval phase starts. `None` means the series start.
    /// "Move from now on" sets it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub dtstart: Option<Timestamp>,
}

#[cfg(feature = "serde")]
fn one() -> u32 {
    1
}
#[cfg(feature = "serde")]
fn nine() -> TimeOfDay {
    TimeOfDay { hour: 9, minute: 0 }
}

impl CalendarRule {
    /// A rule with only a frequency and interval, at 09:00 local.
    pub fn every(interval: u32, freq: Freq) -> Self {
        Self {
            freq,
            interval,
            by_day: Vec::new(),
            by_month_day: Vec::new(),
            by_month: Vec::new(),
            time: TimeOfDay { hour: 9, minute: 0 },
            dtstart: None,
        }
    }
}

/// Calendar units for the since-done interval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Unit {
    Day,
    Week,
    Month,
    Year,
}

/// A span of calendar time, for example 6 months. Stored as an ISO 8601
/// duration: `"P6M"`, `"P1Y"`, `"P2W"`, `"P10D"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    pub amount: u32,
    pub unit: Unit,
}

/// Fires every `every` units of a named meter after the reading at the last
/// completion (for example +5000 miles).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct MeterTrigger {
    /// The asset the meter belongs to, when meters are per asset.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub asset: Option<String>,
    pub meter: String,
    /// Finite and greater than zero.
    pub every: f64,
    /// A reading this far (or less) below the previous one is noise and is
    /// ignored (default 0.5, half a unit of the meter). A larger drop, or a reading marked `reset`, is a meter reset or
    /// replacement: the remaining distance carries over to the new meter.
    #[cfg_attr(feature = "serde", serde(default = "half"))]
    pub dip_tolerance: f64,
    /// Readings older than this many days before the newest reading are left
    /// out of the rate projection. 0 uses every reading since the baseline.
    #[cfg_attr(feature = "serde", serde(default = "ninety"))]
    pub rate_window_days: u32,
}

#[cfg(feature = "serde")]
fn ninety() -> u32 {
    90
}
#[cfg(feature = "serde")]
fn half() -> f64 {
    0.5
}

impl MeterTrigger {
    /// A trigger with the default tolerance (half a unit of the meter) and a
    /// 90-day rate window.
    pub fn new(meter: &str, every: f64) -> Self {
        Self {
            asset: None,
            meter: meter.to_string(),
            every,
            dip_tolerance: 0.5,
            rate_window_days: 90,
        }
    }
}

/// One way a series becomes due. A series is due when its first trigger fires.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Trigger {
    Calendar(CalendarRule),
    /// This long after the last completion (or the series start, for the first
    /// instance).
    SinceDone(Interval),
    Meter(MeterTrigger),
}

/// Which date of the instance the computed anchor date lands on; the other
/// dates keep their offset from it (spec 7). The engine returns the anchor
/// date; applying the offsets is the ticket crate's job.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Anchor {
    Start,
    Planned,
    #[default]
    Due,
}

/// What happens to calendar occurrences that passed while the last instance was
/// open Always exactly one instance is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Missed {
    /// The next occurrence after the previous anchor date, even if already
    /// past: the new instance starts overdue.
    #[default]
    Keep,
    /// The first occurrence on or after now (or the completion, if later).
    CatchUp,
    /// Like `CatchUp`, and each skipped occurrence is returned in
    /// `Plan::skipped` so the series can record it.
    Skip,
}

/// When a series stops producing instances.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum End {
    #[default]
    Never,
    /// Total number of instances the series ever produces.
    #[cfg_attr(feature = "serde", serde(rename = "after"))]
    AfterCount(u32),
    /// No hard due date after this instant. A meter estimate is a guess, so it
    /// never ends a series: while only estimates exist the series stays open
    /// (and an estimate earlier than the limit keeps it open too).
    Until(Timestamp),
}

/// "Due soon" window.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Warning {
    /// Show as due soon this many calendar days (local time, DST-safe) before a
    /// time-based due date.
    #[cfg_attr(feature = "serde", serde(default))]
    pub days: u32,
    /// Show as due soon this many meter units before the target.
    #[cfg_attr(feature = "serde", serde(default))]
    pub units: f64,
}

/// A recurring series: triggers plus options.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Series {
    /// Stored-format version, see [`SCHEMA_VERSION`].
    #[cfg_attr(feature = "serde", serde(default = "schema_version"))]
    pub v: u32,
    /// One or more; the series is due when the first one fires.
    pub triggers: Vec<Trigger>,
    #[cfg_attr(feature = "serde", serde(default))]
    pub anchor: Anchor,
    #[cfg_attr(feature = "serde", serde(default))]
    pub missed: Missed,
    #[cfg_attr(feature = "serde", serde(default, rename = "warn"))]
    pub warning: Warning,
    #[cfg_attr(feature = "serde", serde(default))]
    pub end: End,
    /// When the series began. The first instance and the calendar phase start
    /// here.
    pub start: Timestamp,
    /// IANA time zone name, for example `America/Phoenix`.
    pub tz: String,
}

/// The stored-format version written by this crate. Readers accept this and
/// older versions; unknown fields are ignored, missing ones take defaults.
pub const SCHEMA_VERSION: u32 = 1;

#[cfg(feature = "serde")]
fn schema_version() -> u32 {
    SCHEMA_VERSION
}

impl Series {
    /// A series with the default options: anchor due, missed keep, no warning,
    /// never ends. `tz` always comes from the caller (the install's home zone,
    /// decision F-013: America/Phoenix by default, configurable); the engine
    /// has no zone of its own.
    pub fn new(triggers: Vec<Trigger>, start: Timestamp, tz: &str) -> Self {
        Self {
            v: SCHEMA_VERSION,
            triggers,
            anchor: Anchor::default(),
            missed: Missed::default(),
            warning: Warning::default(),
            end: End::default(),
            start,
            tz: tz.to_string(),
        }
    }
}

/// A meter reading.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Reading {
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub asset: Option<String>,
    pub meter: String,
    pub at: Timestamp,
    pub value: f64,
    /// The meter was reset or replaced at this reading (the value restarts).
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "is_false"))]
    pub reset: bool,
}

#[cfg(feature = "serde")]
fn is_false(b: &bool) -> bool {
    !*b
}

/// A meter's value at the last completion (or when the series began).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Baseline {
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub asset: Option<String>,
    pub meter: String,
    pub value: f64,
}

/// Everything the engine knows about the past of a series.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct State {
    /// Stored-format version, see [`SCHEMA_VERSION`].
    #[cfg_attr(feature = "serde", serde(default = "schema_version"))]
    pub v: u32,
    /// The rule date (not any manual override) of the instance that just
    /// closed. `None` before the first instance.
    #[cfg_attr(feature = "serde", serde(default))]
    pub last_scheduled: Option<Timestamp>,
    /// When the last instance was completed as done. A `wont_do` close does not
    /// move it.
    #[cfg_attr(feature = "serde", serde(default))]
    pub last_completed: Option<Timestamp>,
    /// Instances closed so far, for [`End::AfterCount`].
    #[cfg_attr(feature = "serde", serde(default))]
    pub closed_count: u32,
    #[cfg_attr(feature = "serde", serde(default))]
    pub baselines: Vec<Baseline>,
    /// Any order; readings from before the last completion are ignored.
    #[cfg_attr(feature = "serde", serde(default))]
    pub readings: Vec<Reading>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            v: SCHEMA_VERSION,
            last_scheduled: None,
            last_completed: None,
            closed_count: 0,
            baselines: Vec::new(),
            readings: Vec::new(),
        }
    }
}

/// Which trigger produced a date.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum TriggerKind {
    Calendar,
    SinceDone,
    Meter,
}

/// A date and the reason for it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Fire {
    /// Index into `Series::triggers`.
    pub trigger: usize,
    pub kind: TriggerKind,
    pub at: Timestamp,
    /// True for a meter date projected from the reading rate. An estimate is
    /// never a hard due date.
    pub estimated: bool,
}

/// Show-state of the open instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Status {
    NotYet,
    DueSoon,
    /// A hard due date or a reached meter target has passed. Never set by an
    /// estimate alone.
    Overdue,
}

/// The next instance.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Next {
    /// The series anchor, echoed so the caller knows which date of the
    /// instance `due`/`hard_due` set.
    pub anchor: Anchor,
    /// Every trigger that has a date, in trigger order.
    pub fires: Vec<Fire>,
    /// Whichever fires first (hard dates win ties). `None` when no trigger has
    /// a date yet, for example a meter with no rate.
    pub due: Option<Fire>,
    /// The earliest date that is not an estimate: the only one safe to write as
    /// a hard due date.
    pub hard_due: Option<Fire>,
    /// Triggers with no date yet (meter without baseline or rate).
    pub unresolved: Vec<usize>,
    pub status: Status,
}

/// Why a series stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum EndReason {
    CountReached,
    UntilPassed,
}

/// The result of closing an instance: the one instance to open now.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Plan {
    /// Calendar occurrences passed over by [`Missed::Skip`], oldest first, for
    /// the series to record (capped, see `skipped_truncated`).
    pub skipped: Vec<Timestamp>,
    pub skipped_truncated: bool,
    /// The next open instance, unless the series ended.
    pub next: Option<Next>,
    pub ended: Option<EndReason>,
}

/// Why a series or request is not valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    NoTriggers,
    ZeroInterval,
    BadMonthDay(u8),
    BadMonth(u8),
    BadNth(i8),
    BadTime,
    BadMeterValue,
    /// A change that cannot be made without dropping or guessing part of the
    /// rule. The caller should put the question to the owner.
    NeedsOwner(&'static str),
    /// Stored with a newer format version than this crate reads.
    UnknownVersion(u32),
    UnknownTimeZone(String),
    /// A combination the rule cannot express, with the reason.
    Unsupported(&'static str),
    OutOfRange,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::NoTriggers => write!(f, "a series needs at least one trigger"),
            Error::ZeroInterval => write!(f, "an interval must be at least 1"),
            Error::BadMonthDay(d) => write!(f, "day of month {d} is not 1 to 31"),
            Error::BadMonth(m) => write!(f, "month {m} is not 1 to 12"),
            Error::BadNth(n) => write!(f, "weekday position {n} is not 1 to 5 or -1 to -5"),
            Error::NeedsOwner(why) => write!(f, "needs the owner to decide: {why}"),
            Error::UnknownVersion(v) => {
                write!(f, "stored format version {v} is newer than supported")
            }
            Error::BadTime => write!(f, "time of day is out of range"),
            Error::BadMeterValue => write!(
                f,
                "meter values must be finite, steps positive, tolerances not negative"
            ),
            Error::UnknownTimeZone(z) => write!(f, "unknown time zone {z}"),
            Error::Unsupported(why) => write!(f, "unsupported: {why}"),
            Error::OutOfRange => write!(f, "date out of the supported range"),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(feature = "serde")]
mod wire {
    //! String forms for the stored format (spec 7): `"SA"`, `"-1FR"`, `"P6M"`,
    //! `"09:00"`, and -1 for the last day of the month.

    use super::*;
    use serde::de::Error as _;
    use serde::{Deserializer, Serializer};

    fn wd_code(w: Weekday) -> &'static str {
        ["MO", "TU", "WE", "TH", "FR", "SA", "SU"][w.index() as usize]
    }

    impl Serialize for ByDay {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            match self.nth {
                Some(n) => s.collect_str(&format_args!("{n}{}", wd_code(self.weekday))),
                None => s.serialize_str(wd_code(self.weekday)),
            }
        }
    }

    impl<'de> Deserialize<'de> for ByDay {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            let text = String::deserialize(d)?;
            if text.len() < 2 || !text.is_char_boundary(text.len() - 2) {
                return Err(D::Error::custom("expected a weekday like SA or -1FR"));
            }
            let (num, code) = text.split_at(text.len() - 2);
            let weekday = match code {
                "MO" => Weekday::Mon,
                "TU" => Weekday::Tue,
                "WE" => Weekday::Wed,
                "TH" => Weekday::Thu,
                "FR" => Weekday::Fri,
                "SA" => Weekday::Sat,
                "SU" => Weekday::Sun,
                _ => return Err(D::Error::custom("unknown weekday code")),
            };
            let nth = if num.is_empty() {
                None
            } else {
                Some(
                    num.parse::<i8>()
                        .map_err(|_| D::Error::custom("bad weekday position"))?,
                )
            };
            Ok(ByDay { nth, weekday })
        }
    }

    impl Serialize for MonthDay {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            match self {
                MonthDay::Day(d) => s.serialize_u8(*d),
                MonthDay::Last => s.serialize_i8(-1),
            }
        }
    }

    impl<'de> Deserialize<'de> for MonthDay {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            match i8::deserialize(d)? {
                -1 => Ok(MonthDay::Last),
                n @ 1..=31 => Ok(MonthDay::Day(n as u8)),
                _ => Err(D::Error::custom("day of month must be 1 to 31 or -1")),
            }
        }
    }

    impl Serialize for TimeOfDay {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_str(&format_args!("{:02}:{:02}", self.hour, self.minute))
        }
    }

    impl<'de> Deserialize<'de> for TimeOfDay {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            let text = String::deserialize(d)?;
            let bad = || D::Error::custom("time of day must be HH:MM");
            let (h, m) = text.split_once(':').ok_or_else(bad)?;
            let (hour, minute) = (
                h.parse::<u8>().map_err(|_| bad())?,
                m.parse::<u8>().map_err(|_| bad())?,
            );
            if hour > 23 || minute > 59 {
                return Err(bad());
            }
            Ok(TimeOfDay { hour, minute })
        }
    }

    impl Serialize for Interval {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            let u = match self.unit {
                Unit::Day => 'D',
                Unit::Week => 'W',
                Unit::Month => 'M',
                Unit::Year => 'Y',
            };
            s.collect_str(&format_args!("P{}{u}", self.amount))
        }
    }

    impl<'de> Deserialize<'de> for Interval {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            let text = String::deserialize(d)?;
            let bad = || D::Error::custom("duration must be like P6M, P1Y, P2W or P10D");
            let body = text.strip_prefix('P').ok_or_else(bad)?;
            let unit = match body.chars().last().ok_or_else(bad)? {
                'D' => Unit::Day,
                'W' => Unit::Week,
                'M' => Unit::Month,
                'Y' => Unit::Year,
                _ => return Err(bad()),
            };
            let amount = body[..body.len() - 1].parse::<u32>().map_err(|_| bad())?;
            Ok(Interval { amount, unit })
        }
    }
}

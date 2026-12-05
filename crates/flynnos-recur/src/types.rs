//! Plain data types for series, triggers and results.

use jiff::Timestamp;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

/// Day of the week. Weeks start on Monday.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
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
/// last. Positions only make sense for monthly and yearly rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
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

/// A day of the month. A day past the end of a short month is clamped to the
/// last day of that month (31 in April is April 30).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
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
    Day,
    Week,
    Month,
    Year,
}

/// Wall-clock time of day for calendar occurrences.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct TimeOfDay {
    pub hour: u8,
    pub minute: u8,
}

/// A calendar rule, an RRULE-like subset.
///
/// Every `interval` days, weeks, months or years, counted from the series start
/// date. With no `by_*` list, the rule follows the start date: the same weekday
/// (weekly), the same day of month (monthly, clamped to month end) or the same
/// month and day (yearly; Feb 29 becomes Feb 28 in common years).
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct CalendarRule {
    pub freq: Freq,
    /// At least 1.
    pub interval: u32,
    /// Weekly: the days of the week. Monthly and yearly: weekdays in the month,
    /// optionally the nth one. Not allowed for daily rules.
    pub by_weekday: Vec<ByDay>,
    /// Monthly and yearly: days of the month. With `by_weekday` too, only days
    /// that are also one of those weekdays are kept (Friday the 13th).
    pub by_month_day: Vec<MonthDay>,
    /// Yearly only: months, 1 to 12.
    pub by_month: Vec<u8>,
    /// Local time of each occurrence. A time skipped by a DST jump moves
    /// forward by the length of the jump; a repeated time uses the first one.
    pub time: TimeOfDay,
}

impl CalendarRule {
    /// A rule with only a frequency and interval, at 09:00 local.
    pub fn every(interval: u32, freq: Freq) -> Self {
        Self {
            freq,
            interval,
            by_weekday: Vec::new(),
            by_month_day: Vec::new(),
            by_month: Vec::new(),
            time: TimeOfDay { hour: 9, minute: 0 },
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

/// A span of calendar time, for example 6 months.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Interval {
    pub amount: u32,
    pub unit: Unit,
}

/// Fires every `every` units of a named meter after the reading at the last
/// completion (for example +5000 miles).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct MeterTrigger {
    pub meter: String,
    /// Finite and greater than zero.
    pub every: f64,
    /// Readings older than this many days before the newest reading are left
    /// out of the rate projection. 0 uses every reading since the baseline.
    pub rate_window_days: u32,
}

/// One way a series becomes due. A series is due when its first trigger fires.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Trigger {
    Calendar(CalendarRule),
    /// This long after the last completion (or the series start, for the first
    /// instance).
    SinceDone(Interval),
    Meter(MeterTrigger),
}

/// What the next calendar occurrence is measured from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Anchor {
    /// The next occurrence after the completion time.
    Completion,
    /// The next occurrence after the previous instance's scheduled date, so the
    /// rhythm stays fixed however late the work was done.
    Scheduled,
}

/// What happens to calendar occurrences that passed while the last instance was
/// open (only with [`Anchor::Scheduled`]). The names follow Org-mode repeaters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Missed {
    /// Org `+`: one instance, the first occurrence after the old one, which may
    /// already be overdue.
    StayOverdue,
    /// One instance per missed occurrence, then the next future one. At most
    /// `max` missed instances are generated; the rest are dropped and
    /// `Plan::missed_truncated` is set.
    CatchUp { max: u32 },
    /// Org `++`: drop the missed ones and open the next future occurrence.
    SkipToNext,
}

/// When a series stops producing instances.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum End {
    Never,
    /// Total number of instances the series ever produces.
    AfterCount(u32),
    /// No instance is due after this instant.
    Until(Timestamp),
}

/// "Due soon" window.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Warning {
    /// Show as due soon this many days before a time-based due date.
    pub days: u32,
    /// Show as due soon this many meter units before the target.
    pub meter_units: f64,
}

/// A recurring series: triggers plus options.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Series {
    /// One or more; the series is due when the first one fires.
    pub triggers: Vec<Trigger>,
    pub anchor: Anchor,
    pub missed: Missed,
    pub warning: Warning,
    pub end: End,
    /// When the series began. The first instance and the calendar phase start
    /// here.
    pub start: Timestamp,
    /// IANA time zone name, for example `America/Phoenix`.
    pub tz: String,
}

/// A meter reading.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Reading {
    pub meter: String,
    pub at: Timestamp,
    pub value: f64,
}

/// A meter's value at the last completion (or when the series began).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Baseline {
    pub meter: String,
    pub value: f64,
}

/// Everything the engine knows about the past of a series.
#[derive(Clone, Debug, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct State {
    /// The rule date (not any manual override) of the instance that just
    /// closed. `None` before the first instance.
    pub last_scheduled: Option<Timestamp>,
    pub last_completed: Option<Timestamp>,
    /// Instances closed so far, for [`End::AfterCount`].
    pub closed_count: u32,
    pub baselines: Vec<Baseline>,
    /// Any order; readings from before the last completion are ignored.
    pub readings: Vec<Reading>,
}

/// Which trigger produced a date.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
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
pub enum EndReason {
    CountReached,
    UntilPassed,
}

/// The result of closing an instance: instances to open now.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Plan {
    /// Missed calendar occurrences, oldest first, one instance each
    /// ([`Missed::CatchUp`] only).
    pub missed: Vec<Timestamp>,
    pub missed_truncated: bool,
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
            Error::BadTime => write!(f, "time of day is out of range"),
            Error::BadMeterValue => write!(f, "meter values must be finite and positive steps"),
            Error::UnknownTimeZone(z) => write!(f, "unknown time zone {z}"),
            Error::Unsupported(why) => write!(f, "unsupported: {why}"),
            Error::OutOfRange => write!(f, "date out of the supported range"),
        }
    }
}

impl std::error::Error for Error {}

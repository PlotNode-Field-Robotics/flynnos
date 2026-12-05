//! Open instances and edits: "this instance only" versus "the rule from now on".

use crate::calendar::weekday_of;
use crate::engine::{refresh, validate};
use crate::types::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;

/// The one open instance of a series.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OpenInstance {
    /// Stored-format version, see [`SCHEMA_VERSION`].
    #[cfg_attr(feature = "serde", serde(default = "schema_version"))]
    pub v: u32,
    pub opened_at: Timestamp,
    /// The date the calendar rule gave (the earliest calendar fire). Never
    /// changed by a one-off move, so the rhythm of the series stays put. `None`
    /// for a series with no calendar trigger.
    #[cfg_attr(feature = "serde", serde(default))]
    pub rule_due: Option<Timestamp>,
    /// A one-off date set by hand for this instance only.
    #[cfg_attr(feature = "serde", serde(default))]
    pub override_due: Option<Timestamp>,
}

#[cfg(feature = "serde")]
fn schema_version() -> u32 {
    SCHEMA_VERSION
}

/// The date to show for an instance, and whether it is only an estimate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectiveDue {
    pub at: Timestamp,
    /// True when no hard date exists and this is a meter projection. Show it as
    /// an estimate; never store it as a due date.
    pub estimated: bool,
}

impl OpenInstance {
    /// Open an instance from a computed [`Next`].
    pub fn from_next(next: &Next, opened_at: Timestamp) -> Self {
        Self {
            v: SCHEMA_VERSION,
            opened_at,
            rule_due: calendar_due(next),
            override_due: None,
        }
    }

    /// The date to show: a hand-set override, else the earliest hard date, else
    /// the earliest estimate flagged as one.
    pub fn effective_due(&self, next: &Next) -> Option<EffectiveDue> {
        if let Some(at) = self.override_due {
            return Some(EffectiveDue {
                at,
                estimated: false,
            });
        }
        next.hard_due
            .as_ref()
            .or(next.due.as_ref())
            .map(|f| EffectiveDue {
                at: f.at,
                estimated: f.estimated,
            })
    }
}

fn calendar_due(next: &Next) -> Option<Timestamp> {
    next.fires
        .iter()
        .filter(|f| f.kind == TriggerKind::Calendar)
        .map(|f| f.at)
        .min()
}

/// How an instance closed.
#[derive(Clone, Debug, PartialEq)]
pub enum Resolution {
    /// Done at `at`; `baselines` are the meter values then.
    Done {
        at: Timestamp,
        baselines: Vec<Baseline>,
    },
    /// Closed without doing the work. Does not move the last completion or the
    /// meter baselines.
    WontDo,
}

/// The state after an instance closes, ready for `plan_next`. Readings are
/// kept. Either resolution counts toward `End::AfterCount` and moves the
/// scheduled date on, so the next occurrence is found after it.
pub fn close(state: &State, open: &OpenInstance, resolution: Resolution) -> State {
    let mut next = State {
        last_scheduled: open.rule_due.or(state.last_scheduled),
        closed_count: state.closed_count.saturating_add(1),
        ..state.clone()
    };
    if let Resolution::Done { at, baselines } = resolution {
        next.last_completed = Some(at);
        next.baselines = baselines;
    }
    next
}

/// Something the caller should show in the plan preview before a close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    /// A `wont_do` close does not move the last completion, so a since-done
    /// trigger still counts from it and the next instance may open already
    /// due or overdue.
    SinceDoneNotMoved,
    /// A `wont_do` close keeps the old meter baselines, so the next meter
    /// target is unchanged.
    MeterBaselineNotMoved,
}

impl core::fmt::Display for Note {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Note::SinceDoneNotMoved => write!(
                f,
                "won't do keeps the last completion, so the time-since-done date does not move and the next copy may open already due"
            ),
            Note::MeterBaselineNotMoved => write!(
                f,
                "won't do keeps the old meter baseline, so the meter target does not move"
            ),
        }
    }
}

/// Notes for the close preview. Empty for a `done` close.
pub fn close_notes(series: &Series, resolution: &Resolution) -> Vec<Note> {
    let mut notes = Vec::new();
    if matches!(resolution, Resolution::WontDo) {
        if series
            .triggers
            .iter()
            .any(|t| matches!(t, Trigger::SinceDone(_)))
        {
            notes.push(Note::SinceDoneNotMoved);
        }
        if series
            .triggers
            .iter()
            .any(|t| matches!(t, Trigger::Meter(_)))
        {
            notes.push(Note::MeterBaselineNotMoved);
        }
    }
    notes
}

/// What to change.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Move the due date.
    MoveDue(Timestamp),
    /// Replace the whole rule. Only valid for [`Scope::FromNow`].
    ReplaceSeries(Series),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Things 3 "Make Exception": this instance changes, the series does not.
    ThisInstance,
    /// "Update Rule": the series changes, and so does the open instance.
    FromNow,
}

/// Result of an edit.
#[derive(Clone, Debug, PartialEq)]
pub struct Edited {
    pub series: Series,
    pub open: OpenInstance,
}

/// Apply an edit to the series and its open instance.
///
/// Moved instants are cut to the minute (rules keep minutes, not seconds).
///
/// * `MoveDue` + `ThisInstance`: only `override_due` is set. The series, and the
///   `rule_due` the next instance is anchored on, are untouched.
/// * `MoveDue` + `FromNow`: the earliest calendar trigger is changed so its next
///   date is exactly the chosen instant, touching only the part that moved: a
///   weekly rule swaps just the moved weekday (Mon+Thu to Tue+Thu); a monthly
///   or yearly nth-weekday keeps its form with the position taken from the new
///   date (negative stays "from the end"); a list of month days or months
///   replaces only the moved entry. The time of day and the interval phase move
///   to the new instant. If that cannot be done without dropping or guessing
///   part of the rule (the new value is already in the list, the open date does
///   not match the rule, days of the month are combined with weekdays), it fails
///   with [`Error::NeedsOwner`] and nothing changes; the caller should ask the
///   owner. Since-done triggers, meter baselines and readings, and the series
///   start are untouched. A series with no calendar trigger just gets
///   `override_due` set.
/// * `ReplaceSeries` + `FromNow`: the new series is validated, the open
///   instance's rule date is recomputed under it, and any override is cleared.
/// * `ReplaceSeries` + `ThisInstance` is refused.
pub fn apply_edit(
    series: &Series,
    state: &State,
    open: &OpenInstance,
    edit: Edit,
    scope: Scope,
    now: Timestamp,
) -> Result<Edited, Error> {
    if open.v > SCHEMA_VERSION {
        return Err(Error::UnknownVersion(open.v));
    }
    match (edit, scope) {
        (Edit::MoveDue(ts), Scope::ThisInstance) => {
            let ts = to_minute(series, ts)?;
            Ok(Edited {
                series: series.clone(),
                open: OpenInstance {
                    override_due: Some(ts),
                    ..open.clone()
                },
            })
        }
        (Edit::MoveDue(ts), Scope::FromNow) => {
            validate(series)?;
            let ts = to_minute(series, ts)?;
            let next = refresh(series, state, open.opened_at, now)?;
            let target = next
                .fires
                .iter()
                .filter(|f| f.kind == TriggerKind::Calendar)
                .min_by_key(|f| (f.at, f.trigger))
                .map(|f| (f.trigger, f.at));
            let has_calendar = series
                .triggers
                .iter()
                .any(|t| matches!(t, Trigger::Calendar(_)));
            if !has_calendar {
                return Ok(Edited {
                    series: series.clone(),
                    open: OpenInstance {
                        override_due: Some(ts),
                        ..open.clone()
                    },
                });
            }
            let Some((idx, old)) = target else {
                return Err(Error::NeedsOwner(
                    "the calendar rule has no date for this instance to move from",
                ));
            };
            let tz =
                TimeZone::get(&series.tz).map_err(|_| Error::UnknownTimeZone(series.tz.clone()))?;
            let mut s = series.clone();
            if let Trigger::Calendar(rule) = &mut s.triggers[idx] {
                land_on(rule, &tz, old, ts)?;
            }
            validate(&s)?;
            Ok(Edited {
                series: s,
                open: OpenInstance {
                    rule_due: Some(ts),
                    override_due: None,
                    ..open.clone()
                },
            })
        }
        (Edit::ReplaceSeries(new), Scope::FromNow) => {
            validate(&new)?;
            let next = refresh(&new, state, open.opened_at, now)?;
            Ok(Edited {
                open: OpenInstance {
                    rule_due: calendar_due(&next),
                    override_due: None,
                    ..open.clone()
                },
                series: new,
            })
        }
        (Edit::ReplaceSeries(_), Scope::ThisInstance) => Err(Error::Unsupported(
            "replacing the rule applies from now on, not to one instance",
        )),
    }
}

/// Cut an instant to the minute in the series' zone.
fn to_minute(series: &Series, ts: Timestamp) -> Result<Timestamp, Error> {
    let tz = TimeZone::get(&series.tz).map_err(|_| Error::UnknownTimeZone(series.tz.clone()))?;
    let dt = tz.to_datetime(ts);
    tz.to_timestamp(dt.date().at(dt.hour(), dt.minute(), 0, 0))
        .map_err(|_| Error::OutOfRange)
}

fn pos_from_start(day: i8) -> i8 {
    (day - 1) / 7 + 1
}

fn pos_from_end(day: i8, dim: i8) -> i8 {
    (dim - day) / 7 + 1
}

/// Swap one weekday-with-position entry for the moved date, keeping its form.
fn move_by_day(
    list: &mut [ByDay],
    old: jiff::civil::Date,
    new: jiff::civil::Date,
) -> Result<(), Error> {
    let (ow, nw) = (weekday_of(old), weekday_of(new));
    let hit = list.iter().position(|b| {
        b.weekday == ow
            && match b.nth {
                None => true,
                Some(n) if n > 0 => n == pos_from_start(old.day()),
                Some(n) => -n == pos_from_end(old.day(), old.days_in_month()),
            }
    });
    let Some(i) = hit else {
        return Err(Error::NeedsOwner(
            "the open date does not match any weekday in the rule",
        ));
    };
    let moved = match list[i].nth {
        None => ByDay::every(nw),
        Some(n) if n > 0 => ByDay::nth(pos_from_start(new.day()), nw),
        Some(_) => ByDay::nth(-pos_from_end(new.day(), new.days_in_month()), nw),
    };
    if list.iter().enumerate().any(|(j, b)| j != i && *b == moved) {
        return Err(Error::NeedsOwner("the new weekday is already in the rule"));
    }
    list[i] = moved;
    Ok(())
}

/// Swap one day-of-month entry for the moved date.
fn move_month_day(
    list: &mut [MonthDay],
    old: jiff::civil::Date,
    new: jiff::civil::Date,
) -> Result<(), Error> {
    let old_last = old.day() == old.days_in_month();
    let hit = list.iter().position(|d| match d {
        MonthDay::Day(n) => i8::try_from(*n).is_ok_and(|n| n == old.day()),
        MonthDay::Last => old_last,
    });
    let Some(i) = hit else {
        return Err(Error::NeedsOwner(
            "the open date does not match any day of the month in the rule",
        ));
    };
    let moved = if list[i] == MonthDay::Last && new.day() == new.days_in_month() {
        MonthDay::Last
    } else {
        MonthDay::Day(new.day() as u8)
    };
    if list.iter().enumerate().any(|(j, d)| j != i && *d == moved) {
        return Err(Error::NeedsOwner(
            "the new day of the month is already in the rule",
        ));
    }
    list[i] = moved;
    Ok(())
}

/// Change a rule so the occurrence on `old` becomes `new`, touching only what
/// moved, and restart the phase at `new`.
fn land_on(
    rule: &mut CalendarRule,
    tz: &TimeZone,
    old: Timestamp,
    new: Timestamp,
) -> Result<(), Error> {
    let (odt, ndt) = (tz.to_datetime(old), tz.to_datetime(new));
    let (od, nd) = (odt.date(), ndt.date());
    let mut r = rule.clone();
    r.time = TimeOfDay {
        hour: ndt.hour() as u8,
        minute: ndt.minute() as u8,
    };
    r.dtstart = Some(new);
    let weekdays = !r.by_day.is_empty();
    let month_days = !r.by_month_day.is_empty();
    match r.freq {
        Freq::Day => {}
        Freq::Week => {
            if weekdays {
                let i = r.by_day.iter().position(|b| b.weekday == weekday_of(od));
                let Some(i) = i else {
                    return Err(Error::NeedsOwner(
                        "the open date does not match any weekday in the rule",
                    ));
                };
                let moved = ByDay::every(weekday_of(nd));
                if r.by_day
                    .iter()
                    .enumerate()
                    .any(|(j, b)| j != i && *b == moved)
                {
                    return Err(Error::NeedsOwner("the new weekday is already in the rule"));
                }
                r.by_day[i] = moved;
            } else {
                // Follows the start date's weekday, which is now the new date.
            }
        }
        Freq::Month | Freq::Year => {
            if weekdays && month_days {
                return Err(Error::NeedsOwner(
                    "the rule combines days of the month with weekdays",
                ));
            }
            if weekdays {
                move_by_day(&mut r.by_day, od, nd)?;
            } else if month_days {
                move_month_day(&mut r.by_month_day, od, nd)?;
            }
            // With neither list the rule follows the start date, now the new one.
            if r.freq == Freq::Year && !r.by_month.is_empty() {
                let (om, nm) = (od.month() as u8, nd.month() as u8);
                let Some(i) = r.by_month.iter().position(|m| *m == om) else {
                    return Err(Error::NeedsOwner(
                        "the open date's month is not in the rule",
                    ));
                };
                if r.by_month
                    .iter()
                    .enumerate()
                    .any(|(j, m)| j != i && *m == nm)
                {
                    return Err(Error::NeedsOwner("the new month is already in the rule"));
                }
                r.by_month[i] = nm;
            }
        }
    }
    *rule = r;
    Ok(())
}

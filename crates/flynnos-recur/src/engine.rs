//! The engine: pure functions from a series and its history to the next
//! instance.

use crate::calendar::{self, Occurrences};
use crate::meter::{self, Eval};
use crate::types::*;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};

/// Most skipped occurrences returned for the series to record.
const MAX_SKIPPED: usize = 1000;

/// Check a series. Every other function checks too; call this to reject a bad
/// series when it is saved.
pub fn validate(series: &Series) -> Result<(), Error> {
    resolve_tz(series).map(|_| ())
}

fn resolve_tz(series: &Series) -> Result<TimeZone, Error> {
    if series.v > SCHEMA_VERSION {
        return Err(Error::UnknownVersion(series.v));
    }
    if series.triggers.is_empty() {
        return Err(Error::NoTriggers);
    }
    if !series.warning.units.is_finite() || series.warning.units < 0.0 {
        return Err(Error::BadMeterValue);
    }
    let tz = TimeZone::get(&series.tz).map_err(|_| Error::UnknownTimeZone(series.tz.clone()))?;
    for t in &series.triggers {
        match t {
            Trigger::Calendar(rule) => calendar::validate(
                rule,
                tz.to_datetime(rule.dtstart.unwrap_or(series.start)).date(),
            )?,
            Trigger::SinceDone(i) if i.amount == 0 => return Err(Error::ZeroInterval),
            Trigger::SinceDone(_) => {}
            Trigger::Meter(m) => meter::check(m)?,
        }
    }
    Ok(tz)
}

fn check_state(state: &State) -> Result<(), Error> {
    if state.v > SCHEMA_VERSION {
        return Err(Error::UnknownVersion(state.v));
    }
    Ok(())
}

fn add_interval(tz: &TimeZone, from: Timestamp, i: Interval) -> Result<Timestamp, Error> {
    let n = i64::from(i.amount);
    let span = match i.unit {
        Unit::Day => Span::new().try_days(n),
        Unit::Week => Span::new().try_weeks(n),
        Unit::Month => Span::new().try_months(n),
        Unit::Year => Span::new().try_years(n),
    }
    .map_err(|_| Error::OutOfRange)?;
    // Civil arithmetic: month and year steps clamp to month end (Jan 31 plus
    // one month is Feb 28 or 29) and keep the local time of day.
    let dt: DateTime = tz.to_datetime(from);
    let dt = dt.checked_add(span).map_err(|_| Error::OutOfRange)?;
    tz.to_timestamp(dt)
        .map(|t| t.max(from))
        .map_err(|_| Error::OutOfRange)
}

fn occ<'a>(
    series: &Series,
    tz: &'a TimeZone,
    rule: &'a CalendarRule,
    lower: Timestamp,
    inclusive: bool,
) -> Occurrences<'a> {
    Occurrences::new(rule, tz, series.start, lower, inclusive)
}

/// The occurrence a calendar trigger gives, per the missed style (spec 7 rule 4).
fn calendar_next(
    series: &Series,
    state: &State,
    tz: &TimeZone,
    rule: &CalendarRule,
    floor_at: Timestamp,
) -> Option<Timestamp> {
    let first = |lower, inclusive| occ(series, tz, rule, lower, inclusive).next();
    match (state.last_scheduled, state.last_completed) {
        (None, None) => first(series.start, true),
        (None, Some(c)) => first(c, false),
        // Always after the previous anchor date, so finishing early never
        // respawns the occurrence just closed.
        (Some(b), c) => match series.missed {
            Missed::Keep => first(b, false),
            Missed::CatchUp | Missed::Skip => {
                let floor = c.unwrap_or(b).max(floor_at);
                if floor > b {
                    first(floor, true)
                } else {
                    first(b, false)
                }
            }
        },
    }
}

struct Core {
    fires: Vec<Fire>,
    unresolved: Vec<usize>,
    near: bool,
}

/// Dates of every trigger. Calendar dates are chosen as of `floor_at` (the
/// moment the instance was opened); meter estimates and status as of `now`.
fn fires(
    series: &Series,
    state: &State,
    tz: &TimeZone,
    now: Timestamp,
    floor_at: Timestamp,
) -> Result<Core, Error> {
    let since = state.last_completed.unwrap_or(series.start);
    let mut core = Core {
        fires: Vec::new(),
        unresolved: Vec::new(),
        near: false,
    };
    for (idx, trig) in series.triggers.iter().enumerate() {
        let (kind, found, estimated) = match trig {
            Trigger::Calendar(rule) => (
                TriggerKind::Calendar,
                calendar_next(series, state, tz, rule, floor_at),
                false,
            ),
            Trigger::SinceDone(i) => (
                TriggerKind::SinceDone,
                Some(add_interval(tz, since, *i)?),
                false,
            ),
            Trigger::Meter(m) => {
                let out = meter::eval(m, state, since, now, series.warning.units)?;
                core.near |= out.near;
                match out.eval {
                    Eval::Reached(at) => (TriggerKind::Meter, Some(at), false),
                    Eval::Projected(at) => (TriggerKind::Meter, Some(at), true),
                    Eval::NoBaseline | Eval::NoRate => (TriggerKind::Meter, None, false),
                }
            }
        };
        match found {
            Some(at) => core.fires.push(Fire {
                trigger: idx,
                kind,
                at,
                estimated,
            }),
            None => core.unresolved.push(idx),
        }
    }
    Ok(core)
}

fn earliest<'a>(it: impl Iterator<Item = &'a Fire>) -> Option<Fire> {
    // Earliest first; at a tie a hard date beats an estimate, then trigger order.
    it.min_by_key(|f| (f.at, f.estimated, f.trigger)).cloned()
}

/// `at` minus whole local calendar days, so a DST change does not move the
/// window by an hour.
fn minus_days(tz: &TimeZone, at: Timestamp, days: u32) -> Timestamp {
    let back = Span::new().try_days(-i64::from(days)).ok();
    back.and_then(|span| tz.to_datetime(at).checked_add(span).ok())
        .and_then(|dt| tz.to_timestamp(dt).ok())
        .unwrap_or(Timestamp::MIN)
}

fn build_next(series: &Series, tz: &TimeZone, core: Core, now: Timestamp) -> Next {
    let due = earliest(core.fires.iter());
    let hard_due = earliest(core.fires.iter().filter(|f| !f.estimated));
    let soon = |f: &Fire| minus_days(tz, f.at, series.warning.days) <= now;
    let status = if core.fires.iter().any(|f| !f.estimated && f.at <= now) {
        Status::Overdue
    } else if core.near || core.fires.iter().any(soon) {
        Status::DueSoon
    } else {
        Status::NotYet
    };
    Next {
        anchor: series.anchor,
        fires: core.fires,
        due,
        hard_due,
        unresolved: core.unresolved,
        status,
    }
}

/// The due state of an open instance, refreshed at `now`.
///
/// `state` is the history at the moment the instance was opened (plus any
/// readings logged since), and `opened_at` is when that was. Calendar dates
/// are fixed by `opened_at`; meter estimates and the status follow `now`. Does
/// not apply the end condition; use [`plan_next`] when an instance closes.
pub fn refresh(
    series: &Series,
    state: &State,
    opened_at: Timestamp,
    now: Timestamp,
) -> Result<Next, Error> {
    let tz = resolve_tz(series)?;
    check_state(state)?;
    let core = fires(series, state, &tz, now, opened_at)?;
    Ok(build_next(series, &tz, core, now))
}

/// The one instance to open now. Call at series creation (default `State`) and
/// whenever an instance closes.
///
/// * Calendar dates come after the previous anchor date (`state.last_scheduled`),
///   so completing early never respawns the same occurrence; the first instance
///   starts at the series start, inclusive.
/// * [`Missed::Keep`] gives the next occurrence even if past (overdue);
///   `CatchUp` the first one on or after `now`; `Skip` the same, and returns the
///   passed-over occurrences in `Plan::skipped`.
/// * Since-done and meter dates are measured from the last completion (or the
///   series start), so they are never earlier than it.
/// * The end condition: `AfterCount` stops after n instances; `Until` stops
///   when the hard due date is past the limit and no estimate falls before it.
///   Estimates are guesses, so a series with only estimates stays open.
pub fn plan_next(series: &Series, state: &State, now: Timestamp) -> Result<Plan, Error> {
    let tz = resolve_tz(series)?;
    check_state(state)?;
    let ended = |reason| Plan {
        skipped: Vec::new(),
        skipped_truncated: false,
        next: None,
        ended: Some(reason),
    };
    if let End::AfterCount(n) = series.end
        && state.closed_count >= n
    {
        return Ok(ended(EndReason::CountReached));
    }

    let core = fires(series, state, &tz, now, now)?;
    let next = build_next(series, &tz, core, now);
    if let (End::Until(u), Some(hard), Some(due)) = (series.end, &next.hard_due, &next.due)
        && hard.at > u
        && due.at > u
    {
        return Ok(ended(EndReason::UntilPassed));
    }

    let mut skipped: Vec<Timestamp> = Vec::new();
    let mut truncated = false;
    if let (Missed::Skip, Some(base)) = (series.missed, state.last_scheduled) {
        let floor = state.last_completed.unwrap_or(base).max(now);
        for trig in &series.triggers {
            if let Trigger::Calendar(rule) = trig {
                skipped.extend(
                    occ(series, &tz, rule, base, false)
                        .take_while(|t| *t < floor)
                        .take(MAX_SKIPPED + 1),
                );
            }
        }
        skipped.sort();
        skipped.dedup();
        if skipped.len() > MAX_SKIPPED {
            skipped.truncate(MAX_SKIPPED);
            truncated = true;
        }
    }
    Ok(Plan {
        skipped,
        skipped_truncated: truncated,
        next: Some(next),
        ended: None,
    })
}

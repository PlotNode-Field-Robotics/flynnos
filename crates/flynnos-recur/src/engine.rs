//! The engine: pure functions from a series and its history to the next
//! instance.

use crate::calendar::{self, Occurrences};
use crate::meter::{self, Eval};
use crate::types::*;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};

/// Scan ceiling for missed occurrences, so a huge gap cannot stall the engine.
const MAX_SCAN: usize = 10_000;

/// Check a series. Every other function checks too; call this to reject a bad
/// series when it is saved.
pub fn validate(series: &Series) -> Result<(), Error> {
    resolve_tz(series).map(|_| ())
}

fn resolve_tz(series: &Series) -> Result<TimeZone, Error> {
    if series.triggers.is_empty() {
        return Err(Error::NoTriggers);
    }
    if !series.warning.meter_units.is_finite() || series.warning.meter_units < 0.0 {
        return Err(Error::BadMeterValue);
    }
    for t in &series.triggers {
        match t {
            Trigger::Calendar(rule) => calendar::validate(rule)?,
            Trigger::SinceDone(i) if i.amount == 0 => return Err(Error::ZeroInterval),
            Trigger::SinceDone(_) => {}
            Trigger::Meter(m) => meter::check(m)?,
        }
    }
    TimeZone::get(&series.tz).map_err(|_| Error::UnknownTimeZone(series.tz.clone()))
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

fn after(
    series: &Series,
    tz: &TimeZone,
    rule: &CalendarRule,
    lower: Timestamp,
    inclusive: bool,
) -> Option<Timestamp> {
    Occurrences::new(rule, tz, series.start, lower, inclusive).next()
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
    let scheduled_mode = series.anchor == Anchor::Scheduled && state.last_scheduled.is_some();
    let mut core = Core {
        fires: Vec::new(),
        unresolved: Vec::new(),
        near: false,
    };
    for (idx, trig) in series.triggers.iter().enumerate() {
        match trig {
            Trigger::Calendar(rule) => {
                let found = if scheduled_mode {
                    let base = state.last_scheduled.unwrap_or(since);
                    match (series.missed, state.last_completed) {
                        (Missed::StayOverdue, _) | (_, None) => {
                            after(series, tz, rule, base, false)
                        }
                        (_, Some(c)) => {
                            let floor = c.max(floor_at).max(base);
                            after(series, tz, rule, floor, false)
                        }
                    }
                } else {
                    match state.last_completed {
                        Some(c) => after(series, tz, rule, c, false),
                        None => after(series, tz, rule, series.start, true),
                    }
                };
                match found {
                    Some(at) => core.fires.push(Fire {
                        trigger: idx,
                        kind: TriggerKind::Calendar,
                        at,
                        estimated: false,
                    }),
                    None => core.unresolved.push(idx),
                }
            }
            Trigger::SinceDone(i) => core.fires.push(Fire {
                trigger: idx,
                kind: TriggerKind::SinceDone,
                at: add_interval(tz, since, *i)?,
                estimated: false,
            }),
            Trigger::Meter(m) => {
                let out = meter::eval(m, state, since, now, series.warning.meter_units)?;
                core.near |= out.near;
                match out.eval {
                    Eval::Reached(at) => core.fires.push(Fire {
                        trigger: idx,
                        kind: TriggerKind::Meter,
                        at,
                        estimated: false,
                    }),
                    Eval::Projected(at) => core.fires.push(Fire {
                        trigger: idx,
                        kind: TriggerKind::Meter,
                        at,
                        estimated: true,
                    }),
                    Eval::NoBaseline | Eval::NoRate => core.unresolved.push(idx),
                }
            }
        }
    }
    Ok(core)
}

fn earliest<'a>(it: impl Iterator<Item = &'a Fire>) -> Option<Fire> {
    // Earliest first; at a tie a hard date beats an estimate, then trigger order.
    it.min_by_key(|f| (f.at, f.estimated, f.trigger)).cloned()
}

fn build_next(series: &Series, core: Core, now: Timestamp) -> Next {
    let due = earliest(core.fires.iter());
    let hard_due = earliest(core.fires.iter().filter(|f| !f.estimated));
    let lead = i64::from(series.warning.days) * 86_400;
    let soon = |f: &Fire| f.at.as_second().saturating_sub(lead) <= now.as_second();
    let status = if core.fires.iter().any(|f| !f.estimated && f.at <= now) {
        Status::Overdue
    } else if core.near || core.fires.iter().any(soon) {
        Status::DueSoon
    } else {
        Status::NotYet
    };
    Next {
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
/// not apply the end condition or the missed list; use [`plan_next`] when an
/// instance closes.
pub fn refresh(
    series: &Series,
    state: &State,
    opened_at: Timestamp,
    now: Timestamp,
) -> Result<Next, Error> {
    let tz = resolve_tz(series)?;
    let core = fires(series, state, &tz, now, opened_at)?;
    Ok(build_next(series, core, now))
}

/// The instances to open now. Call at series creation (default `State`) and
/// whenever an instance closes.
///
/// Rules:
/// * Calendar dates come after the completion ([`Anchor::Completion`]) or after
///   the previous scheduled date ([`Anchor::Scheduled`]); the first instance
///   starts at the series start, inclusive.
/// * With `Scheduled`, occurrences that passed (up to the later of the
///   completion and `now`) follow the [`Missed`] style.
/// * Since-done and meter dates are measured from the last completion (or the
///   series start), so they are never earlier than it. Calendar dates are never
///   earlier than the completion either, except under `Missed::StayOverdue`,
///   which exists to keep the old date.
/// * The end condition counts missed instances too.
pub fn plan_next(series: &Series, state: &State, now: Timestamp) -> Result<Plan, Error> {
    let tz = resolve_tz(series)?;
    let slots = match series.end {
        End::AfterCount(n) => n.saturating_sub(state.closed_count),
        _ => u32::MAX,
    };
    let ended_plan = |reason| Plan {
        missed: Vec::new(),
        missed_truncated: false,
        next: None,
        ended: Some(reason),
    };
    if slots == 0 {
        return Ok(ended_plan(EndReason::CountReached));
    }

    let mut missed: Vec<Timestamp> = Vec::new();
    let mut truncated = false;
    if let (Anchor::Scheduled, Missed::CatchUp { max }, Some(base), Some(c)) = (
        series.anchor,
        series.missed,
        state.last_scheduled,
        state.last_completed,
    ) {
        let floor = c.max(now);
        let cap = max as usize;
        for trig in &series.triggers {
            if let Trigger::Calendar(rule) = trig {
                missed.extend(
                    Occurrences::new(rule, &tz, series.start, base, false)
                        .take(MAX_SCAN)
                        .take_while(|t| *t <= floor)
                        .take(cap + 1),
                );
            }
        }
        missed.sort();
        missed.dedup();
        if missed.len() > cap {
            missed.truncate(cap);
            truncated = true;
        }
    }
    if let End::Until(u) = series.end {
        missed.retain(|t| *t <= u);
    }
    if missed.len() >= slots as usize {
        missed.truncate(slots as usize);
        return Ok(Plan {
            missed,
            missed_truncated: truncated,
            next: None,
            ended: Some(EndReason::CountReached),
        });
    }

    let core = fires(series, state, &tz, now, now)?;
    let next = build_next(series, core, now);
    if let (End::Until(u), Some(due)) = (series.end, &next.due)
        && due.at > u
    {
        return Ok(Plan {
            missed,
            missed_truncated: truncated,
            next: None,
            ended: Some(EndReason::UntilPassed),
        });
    }
    Ok(Plan {
        missed,
        missed_truncated: truncated,
        next: Some(next),
        ended: None,
    })
}

/// The earliest calendar occurrence at or after `from`, over all calendar
/// triggers, for a series whose start is already set.
pub(crate) fn first_calendar_from(
    series: &Series,
    from: Timestamp,
) -> Result<Option<Timestamp>, Error> {
    let tz = resolve_tz(series)?;
    Ok(series
        .triggers
        .iter()
        .filter_map(|t| match t {
            Trigger::Calendar(rule) => after(series, &tz, rule, from, true),
            _ => None,
        })
        .min())
}

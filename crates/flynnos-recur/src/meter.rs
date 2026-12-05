//! Meter triggers: reached targets and rate projection.

use crate::types::{Error, MeterTrigger, State};
use jiff::Timestamp;

/// Projections further out than this are not credible and are left unresolved.
const MAX_PROJECTION_SECS: f64 = 100.0 * 365.0 * 86_400.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Eval {
    /// No baseline reading for this meter.
    NoBaseline,
    /// Not reached and no usable rate (fewer than two points, or no growth).
    NoRate,
    /// A reading at or past the target was observed at this time.
    Reached(Timestamp),
    /// Projected from the recent rate; never before `now`.
    Projected(Timestamp),
}

pub(crate) struct Out {
    pub eval: Eval,
    /// The newest reading is within the warning distance of the target.
    pub near: bool,
}

pub(crate) fn check(t: &MeterTrigger) -> Result<(), Error> {
    if !t.every.is_finite() || t.every <= 0.0 {
        return Err(Error::BadMeterValue);
    }
    Ok(())
}

pub(crate) fn eval(
    t: &MeterTrigger,
    state: &State,
    since: Timestamp,
    now: Timestamp,
    warn_units: f64,
) -> Result<Out, Error> {
    check(t)?;
    let Some(base) = state.baselines.iter().find(|b| b.meter == t.meter) else {
        return Ok(Out {
            eval: Eval::NoBaseline,
            near: false,
        });
    };
    if !base.value.is_finite() {
        return Err(Error::BadMeterValue);
    }
    let target = base.value + t.every;

    let mut readings: Vec<(Timestamp, f64)> = Vec::new();
    for r in state.readings.iter().filter(|r| r.meter == t.meter) {
        if !r.value.is_finite() {
            return Err(Error::BadMeterValue);
        }
        if r.at >= since {
            readings.push((r.at, r.value));
        }
    }
    readings.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));

    // A drop means the meter was replaced or reset: only readings after the
    // last drop are comparable with each other, and the baseline no longer is.
    let mut start = 0;
    for i in 1..readings.len() {
        if readings[i].1 < readings[i - 1].1 {
            start = i;
        }
    }
    let reset = start > 0;
    let kept = &readings[start..];

    if let Some(&(at, _)) = kept.iter().find(|(_, v)| *v >= target) {
        return Ok(Out {
            eval: Eval::Reached(at),
            near: false,
        });
    }
    let near = kept
        .last()
        .is_some_and(|&(_, v)| warn_units > 0.0 && v >= target - warn_units);

    let mut points: Vec<(Timestamp, f64)> = Vec::with_capacity(kept.len() + 1);
    if !reset {
        points.push((since, base.value));
    }
    points.extend_from_slice(kept);

    let eval = project(t, &points, target, now);
    Ok(Out { eval, near })
}

fn project(t: &MeterTrigger, points: &[(Timestamp, f64)], target: f64, now: Timestamp) -> Eval {
    let Some(&(newest_at, _)) = points.last() else {
        return Eval::NoRate;
    };
    let window_start = newest_at.as_second() - i64::from(t.rate_window_days) * 86_400;
    let mut sel: &[(Timestamp, f64)] = if t.rate_window_days == 0 {
        points
    } else {
        let i = points.partition_point(|(at, _)| at.as_second() < window_start);
        &points[i..]
    };
    if sel.len() < 2 {
        sel = points;
    }
    let (Some(&(t0, v0)), Some(&(t1, v1))) = (sel.first(), sel.last()) else {
        return Eval::NoRate;
    };
    let dt = (t1.as_second() - t0.as_second()) as f64;
    let dv = v1 - v0;
    if dt <= 0.0 || dv <= 0.0 {
        return Eval::NoRate;
    }
    let secs = (target - v1) / (dv / dt);
    if !secs.is_finite() || !(0.0..=MAX_PROJECTION_SECS).contains(&secs) {
        return Eval::NoRate;
    }
    let Some(at) = t1.as_second().checked_add(secs.ceil() as i64) else {
        return Eval::NoRate;
    };
    match Timestamp::from_second(at) {
        Ok(at) => Eval::Projected(at.max(now)),
        Err(_) => Eval::NoRate,
    }
}

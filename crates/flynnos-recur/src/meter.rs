//! Meter triggers: reached targets and rate projection.

use crate::types::{Error, MeterTrigger, Reading, State};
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
    if !t.every.is_finite()
        || t.every <= 0.0
        || !t.dip_tolerance.is_finite()
        || t.dip_tolerance < 0.0
    {
        return Err(Error::BadMeterValue);
    }
    Ok(())
}

pub(crate) fn matches(asset: &Option<String>, meter: &str, t: &MeterTrigger) -> bool {
    asset == &t.asset && meter == t.meter
}

pub(crate) fn eval(
    t: &MeterTrigger,
    state: &State,
    since: Timestamp,
    now: Timestamp,
    warn_units: f64,
) -> Result<Out, Error> {
    check(t)?;
    let Some(base) = state
        .baselines
        .iter()
        .find(|b| matches(&b.asset, &b.meter, t))
    else {
        return Ok(Out {
            eval: Eval::NoBaseline,
            near: false,
        });
    };
    if !base.value.is_finite() {
        return Err(Error::BadMeterValue);
    }

    let mut readings: Vec<&Reading> = Vec::new();
    for r in state
        .readings
        .iter()
        .filter(|r| matches(&r.asset, &r.meter, t))
    {
        if !r.value.is_finite() {
            return Err(Error::BadMeterValue);
        }
        if r.at >= since {
            readings.push(r);
        }
    }
    readings.sort_by(|a, b| a.at.cmp(&b.at).then(a.value.total_cmp(&b.value)));

    // Walk the readings in time order. `seg` holds the points of the current
    // meter (since the last reset); `target` is where it must read to be due.
    let mut target = base.value + t.every;
    let mut seg: Vec<(Timestamp, f64)> = vec![(since, base.value)];
    let mut prev = base.value;
    // The rate before the last reset, kept until the new meter has two points.
    let mut carried: Option<f64> = None;
    for r in readings {
        let dropped = r.value < prev - t.dip_tolerance;
        if r.reset || dropped {
            // The meter was replaced or reset: carry the remaining distance
            // over to the new meter.
            carried = rate(t, &seg).or(carried);
            let remaining = (target - prev).max(0.0);
            target = r.value + remaining;
            seg = vec![(r.at, r.value)];
            prev = r.value;
        } else if r.value < prev {
            // A small dip: noise, ignore it.
            continue;
        } else {
            seg.push((r.at, r.value));
            prev = r.value;
        }
        if prev >= target {
            return Ok(Out {
                eval: Eval::Reached(r.at),
                near: false,
            });
        }
    }
    let near = warn_units > 0.0 && prev >= target - warn_units;
    let eval = project(t, &seg, target, now, carried);
    Ok(Out { eval, near })
}

/// Units per second over the rate window, from the first and last point in it.
fn rate(t: &MeterTrigger, points: &[(Timestamp, f64)]) -> Option<f64> {
    let &(newest_at, _) = points.last()?;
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
    let (&(t0, v0), &(t1, v1)) = (sel.first()?, sel.last()?);
    let dt = (t1.as_second() - t0.as_second()) as f64;
    let dv = v1 - v0;
    (dt > 0.0 && dv > 0.0).then(|| dv / dt)
}

fn project(
    t: &MeterTrigger,
    points: &[(Timestamp, f64)],
    target: f64,
    now: Timestamp,
    carried: Option<f64>,
) -> Eval {
    let Some(&(t1, v1)) = points.last() else {
        return Eval::NoRate;
    };
    let Some(per_sec) = rate(t, points).or(carried) else {
        return Eval::NoRate;
    };
    let secs = (target - v1) / per_sec;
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

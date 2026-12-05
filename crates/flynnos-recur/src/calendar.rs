//! Calendar rule evaluation: the occurrences of a rule in a time zone.

use crate::types::{ByDay, CalendarRule, Error, Freq, MonthDay, Weekday};
use jiff::Timestamp;
use jiff::civil::{Date, Weekday as JWeekday};
use jiff::tz::TimeZone;
use std::collections::VecDeque;

/// Periods with no occurrence tolerated in a row before giving up. A rule such
/// as "5th Monday every 12 months" legitimately skips years; this bounds the
/// search for rules that never match.
const MAX_EMPTY_PERIODS: u32 = 2000;

pub(crate) fn weekday_of(d: Date) -> Weekday {
    match d.weekday() {
        JWeekday::Monday => Weekday::Mon,
        JWeekday::Tuesday => Weekday::Tue,
        JWeekday::Wednesday => Weekday::Wed,
        JWeekday::Thursday => Weekday::Thu,
        JWeekday::Friday => Weekday::Fri,
        JWeekday::Saturday => Weekday::Sat,
        JWeekday::Sunday => Weekday::Sun,
    }
}

fn date(y: i64, m: i64, d: i64) -> Option<Date> {
    Date::new(
        i16::try_from(y).ok()?,
        i8::try_from(m).ok()?,
        i8::try_from(d).ok()?,
    )
    .ok()
}

fn days_in_month(y: i64, m: i64) -> Option<i64> {
    date(y, m, 1).map(|d| i64::from(d.days_in_month()))
}

fn add_days(d: Date, n: i64) -> Option<Date> {
    d.checked_add(jiff::Span::new().try_days(n).ok()?).ok()
}

fn days_between(a: Date, b: Date) -> i64 {
    // Days from a to b using the proleptic Gregorian day number.
    day_number(b) - day_number(a)
}

fn day_number(d: Date) -> i64 {
    // Days from civil, Howard Hinnant's algorithm.
    let y = i64::from(d.year()) - i64::from(d.month() <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(d.month());
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d.day()) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn monday_of(d: Date) -> Option<Date> {
    add_days(d, -weekday_of(d).index())
}

/// Check a rule. `start` is the date its interval phase starts from; it decides
/// which months a rule without a month list visits.
pub(crate) fn validate(rule: &CalendarRule, start: Date) -> Result<(), Error> {
    if rule.interval == 0 {
        return Err(Error::ZeroInterval);
    }
    if rule.time.hour > 23 || rule.time.minute > 59 {
        return Err(Error::BadTime);
    }
    for md in &rule.by_month_day {
        if let MonthDay::Day(d) = md
            && !(1..=31).contains(d)
        {
            return Err(Error::BadMonthDay(*d));
        }
    }
    for m in &rule.by_month {
        if !(1..=12).contains(m) {
            return Err(Error::BadMonth(*m));
        }
    }
    // A day typed in must exist in at least one month the rule actually visits
    // (Feb 30; every 12 months from February with the 31st).
    let visited: Vec<u8> = match rule.freq {
        Freq::Year if !rule.by_month.is_empty() => rule.by_month.clone(),
        Freq::Year => vec![start.month() as u8],
        Freq::Month => {
            let m0 = i64::from(start.month()) - 1;
            let step = i64::from(rule.interval);
            (0..12)
                .map(|k| ((m0 + k * step).rem_euclid(12) + 1) as u8)
                .collect()
        }
        _ => Vec::new(),
    };
    if !visited.is_empty() {
        let longest = |m: u8| match m {
            2 => 29,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        for md in &rule.by_month_day {
            if let MonthDay::Day(d) = md
                && !visited.iter().any(|m| *d <= longest(*m))
            {
                return Err(Error::Unsupported(
                    "that day of the month never occurs in the months this rule visits",
                ));
            }
        }
    }
    for b in &rule.by_day {
        if let Some(n) = b.nth {
            if n == 0 || n.unsigned_abs() > 5 {
                return Err(Error::BadNth(n));
            }
            if matches!(rule.freq, Freq::Day | Freq::Week) {
                return Err(Error::Unsupported(
                    "a weekday position needs a monthly or yearly rule",
                ));
            }
            if !rule.by_month_day.is_empty() {
                return Err(Error::Unsupported(
                    "a weekday position cannot combine with days of the month",
                ));
            }
        }
    }
    match rule.freq {
        Freq::Day if !rule.by_day.is_empty() || !rule.by_month_day.is_empty() => Err(
            Error::Unsupported("a daily rule takes no weekday or month-day list"),
        ),
        Freq::Week if !rule.by_month_day.is_empty() => {
            Err(Error::Unsupported("a weekly rule takes no month-day list"))
        }
        Freq::Day | Freq::Week | Freq::Month if !rule.by_month.is_empty() => {
            Err(Error::Unsupported("a month list needs a yearly rule"))
        }
        _ => Ok(()),
    }
}

/// Dates of a rule's period `k`, sorted and unique.
fn period_dates(rule: &CalendarRule, start: Date, k: i64) -> Vec<Date> {
    let step = k * i64::from(rule.interval);
    let mut out: Vec<Date> = Vec::new();
    match rule.freq {
        Freq::Day => out.extend(add_days(start, step)),
        Freq::Week => {
            if let Some(monday) = monday_of(start).and_then(|m| add_days(m, step * 7)) {
                if rule.by_day.is_empty() {
                    out.extend(add_days(monday, weekday_of(start).index()));
                } else {
                    for b in &rule.by_day {
                        out.extend(add_days(monday, b.weekday.index()));
                    }
                }
            }
        }
        Freq::Month => {
            let idx = i64::from(start.year()) * 12 + i64::from(start.month()) - 1 + step;
            month_dates(
                rule,
                start,
                idx.div_euclid(12),
                idx.rem_euclid(12) + 1,
                &mut out,
            );
        }
        Freq::Year => {
            let y = i64::from(start.year()) + step;
            if rule.by_month.is_empty() {
                month_dates(rule, start, y, i64::from(start.month()), &mut out);
            } else {
                for m in &rule.by_month {
                    month_dates(rule, start, y, i64::from(*m), &mut out);
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn month_dates(rule: &CalendarRule, start: Date, y: i64, m: i64, out: &mut Vec<Date>) {
    let Some(dim) = days_in_month(y, m) else {
        return;
    };
    let by_wd = !rule.by_day.is_empty();
    let by_md = !rule.by_month_day.is_empty();
    let md_days = |out: &mut Vec<i64>| {
        for md in &rule.by_month_day {
            match md {
                MonthDay::Day(d) if i64::from(*d) <= dim => out.push(i64::from(*d)),
                MonthDay::Day(_) => {}
                MonthDay::Last => out.push(dim),
            }
        }
    };
    let mut days: Vec<i64> = Vec::new();
    if by_md {
        md_days(&mut days);
        if by_wd {
            days.retain(|&d| {
                date(y, m, d)
                    .is_some_and(|dt| rule.by_day.iter().any(|b| b.weekday == weekday_of(dt)))
            });
        }
    } else if by_wd {
        for b in &rule.by_day {
            days.extend(weekday_days(y, m, dim, *b));
        }
    } else {
        // Follow the start date; Feb 29 and the 31st clamp to month end.
        days.push(i64::from(start.day()).min(dim));
    }
    out.extend(days.into_iter().filter_map(|d| date(y, m, d)));
}

fn weekday_days(y: i64, m: i64, dim: i64, b: ByDay) -> Vec<i64> {
    let Some(first) = date(y, m, 1) else {
        return Vec::new();
    };
    let offset = (b.weekday.index() - weekday_of(first).index()).rem_euclid(7);
    let all: Vec<i64> = (0..)
        .map(|i| 1 + offset + 7 * i)
        .take_while(|&d| d <= dim)
        .collect();
    match b.nth {
        None => all,
        Some(n) if n > 0 => all
            .get(usize::from(n.unsigned_abs()) - 1)
            .copied()
            .into_iter()
            .collect(),
        Some(n) => all
            .len()
            .checked_sub(usize::from(n.unsigned_abs()))
            .and_then(|i| all.get(i).copied())
            .into_iter()
            .collect(),
    }
}

/// Occurrences of a rule, in increasing order.
pub(crate) struct Occurrences<'a> {
    rule: &'a CalendarRule,
    tz: &'a TimeZone,
    start: Date,
    k: i64,
    buf: VecDeque<Timestamp>,
    lower: Timestamp,
    inclusive: bool,
    empty_run: u32,
    done: bool,
}

impl<'a> Occurrences<'a> {
    /// Occurrences strictly after `lower`, or at/after it when `inclusive`.
    /// The phase of the rule comes from the rule's own start, else
    /// `series_start`, as a date in `tz`; nothing is produced before that date.
    pub(crate) fn new(
        rule: &'a CalendarRule,
        tz: &'a TimeZone,
        series_start: Timestamp,
        lower: Timestamp,
        inclusive: bool,
    ) -> Self {
        let start = tz.to_datetime(rule.dtstart.unwrap_or(series_start)).date();
        let lower_date = tz.to_datetime(lower).date();
        let gap = match rule.freq {
            Freq::Day => days_between(start, lower_date),
            Freq::Week => match (monday_of(start), monday_of(lower_date)) {
                (Some(a), Some(b)) => days_between(a, b) / 7,
                _ => 0,
            },
            Freq::Month => {
                (i64::from(lower_date.year()) * 12 + i64::from(lower_date.month()))
                    - (i64::from(start.year()) * 12 + i64::from(start.month()))
            }
            Freq::Year => i64::from(lower_date.year()) - i64::from(start.year()),
        };
        // Back off one period so no occurrence before `lower` is skipped.
        let k = (gap.div_euclid(i64::from(rule.interval)) - 1).max(0);
        Self {
            rule,
            tz,
            start,
            k,
            buf: VecDeque::new(),
            lower,
            inclusive,
            empty_run: 0,
            done: false,
        }
    }

    fn stamp(&self, d: Date) -> Option<Timestamp> {
        let dt = d.at(
            i8::try_from(self.rule.time.hour).ok()?,
            i8::try_from(self.rule.time.minute).ok()?,
            0,
            0,
        );
        // Compatible disambiguation: a skipped local time moves forward, a
        // repeated one takes the first.
        self.tz.to_timestamp(dt).ok()
    }
}

impl Iterator for Occurrences<'_> {
    type Item = Timestamp;

    fn next(&mut self) -> Option<Timestamp> {
        loop {
            if let Some(t) = self.buf.pop_front() {
                return Some(t);
            }
            if self.done {
                return None;
            }
            let dates = period_dates(self.rule, self.start, self.k);
            self.k += 1;
            let mut found = false;
            for d in dates {
                if d < self.start {
                    continue;
                }
                let Some(t) = self.stamp(d) else {
                    self.done = true;
                    return None;
                };
                let ok = if self.inclusive {
                    t >= self.lower
                } else {
                    t > self.lower
                };
                if ok {
                    found = true;
                    self.buf.push_back(t);
                }
            }
            if found {
                self.empty_run = 0;
            } else {
                self.empty_run += 1;
                if self.empty_run > MAX_EMPTY_PERIODS {
                    self.done = true;
                }
            }
            // Past the representable range: period_dates returns nothing, so
            // the empty-run cap ends the loop.
        }
    }
}

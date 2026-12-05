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
/// * `MoveDue` + `ThisInstance`: only `override_due` is set. The series, and the
///   `rule_due` the next instance is anchored on, are untouched.
/// * `MoveDue` + `FromNow`: the earliest calendar trigger is rewritten so its
///   next date is exactly the chosen instant (weekday, day of month, month and
///   time of day taken from it, interval phase restarted there). The open
///   instance's `rule_due` is that instant. Since-done triggers, meter
///   baselines and readings, and the series start are untouched. A series with
///   no calendar trigger just gets `override_due` set.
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
    match (edit, scope) {
        (Edit::MoveDue(ts), Scope::ThisInstance) => Ok(Edited {
            series: series.clone(),
            open: OpenInstance {
                override_due: Some(ts),
                ..open.clone()
            },
        }),
        (Edit::MoveDue(ts), Scope::FromNow) => {
            validate(series)?;
            let next = refresh(series, state, open.opened_at, now)?;
            let target = next
                .fires
                .iter()
                .filter(|f| f.kind == TriggerKind::Calendar)
                .min_by_key(|f| (f.at, f.trigger))
                .map(|f| f.trigger)
                .or_else(|| {
                    series
                        .triggers
                        .iter()
                        .position(|t| matches!(t, Trigger::Calendar(_)))
                });
            let Some(idx) = target else {
                return Ok(Edited {
                    series: series.clone(),
                    open: OpenInstance {
                        override_due: Some(ts),
                        ..open.clone()
                    },
                });
            };
            let tz =
                TimeZone::get(&series.tz).map_err(|_| Error::UnknownTimeZone(series.tz.clone()))?;
            let mut s = series.clone();
            if let Trigger::Calendar(rule) = &mut s.triggers[idx] {
                land_on(rule, &tz, ts);
            }
            validate(&s)?;
            Ok(Edited {
                series: s,
                open: OpenInstance {
                    opened_at: open.opened_at,
                    rule_due: Some(ts),
                    override_due: None,
                },
            })
        }
        (Edit::ReplaceSeries(new), Scope::FromNow) => {
            validate(&new)?;
            let next = refresh(&new, state, open.opened_at, now)?;
            Ok(Edited {
                open: OpenInstance {
                    opened_at: open.opened_at,
                    rule_due: calendar_due(&next),
                    override_due: None,
                },
                series: new,
            })
        }
        (Edit::ReplaceSeries(_), Scope::ThisInstance) => Err(Error::Unsupported(
            "replacing the rule applies from now on, not to one instance",
        )),
    }
}

/// Rewrite a rule so one of its occurrences is `ts`, with the phase restarting
/// there.
fn land_on(rule: &mut CalendarRule, tz: &TimeZone, ts: Timestamp) {
    let dt = tz.to_datetime(ts);
    let date = dt.date();
    rule.time = TimeOfDay {
        hour: dt.hour() as u8,
        minute: dt.minute() as u8,
    };
    rule.dtstart = Some(ts);
    match rule.freq {
        Freq::Day => {}
        Freq::Week => rule.by_day = vec![ByDay::every(weekday_of(date))],
        Freq::Month | Freq::Year => {
            let last = rule.by_month_day == [MonthDay::Last] && date.day() == date.days_in_month();
            rule.by_day.clear();
            rule.by_month_day = vec![if last {
                MonthDay::Last
            } else {
                MonthDay::Day(date.day() as u8)
            }];
            if rule.freq == Freq::Year {
                rule.by_month = vec![date.month() as u8];
            }
        }
    }
}

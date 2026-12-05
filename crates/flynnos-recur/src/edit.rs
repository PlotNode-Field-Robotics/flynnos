//! Open instances and edits: "this instance only" versus "the rule from now on".

use crate::engine::{first_calendar_from, refresh, validate};
use crate::types::*;
use jiff::Timestamp;

/// The one open instance of a series.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OpenInstance {
    pub opened_at: Timestamp,
    /// The date the calendar rule gave (the earliest calendar fire). Never
    /// changed by a one-off move, so the rhythm of the series stays put.
    pub rule_due: Option<Timestamp>,
    /// A one-off date set by hand for this instance only.
    pub override_due: Option<Timestamp>,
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

    /// The date shown: the override if there is one, else the best computed
    /// date (which may be an estimate).
    pub fn effective_due(&self, next: &Next) -> Option<Timestamp> {
        self.override_due.or(next.due.as_ref().map(|f| f.at))
    }
}

fn calendar_due(next: &Next) -> Option<Timestamp> {
    next.fires
        .iter()
        .filter(|f| f.kind == TriggerKind::Calendar)
        .map(|f| f.at)
        .min()
}

/// The state after an instance closes, ready for `plan_next`.
///
/// `baselines` are the meter values at `completed_at`. Readings are kept.
pub fn close(
    state: &State,
    open: &OpenInstance,
    completed_at: Timestamp,
    baselines: Vec<Baseline>,
) -> State {
    State {
        last_scheduled: open.rule_due.or(state.last_scheduled),
        last_completed: Some(completed_at),
        closed_count: state.closed_count.saturating_add(1),
        baselines,
        readings: state.readings.clone(),
    }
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
/// * `MoveDue` + `FromNow`: the calendar phase moves to the new date (the
///   series start becomes that instant; the rule keeps its own time of day), the override is cleared, and the
///   other triggers keep following the last completion.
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
            let mut s = series.clone();
            s.start = ts;
            let rule_due = first_calendar_from(&s, ts)?.or(Some(ts));
            Ok(Edited {
                series: s,
                open: OpenInstance {
                    opened_at: open.opened_at,
                    rule_due,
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

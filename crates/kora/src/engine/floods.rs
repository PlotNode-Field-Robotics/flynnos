//! A routine line that is only counted, and suddenly comes in far greater
//! numbers (FT-1800). The Tentacle folds chatter (sandbox denials, kernel
//! lines, traceback bodies, firewall drops) into one info summary per window
//! with a count, so a jump from 3 to 30,000 stayed an info line. Kora now
//! adds up each device's counts per summary name and clock hour, and raises
//! one normal-urgency incident when a count is far above that device's usual
//! **and stays there**. Report only: no phone alert, no action.
//!
//! Made to stay quiet, since noise costs more than a late row:
//!
//! * **Usual** is the middle of the last [`KEPT_HOURS`] hours that had the
//!   count. A name with fewer than [`USUAL_HOURS`] of them, or first seen
//!   less than [`AGE_HOURS`] ago, has no usual yet and says nothing.
//! * **Far above** is over [`FACTOR`] times the middle, over three times the
//!   second highest of those hours (so a nightly burst is usual), and over
//!   [`FLOOR`] in any case.
//! * **Lasting** is two clock hours in a row, at least [`LASTING_MS`] from
//!   the first summary over the line to the one that raises it.
//!
//! **A raised flood** keeps the line it was raised over, so it stays one
//! open row while its counts are over that line, also across a restart. It
//! closes [`QUIET_MS`] after the last summary over it (a flood back sooner is
//! the same row). **A level that stays** for [`KEPT_HOURS`] hours over the
//! line is the new usual: the row closes and says so, and is not said again.
//! The high hours count toward the usual, so a flood that stopped and comes
//! back within about two days of counts is usually not said again.
//! So do spikes never said: two single hours far over the usual among the
//! last [`KEPT_HOURS`] counted put the line at three times the smaller one,
//! and a lasting flood no bigger than that, starting while both are among
//! them, is never said, because its own hours then hold the line up
//! (accepted: quiet over complete).
//!
//! Hours with planned work, and summaries older than the hour being counted
//! (a clock set back), are left out.

use super::*;

/// The fingerprint prefix of these incidents.
pub(super) const PREFIX: &str = "flood:";
const HOUR_MS: i64 = 3600 * 1000;
/// Hours of counts kept per name.
const KEPT_HOURS: usize = 48;
/// Hours with a count needed before there is a usual one.
const USUAL_HOURS: usize = 24;
/// And this long since the name was first counted.
const AGE_HOURS: i64 = 48;
const FACTOR: u64 = 10;
/// Fewer lines in an hour than this are never a flood.
const FLOOR: u64 = 1000;
const LASTING_MS: i64 = 30 * 60 * 1000;
/// Most names watched per device; the one counted longest ago goes first.
const MAX_NAMES: usize = 32;
/// Most devices watched, likewise.
const MAX_DEVICES: usize = 64;
/// A name not counted for this long is forgotten.
const FORGET_MS: i64 = 30 * 24 * HOUR_MS;
/// A raised flood ends, and its incident closes, this long after the last
/// summary over its line.
const QUIET_MS: i64 = 6 * HOUR_MS;
/// Longest name, and most lines one summary is believed to stand for.
const MAX_NAME: usize = 48;
const MAX_LINES: u64 = 1_000_000_000;

/// The summaries over the line, in a row of hours.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Run {
    since_ms: i64,
    /// The last hour that was over the line.
    hour: i64,
    /// The count of the hour before, not yet taken into the usual.
    #[serde(default)]
    held: Option<u64>,
    #[serde(default)]
    raised: bool,
    /// Once raised: the line it was raised over, the last summary over it,
    /// and the hours that were over it.
    #[serde(default)]
    line: u64,
    #[serde(default)]
    over_ms: i64,
    #[serde(default)]
    hours: usize,
}

/// What is kept about one name on one device.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Counted {
    first_hour: i64,
    /// The hour being added up, and its count so far.
    hour: i64,
    sum: u64,
    last_ms: i64,
    /// The counts of finished hours, oldest first.
    #[serde(default)]
    past: VecDeque<u64>,
    #[serde(default)]
    run: Option<Run>,
}

/// What a count says of a raised flood.
enum Flood {
    /// An hour that stayed far over the usual.
    Over {
        sum: u64,
        usual: u64,
        /// Said now for the first time in this run.
        new: bool,
    },
    /// The level stayed so long that it is the usual now.
    Settled { usual: u64 },
}

impl Counted {
    fn keep(&mut self, n: u64) {
        self.past.push_back(n);
        while self.past.len() > KEPT_HOURS {
            self.past.pop_front();
        }
    }

    fn end_run(&mut self) {
        if let Some(held) = self.run.take().and_then(|r| r.held) {
            self.keep(held);
        }
    }

    /// Finish the hour being added up and start `hour`.
    fn turn(&mut self, hour: i64) {
        let over = self.run.as_ref().is_some_and(|r| r.hour == self.hour);
        match self.run.as_mut() {
            // a raised run outlasts hours under its line: see `count`
            Some(r) if r.raised => {
                r.hours += usize::from(over);
                self.keep(self.sum);
            }
            Some(r) if over => {
                if let Some(before) = r.held.replace(self.sum) {
                    self.keep(before);
                }
            }
            _ => self.keep(self.sum),
        }
        // before it is raised, an hour under the line, or one with no count
        // at all, ends the run
        if self.run.as_ref().is_some_and(|r| !r.raised)
            && (!over || hour != self.hour.saturating_add(1))
        {
            self.end_run();
        }
        self.hour = hour;
        self.sum = 0;
    }

    /// The middle of the hours kept.
    fn middle(&self) -> u64 {
        let mut all: Vec<u64> = self.past.iter().copied().collect();
        all.sort_unstable();
        all.get(all.len() / 2).copied().unwrap_or(0)
    }

    /// The usual count of an hour, and the line above which it is a flood.
    fn usual(&self) -> Option<(u64, u64)> {
        if self.past.len() < USUAL_HOURS || self.hour.saturating_sub(self.first_hour) < AGE_HOURS {
            return None;
        }
        let mut all: Vec<u64> = self.past.iter().copied().collect();
        all.sort_unstable();
        let middle = self.middle();
        let second = all[all.len() - 2];
        let line = middle
            .saturating_mul(FACTOR)
            .max(second.saturating_mul(3))
            .max(FLOOR);
        Some((middle, line))
    }

    /// Count `n` lines said at `time_ms`.
    fn count(&mut self, n: u64, time_ms: i64) -> Option<Flood> {
        let hour = time_ms.div_euclid(HOUR_MS);
        if hour < self.hour {
            return None;
        }
        if hour > self.hour {
            self.turn(hour);
        }
        self.sum = self.sum.saturating_add(n);
        self.last_ms = self.last_ms.max(time_ms);
        if let Some(run) = self.run.as_mut().filter(|r| r.raised) {
            if time_ms.saturating_sub(run.over_ms) > QUIET_MS {
                self.run = None;
            } else if self.sum <= run.line {
                return None;
            } else if run.hours >= KEPT_HOURS {
                // said only while it is still over the line
                self.run = None;
                return Some(Flood::Settled {
                    usual: self.middle(),
                });
            } else {
                run.hour = hour;
                run.over_ms = time_ms;
                let sum = self.sum;
                return Some(Flood::Over {
                    sum,
                    usual: self.middle(),
                    new: false,
                });
            }
        }
        let (usual, line) = self.usual()?;
        if self.sum <= line {
            return None;
        }
        let run = self.run.get_or_insert(Run {
            since_ms: time_ms,
            hour,
            ..Run::default()
        });
        run.hour = hour;
        if run.held.is_none() || time_ms - run.since_ms < LASTING_MS {
            return None;
        }
        run.raised = true;
        run.line = line;
        run.over_ms = time_ms;
        // the hour before this one
        run.hours = 1;
        let held = run.held.take();
        if let Some(held) = held {
            self.keep(held);
        }
        Some(Flood::Over {
            sum: self.sum,
            usual,
            new: true,
        })
    }
}

/// A summary's name and how many lines it stands for. Only the Tentacle's
/// own summaries have these fields, never a log line.
fn counted_in(e: &Event) -> Option<(String, u64)> {
    let (name, n) = match e.source {
        Source::Journal => (e.field("rollup")?, e.field("rolled")?),
        Source::Kmsg => ("firewall drops", e.field("fw_blocked")?),
        _ => return None,
    };
    let n: u64 = n.parse().ok()?;
    // the Tentacle folds summaries alike in all but their numbers into one
    // with a repeat count, carrying the first one's numbers
    let n = n.saturating_mul(e.count.clamp(1, 100)).min(MAX_LINES);
    let name: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.'))
        .take(MAX_NAME)
        .collect();
    (!name.is_empty()).then_some((name, n))
}

impl Engine {
    /// Is this the incident of a counted line that jumped?
    pub(crate) fn is_flood(rec: &IncidentRecord) -> bool {
        rec.fingerprint.starts_with(PREFIX)
    }

    /// Add up a summary event. Gives the incident opened now, if one was.
    pub(super) fn note_count(&mut self, e: &Event, now_ms: i64) -> Option<String> {
        let (name, n) = counted_in(e)?;
        let time_ms = settings::not_ahead(e.time_ms, now_ms);
        // planned work makes its own noise: neither usual nor news
        if e.field(kora_core::planned::FIELD_PLANNED).is_some()
            || self
                .windows
                .iter()
                .any(|w| w.device == e.device && w.active(time_ms))
        {
            return None;
        }
        if !self.counts.contains_key(&e.device) && self.counts.len() >= MAX_DEVICES {
            let oldest = self
                .counts
                .iter()
                .min_by_key(|(_, names)| names.values().map(|c| c.last_ms).max())
                .map(|(d, _)| d.clone())?;
            self.counts.remove(&oldest);
        }
        let names = self.counts.entry(e.device.clone()).or_default();
        if !names.contains_key(&name) && names.len() >= MAX_NAMES {
            let oldest = names
                .iter()
                .min_by_key(|(_, c)| c.last_ms)
                .map(|(k, _)| k.clone())?;
            names.remove(&oldest);
        }
        let flood = names
            .entry(name.clone())
            .or_insert_with(|| Counted {
                first_hour: time_ms.div_euclid(HOUR_MS),
                hour: time_ms.div_euclid(HOUR_MS),
                ..Counted::default()
            })
            .count(n, time_ms)?;
        let fingerprint = format!("{PREFIX}{}:{name}", e.device);
        let open = self
            .incidents
            .values()
            .find(|r| r.is_open() && r.fingerprint == fingerprint)
            .map(|r| r.id.clone());
        let (sum, usual, new) = match flood {
            Flood::Over { sum, usual, new } => (sum, usual, new),
            Flood::Settled { usual } => {
                let id = open?;
                let r = self.incidents.get_mut(&id)?;
                r.closed_ms = Some(now_ms);
                r.cause.message = format!(
                    "{name}: about {usual} lines an hour for {KEPT_HOURS} hours, now taken as usual"
                );
                self.dirty.insert(id);
                return None;
            }
        };
        let message = format!("{name}: {sum} lines counted in an hour, usually about {usual}");
        // one that closed while its run goes on (Kora was away, and the
        // summaries come late) opens again: the same flood, not a new one
        let same = open.or_else(|| {
            self.incidents
                .values()
                .filter(|r| !new && r.fingerprint == fingerprint)
                .max_by_key(|r| r.closed_ms)
                .map(|r| r.id.clone())
        });
        if let Some(r) = same.and_then(|id| self.incidents.get_mut(&id)) {
            r.closed_ms = None;
            // Kora's time, as closing is judged: the device's may be slow
            r.last_ms = r.last_ms.max(now_ms);
            self.dirty.insert(r.id.clone());
            return None;
        }
        if !new {
            return None;
        }
        let id = hash::id("finc-", &[&fingerprint, &now_ms.to_string()]);
        let rec = IncidentRecord {
            id: id.clone(),
            fingerprint: fingerprint.clone(),
            kind: IncidentKind::Events,
            devices: vec![e.device.clone()],
            // the row keeps these words: no count that goes stale
            title: format!(
                "{}: far more {name} lines than usual since {} UTC",
                e.device,
                crate::utc_time(time_ms),
            ),
            urgency: Urgency::Normal,
            severity: Severity::Warning,
            opened_ms: time_ms,
            last_ms: now_ms,
            closed_ms: None,
            count: 1,
            cause: Cause {
                fingerprint,
                node: None,
                message,
                suspect: None,
            },
            events: Vec::new(),
            playbooks: Vec::new(),
            would_haves: Vec::new(),
            cross: None,
            ticket: None,
            alerted_ms: None,
            reopens: 0,
            returned_ms: Vec::new(),
            unheard: Default::default(),
            units: Default::default(),
        };
        self.incidents.insert(id.clone(), rec);
        self.dirty.insert(id.clone());
        Some(id)
    }

    /// Close the floods that stopped, and forget names long not counted.
    pub(super) fn close_quiet_floods(&mut self, now_ms: i64) {
        for r in self.incidents.values_mut() {
            if r.is_open() && Self::is_flood(r) && now_ms.saturating_sub(r.last_ms) > QUIET_MS {
                r.closed_ms = Some(now_ms);
                self.dirty.insert(r.id.clone());
            }
        }
        self.counts.retain(|_, names| {
            names.retain(|_, c| now_ms.saturating_sub(c.last_ms) <= FORGET_MS);
            !names.is_empty()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name with `hours` hours of `n` lines, one summary each.
    fn usual(hours: i64, n: u64) -> Counted {
        let mut c = Counted::default();
        for h in 0..hours {
            assert!(c.count(n, h * HOUR_MS).is_none());
        }
        c
    }

    fn said(c: &mut Counted, n: u64, time_ms: i64) -> bool {
        matches!(c.count(n, time_ms), Some(Flood::Over { new: true, .. }))
    }

    #[test]
    fn a_burst_across_the_turn_of_an_hour_is_not_lasting() {
        let mut c = usual(72, 30);
        assert!(!said(&mut c, 30_000, 73 * HOUR_MS - 60_000));
        assert!(!said(&mut c, 30_000, 73 * HOUR_MS + 60_000));
        assert!(!said(&mut c, 30, 74 * HOUR_MS));
    }

    #[test]
    fn hours_apart_are_not_in_a_row() {
        let mut c = usual(72, 30);
        assert!(!said(&mut c, 30_000, 72 * HOUR_MS));
        assert!(!said(&mut c, 30_000, 74 * HOUR_MS));
    }

    #[test]
    fn a_nightly_burst_is_usual() {
        let mut c = Counted::default();
        let mut raised = 0;
        for h in 0..24 * 10 {
            let n = if h % 24 < 2 { 20_000 } else { 30 };
            raised += u32::from(said(&mut c, n, h * HOUR_MS));
        }
        assert_eq!(raised, 0);
    }

    #[test]
    fn a_level_that_stays_is_said_once() {
        let mut c = usual(72, 30);
        let raised: u32 = (72..200)
            .map(|h| u32::from(said(&mut c, 30_000, h * HOUR_MS)))
            .sum();
        assert_eq!(raised, 1);
        assert!(c.past.len() <= KEPT_HOURS);
    }

    #[test]
    fn only_the_tentacles_summaries_are_counted() {
        let e = |source, name: &str| {
            Event::new("DV-13", source, 0, Severity::Info, "x")
                .with_field("rollup", name)
                .with_field("rolled", "7")
        };
        assert_eq!(
            counted_in(&e(Source::Journal, "mac chatter")),
            Some(("mac chatter".into(), 7))
        );
        assert_eq!(counted_in(&e(Source::App, "mac chatter")), None);
        assert_eq!(counted_in(&e(Source::Journal, "\n\n")), None);
        let mut folded = e(Source::Journal, "n");
        folded.count = 3;
        assert_eq!(counted_in(&folded), Some(("n".into(), 21)));
    }
}

//! The "unexplained errors" digest (FT-1360): error-level lines that no
//! playbook explains and that belong to no open incident. They used to
//! become one incident each; now each device keeps one bounded table of
//! them, one row per template, so nothing vanishes (count, first and last
//! seen, one sample line) but the incident list stays for real problems.
//!
//! The table is bounded: past [`MAX_TEMPLATES`] rows per device the least
//! severe, oldest row makes room (or the new line is not stored when it is
//! less severe than everything in a full table), and what was dropped is
//! counted and said. A Critical row is never pushed out by a lesser one and
//! is listed first.

use std::collections::BTreeMap;

use kora_core::wire::{Event, Severity};
use serde::{Deserialize, Serialize};

/// Most rows (templates) one device's digest holds.
pub const MAX_TEMPLATES: usize = 300;
/// A Critical row that was quiet this long and then returns is noticed again.
pub const QUIET_SPELL_MS: i64 = 6 * HOUR_MS;
/// A row first seen within this long is "new".
pub const NEW_WITHIN_MS: i64 = 24 * HOUR_MS;
/// A row not seen for this long may be pushed out even if it once returned.
pub const STALE_RETURNING_MS: i64 = 14 * DAY_MS;
const HOUR_MS: i64 = 3_600_000;
/// A device's own clock is believed only within this long of the time Kora
/// received its line (a Pi that thinks it is 1970, or years ahead).
pub const CLOCK_SLACK_MS: i64 = 24 * HOUR_MS;

/// A device event time held to the receive time, give or take a day.
pub fn clamp_time(t: i64, now_ms: i64) -> i64 {
    t.clamp(
        now_ms.saturating_sub(CLOCK_SLACK_MS),
        now_ms.saturating_add(CLOCK_SLACK_MS),
    )
}
const DAY_MS: i64 = 86_400_000;
/// Longest sample line kept.
pub const SAMPLE_CHARS: usize = 240;
/// Most devices the digest keeps a table for.
pub const MAX_DEVICES: usize = 256;

/// One template's row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub fingerprint: String,
    /// One line as the device sent it (scrubbed on the device), the first
    /// seen for this template. Outside data.
    pub sample: String,
    /// The worst severity seen for it.
    pub severity: Severity,
    /// Lines counted (a Tentacle's repeats are already summed in `count`).
    pub count: u64,
    pub first_ms: i64,
    pub last_ms: i64,
    /// Distinct UTC days it was seen on: a rare row that keeps coming back
    /// over days is kept ahead of one-off templates.
    #[serde(default)]
    pub days: u32,
    #[serde(default)]
    pub last_day: i64,
    /// The hour (since 1970) of `hour_n`, the lines counted in it.
    #[serde(default)]
    pub hour: i64,
    #[serde(default)]
    pub hour_n: u64,
    /// Typical lines per hour before this one (a running average).
    #[serde(default)]
    pub base: f32,
}

/// Why a row is worth a look besides being Critical.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Flag {
    /// First seen in the last 24 hours.
    New,
    /// Its hourly rate rose sharply.
    Rising,
}

impl Row {
    /// New or rising, for an error-level row (notes never flag).
    pub fn flag(&self, now_ms: i64) -> Option<Flag> {
        if self.severity < Severity::Error {
            return None;
        }
        let hour = now_ms.div_euclid(HOUR_MS);
        if self.hour >= hour - 1
            && self.hour_n >= 10
            && self.hour_n as f32 >= 5.0 * self.base.max(1.0)
        {
            return Some(Flag::Rising);
        }
        (now_ms.saturating_sub(self.first_ms) < NEW_WITHIN_MS).then_some(Flag::New)
    }

    /// An Error-or-worse row first seen within 24 h of `now_ms`.
    fn protected(&self, now_ms: i64) -> bool {
        self.severity >= Severity::Error && now_ms.saturating_sub(self.first_ms) < NEW_WITHIN_MS
    }

    fn touch(&mut self, count: u64, last_ms: i64) {
        let day = last_ms.div_euclid(DAY_MS);
        if day != self.last_day {
            self.days = self.days.saturating_add(1);
            self.last_day = day;
        }
        let hour = last_ms.div_euclid(HOUR_MS);
        if hour == self.hour {
            self.hour_n = self.hour_n.saturating_add(count);
        } else if hour > self.hour {
            // the hour just ended joins the average; a gap lets it fade
            self.base = if hour == self.hour + 1 {
                self.base * 0.75 + self.hour_n as f32 * 0.25
            } else {
                self.base * 0.25
            };
            self.hour = hour;
            self.hour_n = count;
        }
    }
}

/// Whether a line is worth a ticket of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// Nothing new.
    None,
    /// A Critical line seen for the first time (or a row that became Critical).
    First,
    /// A Critical row that was quiet for a spell and is back.
    Returned,
}

/// One device's table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DeviceDigest {
    #[serde(default)]
    pub rows: BTreeMap<String, Row>,
    /// Lines ever counted into this table, dropped ones too.
    #[serde(default)]
    pub lines: u64,
    /// Templates pushed out of a full table (or never stored).
    #[serde(default)]
    pub dropped_templates: u64,
    /// Lines those templates held.
    #[serde(default)]
    pub dropped_lines: u64,
}

/// Every device's table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Digest {
    #[serde(default)]
    pub devices: BTreeMap<String, DeviceDigest>,
}

fn clean(s: &str, max: usize) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect()
}

impl Digest {
    /// Count an event that no playbook explains.
    pub fn note(&mut self, e: &Event, now_ms: i64) -> Notice {
        let t = clamp_time(e.time_ms, now_ms);
        self.note_row(
            &e.device,
            &e.fingerprint,
            &clean(&e.message, SAMPLE_CHARS),
            e.severity,
            e.count.max(1),
            t,
            t,
        )
    }

    /// Count `count` lines of one template seen from `first_ms` to
    /// `last_ms`. Says whether a Critical line is news.
    #[allow(clippy::too_many_arguments)]
    pub fn note_row(
        &mut self,
        device: &str,
        fingerprint: &str,
        sample: &str,
        severity: Severity,
        count: u64,
        first_ms: i64,
        last_ms: i64,
    ) -> Notice {
        if !self.devices.contains_key(device) && self.devices.len() >= MAX_DEVICES {
            return Notice::None;
        }
        let d = self.devices.entry(device.to_string()).or_default();
        d.lines = d.lines.saturating_add(count);
        if let Some(r) = d.rows.get_mut(fingerprint) {
            let was = r.severity;
            let gap = last_ms.saturating_sub(r.last_ms);
            r.count = r.count.saturating_add(count);
            r.first_ms = r.first_ms.min(first_ms);
            r.severity = r.severity.max(severity);
            r.touch(count, last_ms);
            r.last_ms = r.last_ms.max(last_ms);
            return if r.severity != Severity::Critical {
                Notice::None
            } else if was != Severity::Critical {
                Notice::First
            } else if gap >= QUIET_SPELL_MS {
                Notice::Returned
            } else {
                Notice::None
            };
        }
        if d.rows.len() >= MAX_TEMPLATES {
            // The row to make room: the least severe; among those a one-off
            // before one that keeps returning, then one that is not
            // protected (an Error-or-worse row under 24 h old), then the
            // oldest. A row is never pushed out for a lesser one.
            let victim = d
                .rows
                .iter()
                .min_by_key(|(k, r)| {
                    (
                        r.severity,
                        r.days.min(2),
                        r.protected(last_ms),
                        r.last_ms,
                        (*k).clone(),
                    )
                })
                .map(|(k, r)| (k.clone(), r.severity, r.days, r.last_ms, r.count));
            match victim {
                Some((k, sev, days, vlast, n))
                    if sev < severity
                        || (sev == severity
                            && (severity >= Severity::Error
                                || days <= 1
                                || last_ms.saturating_sub(vlast) > STALE_RETURNING_MS)) =>
                {
                    d.rows.remove(&k);
                    d.dropped_templates = d.dropped_templates.saturating_add(1);
                    d.dropped_lines = d.dropped_lines.saturating_add(n);
                }
                _ => {
                    // every row is worth more than this line: it is only counted
                    d.dropped_templates = d.dropped_templates.saturating_add(1);
                    d.dropped_lines = d.dropped_lines.saturating_add(count);
                    return Notice::None;
                }
            }
        }
        d.rows.insert(
            fingerprint.to_string(),
            Row {
                fingerprint: fingerprint.to_string(),
                sample: sample.to_string(),
                severity,
                count,
                first_ms,
                last_ms,
                days: 1,
                last_day: last_ms.div_euclid(DAY_MS),
                hour: last_ms.div_euclid(HOUR_MS),
                hour_n: count,
                base: 0.0,
            },
        );
        if severity == Severity::Critical {
            Notice::First
        } else {
            Notice::None
        }
    }

    /// A device's rows: Critical first, then new or rising ones, then most
    /// lines, then newest.
    pub fn sorted(&self, device: &str, now_ms: i64) -> Vec<&Row> {
        let mut v: Vec<&Row> = self
            .devices
            .get(device)
            .map(|d| d.rows.values().collect())
            .unwrap_or_default();
        v.sort_by(|a, b| {
            let rank = |r: &Row| (r.severity == Severity::Critical, r.flag(now_ms).is_some());
            rank(b)
                .cmp(&rank(a))
                .then(b.count.cmp(&a.count))
                .then(b.last_ms.cmp(&a.last_ms))
                .then(a.fingerprint.cmp(&b.fingerprint))
        });
        v
    }

    /// (lines, templates) the tables had to drop, over all devices.
    pub fn dropped(&self) -> (u64, u64) {
        self.devices.values().fold((0, 0), |(l, t), d| {
            (
                l.saturating_add(d.dropped_lines),
                t.saturating_add(d.dropped_templates),
            )
        })
    }

    /// (new, rising) error-level rows across all devices.
    pub fn flagged(&self, now_ms: i64) -> (usize, usize) {
        let (mut new, mut rising) = (0, 0);
        for r in self.devices.values().flat_map(|d| d.rows.values()) {
            match r.flag(now_ms) {
                Some(Flag::New) => new += 1,
                Some(Flag::Rising) => rising += 1,
                None => {}
            }
        }
        (new, rising)
    }

    /// The Critical rows of every device: (device, row), newest first.
    pub fn critical(&self) -> Vec<(&str, &Row)> {
        let mut v: Vec<(&str, &Row)> = self
            .devices
            .iter()
            .flat_map(|(d, t)| {
                t.rows
                    .values()
                    .filter(|r| r.severity == Severity::Critical)
                    .map(move |r| (d.as_str(), r))
            })
            .collect();
        v.sort_by(|a, b| {
            b.1.last_ms
                .cmp(&a.1.last_ms)
                .then(a.1.fingerprint.cmp(&b.1.fingerprint))
        });
        v
    }

    /// Lines counted across all devices.
    pub fn total_lines(&self) -> u64 {
        self.devices.values().map(|d| d.lines).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = HOUR_MS;
    const D: i64 = DAY_MS;

    fn ev(device: &str, msg: &str, sev: Severity, t: i64) -> Event {
        Event::new(device, kora_core::wire::Source::Journal, t, sev, msg)
    }

    #[test]
    fn one_row_per_template_with_counts_first_last_and_a_sample() {
        let mut d = Digest::default();
        d.note(
            &ev("DV-1", "cache folder missing", Severity::Error, 100),
            300,
        );
        d.note(
            &ev("DV-1", "cache folder missing", Severity::Error, 300),
            300,
        );
        d.note(
            &ev("DV-1", "cache folder missing", Severity::Error, 200),
            300,
        );
        let t = &d.devices["DV-1"];
        assert_eq!(t.rows.len(), 1);
        let r = t.rows.values().next().unwrap();
        assert_eq!((r.count, r.first_ms, r.last_ms), (3, 100, 300));
        assert_eq!(r.sample, "cache folder missing");
        assert_eq!(t.lines, 3);
    }

    #[test]
    fn a_full_table_pushes_out_a_one_off_least_severe_oldest_and_says_so() {
        let mut d = Digest::default();
        for i in 0..MAX_TEMPLATES {
            d.note_row(
                "DV-1",
                &format!("f{i}"),
                "x",
                Severity::Error,
                2,
                i as i64,
                i as i64,
            );
        }
        d.note_row("DV-1", "crit", "boom", Severity::Critical, 1, 9999, 9999);
        let t = &d.devices["DV-1"];
        assert_eq!(t.rows.len(), MAX_TEMPLATES);
        assert!(t.rows.contains_key("crit"));
        assert!(!t.rows.contains_key("f0"), "the oldest one-off went");
        assert_eq!((t.dropped_templates, t.dropped_lines), (1, 2));
        // a lesser line never pushes a worse row out; it is only counted
        let mut full = Digest::default();
        for i in 0..MAX_TEMPLATES {
            full.note_row("DV-1", &format!("c{i}"), "x", Severity::Critical, 1, 1, 1);
        }
        full.note_row("DV-1", "e", "x", Severity::Error, 5, 2, 2);
        let t = &full.devices["DV-1"];
        assert!(!t.rows.contains_key("e"));
        assert_eq!((t.dropped_templates, t.dropped_lines), (1, 5));
        assert_eq!(t.lines, MAX_TEMPLATES as u64 + 5);
    }

    #[test]
    fn a_rare_row_that_keeps_returning_outlives_one_off_templates() {
        let mut d = Digest::default();
        // a rare row seen on three different days
        for day in 0..3 {
            d.note_row("DV-1", "rare", "x", Severity::Error, 1, day * D, day * D);
        }
        // then a table's worth of one-offs, oldest first, the rare row oldest of all
        for i in 0..(MAX_TEMPLATES as i64 * 2) {
            d.note_row(
                "DV-1",
                &format!("one{i}"),
                "x",
                Severity::Error,
                1,
                3 * D + i,
                3 * D + i,
            );
        }
        let t = &d.devices["DV-1"];
        assert_eq!(t.rows.len(), MAX_TEMPLATES);
        assert!(t.rows.contains_key("rare"), "the returning row stayed");
        assert_eq!(t.rows["rare"].days, 3);
        assert!(t.dropped_templates > 0);
    }

    #[test]
    fn critical_rows_are_listed_first_then_new_or_rising_then_the_rest() {
        let now = 100 * D;
        let mut d = Digest::default();
        // an old, frequent row
        d.note_row(
            "DV-1",
            "old",
            "old",
            Severity::Error,
            500,
            now - 10 * D,
            now - D,
        );
        // a new rare one
        d.note_row("DV-1", "new", "new", Severity::Error, 1, now - H, now - H);
        d.note_row(
            "DV-1",
            "crit",
            "crit",
            Severity::Critical,
            1,
            now - 5 * D,
            now - 5 * D,
        );
        let s: Vec<&str> = d
            .sorted("DV-1", now)
            .iter()
            .map(|r| r.fingerprint.as_str())
            .collect();
        assert_eq!(s, ["crit", "new", "old"]);
        assert_eq!(d.devices["DV-1"].rows["new"].flag(now), Some(Flag::New));
        assert_eq!(d.devices["DV-1"].rows["old"].flag(now), None);
        assert_eq!(d.flagged(now), (1, 0));
        assert_eq!(d.critical().len(), 1);
    }

    #[test]
    fn a_sharp_rise_in_the_hourly_rate_is_flagged() {
        let t0 = 100 * D;
        let mut d = Digest::default();
        // a steady trickle for a day: 1 line an hour
        for h in 0..24 {
            d.note_row("DV-1", "x", "x", Severity::Error, 1, t0 + h * H, t0 + h * H);
        }
        let now = t0 + 25 * H;
        assert_ne!(d.devices["DV-1"].rows["x"].flag(now), Some(Flag::Rising));
        // then 40 lines in one hour
        d.note_row("DV-1", "x", "x", Severity::Error, 40, now, now);
        assert_eq!(d.devices["DV-1"].rows["x"].flag(now), Some(Flag::Rising));
        // notes (below error) never flag
        d.note_row("DV-1", "n", "n", Severity::Notice, 50, now, now);
        assert_eq!(d.devices["DV-1"].rows["n"].flag(now), None);
    }

    #[test]
    fn a_critical_line_is_news_once_and_again_after_a_quiet_spell() {
        let mut d = Digest::default();
        let c =
            |d: &mut Digest, t: i64| d.note_row("DV-1", "c", "boom", Severity::Critical, 1, t, t);
        assert_eq!(c(&mut d, 0), Notice::First);
        assert_eq!(c(&mut d, H), Notice::None, "a repeat is not news");
        assert_eq!(c(&mut d, 2 * H), Notice::None);
        assert_eq!(c(&mut d, 2 * H + QUIET_SPELL_MS), Notice::Returned);
        // an error row that becomes critical is news too
        let mut d = Digest::default();
        assert_eq!(
            d.note_row("DV-1", "e", "x", Severity::Error, 1, 0, 0),
            Notice::None
        );
        assert_eq!(
            d.note_row("DV-1", "e", "x", Severity::Critical, 1, 5, 5),
            Notice::First
        );
    }

    #[test]
    fn a_recent_error_row_is_not_pushed_out_for_a_lesser_row_and_a_new_error_row_is_kept() {
        let now = 50 * D;
        let mut d = Digest::default();
        for i in 0..MAX_TEMPLATES {
            d.note_row(
                "DV-1",
                &format!("e{i}"),
                "x",
                Severity::Error,
                1,
                now - H,
                now - H,
            );
        }
        // a notice never pushes an Error row out; it is only counted
        d.note_row("DV-1", "n", "x", Severity::Notice, 3, now, now);
        let t = &d.devices["DV-1"];
        assert!(!t.rows.contains_key("n"));
        assert_eq!(t.rows.len(), MAX_TEMPLATES);
        assert_eq!((t.dropped_templates, t.dropped_lines), (1, 3));
        // a new Error row is stored: the lowest row makes room
        d.note_row("DV-1", "fresh", "x", Severity::Error, 1, now, now);
        let t = &d.devices["DV-1"];
        assert!(t.rows.contains_key("fresh"), "the new row is kept");
        assert_eq!(t.rows.len(), MAX_TEMPLATES);
        assert_eq!(d.dropped(), (4, 2));
    }

    #[test]
    fn a_device_clock_is_held_to_the_receive_time_plus_or_minus_a_day() {
        let now = 100 * D;
        let mut d = Digest::default();
        d.note(&ev("DV-1", "boot", Severity::Error, 0), now); // a Pi at 1970
        d.note(&ev("DV-1", "later", Severity::Error, now + 400 * D), now); // far ahead
        let t = &d.devices["DV-1"];
        let by = |m: &str| t.rows.values().find(|r| r.sample == m).unwrap();
        assert_eq!(by("boot").first_ms, now - D);
        assert_eq!(by("later").last_ms, now + D);
        // a line from the future does not make a "quiet spell" for the next one
        assert_eq!(clamp_time(now + 3, now), now + 3);
    }
}

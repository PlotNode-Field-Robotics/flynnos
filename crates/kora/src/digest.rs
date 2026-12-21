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
pub const MAX_TEMPLATES: usize = 100;
/// Longest sample line kept.
pub const SAMPLE_CHARS: usize = 240;
/// Most devices the digest keeps a table for.
pub const MAX_DEVICES: usize = 256;

/// One template's row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
}

/// One device's table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    pub fn note(&mut self, e: &Event) {
        self.note_row(
            &e.device,
            &e.fingerprint,
            &clean(&e.message, SAMPLE_CHARS),
            e.severity,
            e.count.max(1),
            e.time_ms,
            e.time_ms,
        );
    }

    /// Count `count` lines of one template seen from `first_ms` to
    /// `last_ms`.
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
    ) {
        if !self.devices.contains_key(device) && self.devices.len() >= MAX_DEVICES {
            return;
        }
        let d = self.devices.entry(device.to_string()).or_default();
        d.lines = d.lines.saturating_add(count);
        if let Some(r) = d.rows.get_mut(fingerprint) {
            r.count = r.count.saturating_add(count);
            r.first_ms = r.first_ms.min(first_ms);
            r.last_ms = r.last_ms.max(last_ms);
            r.severity = r.severity.max(severity);
            return;
        }
        if d.rows.len() >= MAX_TEMPLATES {
            // the row to make room: least severe, then oldest
            let victim = d
                .rows
                .iter()
                .min_by_key(|(k, r)| (r.severity, r.last_ms, (*k).clone()))
                .map(|(k, r)| (k.clone(), r.severity, r.count));
            match victim {
                Some((k, sev, n)) if sev <= severity => {
                    d.rows.remove(&k);
                    d.dropped_templates = d.dropped_templates.saturating_add(1);
                    d.dropped_lines = d.dropped_lines.saturating_add(n);
                }
                _ => {
                    // every row is worse than this line: it is only counted
                    d.dropped_templates = d.dropped_templates.saturating_add(1);
                    d.dropped_lines = d.dropped_lines.saturating_add(count);
                    return;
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
            },
        );
    }

    /// A device's rows, Critical first, then most lines, then newest.
    pub fn sorted(&self, device: &str) -> Vec<&Row> {
        let mut v: Vec<&Row> = self
            .devices
            .get(device)
            .map(|d| d.rows.values().collect())
            .unwrap_or_default();
        v.sort_by(|a, b| {
            b.severity
                .cmp(&a.severity)
                .then(b.count.cmp(&a.count))
                .then(b.last_ms.cmp(&a.last_ms))
                .then(a.fingerprint.cmp(&b.fingerprint))
        });
        v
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

    fn ev(device: &str, msg: &str, sev: Severity, t: i64) -> Event {
        Event::new(device, kora_core::wire::Source::Journal, t, sev, msg)
    }

    #[test]
    fn one_row_per_template_with_counts_first_last_and_a_sample() {
        let mut d = Digest::default();
        d.note(&ev("DV-1", "cache folder missing", Severity::Error, 100));
        d.note(&ev("DV-1", "cache folder missing", Severity::Error, 300));
        d.note(&ev("DV-1", "cache folder missing", Severity::Error, 200));
        let t = &d.devices["DV-1"];
        assert_eq!(t.rows.len(), 1);
        let r = t.rows.values().next().unwrap();
        assert_eq!((r.count, r.first_ms, r.last_ms), (3, 100, 300));
        assert_eq!(r.sample, "cache folder missing");
        assert_eq!(t.lines, 3);
    }

    #[test]
    fn a_full_table_pushes_out_the_least_severe_oldest_and_says_so() {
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
        assert!(!t.rows.contains_key("f0"), "the oldest error row went");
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
    fn critical_rows_are_listed_first() {
        let mut d = Digest::default();
        d.note(&ev("DV-1", "many errors", Severity::Error, 1));
        d.note(&ev("DV-1", "many errors", Severity::Error, 2));
        d.note(&ev("DV-1", "one critical", Severity::Critical, 3));
        let s = d.sorted("DV-1");
        assert_eq!(s[0].sample, "one critical");
        assert_eq!(d.critical().len(), 1);
    }
}

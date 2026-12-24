//! Checking a plan against reality (FT-1367): what a device tells Kora
//! about itself, so that a suggestion is made only when the problem is
//! still there.
//!
//! Two things travel from a Tentacle to Kora, both made by the Tentacle's
//! own code and never taken from a log line:
//!
//! * **Check answers** ([`FIELD_CHECKS`]): the results of the read-only
//!   confirm checks of the playbooks an event matches, stamped on the event
//!   when it is made. Kora hands them to the planner as
//!   [`crate::planner::PlanContext::checks`]. An answer is only trusted
//!   for [`CHECKS_MAX_AGE_MS`]; a check that was not answered, or whose
//!   answer is old, is simply missing, which the planner reads as "not
//!   run": **never as yes**.
//! * **The unit list** ([`UnitReport`], carried in the heartbeat): which
//!   systemd units are loaded on the device, so that Kora's own plans keep
//!   a restart step for a unit that exists, and only for that. It is
//!   bounded ([`MAX_UNITS`], [`MAX_UNIT_LEN`]), sent in full only when it
//!   changed (and at a slow refresh), checked on receipt, and aged
//!   ([`UNITS_MAX_AGE_MS`]): a device that stops telling her (an old
//!   Tentacle, a rollback, a device without systemd) is `Unknown` again.
//!
//! Pure logic: no I/O, no clock.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::hash;
use crate::planner::{Units, plausible_unit};

/// The event field the Tentacle stamps with its check answers. A log line
/// cannot set it: the Tentacle takes it off every collected event first,
/// and Kora takes it off events a watcher sends about another device.
pub const FIELD_CHECKS: &str = "checks";

/// How long a check answer is good for, from the moment the Tentacle read
/// the device.
pub const CHECKS_MAX_AGE_MS: i64 = 10 * 60 * 1000;

/// How far into Kora's future a check stamp may be (clocks differ).
pub const CHECKS_SKEW_MS: i64 = 60 * 1000;

/// Longest value of [`FIELD_CHECKS`] (the wire's field cap is 1024).
pub const MAX_CHECKS_VALUE: usize = 900;

/// Put check answers into the one string the event field holds:
/// `t=<unix ms>;<check>|y;<check>|n`. A check string is a
/// verb and [`crate::wire::safe_arg`] arguments, so it holds neither `;`
/// nor `|`; one that does is left out, and so is one that does not fit
/// (both then read as not run).
pub fn encode_checks(at_ms: i64, answers: &[(String, bool)]) -> String {
    let mut out = format!("t={at_ms}");
    for (check, yes) in answers {
        if check.is_empty()
            || check.len() > 300
            || check
                .chars()
                .any(|c| c.is_control() || c == ';' || c == '|')
        {
            continue;
        }
        let part = format!(";{check}|{}", if *yes { 'y' } else { 'n' });
        if out.len() + part.len() > MAX_CHECKS_VALUE {
            break;
        }
        out.push_str(&part);
    }
    out
}

/// The answers in an event's [`FIELD_CHECKS`] value, when they are fresh at
/// `now_ms`: empty for a missing value, a value that does not parse, a
/// stamp older than [`CHECKS_MAX_AGE_MS`] or from the future.
pub fn decode_checks(value: Option<&str>, now_ms: i64) -> BTreeMap<String, bool> {
    let mut out = BTreeMap::new();
    let Some(value) = value else {
        return out;
    };
    let mut parts = value.split(';');
    let Some(at) = parts
        .next()
        .and_then(|t| t.strip_prefix("t="))
        .and_then(|t| t.parse::<i64>().ok())
    else {
        return out;
    };
    if at > now_ms.saturating_add(CHECKS_SKEW_MS) || now_ms.saturating_sub(at) > CHECKS_MAX_AGE_MS {
        return out;
    }
    for p in parts.take(64) {
        let Some((check, v)) = p.rsplit_once('|') else {
            continue;
        };
        if check.is_empty() || check.len() > 300 || check.chars().any(char::is_control) {
            continue;
        }
        match v {
            "y" => out.insert(check.to_string(), true),
            "n" => out.insert(check.to_string(), false),
            _ => continue,
        };
    }
    out
}

/// Most units in one report.
pub const MAX_UNITS: usize = 1024;
/// Longest unit name in a report.
pub const MAX_UNIT_LEN: usize = 128;
/// How long a unit list is good for after the last heartbeat that vouched
/// for it.
pub const UNITS_MAX_AGE_MS: i64 = 15 * 60 * 1000;

/// A unit name Kora takes: a plain systemd name with a unit suffix.
pub fn unit_name_ok(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= MAX_UNIT_LEN
        && !u.starts_with('-')
        && u.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@' | b':' | b'\\')
        })
        && plausible_unit(u)
}

/// A fingerprint of a unit list (`u-` and 16 hex digits).
pub fn units_digest(names: &BTreeSet<String>) -> String {
    let parts: Vec<&str> = names.iter().map(String::as_str).collect();
    let joined = parts.join("\n");
    hash::id("u-", &[&joined])
}

/// What a Tentacle says about its units, in the heartbeat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitReport {
    /// [`units_digest`] of the full list. Sent with every heartbeat that
    /// has a fresh list, so Kora can tell the list she holds is still right.
    pub digest: String,
    /// The full list, only when it changed (and at a slow refresh).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names: Option<Vec<String>>,
}

impl UnitReport {
    /// Shape check for a received report.
    pub fn check(&self) -> Result<(), String> {
        if self.digest.len() > 32 || self.digest.chars().any(|c| c.is_control()) {
            return Err("bad units digest".into());
        }
        if let Some(n) = &self.names
            && n.len() > MAX_UNITS
        {
            return Err("too many units".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Held {
    digest: String,
    names: BTreeSet<String>,
    /// The last time a heartbeat vouched for the list, Kora's clock, unix
    /// ms. `None` never ages (tests and callers that set a fixed list).
    seen_ms: Option<i64>,
}

/// The unit lists Kora holds, one per device.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceUnits {
    by: BTreeMap<String, Held>,
}

impl DeviceUnits {
    /// Take a heartbeat's report for `device` at `now_ms`.
    ///
    /// * With a full list: the names that pass [`unit_name_ok`] are kept,
    ///   and only if their digest is the one the report names (a list that
    ///   does not match its digest is thrown away, and so is whatever was
    ///   held).
    /// * With a digest alone: the held list is vouched for if its digest is
    ///   the same; if not, it is dropped (the device changed its list and
    ///   the full one has not reached Kora yet), so nothing stale is used.
    pub fn apply(&mut self, device: &str, r: &UnitReport, now_ms: i64) {
        if r.check().is_err() {
            self.by.remove(device);
            return;
        }
        match &r.names {
            Some(list) => {
                let names: BTreeSet<String> = list
                    .iter()
                    .filter(|u| unit_name_ok(u))
                    .take(MAX_UNITS)
                    .cloned()
                    .collect();
                if list.len() != names.len() || units_digest(&names) != r.digest {
                    self.by.remove(device);
                    return;
                }
                self.by.insert(
                    device.to_string(),
                    Held {
                        digest: r.digest.clone(),
                        names,
                        seen_ms: Some(now_ms),
                    },
                );
            }
            None => match self.by.get_mut(device) {
                Some(h) if h.digest == r.digest => h.seen_ms = Some(now_ms),
                _ => {
                    self.by.remove(device);
                }
            },
        }
    }

    /// Hold a fixed list for `device`, which never ages (tests, and
    /// callers with their own list).
    pub fn set_fixed(&mut self, device: &str, names: BTreeSet<String>) {
        self.by.insert(
            device.to_string(),
            Held {
                digest: units_digest(&names),
                names,
                seen_ms: None,
            },
        );
    }

    /// Put new names in place of old ones in `device`'s list (FT-1378: a
    /// private name by its tagged form). The digest stays the device's, so
    /// its digest-only reports still vouch for the list.
    pub fn rename(&mut self, device: &str, renames: &[(String, String)]) {
        let Some(held) = self.by.get_mut(device) else {
            return;
        };
        for (old, new) in renames {
            if held.names.remove(old) {
                held.names.insert(new.clone());
            }
        }
    }

    /// Forget a device's list.
    pub fn forget(&mut self, device: &str) {
        self.by.remove(device);
    }

    /// What is known about `device` at `now_ms`: its list while a heartbeat
    /// vouched for it within [`UNITS_MAX_AGE_MS`], else unknown.
    pub fn units(&self, device: &str, now_ms: i64) -> Units {
        match self.by.get(device) {
            Some(Held {
                names,
                seen_ms: None,
                ..
            }) => Units::Known(names.clone()),
            Some(Held {
                names,
                seen_ms: Some(t),
                ..
            }) if *t <= now_ms.saturating_add(CHECKS_SKEW_MS)
                && now_ms.saturating_sub(*t) <= UNITS_MAX_AGE_MS =>
            {
                Units::Known(names.clone())
            }
            _ => Units::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(v: &[&str]) -> BTreeSet<String> {
        v.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn checks_round_trip_and_age() {
        let v = encode_checks(
            1_000,
            &[
                ("unit_failed:a.service".into(), true),
                ("reboot_required:yes".into(), false),
            ],
        );
        let d = decode_checks(Some(&v), 1_000 + 5_000);
        assert_eq!(d.get("unit_failed:a.service"), Some(&true));
        assert_eq!(d.get("reboot_required:yes"), Some(&false));
        // too old, from the future, missing, junk
        assert!(decode_checks(Some(&v), 1_000 + CHECKS_MAX_AGE_MS + 1).is_empty());
        assert!(decode_checks(Some(&v), 1_000 - CHECKS_SKEW_MS - 1).is_empty());
        assert!(decode_checks(None, 0).is_empty());
        assert!(decode_checks(Some("garbage"), 0).is_empty());
        assert!(decode_checks(Some("t=x;a|y"), 0).is_empty());
        // an answer that is neither y nor n is dropped, not read as yes
        let d = decode_checks(Some("t=0;a:b|maybe;c:d|y"), 0);
        assert_eq!(d.len(), 1);
    }

    #[test]
    fn checks_value_stays_under_the_cap() {
        let many: Vec<(String, bool)> = (0..200)
            .map(|i| (format!("unit_failed:unit-number-{i}.service"), true))
            .collect();
        assert!(encode_checks(0, &many).len() <= MAX_CHECKS_VALUE);
    }

    #[test]
    fn units_full_list_then_digest_then_age() {
        let names = set(&["a.service", "b.timer"]);
        let digest = units_digest(&names);
        let mut d = DeviceUnits::default();
        assert_eq!(d.units("DV-1", 0), Units::Unknown);
        d.apply(
            "DV-1",
            &UnitReport {
                digest: digest.clone(),
                names: Some(names.iter().cloned().collect()),
            },
            1_000,
        );
        assert_eq!(d.units("DV-1", 2_000), Units::Known(names.clone()));
        // a digest alone vouches again
        d.apply(
            "DV-1",
            &UnitReport {
                digest: digest.clone(),
                names: None,
            },
            500_000,
        );
        assert_eq!(d.units("DV-1", 600_000), Units::Known(names.clone()));
        // ... but only for so long
        assert_eq!(
            d.units("DV-1", 500_000 + UNITS_MAX_AGE_MS + 1),
            Units::Unknown
        );
        // another device is not helped
        assert_eq!(d.units("DV-2", 600_000), Units::Unknown);
    }

    #[test]
    fn a_changed_digest_without_a_list_drops_the_old_list() {
        let names = set(&["a.service"]);
        let mut d = DeviceUnits::default();
        d.apply(
            "DV-1",
            &UnitReport {
                digest: units_digest(&names),
                names: Some(vec!["a.service".into()]),
            },
            0,
        );
        d.apply(
            "DV-1",
            &UnitReport {
                digest: "u-0000000000000000".into(),
                names: None,
            },
            1,
        );
        assert_eq!(d.units("DV-1", 2), Units::Unknown);
    }

    #[test]
    fn a_list_that_does_not_match_its_digest_or_has_bad_names_is_refused() {
        let mut d = DeviceUnits::default();
        // wrong digest
        d.apply(
            "DV-1",
            &UnitReport {
                digest: "u-0000000000000000".into(),
                names: Some(vec!["a.service".into()]),
            },
            0,
        );
        assert_eq!(d.units("DV-1", 1), Units::Unknown);
        // a bad name: the whole list is refused, not trimmed to fit
        let good = set(&["a.service"]);
        d.apply(
            "DV-1",
            &UnitReport {
                digest: units_digest(&good),
                names: Some(vec!["a.service".into(), "x; rm -rf /".into()]),
            },
            0,
        );
        assert_eq!(d.units("DV-1", 1), Units::Unknown);
        // too many
        let big: Vec<String> = (0..=MAX_UNITS).map(|i| format!("u{i}.service")).collect();
        let digest = units_digest(&big.iter().cloned().collect());
        d.apply(
            "DV-1",
            &UnitReport {
                digest,
                names: Some(big),
            },
            0,
        );
        assert_eq!(d.units("DV-1", 1), Units::Unknown);
    }

    #[test]
    fn a_fixed_list_never_ages() {
        let mut d = DeviceUnits::default();
        d.set_fixed("DV-1", set(&["a.service"]));
        assert_eq!(
            d.units("DV-1", i64::MAX / 2),
            Units::Known(set(&["a.service"]))
        );
        d.forget("DV-1");
        assert_eq!(d.units("DV-1", 0), Units::Unknown);
    }

    #[test]
    fn unit_names_are_plain() {
        assert!(unit_name_ok("jellyfin.service"));
        assert!(unit_name_ok("mnt-media\\x2ddata.mount"));
        assert!(unit_name_ok("getty@tty1.service"));
        assert!(!unit_name_ok("memory"));
        assert!(!unit_name_ok("a b.service"));
        assert!(!unit_name_ok("-x.service"));
        assert!(!unit_name_ok(&format!("{}.service", "a".repeat(200))));
    }
}

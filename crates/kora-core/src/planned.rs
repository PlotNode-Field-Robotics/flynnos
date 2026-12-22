//! Planned work (FT-1367): somebody, on purpose, is doing something to a
//! device for a short while (an update, a rollback, a NixOS switch, the Home
//! Assistant app update, a macOS update, a job of the FlynnOS device tool).
//! The noise that work makes is not a fault, and Kora should not suggest a
//! fix for it.
//!
//! A [`Window`] says **who** does **what** on **which device**, touching
//! **which units**, from a **start** to an **end**. The end always comes:
//! a window is never longer than [`MAX_WINDOW_MS`], and one that does not
//! pass [`Window::check`] is no window at all (the default is to report).
//!
//! A window may quiet only what the work itself explains
//! ([`Window::explains`]):
//!
//! * the **systemd collector stall** that replacing units causes;
//! * the **stop timeout** of a unit the window names (or of a `tentacle*`
//!   unit for work on the Tentacle itself);
//! * the **silence** of the device the window names (its Tentacle is being
//!   replaced), for work that restarts the Tentacle.
//!
//! Anything else (a crash, a different unit, a disk or memory problem, a
//! drive dropping) is still planned and reported in the same minutes. A
//! quieted event that is still true when the window ends is reported
//! again by whoever held it: the Tentacle for a unit still failed, Kora for
//! a device still silent.
//!
//! **Who may open a window** is not decided here. A window is only ever
//! believed from two places: a marker file on the device that only root
//! can have written (the Tentacle checks that), and a file on ARCADE that
//! the fleet updater or the device tool wrote and only its own user can
//! have written (Kora checks that). A log line cannot make either.
//!
//! Pure logic: no I/O, no clock.

use serde::{Deserialize, Serialize};

use crate::reality::unit_name_ok;
use crate::wire::Event;

/// The first line of a marker or window file.
pub const HEAD: &str = "tentacle-planned/1";

/// The event field the Tentacle stamps while a device marker is in force
/// ([`Window::to_field`]). A log line cannot set it: the Tentacle removes it
/// from every collected event first.
pub const FIELD_PLANNED: &str = "planned_work";

/// The event field set on an event that was quieted by a window and is
/// reported again because it is still true when the window ends.
pub const FIELD_AFTER_WINDOW: &str = "after_planned_work";

/// The longest a window lasts.
pub const MAX_WINDOW_MS: i64 = 30 * 60 * 1000;

/// How early before its start a window already counts (clocks differ).
pub const START_SKEW_MS: i64 = 60 * 1000;

/// Most units a window names.
pub const MAX_WINDOW_UNITS: usize = 16;

/// The kinds of work a window can be for.
pub const WHATS: &[&str] = &[
    "update",
    "rollback",
    "nixos",
    "ha_app",
    "macos",
    "device_job",
];

/// Kinds that replace or restart the Tentacle itself, so the device may go
/// quiet and `tentacle*` units stop and start.
const RESTARTS_TENTACLE: &[&str] = &["update", "rollback", "nixos", "ha_app", "macos"];

/// Planned work on a device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    /// Who does it (`fleet-updater`, `device-tool`, `install`).
    pub who: String,
    /// What kind of work: one of [`WHATS`].
    pub what: String,
    /// The device (`DV-13`). Empty in a marker on the device itself, where
    /// it is the device.
    #[serde(default)]
    pub device: String,
    /// The units the work touches.
    #[serde(default)]
    pub units: Vec<String>,
    /// Start, unix ms.
    pub start_ms: i64,
    /// End, unix ms. Always set.
    pub end_ms: i64,
}

fn word_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

impl Window {
    /// Is this a window Kora believes at all? Known kind, plain names,
    /// a start before the end, and no longer than [`MAX_WINDOW_MS`].
    pub fn check(&self) -> Result<(), String> {
        if !word_ok(&self.who) {
            return Err("who is not a plain word".into());
        }
        if !WHATS.contains(&self.what.as_str()) {
            return Err("what is not a known kind of work".into());
        }
        if !self.device.is_empty() && !crate::batch::valid_device(&self.device) {
            return Err("device is not a FlynnOS device id".into());
        }
        if self.units.len() > MAX_WINDOW_UNITS || !self.units.iter().all(|u| unit_name_ok(u)) {
            return Err("units are not plain unit names".into());
        }
        if self.start_ms < 0 || self.end_ms <= self.start_ms {
            return Err("the end is not after the start".into());
        }
        if self.end_ms - self.start_ms > MAX_WINDOW_MS {
            return Err("the window is longer than the limit".into());
        }
        Ok(())
    }

    /// Is the window in force at `now_ms`?
    pub fn active(&self, now_ms: i64) -> bool {
        now_ms >= self.start_ms.saturating_sub(START_SKEW_MS) && now_ms < self.end_ms
    }

    /// The marker or window file text.
    pub fn to_text(&self) -> String {
        let mut s = format!(
            "{HEAD}\nwho={}\nwhat={}\n{}start={}\nend={}\n",
            self.who,
            self.what,
            if self.units.is_empty() {
                String::new()
            } else {
                format!("units={}\n", self.units.join(","))
            },
            self.start_ms / 1000,
            self.end_ms / 1000,
        );
        if !self.device.is_empty() {
            s.push_str(&format!("device={}\n", self.device));
        }
        s
    }

    /// Read a marker or window file. Anything odd (too long, an unknown
    /// key, a repeated key, a window that fails [`Window::check`]) is no
    /// window.
    pub fn parse(text: &str) -> Result<Window, String> {
        if text.len() > 2048 {
            return Err("too long".into());
        }
        let mut lines = text.lines();
        if lines.next().map(str::trim) != Some(HEAD) {
            return Err("not a planned-work file".into());
        }
        let (mut who, mut what, mut device) = (None, None, None);
        let (mut units, mut start, mut end) = (None, None, None);
        for l in lines {
            let l = l.trim();
            if l.is_empty() {
                continue;
            }
            let (k, v) = l.split_once('=').ok_or("a line without =")?;
            let dup = match k {
                "who" => who.replace(v.to_string()).is_some(),
                "what" => what.replace(v.to_string()).is_some(),
                "device" => device.replace(v.to_string()).is_some(),
                "units" => units.replace(v.to_string()).is_some(),
                "start" => start.replace(v.to_string()).is_some(),
                "end" => end.replace(v.to_string()).is_some(),
                _ => return Err("an unknown key".into()),
            };
            if dup {
                return Err("a repeated key".into());
            }
        }
        let secs = |v: Option<String>, name: &str| -> Result<i64, String> {
            v.ok_or_else(|| format!("no {name}"))?
                .parse::<i64>()
                .ok()
                .filter(|s| (0..=i64::MAX / 1000).contains(s))
                .map(|s| s * 1000)
                .ok_or_else(|| format!("{name} is not a time"))
        };
        let w = Window {
            who: who.ok_or("no who")?,
            what: what.ok_or("no what")?,
            device: device.unwrap_or_default(),
            units: units
                .map(|u| {
                    u.split(',')
                        .filter(|x| !x.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            start_ms: secs(start, "start")?,
            end_ms: secs(end, "end")?,
        };
        w.check()?;
        Ok(w)
    }

    /// The window as one event field value: `what|who|start|end|units`
    /// (times in seconds). Unit names hold no `|`.
    pub fn to_field(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}",
            self.what,
            self.who,
            self.start_ms / 1000,
            self.end_ms / 1000,
            self.units.join(",")
        )
    }

    /// The window in an event field, when it is a good one.
    pub fn from_field(v: &str, device: &str) -> Option<Window> {
        let mut p = v.split('|');
        let (what, who, start, end, units) =
            (p.next()?, p.next()?, p.next()?, p.next()?, p.next()?);
        if p.next().is_some() {
            return None;
        }
        let w = Window {
            who: who.to_string(),
            what: what.to_string(),
            device: String::new(),
            units: units
                .split(',')
                .filter(|x| !x.is_empty())
                .map(str::to_string)
                .collect(),
            start_ms: start.parse::<i64>().ok()?.checked_mul(1000)?,
            end_ms: end.parse::<i64>().ok()?.checked_mul(1000)?,
        };
        // the device is the event's own, whatever its spelling
        w.check().ok().map(|()| Window {
            device: device.to_string(),
            ..w
        })
    }

    /// Does the work touch this unit? A unit it names, or, for work that
    /// restarts the Tentacle, a `tentacle*` unit.
    pub fn touches(&self, unit: &str) -> bool {
        self.units.iter().any(|u| u == unit)
            || (RESTARTS_TENTACLE.contains(&self.what.as_str()) && unit.starts_with("tentacle"))
    }

    /// Does this window, if it is in force, explain why `playbook_id` has
    /// something to say about `e`? Only the three things the work itself
    /// makes (see the module text); everything else is not explained.
    pub fn explains(&self, playbook_id: &str, e: &Event) -> bool {
        match playbook_id {
            // replacing units makes `systemctl` stall
            "collector_stalled" => e.field("collector") == Some("systemd"),
            // a unit the work stops, and systemd's own stop-timeout line
            "unit_failed" => {
                e.unit.as_deref().is_some_and(|u| self.touches(u))
                    && e.field(crate::planner::FIELD_STOP_TIMEOUT) == Some("yes")
                    && e.message.to_ascii_lowercase().contains("result 'timeout'")
            }
            // the Tentacle of this device is being replaced
            "heartbeat_missing" => {
                // a reboot (device work that names no unit) silences the
                // device as well
                (RESTARTS_TENTACLE.contains(&self.what.as_str())
                    || (self.what == "device_job" && self.units.is_empty()))
                    && (self.device.is_empty() || self.device == e.device)
            }
            _ => false,
        }
    }

    /// The window that matches an event's device, for a window read from
    /// ARCADE: it must name this device.
    pub fn is_for(&self, device: &str) -> bool {
        self.device == device
    }
}

/// Is any of these windows in force at `now_ms` and explaining `playbook_id`
/// for `e`? A window about another device never counts.
pub fn explained_by<'a>(
    windows: impl IntoIterator<Item = &'a Window>,
    playbook_id: &str,
    e: &Event,
    now_ms: i64,
) -> Option<&'a Window> {
    windows.into_iter().find(|w| {
        (w.device.is_empty() || w.device == e.device)
            && w.active(now_ms)
            && w.explains(playbook_id, e)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w() -> Window {
        Window {
            who: "fleet-updater".into(),
            what: "update".into(),
            device: "DV-13".into(),
            units: vec!["jellyfin.service".into()],
            start_ms: 1_000_000_000,
            end_ms: 1_000_000_000 + 10 * 60 * 1000,
        }
    }

    #[test]
    fn text_round_trips() {
        let x = w();
        assert_eq!(Window::parse(&x.to_text()).unwrap(), x);
        let y = Window {
            device: String::new(),
            units: vec![],
            ..w()
        };
        assert_eq!(Window::parse(&y.to_text()).unwrap(), y);
    }

    #[test]
    fn field_round_trips_and_names_the_device() {
        let x = Window {
            device: "DV-13".into(),
            ..w()
        };
        assert_eq!(Window::from_field(&x.to_field(), "DV-13").unwrap(), x);
        assert!(Window::from_field("update|who|1|2", "DV-13").is_none());
        assert!(Window::from_field("update|who|1|2|a.service|extra", "DV-13").is_none());
    }

    #[test]
    fn odd_files_are_no_window() {
        let base = w().to_text();
        for bad in [
            "".to_string(),
            "tentacle-planned/2\nwho=a\nwhat=update\nstart=1\nend=2\n".into(),
            base.replace("what=update", "what=anything"),
            base.replace("who=fleet-updater", "who=Fleet Updater"),
            format!("{base}who=again\n"),
            format!("{base}color=blue\n"),
            base.replace("end=1000600", "end=1000000"),
            // longer than the limit
            base.replace("end=1000600", "end=1009999"),
            base.replace("units=jellyfin.service", "units=a b.service"),
            "x".repeat(5000),
        ] {
            assert!(Window::parse(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_window_has_an_end_and_is_in_force_only_between() {
        let x = w();
        assert!(!x.active(x.start_ms - START_SKEW_MS - 1));
        assert!(x.active(x.start_ms - START_SKEW_MS));
        assert!(x.active(x.end_ms - 1));
        assert!(!x.active(x.end_ms));
    }
}

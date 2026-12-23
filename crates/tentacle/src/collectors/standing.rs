//! Things a collector found that stay true until someone acts (FT-1455,
//! FT-1392, FT-1438): packages waiting, a held package, a reboot waiting, a
//! half-done dpkg, a drive tool that does not run.
//!
//! Each is said once when it starts ([`FIELD_STANDING`], `state` =
//! `waiting`), again with `again=yes` when its words change and once a day
//! while it lasts (so Kora keeps the one incident and knows it still
//! holds), and once as `cleared` when it ends. What is open is kept in a
//! file, so a restart says nothing twice and still says when it ends.
//!
//! All of it is report only: nothing here changes the device.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;

use kora_core::{Event, Severity, Source};
use serde::{Deserialize, Serialize};

use crate::util::due;

/// The field that names what a standing line is about.
pub const FIELD_STANDING: &str = "standing";
/// Set on a line about something already said: it is sent, and the local
/// planner does not plan it again.
pub const FIELD_AGAIN: &str = "again";
/// Set on a line about a new trouble (never said, or over for a day): the
/// local planner starts afresh.
pub const FIELD_FRESH: &str = "fresh";

/// Security updates waiting.
pub const SECURITY: &str = "security";
/// Packages held or kept back.
pub const HELD: &str = "held";
/// A reboot is waiting.
pub const REBOOT: &str = "reboot";
/// A half-done dpkg run nobody is working on.
pub const DPKG: &str = "dpkg";
/// The package manager cannot be asked what waits.
pub const CHECK: &str = "updates_check";
/// The drive health tool does not work.
pub const SMARTCTL: &str = "smartctl";

/// The playbook that answers a standing line.
pub fn playbook_of(kind: &str) -> Option<&'static str> {
    match kind {
        SECURITY => Some("security_updates_waiting"),
        HELD => Some("held_packages"),
        REBOOT => Some("reboot_needed"),
        DPKG => Some("dpkg_interrupted"),
        CHECK => Some("updates_check_broken"),
        SMARTCTL => Some("smart_unreadable"),
        _ => None,
    }
}

/// The words for "it ended". None of them may match the playbook's own.
fn over(kind: &str) -> &'static str {
    match kind {
        SECURITY => "no security package is waiting any more",
        HELD => "no package is held back any more",
        REBOOT => "no restart is waiting any more",
        DPKG => "the half finished dpkg run is done",
        CHECK => "this device checks for updates again",
        _ => "smartctl reads the drives again",
    }
}

/// Said again this often while it lasts. Kora closes what goes unsaid for
/// 36 hours of the device's reporting.
const REMIND_MS: i64 = 24 * 3600 * 1000;
/// Back after this long, it is a new trouble.
const SETTLED_MS: i64 = 24 * 3600 * 1000;
/// Largest memory file read back.
const MAX_MEMORY: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Told {
    said_ms: i64,
    /// The line as said, to say again while nothing new is known.
    line: Event,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    open: BTreeMap<String, Told>,
    #[serde(default)]
    cleared: BTreeMap<String, i64>,
    /// What else a collector wants kept: how long each update has waited.
    #[serde(default)]
    waited: BTreeMap<String, i64>,
    #[serde(default)]
    looked_ms: i64,
    /// Whether automatic updates were on, the last time it could be read.
    #[serde(default)]
    auto: Option<bool>,
    /// Update checks in a row that failed.
    #[serde(default)]
    failed_checks: u32,
}

/// What a collector has said and not yet taken back.
#[derive(Debug, Default)]
pub struct Standing {
    path: Option<PathBuf>,
    kept: Kept,
    written: Kept,
}

impl Standing {
    /// Keep it in `path` across restarts.
    pub fn load(path: PathBuf) -> Standing {
        let mut text = Vec::new();
        let kept: Kept = if std::fs::File::open(&path)
            .is_ok_and(|f| f.take(MAX_MEMORY).read_to_end(&mut text).is_ok())
        {
            serde_json::from_slice(&text).unwrap_or_default()
        } else {
            Kept::default()
        };
        Standing {
            path: Some(path),
            written: kept.clone(),
            kept,
        }
    }

    /// Write what changed.
    pub fn save(&mut self) {
        let Some(path) = &self.path else { return };
        if self.kept != self.written
            && let Ok(text) = serde_json::to_vec(&self.kept)
            && crate::util::write_atomic(path, &text, 0o600).is_ok()
        {
            self.written.clone_from(&self.kept);
        }
    }

    /// The automatic-updates setting: what was read, or the last answer
    /// when it could not be. Never read at all counts as off.
    pub fn auto(&mut self, read: Option<bool>) -> bool {
        self.kept.auto = read.or(self.kept.auto);
        self.kept.auto.unwrap_or(false)
    }

    /// An update check failed: how many in a row now have.
    pub fn check_failed(&mut self) -> u32 {
        self.kept.failed_checks = self.kept.failed_checks.saturating_add(1);
        self.kept.failed_checks
    }

    /// An update check worked.
    pub fn check_worked(&mut self) {
        self.kept.failed_checks = 0;
    }

    /// Nothing is known either way: what is open is said again as it last
    /// was once a day, so Kora does not take silence for "over".
    pub fn still(&mut self, kind: &str, now_ms: i64, out: &mut Vec<Event>) {
        let Some(t) = self.kept.open.get_mut(kind) else {
            return;
        };
        if !due(now_ms, t.said_ms, REMIND_MS) {
            return;
        }
        t.said_ms = now_ms;
        let mut line = t.line.clone().with_field(FIELD_AGAIN, "yes");
        line.time_ms = now_ms;
        out.push(line);
    }

    /// Is this said and not taken back?
    pub fn is_open(&self, kind: &str) -> bool {
        self.kept.open.contains_key(kind)
    }

    /// `line` holds now: say it if that is news or a day has passed.
    pub fn holds(&mut self, kind: &str, line: Event, out: &mut Vec<Event>) {
        let now = line.time_ms;
        let line = line
            .with_field(FIELD_STANDING, kind)
            .with_field("state", "waiting");
        let mut said = line.clone();
        match self.kept.open.get(kind) {
            Some(t) if t.line.message == line.message && !due(now, t.said_ms, REMIND_MS) => return,
            Some(_) => said = said.with_field(FIELD_AGAIN, "yes"),
            None => {
                if (self.kept.cleared.get(kind)).is_none_or(|c| due(now, *c, SETTLED_MS)) {
                    said = said.with_field(FIELD_FRESH, "yes");
                }
            }
        }
        let told = Told { said_ms: now, line };
        self.kept.open.insert(kind.to_string(), told);
        out.push(said);
    }

    /// It does not hold now: say so once, if it was said.
    pub fn ended(
        &mut self,
        kind: &str,
        device: &str,
        source: Source,
        now_ms: i64,
        out: &mut Vec<Event>,
    ) {
        if self.kept.open.remove(kind).is_none() {
            return;
        }
        self.kept.cleared.insert(kind.to_string(), now_ms);
        out.push(
            Event::new(device, source, now_ms, Severity::Notice, over(kind))
                .with_field(FIELD_STANDING, kind)
                .with_field("state", "cleared"),
        );
    }

    /// Add the time since the last look to every key of `keys` that was
    /// there then, drop the rest, and give back those that have waited
    /// `grace_ms`. A gap longer than `gap_max_ms` (the device was off or
    /// asleep, or its clock jumped) counts as that much only, so what was
    /// meant to install it gets its turn.
    pub fn waited(
        &mut self,
        keys: &[String],
        now_ms: i64,
        gap_max_ms: i64,
        grace_ms: i64,
    ) -> Vec<bool> {
        let gap = now_ms
            .saturating_sub(self.kept.looked_ms)
            .clamp(0, gap_max_ms);
        self.kept.looked_ms = now_ms;
        let before = std::mem::take(&mut self.kept.waited);
        keys.iter()
            .map(|k| {
                let ms = before.get(k).map_or(0, |w| w.saturating_add(gap));
                self.kept.waited.insert(k.clone(), ms);
                ms >= grace_ms
            })
            .collect()
    }
}

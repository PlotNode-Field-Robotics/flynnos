//! systemd failed units and restart loops, by polling `systemctl` (the
//! D-Bus fallback the design allows: it needs no D-Bus client and no async
//! runtime, and the journal collector already gives the live systemd
//! messages).
//!
//! Each poll lists the service units (`systemctl list-units --all
//! --output=json`) and reads `Id`, `ActiveState`, `Result` and `NRestarts`
//! for them (`systemctl show`). A unit that turns `failed` gives an error
//! event in systemd's own words (`Failed with result '<result>'`); a unit
//! whose restart counter climbs by the threshold inside the window gives a
//! restart loop warning.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kora_core::planner::Units;

use kora_core::{Event, Severity, Source};
use serde::Deserialize;

use super::Poll;
use crate::util::run_cmd;

/// A list of units and when it was made, unix ms.
type Listed = (BTreeSet<String>, i64);

/// The units loaded on this device, as the last poll saw them (FT-1354).
/// The systemd collector fills it; the pipeline reads it for every plan, so
/// no `systemctl` call is made per event. It goes stale: a list older than
/// `max_age_ms` (or never filled) reads as [`Units::Unknown`], and the
/// planner then makes no unit step.
#[derive(Debug, Clone)]
pub struct UnitInventory {
    inner: Arc<Mutex<Option<Listed>>>,
    max_age_ms: i64,
}

impl UnitInventory {
    /// An empty inventory whose list is good for `max_age_ms`.
    pub fn new(max_age_ms: i64) -> UnitInventory {
        UnitInventory {
            inner: Arc::new(Mutex::new(None)),
            max_age_ms,
        }
    }

    /// Replace the list (a poll that listed these units at `at_ms`).
    pub fn set(&self, units: BTreeSet<String>, at_ms: i64) {
        if let Ok(mut g) = self.inner.lock() {
            *g = Some((units, at_ms));
        }
    }

    /// Forget the list (a poll that failed): the next read is unknown.
    pub fn clear(&self) {
        if let Ok(mut g) = self.inner.lock() {
            *g = None;
        }
    }

    /// What is known at `now_ms`: the list when it is fresh, else unknown.
    /// A list stamped in the future (a clock that stepped back) is not
    /// trusted either.
    pub fn units_at(&self, now_ms: i64) -> Units {
        match self.inner.lock() {
            Ok(g) => match g.as_ref() {
                Some((u, at))
                    if *at <= now_ms.saturating_add(60_000)
                        && now_ms.saturating_sub(*at) <= self.max_age_ms =>
                {
                    Units::Known(u.clone())
                }
                _ => Units::Unknown,
            },
            Err(_) => Units::Unknown,
        }
    }
}

/// One unit as `systemctl show` gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitState {
    /// The unit name.
    pub id: String,
    /// `active`, `failed`...
    pub active: String,
    /// `success`, `exit-code`, `signal`...
    pub result: String,
    /// How many times systemd restarted it.
    pub restarts: u64,
}

#[derive(Deserialize)]
struct ListedUnit {
    unit: String,
}

/// Parse `systemctl list-units --output=json`: the unit names.
pub fn parse_list(json: &[u8]) -> Result<Vec<String>, String> {
    let units: Vec<ListedUnit> =
        serde_json::from_slice(json).map_err(|_| "systemctl list-units: not JSON".to_string())?;
    Ok(units
        .into_iter()
        .map(|u| u.unit)
        .filter(|u| crate::collectors::systemd::unit_name_ok(u))
        .collect())
}

/// Only plain unit names are passed back to systemctl.
pub fn unit_name_ok(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= 256
        && !u.starts_with('-')
        && u.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@' | b':' | b'\\')
        })
}

/// Parse `systemctl show -p Id,ActiveState,Result,NRestarts`: blocks of
/// `Key=value` lines separated by blank lines.
pub fn parse_show(text: &str) -> Vec<UnitState> {
    let mut out = Vec::new();
    let mut cur = UnitState::default();
    let mut any = false;
    for line in text.lines().chain(std::iter::once("")) {
        if line.trim().is_empty() {
            if any && !cur.id.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            cur = UnitState::default();
            any = false;
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            any = true;
            match k {
                "Id" => cur.id = v.to_string(),
                "ActiveState" => cur.active = v.to_string(),
                "Result" => cur.result = v.to_string(),
                "NRestarts" => cur.restarts = v.parse().unwrap_or(0),
                _ => {}
            }
        }
    }
    out
}

/// What the poller remembers between polls.
#[derive(Debug, Default)]
pub struct Tracker {
    failed: BTreeSet<String>,
    restarts: BTreeMap<String, VecDeque<(i64, u64)>>,
    looping: BTreeSet<String>,
    first: bool,
}

impl Tracker {
    /// An empty tracker. Units already failed at the first poll are still
    /// reported once.
    pub fn new() -> Tracker {
        Tracker {
            first: true,
            ..Tracker::default()
        }
    }

    /// Compare a poll with the last one.
    pub fn update(
        &mut self,
        device: &str,
        now_ms: i64,
        units: &[UnitState],
        threshold: u32,
        window_ms: i64,
        out: &mut Vec<Event>,
    ) {
        let mut seen = BTreeSet::new();
        for u in units {
            seen.insert(u.id.clone());
            let failed = u.active == "failed";
            if failed && self.failed.insert(u.id.clone()) {
                let result = if u.result.is_empty() {
                    "failed"
                } else {
                    &u.result
                };
                out.push(
                    Event::new(
                        device,
                        Source::Systemd,
                        now_ms,
                        Severity::Error,
                        format!("Failed with result '{result}'."),
                    )
                    .with_unit(u.id.clone())
                    .with_field("seen_by", "systemctl")
                    .with_field("result", result.to_string()),
                );
            } else if !failed && self.failed.remove(&u.id) {
                out.push(
                    Event::new(
                        device,
                        Source::Systemd,
                        now_ms,
                        Severity::Notice,
                        "unit left the failed state",
                    )
                    .with_unit(u.id.clone())
                    .with_field("seen_by", "systemctl"),
                );
            }
            let hist = self.restarts.entry(u.id.clone()).or_default();
            hist.push_back((now_ms, u.restarts));
            while hist.front().is_some_and(|(t, _)| now_ms - *t > window_ms) && hist.len() > 1 {
                hist.pop_front();
            }
            let base = hist.front().map_or(u.restarts, |(_, n)| *n);
            let climbed = u.restarts.saturating_sub(base);
            if !self.first && climbed >= u64::from(threshold) {
                if self.looping.insert(u.id.clone()) {
                    out.push(
                        Event::new(
                            device,
                            Source::Systemd,
                            now_ms,
                            Severity::Warning,
                            format!("restart loop: {climbed} restarts in {}s", window_ms / 1000),
                        )
                        .with_unit(u.id.clone())
                        .with_field("restarts", climbed.to_string())
                        .with_field("seen_by", "systemctl"),
                    );
                }
            } else if climbed == 0 {
                self.looping.remove(&u.id);
            }
        }
        self.failed.retain(|u| seen.contains(u));
        self.restarts.retain(|u, _| seen.contains(u));
        self.looping.retain(|u| seen.contains(u));
        self.first = false;
    }
}

/// The systemd poller.
pub struct Systemd {
    systemctl: String,
    interval: Duration,
    threshold: u32,
    window_ms: i64,
    tracker: Tracker,
    inventory: Option<UnitInventory>,
}

impl Systemd {
    /// A poller.
    pub fn new(systemctl: String, interval: Duration, threshold: u32, window: Duration) -> Systemd {
        Systemd {
            systemctl,
            interval,
            threshold: threshold.max(1),
            window_ms: i64::try_from(window.as_millis()).unwrap_or(600_000),
            tracker: Tracker::new(),
            inventory: None,
        }
    }

    /// Also publish every loaded unit to this inventory on each poll.
    #[must_use]
    pub fn with_inventory(mut self, inventory: UnitInventory) -> Systemd {
        self.inventory = Some(inventory);
        self
    }
}

impl Poll for Systemd {
    fn name(&self) -> &'static str {
        "systemd"
    }

    fn interval(&self) -> Duration {
        self.interval
    }

    fn poll(&mut self, device: &str, now_ms: i64, out: &mut Vec<Event>) -> Result<(), String> {
        let t = Duration::from_secs(20);
        // One listing serves both: the services to watch and, for the
        // planner, every unit a restart could name (FT-1354). A unit that
        // failed and is no longer loaded is not in it.
        let listed = run_cmd(
            &[
                self.systemctl.clone(),
                "list-units".into(),
                "--all".into(),
                "--type=service,timer,socket,mount,path,target".into(),
                "--output=json".into(),
                "--no-pager".into(),
                "--plain".into(),
            ],
            t,
        )
        .and_then(|l| parse_list(&l.stdout));
        let all = match listed {
            Ok(v) => v,
            Err(e) => {
                if let Some(inv) = &self.inventory {
                    inv.clear();
                }
                return Err(e);
            }
        };
        if let Some(inv) = &self.inventory {
            inv.set(all.iter().cloned().collect(), now_ms);
        }
        let units: Vec<String> = all
            .into_iter()
            .filter(|u| u.ends_with(".service"))
            .collect();
        let mut states = Vec::new();
        for chunk in units.chunks(100) {
            let mut argv = vec![
                self.systemctl.clone(),
                "show".into(),
                "--no-pager".into(),
                "--property=Id,ActiveState,Result,NRestarts".into(),
                "--".into(),
            ];
            argv.extend(chunk.iter().cloned());
            let o = run_cmd(&argv, t)?;
            states.extend(parse_show(&String::from_utf8_lossy(&o.stdout)));
        }
        self.tracker
            .update(device, now_ms, &states, self.threshold, self.window_ms, out);
        Ok(())
    }
}

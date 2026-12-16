//! The per-device update policy (design v2 section 6).
//!
//! ```text
//! [updates.nuc]
//! window        = "02:00-06:00 America/Phoenix"
//! idle_when     = { psi_cpu_some_avg60_below = 10, psi_io_some_avg60_below = 10, no_jellyfin_playback_for = "30m" }
//! security      = { deadline = "3d" }
//! normal        = { every = "weekly" }
//! reboot        = "window"
//! containers    = { pull = "weekly", recreate = "window", rollback_if_unhealthy = "5m" }
//! abort_if      = ["simulation_removes_packages", "battery_below_50", "metered_network"]
//! ```
//!
//! [`UpdatePolicy::decide`] is the whole "may it update now?" decision. It
//! reads no clock and no time zone database: the caller passes the local
//! minute of the day in the policy's zone ([`Window::zone`]).

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::Error;
use crate::dur::Dur;

/// A daily window in a named time zone. It may run past midnight
/// (`22:00-04:00`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// Start, minutes after local midnight.
    pub start_min: u16,
    /// End (exclusive), minutes after local midnight.
    pub end_min: u16,
    /// The IANA zone name, for the caller to resolve.
    pub zone: String,
}

fn parse_hm(s: &str) -> Option<u16> {
    let (h, m) = s.split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    let h: u16 = h.parse().ok()?;
    let m: u16 = m.parse().ok()?;
    (h < 24 && m < 60).then_some(h * 60 + m)
}

impl Window {
    /// Parse `HH:MM-HH:MM Zone/Name`.
    pub fn parse(s: &str) -> Result<Window, String> {
        let bad = || format!("window {s:?}: write \"HH:MM-HH:MM Area/City\"");
        let (range, zone) = s.trim().split_once(' ').ok_or_else(bad)?;
        let (a, b) = range.split_once('-').ok_or_else(bad)?;
        let start_min = parse_hm(a).ok_or_else(bad)?;
        let end_min = parse_hm(b).ok_or_else(bad)?;
        let zone = zone.trim();
        if start_min == end_min
            || zone.is_empty()
            || zone.len() > 64
            || !zone
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'_' | b'-' | b'+'))
        {
            return Err(bad());
        }
        Ok(Window {
            start_min,
            end_min,
            zone: zone.to_string(),
        })
    }

    /// Is a local minute of the day inside the window?
    pub fn contains(&self, minute: u16) -> bool {
        let m = minute % 1440;
        if self.start_min < self.end_min {
            m >= self.start_min && m < self.end_min
        } else {
            m >= self.start_min || m < self.end_min
        }
    }
}

/// When the device counts as idle. Every given limit must hold.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdleWhen {
    /// CPU pressure (PSI `some avg60`, percent) must be below this.
    pub psi_cpu_some_avg60_below: Option<f64>,
    /// IO pressure must be below this.
    pub psi_io_some_avg60_below: Option<f64>,
    /// Memory pressure must be below this.
    pub psi_memory_some_avg60_below: Option<f64>,
    /// Nobody has watched anything on Jellyfin for this long.
    pub no_jellyfin_playback_for: Option<Dur>,
}

/// How often.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Every {
    /// Once a day.
    Daily,
    /// Once a week.
    Weekly,
    /// Once a month (30 days).
    Monthly,
    /// A fixed interval.
    Interval(Dur),
}

impl Every {
    fn parse(s: &str) -> Result<Every, String> {
        Ok(match s {
            "daily" => Every::Daily,
            "weekly" => Every::Weekly,
            "monthly" => Every::Monthly,
            other => Every::Interval(Dur::parse(other)?),
        })
    }

    /// As a duration.
    pub fn dur(self) -> Dur {
        match self {
            Every::Daily => Dur(86_400),
            Every::Weekly => Dur(7 * 86_400),
            Every::Monthly => Dur(30 * 86_400),
            Every::Interval(d) => d,
        }
    }
}

/// When a reboot may happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RebootMode {
    /// Never on its own; report only.
    Never,
    /// Ask Flynn each time.
    Ask,
    /// Allowed inside the window (once the playbook is trusted).
    Window,
}

/// Container updates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Containers {
    /// How often to pull new images.
    pub pull: Every,
    /// Recreate only inside the window.
    pub recreate_in_window: bool,
    /// Roll back to the previous image digest if not healthy within this.
    pub rollback_if_unhealthy: Dur,
}

/// Conditions that abort an update run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbortIf {
    /// The simulation would remove packages.
    SimulationRemovesPackages,
    /// The battery is below this percentage.
    BatteryBelow(u8),
    /// The network is metered.
    MeteredNetwork,
    /// The device is running on battery.
    OnBattery,
}

impl AbortIf {
    fn parse(s: &str) -> Result<AbortIf, String> {
        match s {
            "simulation_removes_packages" => Ok(AbortIf::SimulationRemovesPackages),
            "metered_network" => Ok(AbortIf::MeteredNetwork),
            "on_battery" => Ok(AbortIf::OnBattery),
            _ => {
                if let Some(n) = s.strip_prefix("battery_below_") {
                    let pct: u8 = n
                        .parse()
                        .map_err(|_| format!("abort_if {s:?}: bad percentage"))?;
                    if pct <= 100 {
                        return Ok(AbortIf::BatteryBelow(pct));
                    }
                }
                Err(format!("abort_if {s:?} is not a known condition"))
            }
        }
    }
}

/// A checked update policy for one device.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdatePolicy {
    /// The table name (`[updates.nuc]` is `nuc`).
    pub name: String,
    /// The quiet window.
    pub window: Window,
    /// When the device counts as idle.
    pub idle_when: IdleWhen,
    /// Escalate when a security update finds no idle slot within this.
    pub security_deadline: Dur,
    /// How often normal updates run.
    pub normal_every: Every,
    /// Reboots.
    pub reboot: RebootMode,
    /// Containers, if the device runs any.
    pub containers: Option<Containers>,
    /// What aborts a run.
    pub abort_if: Vec<AbortIf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSecurity {
    deadline: Dur,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNormal {
    every: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawContainers {
    pull: String,
    recreate: String,
    rollback_if_unhealthy: Dur,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolicy {
    window: String,
    #[serde(default)]
    idle_when: IdleWhen,
    security: Option<RawSecurity>,
    normal: Option<RawNormal>,
    reboot: Option<RebootMode>,
    containers: Option<RawContainers>,
    #[serde(default)]
    abort_if: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    #[serde(default)]
    updates: BTreeMap<String, RawPolicy>,
}

/// Parse every `[updates.<name>]` table in a TOML text.
pub fn parse(text: &str) -> Result<Vec<UpdatePolicy>, Error> {
    let raw: RawFile = toml::from_str(text)
        .map_err(|e| Error::new("update policy file", e.message().to_string()))?;
    raw.updates
        .into_iter()
        .map(|(name, r)| {
            let ctx = format!("update policy {}", crate::wire::trunc(&name, 64));
            let err = |m: String| Error::new(ctx.clone(), m);
            let window = Window::parse(&r.window).map_err(err)?;
            for v in [
                r.idle_when.psi_cpu_some_avg60_below,
                r.idle_when.psi_io_some_avg60_below,
                r.idle_when.psi_memory_some_avg60_below,
            ]
            .into_iter()
            .flatten()
            {
                if !(0.0..=100.0).contains(&v) {
                    return Err(err("PSI limits are percentages, 0 to 100".into()));
                }
            }
            let containers = match r.containers {
                None => None,
                Some(c) => {
                    let recreate_in_window = match c.recreate.as_str() {
                        "window" => true,
                        "any" => false,
                        other => {
                            return Err(err(format!(
                                "containers.recreate {other:?}: use window or any"
                            )));
                        }
                    };
                    Some(Containers {
                        pull: Every::parse(&c.pull).map_err(err)?,
                        recreate_in_window,
                        rollback_if_unhealthy: c.rollback_if_unhealthy,
                    })
                }
            };
            let abort_if = r
                .abort_if
                .iter()
                .map(|s| AbortIf::parse(s))
                .collect::<Result<Vec<_>, _>>()
                .map_err(err)?;
            Ok(UpdatePolicy {
                name,
                window,
                idle_when: r.idle_when,
                security_deadline: r.security.map(|s| s.deadline).unwrap_or(Dur(3 * 86_400)),
                normal_every: match r.normal {
                    Some(n) => Every::parse(&n.every).map_err(err)?,
                    None => Every::Weekly,
                },
                reboot: r.reboot.unwrap_or(RebootMode::Ask),
                containers,
                abort_if,
            })
        })
        .collect()
}

/// What the device looks like right now. `None` means "not known", and
/// an unknown reading never counts as idle.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UpdateInputs {
    /// Now, unix ms.
    pub now_ms: i64,
    /// The local minute of the day in the policy's zone (0 to 1439).
    pub local_minute: u16,
    /// PSI CPU `some avg60`, percent.
    pub psi_cpu: Option<f64>,
    /// PSI IO `some avg60`, percent.
    pub psi_io: Option<f64>,
    /// PSI memory `some avg60`, percent.
    pub psi_memory: Option<f64>,
    /// When Jellyfin last had a playing session, unix ms (`Some(now)` while
    /// someone watches). `None` when it has never been seen playing since
    /// the Tentacle started and `jellyfin_known` is true, or unknown.
    pub last_playback_ms: Option<i64>,
    /// True when the Jellyfin session list was read successfully.
    pub jellyfin_known: bool,
    /// The simulation would remove packages.
    pub simulation_removes_packages: bool,
    /// Battery percentage, when on a battery-backed device.
    pub battery_pct: Option<u8>,
    /// Running on battery.
    pub on_battery: bool,
    /// The network is metered.
    pub metered: bool,
    /// When the oldest pending security update appeared, unix ms.
    pub security_pending_since_ms: Option<i64>,
}

/// The decision.
#[derive(Debug, Clone, PartialEq)]
pub enum UpdateDecision {
    /// Go ahead now; reboots follow the policy.
    Go {
        /// The reboot mode.
        reboot: RebootMode,
    },
    /// Not now.
    Wait {
        /// Why not.
        reasons: Vec<String>,
    },
    /// An abort condition holds; do not update this time.
    Abort {
        /// Which.
        reasons: Vec<String>,
    },
    /// A security update found no idle slot before its deadline: tell Flynn
    /// instead of forcing it.
    Escalate {
        /// Why waiting failed.
        reasons: Vec<String>,
    },
}

impl UpdatePolicy {
    /// Why the device is not idle (empty when it is idle).
    pub fn not_idle(&self, i: &UpdateInputs) -> Vec<String> {
        let mut why = Vec::new();
        let psi = |limit: Option<f64>, val: Option<f64>, name: &str, why: &mut Vec<String>| {
            if let Some(l) = limit {
                match val {
                    None => why.push(format!("{name} pressure unknown")),
                    Some(v) if v >= l || v.is_nan() => {
                        why.push(format!("{name} pressure {v:.1}% is not below {l}%"))
                    }
                    _ => {}
                }
            }
        };
        psi(
            self.idle_when.psi_cpu_some_avg60_below,
            i.psi_cpu,
            "cpu",
            &mut why,
        );
        psi(
            self.idle_when.psi_io_some_avg60_below,
            i.psi_io,
            "io",
            &mut why,
        );
        psi(
            self.idle_when.psi_memory_some_avg60_below,
            i.psi_memory,
            "memory",
            &mut why,
        );
        if let Some(d) = self.idle_when.no_jellyfin_playback_for {
            if !i.jellyfin_known {
                why.push("Jellyfin sessions unknown".to_string());
            } else if let Some(last) = i.last_playback_ms
                && i.now_ms.saturating_sub(last) < d.ms()
            {
                why.push(format!("someone watched Jellyfin within {d}"));
            }
        }
        why
    }

    /// Which abort conditions hold.
    pub fn aborts(&self, i: &UpdateInputs) -> Vec<String> {
        let mut why = Vec::new();
        for a in &self.abort_if {
            match a {
                AbortIf::SimulationRemovesPackages if i.simulation_removes_packages => {
                    why.push("the simulation would remove packages".to_string());
                }
                AbortIf::BatteryBelow(p) => {
                    if let Some(b) = i.battery_pct
                        && b < *p
                    {
                        why.push(format!("battery {b}% is below {p}%"));
                    }
                }
                AbortIf::MeteredNetwork if i.metered => {
                    why.push("the network is metered".to_string())
                }
                AbortIf::OnBattery if i.on_battery => why.push("running on battery".to_string()),
                _ => {}
            }
        }
        why
    }

    /// May it update now?
    pub fn decide(&self, i: &UpdateInputs) -> UpdateDecision {
        let aborts = self.aborts(i);
        if !aborts.is_empty() {
            return UpdateDecision::Abort { reasons: aborts };
        }
        let mut reasons = Vec::new();
        if !self.window.contains(i.local_minute) {
            reasons.push(format!(
                "outside the window ({} local)",
                fmt_window(&self.window)
            ));
        }
        reasons.extend(self.not_idle(i));
        if reasons.is_empty() {
            return UpdateDecision::Go {
                reboot: self.reboot,
            };
        }
        if let Some(since) = i.security_pending_since_ms
            && i.now_ms.saturating_sub(since) > self.security_deadline.ms()
        {
            reasons.insert(
                0,
                format!(
                    "a security update has waited longer than {}",
                    self.security_deadline
                ),
            );
            return UpdateDecision::Escalate { reasons };
        }
        UpdateDecision::Wait { reasons }
    }
}

fn fmt_window(w: &Window) -> String {
    format!(
        "{:02}:{:02}-{:02}:{:02} {}",
        w.start_min / 60,
        w.start_min % 60,
        w.end_min / 60,
        w.end_min % 60,
        w.zone
    )
}

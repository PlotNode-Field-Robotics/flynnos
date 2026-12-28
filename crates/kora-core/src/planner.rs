//! The planner: events plus state in, [`WouldHave`] plans out. It never
//! runs anything.
//!
//! For each event and each playbook that matches it:
//!
//! 1. the plan's **key** is the playbook plus its incident field's value
//!    (`group by uuid` gives one key per drive), or else the event's
//!    fingerprint;
//! 2. inside the playbook's **cooldown** for that key, nothing is planned
//!    (the event is reported in [`PlanOutcome::suppressed`]);
//! 3. once **max_tries** plans were made for the key, the next plan holds
//!    the playbook's escalation steps instead of its remedy, once; after
//!    that the key stays quiet until [`Planner::resolved`] is called;
//! 4. the confirm checks are rendered and their results looked up in
//!    [`PlanContext::checks`] (results the caller has not run show as
//!    not run, and a check that could not be answered is never read as
//!    yes). **When a check ran and failed, the problem is already gone**
//!    (FT-1367): the plan holds one `record` step and no fix, says so in
//!    its notes, and does not use up a try, so the same problem coming back
//!    later gets its full set of tries;
//! 5. the actions are the playbook's `pause` steps, then its `remedy`
//!    steps (a `run_maintenance:<flow>` step expands into that flow), with
//!    `{field}` placeholders filled from the event;
//! 6. the plan is always marked with the playbook's mode.
//!
//! **Log text is data, never instructions.** Every verb in a plan comes
//! from the playbook's own fixed lists (or the named flow's), never from
//! the event. An event field only ever fills an argument slot, and only
//! when it passes [`crate::wire::safe_arg`]; otherwise the argument becomes
//! `<blocked>` and the plan is marked blocked, so it can never be run.
//!
//! **Some units are never touched**, whatever a playbook says: a systemd
//! step (`restart_unit`, `start_unit`, `stop_unit`, `reset_failed_unit`,
//! `pause:unit`) on a unit starting with one of [`NEVER_TOUCH_UNITS`] is
//! taken out of the plan and marks it blocked (FT-829: restarting kvmd-otg
//! drops the USB keyboard, mouse and drive of the machine a PiKVM controls).
//! So is a reboot or package upgrade on a PiKVM (FT-830). A step the root
//! helper does not know ([`crate::allow`]) marks the plan blocked.
//!
//! **A Mac is never acted on** (FT-821): for an event with `os = "macos"`
//! every step but `record`, `alert` and `ticket` is taken out of the plan,
//! whatever the playbook says (a Linux playbook with a remedy may match a
//! Mac's journal line), and the plan says so in `blocked`. macOS has no
//! `tentacle-act`; this keeps the plans honest too.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

pub use crate::allow::{NEVER_TOUCH_UNITS, unit_never_touched};
use crate::allow::{PIKVM_ROLE, PIKVM_UNSAFE_VERBS, step_can_run, step_changes};
use crate::hash;
use crate::maintenance::Flow;
use crate::planned::{FIELD_PLANNED, Window, explained_by};
use crate::playbook::{ESCALATE_VERBS, Playbook, render_text};
use crate::wire::{
    CheckOutcome, Event, Evidence, Precondition, Source, Step, WOULD_HAVE_V, WouldHave,
};

/// What the caller knows besides the event.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanContext {
    /// Now, unix ms.
    pub now_ms: i64,
    /// Roles of the device and of the things the event is about (from the
    /// dependency map), for `device_role` matches.
    pub roles: BTreeSet<String>,
    /// Roles the device has anywhere in its map, whatever this event is
    /// about. Only used to hold back what is unsafe on the whole device
    /// (FT-830); playbooks match on [`PlanContext::roles`] alone.
    pub device_roles: BTreeSet<String>,
    /// Results of confirm checks already run, by rendered check
    /// (`mount_missing:/mnt/media`).
    pub checks: BTreeMap<String, bool>,
    /// Services running before a maintenance run (for flows).
    pub was_running: BTreeSet<String>,
    /// What the caller knows about the units on this device (FT-1354).
    pub units: Units,
    /// Planned work the caller knows of on this device, from a source it
    /// trusts (FT-1367): Kora's windows read from ARCADE. A device's own
    /// marker comes on the event ([`FIELD_PLANNED`]).
    pub windows: Vec<Window>,
}

/// What a caller knows about the units that exist on a device. A step that
/// changes a unit is only kept when the unit is one that exists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Units {
    /// Not checked against a list: only the shape of the name is. For a
    /// caller with no unit concept (tests, a Mac, which is never acted on).
    #[default]
    Unchecked,
    /// A fresh list of the units loaded on the device.
    Known(BTreeSet<String>),
    /// The device's list is missing or stale (no systemd collector, a poll
    /// that failed, a device Kora has no list for). Nothing is guessed:
    /// every unit step is taken out of the plan and the plan says why.
    Unknown,
}

/// The event field the Tentacle sets, while a fleet update is going on
/// (FT-1356): when the installer started, unix ms. The Tentacle reads the
/// marker the installer leaves and stamps it on the events it makes, so
/// the Tentacle's own planner and Kora's planner see the same thing.
pub const FIELD_UPDATE_STARTED_MS: &str = "update_started_ms";

/// The event field the Tentacle sets (`yes`) on a `Failed with result
/// 'timeout'` event for a unit whose stop just timed out (FT-1356).
pub const FIELD_STOP_TIMEOUT: &str = "stop_timeout";

/// The event field the Tentacle sets (`yes`) on an event about a service
/// that a systemd timer starts (FT-1356).
pub const FIELD_TIMER_JOB: &str = "timer_job";

/// The event field the Tentacle sets (`yes`) on a kernel `USB disconnect`
/// that came right after a clean unmount of a filesystem (FT-1367): the
/// drive was taken off on purpose, so it did not drop. The Tentacle makes
/// it from its own kernel log reads; a log line cannot set it.
pub const FIELD_CLEAN_REMOVAL: &str = "clean_removal";

/// Is this event a drive taken off in an orderly way (a USB disconnect that
/// followed a clean unmount)? Only the `usb_drive_dropped` plan is quiet
/// for it: it would pause the arr apps and fight a removal that was meant.
pub fn orderly_removal(playbook_id: &str, e: &Event) -> bool {
    playbook_id == "usb_drive_dropped" && e.field(FIELD_CLEAN_REMOVAL) == Some("yes")
}

/// How long after the installer started the update quiet lasts. The
/// window ends by itself: a fault after it is reported as usual.
pub const UPDATE_QUIET_MS: i64 = 10 * 60 * 1000;

/// The fleet updater's own service on ARCADE.
pub const FLEET_UNIT: &str = "flynnos-tentacle-fleet.service";

/// The exit status of a fleet updater run that refused a release because its
/// files do not check out. Kora raises that on the first run.
pub const FLEET_EXIT_BAD_FILES: i32 = 3;

/// FT-1356: is this an event about our own updater's unit? A restart cannot
/// fix what it failed on, so every plan for it is a record, with no restart and
/// no escalation. The updater may be unable to reach FlynnOS to file a ticket,
/// so Kora counts its failed runs and raises the incident herself.
pub fn own_updater_failure(e: &Event) -> bool {
    e.source == Source::Systemd && e.unit.as_deref() == Some(FLEET_UNIT)
}

/// Unit suffixes systemd knows. A restart target must end in one.
const UNIT_SUFFIXES: &[&str] = &[
    ".service",
    ".socket",
    ".timer",
    ".mount",
    ".automount",
    ".path",
    ".target",
    ".slice",
    ".scope",
    ".swap",
    ".device",
];

/// Could this be the name of a systemd unit at all? `memory` (a metric) is
/// not; `jellyfin.service` is (FT-1354).
pub fn plausible_unit(name: &str) -> bool {
    UNIT_SUFFIXES
        .iter()
        .any(|s| name.len() > s.len() && name.ends_with(s))
}

/// A unit systemd made on the fly for one job (`systemd-run`): it is gone
/// once the job ends, so restarting it can only fail (FT-1356). Only
/// systemd's own names count: `run-p<pid>-i<id>.service` and
/// `run-p<pid>-i<id>.scope`, `run-u<n>.service` and `run-r<hex>.scope`
/// (or `.service`). An admin's `run-nightly.service` is a normal unit.
pub fn transient_unit(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("run-") else {
        return false;
    };
    let Some(stem) = rest
        .strip_suffix(".service")
        .or_else(|| rest.strip_suffix(".scope"))
    else {
        return false;
    };
    let mut parts = stem.split('-');
    let first = parts.next().unwrap_or("");
    let Some(kind) = first.chars().next() else {
        return false;
    };
    let num = &first[1..];
    let ok_first = !num.is_empty()
        && match kind {
            'p' | 'u' => num.bytes().all(|b| b.is_ascii_digit()),
            'r' => num.bytes().all(|b| b.is_ascii_hexdigit()),
            _ => false,
        };
    // only `run-p...` carries an invocation part, `-i<digits>`
    ok_first
        && parts.all(|p| {
            kind == 'p'
                && p.strip_prefix('i')
                    .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// Is a Tentacle update, started at `update_started_ms`, still going on at
/// `now_ms`? It is for [`UPDATE_QUIET_MS`], and a start time in the far
/// future (a skewed clock) counts for nothing.
pub fn update_in_progress(update_started_ms: Option<i64>, now_ms: i64) -> bool {
    update_started_ms.is_some_and(|t| {
        now_ms >= t.saturating_sub(60_000) && now_ms < t.saturating_add(UPDATE_QUIET_MS)
    })
}

/// FT-1356: is this event the noise a Tentacle update makes? Only two
/// things, and only for the update window:
/// - a `collector_stalled` event of the **systemd** collector (its
///   `systemctl` call times out while the units are being replaced). A stall
///   fires once, when a collector goes from fine to broken, so any other
///   collector is not quieted: a disk or docker collector that breaks after
///   an install would otherwise never be planned.
/// - a `unit_failed` event for a `tentacle*` unit with result `'timeout'`
///   that the Tentacle saw right after systemd's own stop-timeout line
///   (`State 'stop-sigterm' timed out`), so the field `stop_timeout=yes` is
///   set: the old process being replaced. A start timeout, a crash
///   (`'signal'`, `'exit-code'`, `'core-dump'`) and any other unit still get
///   their plan.
pub fn quiet_for_update(playbook_id: &str, e: &Event) -> bool {
    match playbook_id {
        "collector_stalled" => e.field("collector") == Some("systemd"),
        "unit_failed" => {
            let tentacle = e.unit.as_deref().is_some_and(|u| u.starts_with("tentacle"));
            tentacle
                && e.field(FIELD_STOP_TIMEOUT) == Some("yes")
                && e.message.to_ascii_lowercase().contains("result 'timeout'")
        }
        _ => false,
    }
}

/// Does a playbook change a unit (so a restart plan would be wrong for a
/// transient unit)?
fn changes_units(pb: &Playbook) -> bool {
    pb.pause.iter().chain(&pb.remedy).any(|t| {
        UNIT_VERBS.contains(&t.verb.as_str())
            || (t.verb == "pause" && t.args.first().is_some_and(|k| k == "unit"))
    })
}

/// FT-1356: did a timer job fail on its own error? Such a job fails the
/// same way when run again, so one restart is all it gets.
fn own_error_timer_job(e: &Event) -> bool {
    e.field(FIELD_TIMER_JOB) == Some("yes")
        && e.message
            .to_ascii_lowercase()
            .contains("result 'exit-code'")
}

/// The note on the plan of a problem whose fix the helper cannot run.
pub const RECORD_ONLY_NOTE: &str = "record only: Kora's helper cannot run a fix for this";

/// What a plan expects when the fix it might have had is not in it, so that
/// no text promises what nothing will do (FT-1371).
pub const HELD_EXPECT: &str = "a person looks; Kora changes nothing";

/// The systemd verbs that change a unit.
const UNIT_VERBS: &[&str] = &[
    "restart_unit",
    "start_unit",
    "stop_unit",
    "reset_failed_unit",
];

/// Is this event from a Mac (`os = "macos"`)? Its plans hold no act or
/// pause step.
pub fn from_mac(e: &Event) -> bool {
    e.field("os") == Some("macos")
}

/// The unit a step would change, if it changes one.
fn changed_unit(step: &Step) -> Option<&str> {
    let v = step.verb.as_str();
    if UNIT_VERBS.contains(&v) {
        return step.args.first().map(String::as_str);
    }
    if v == "pause" && step.args.first().is_some_and(|k| k == "unit") {
        return step.args.get(1).map(String::as_str);
    }
    None
}

/// Schema version of [`PlannerState`].
pub const PLANNER_STATE_V: u32 = 1;

/// Most keys the planner remembers, so a flood of distinct keys from
/// hostile log text cannot grow the state without bound. When it is full,
/// only an idle key is forgotten (oldest first): one that is not escalated
/// and whose whole retry budget has run out of time (no plan for at least
/// `(max_tries + 1)` cooldowns, and at least a day). Live keys are never
/// dropped; if none is idle, a new key is refused with
/// [`SuppressReason::StateFull`] instead, so a flood cannot reset a real
/// key's cooldown or try count.
pub const MAX_TRACKS: usize = 10_000;

/// Cooldown and try counts for one key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    /// When the last plan was made, unix ms.
    pub last_ms: i64,
    /// Plans made so far (the escalation counts as one).
    pub tries: u32,
}

/// The planner's memory. It serialises, so Kora keeps it across restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannerState {
    /// Schema version, [`PLANNER_STATE_V`].
    pub v: u32,
    /// By `playbook|key`.
    pub tracks: BTreeMap<String, Track>,
}

impl Default for PlannerState {
    fn default() -> Self {
        PlannerState {
            v: PLANNER_STATE_V,
            tracks: BTreeMap::new(),
        }
    }
}

/// Why a matching playbook made no plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuppressReason {
    /// Inside the cooldown, until this time.
    Cooldown {
        /// Unix ms.
        until_ms: i64,
    },
    /// Already escalated; waiting for it to be resolved.
    Escalated,
    /// A Tentacle update is going on and this is the noise it makes
    /// (FT-1356).
    Updating,
    /// Planned work explains this (FT-1367): somebody is updating, rolling
    /// back or restarting the device on purpose, and this is the noise that
    /// makes. The window ends by itself.
    Planned {
        /// Who does the work.
        who: String,
        /// What kind of work.
        what: String,
    },
    /// The drive was taken off in an orderly way: a clean unmount came
    /// right before the USB disconnect (FT-1367).
    OrderlyRemoval,
    /// Another playbook already has a plan for this unit that covers it: a
    /// unit in a restart loop is not restarted again (FT-1384).
    Superseded {
        /// The playbook that has the plan.
        by: String,
    },
    /// The once-a-day word that a unit is still failed (FT-1393), of a
    /// failure that already has a plan or is covered by one: one made since
    /// the failure began.
    Repeat,
    /// The planner already remembers [`MAX_TRACKS`] keys and none is idle,
    /// so this new key was refused rather than forgetting a live one.
    /// Treat it as a warning: something is flooding distinct keys.
    StateFull,
}

/// A matching playbook that made no plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suppressed {
    /// The playbook.
    pub playbook: String,
    /// The key.
    pub key: String,
    /// Why.
    pub reason: SuppressReason,
}

/// What one event produced.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanOutcome {
    /// New plans.
    pub plans: Vec<WouldHave>,
    /// Matching playbooks that made no plan.
    pub suppressed: Vec<Suppressed>,
}

/// The planner.
#[derive(Debug, Clone)]
pub struct Planner {
    playbooks: Vec<Playbook>,
    flows: BTreeMap<String, Flow>,
    state: PlannerState,
}

impl Planner {
    /// A planner over these playbooks and flows, with empty state.
    pub fn new(playbooks: Vec<Playbook>, flows: Vec<Flow>) -> Planner {
        Planner {
            playbooks,
            flows: flows.into_iter().map(|f| (f.name.clone(), f)).collect(),
            state: PlannerState::default(),
        }
    }

    /// A planner over the embedded starter pack ([`crate::pack`]).
    pub fn starter() -> Result<Planner, crate::Error> {
        Ok(Planner::new(
            crate::pack::playbooks()?,
            crate::pack::flows()?,
        ))
    }

    /// Replace the state (loaded from storage). Refuses an unknown version.
    pub fn set_state(&mut self, state: PlannerState) -> Result<(), crate::Error> {
        if state.v != PLANNER_STATE_V {
            return Err(crate::Error::new(
                "planner state",
                format!("unknown version {}", state.v),
            ));
        }
        self.state = state;
        Ok(())
    }

    /// The state, to save.
    pub fn state(&self) -> &PlannerState {
        &self.state
    }

    /// The playbooks.
    pub fn playbooks(&self) -> &[Playbook] {
        &self.playbooks
    }

    /// A flow by name.
    pub fn flow(&self, name: &str) -> Option<&Flow> {
        self.flows.get(name)
    }

    /// The problem behind `playbook` and `key` on `device` is fixed: forget its tries
    /// and cooldown.
    pub fn resolved(&mut self, playbook: &str, device: &str, key: &str) {
        self.state.tracks.remove(&track_key(playbook, device, key));
        // What this plan covered is covered no longer: the same unit failing
        // later is a new problem (FT-1384 review).
        let prefix = format!("~supersede|{device}|");
        let suffix = format!("|{playbook}|{key}");
        self.state
            .tracks
            .retain(|k, _| !(k.starts_with(&prefix) && k.ends_with(&suffix)));
    }

    /// The check behind `playbook`'s plan for `key` passed (the problem is
    /// real): the playbooks it supersedes stay quiet for this unit until the
    /// plan is resolved or an hour has passed. A plan that is only suggested
    /// covers nothing, so a failed unit is still reported until then. A
    /// plan that escalates counts as confirmed.
    pub fn confirmed(&mut self, playbook: &str, device: &str, key: &str, unit: &str, now_ms: i64) {
        self.cover(playbook, device, key, unit, now_ms);
    }

    fn cover(&mut self, playbook: &str, device: &str, key: &str, unit: &str, now_ms: i64) {
        let targets: Vec<String> = self
            .playbooks
            .iter()
            .find(|p| p.id == playbook)
            .map(|p| p.supersedes.clone())
            .unwrap_or_default();
        for target in targets {
            self.mark_planned(device, &target, unit, now_ms);
            let k = supersede_key(&target, device, unit, playbook, key);
            if !self.state.tracks.contains_key(&k)
                && !make_room(&mut self.state.tracks, &self.playbooks, now_ms)
            {
                continue; // no room: the target keeps planning, which is safe
            }
            self.state.tracks.insert(
                k,
                Track {
                    last_ms: now_ms,
                    tries: 1,
                },
            );
        }
    }

    /// The ids of the playbooks an event matches (no state change).
    pub fn matching(&self, event: &Event, ctx: &PlanContext) -> Vec<&str> {
        self.playbooks
            .iter()
            .filter(|p| p.matcher.matches(event, &ctx.roles))
            .map(|p| p.id.as_str())
            .collect()
    }

    /// Plan for one event.
    pub fn plan(&mut self, event: &Event, ctx: &PlanContext) -> PlanOutcome {
        let mut out = PlanOutcome::default();
        // Playbooks that cover others go first, so one event that matches
        // both is settled the same whichever comes first in the pack.
        let mut order: Vec<usize> = (0..self.playbooks.len()).collect();
        order.sort_by_key(|&i| self.playbooks[i].supersedes.is_empty());
        for i in order {
            let pb = &self.playbooks[i];
            if !pb.matcher.matches(event, &ctx.roles) {
                continue;
            }
            let key = plan_key(pb, event);
            if let Some(by) = self.superseded_by(pb, event, ctx.now_ms) {
                out.suppressed.push(Suppressed {
                    playbook: pb.id.clone(),
                    key,
                    reason: SuppressReason::Superseded { by },
                });
                continue;
            }
            let started = event
                .field(FIELD_UPDATE_STARTED_MS)
                .and_then(|v| v.parse::<i64>().ok());
            if update_in_progress(started, ctx.now_ms) && quiet_for_update(&pb.id, event) {
                out.suppressed.push(Suppressed {
                    playbook: pb.id.clone(),
                    key,
                    reason: SuppressReason::Updating,
                });
                continue;
            }
            let on_event = event
                .field(FIELD_PLANNED)
                .and_then(|v| Window::from_field(v, &event.device));
            if let Some(w) = explained_by(
                ctx.windows.iter().chain(on_event.iter()),
                &pb.id,
                event,
                ctx.now_ms,
            ) {
                out.suppressed.push(Suppressed {
                    playbook: pb.id.clone(),
                    key,
                    reason: SuppressReason::Planned {
                        who: w.who.clone(),
                        what: w.what.clone(),
                    },
                });
                continue;
            }
            if orderly_removal(&pb.id, event) {
                out.suppressed.push(Suppressed {
                    playbook: pb.id.clone(),
                    key,
                    reason: SuppressReason::OrderlyRemoval,
                });
                continue;
            }
            let max_tries = if changes_units(pb) && own_error_timer_job(event) {
                pb.max_tries.min(1)
            } else {
                pb.max_tries
            };
            let tk = track_key(&pb.id, &event.device, &key);
            let track = self.state.tracks.get(&tk).copied();
            if standing_repeat(event) && self.planned_since(pb, event) {
                out.suppressed.push(Suppressed {
                    playbook: pb.id.clone(),
                    key,
                    reason: SuppressReason::Repeat,
                });
                continue;
            }
            if let Some(t) = track {
                if t.tries > max_tries {
                    out.suppressed.push(Suppressed {
                        playbook: pb.id.clone(),
                        key,
                        reason: SuppressReason::Escalated,
                    });
                    continue;
                }
                let until = t.last_ms.saturating_add(pb.cooldown.ms());
                // a plan from after now was made under a clock since set
                // back: it holds nothing back (FT-1722). The plan made now
                // starts the cooldown again.
                let ahead = t.last_ms > ctx.now_ms.saturating_add(CLOCK_SLACK_MS);
                if ctx.now_ms < until && !ahead {
                    out.suppressed.push(Suppressed {
                        playbook: pb.id.clone(),
                        key,
                        reason: SuppressReason::Cooldown { until_ms: until },
                    });
                    continue;
                }
            }
            if track.is_none() && !make_room(&mut self.state.tracks, &self.playbooks, ctx.now_ms) {
                out.suppressed.push(Suppressed {
                    playbook: pb.id.clone(),
                    key,
                    reason: SuppressReason::StateFull,
                });
                continue;
            }
            let tries = track.map_or(0, |t| t.tries);
            let gone = gone_checks(pb, event, ctx);
            // a record of our own updater never escalates and uses no try
            let own = own_updater_failure(event);
            let escalated = !own && tries >= max_tries;
            let next = tries.saturating_add(1);
            let plan = build_plan(
                pb,
                &self.flows,
                event,
                ctx,
                &Try {
                    key: &key,
                    attempt: next,
                    escalated,
                    max_tries,
                    gone: gone.clone(),
                },
            );
            // a plan for a problem that is gone starts the cooldown but
            // uses up no try
            self.state.tracks.insert(
                tk,
                Track {
                    last_ms: ctx.now_ms,
                    tries: if gone.is_empty() && !own { next } else { tries },
                },
            );
            let marked =
                (gone.is_empty() && event.source == Source::Systemd).then(|| pb.id.clone());
            let proven = pb
                .supersede_on
                .as_ref()
                .is_some_and(|m| m.matches(event, &ctx.roles));
            if (escalated || proven)
                && !pb.supersedes.is_empty()
                && let Some(unit) = event.unit.as_deref()
            {
                let (id, device, unit) = (pb.id.clone(), event.device.clone(), unit.to_string());
                self.cover(&id, &device, &key, &unit, ctx.now_ms);
            }
            if let Some(id) = marked
                && let Some(unit) = event.unit.as_deref()
            {
                self.mark_planned(&event.device, &id, unit, event.time_ms);
            }
            out.plans.push(plan);
        }
        out
    }

    /// Was `pb` planned for this unit, or covered by another playbook's
    /// plan, since the failure this event is about began? Both times are
    /// the event's own clock. Nothing known (no start on the event, no
    /// mark saved) is no.
    fn planned_since(&self, pb: &Playbook, event: &Event) -> bool {
        let Some(unit) = event.unit.as_deref() else {
            return false;
        };
        let Some(since) = event
            .field(FIELD_FAILED_SINCE_MS)
            .and_then(|v| v.parse::<i64>().ok())
        else {
            return false;
        };
        self.state
            .tracks
            .get(&planned_key(&event.device, &pb.id, unit))
            .is_some_and(|t| {
                t.last_ms >= since.saturating_sub(SAME_FAILURE_MS)
                    && t.last_ms <= event.time_ms.saturating_add(CLOCK_SLACK_MS)
            })
    }

    /// Remember when `playbook` last had a plan for, or covering, this unit.
    /// Unlike its track this stays when the plan is resolved: a unit still
    /// failed is the same failure. It may be forgotten when the state is
    /// full, which only leads to planning.
    fn mark_planned(&mut self, device: &str, playbook: &str, unit: &str, at_ms: i64) {
        let k = planned_key(device, playbook, unit);
        if self.state.tracks.contains_key(&k)
            || make_room(&mut self.state.tracks, &self.playbooks, at_ms)
        {
            self.state.tracks.insert(
                k,
                Track {
                    last_ms: at_ms,
                    tries: 1,
                },
            );
        }
    }

    /// The playbook that has a recent plan for this event's unit and covers
    /// `pb`, if any.
    fn superseded_by(&self, pb: &Playbook, event: &Event, now_ms: i64) -> Option<String> {
        let unit = event.unit.as_deref()?;
        let prefix = format!("~supersede|{}|{}|{unit}|", event.device, pb.id);
        self.state
            .tracks
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .find(|(_, t)| now_ms >= t.last_ms && now_ms - t.last_ms < SUPERSEDE_MS)
            .map(|(k, _)| {
                k[prefix.len()..]
                    .split('|')
                    .next()
                    .unwrap_or_default()
                    .to_string()
            })
    }
}

/// How far in the future a plan's time may be before the clock is taken to
/// have been set back.
const CLOCK_SLACK_MS: i64 = 5 * 60 * 1000;

/// When a unit's failure began, unix ms by the device's clock (systemd's
/// state-change time, on the Tentacle's own poll).
pub const FIELD_FAILED_SINCE_MS: &str = "failed_since_ms";

/// systemd's stamp has whole seconds, and the line that was planned may
/// have been read a moment before it: this far apart is the same failure.
const SAME_FAILURE_MS: i64 = 2 * 60 * 1000;

/// The mark [`Planner::mark_planned`] leaves. The `~` prefix is no playbook
/// id, so it is always idle.
fn planned_key(device: &str, playbook: &str, unit: &str) -> String {
    format!("~planned|{device}|{playbook}|{unit}")
}

/// A unit the Tentacle's own poll found still failed, told before.
fn standing_repeat(event: &Event) -> bool {
    event.source == Source::Systemd
        && event.field("seen_by") == Some("systemctl")
        && event.field("again") == Some("yes")
}

/// How long a plan keeps covering the playbooks it supersedes: its own
/// cooldown at most, an hour.
const SUPERSEDE_MS: i64 = 3_600_000;

/// The track that says `target` has no plan to make for `unit` on `device`.
/// The `~` prefix is no playbook id, so the entry is always idle (it may be
/// forgotten when the state is full) and no playbook can own it.
fn supersede_key(target: &str, device: &str, unit: &str, by: &str, key: &str) -> String {
    format!("~supersede|{device}|{target}|{unit}|{by}|{key}")
}

/// Make room for one more track by forgetting idle ones, oldest first.
/// Returns false when the state is full and nothing is idle.
fn make_room(tracks: &mut BTreeMap<String, Track>, playbooks: &[Playbook], now_ms: i64) -> bool {
    while tracks.len() >= MAX_TRACKS {
        let oldest = tracks
            .iter()
            .filter(|(k, t)| idle(k, t, playbooks, now_ms))
            .min_by(|a, b| a.1.last_ms.cmp(&b.1.last_ms).then(a.0.cmp(b.0)))
            .map(|(k, _)| k.clone());
        match oldest {
            Some(k) => {
                tracks.remove(&k);
            }
            None => return false,
        }
    }
    true
}

/// Can a track be forgotten without changing what the planner would do?
/// Not when it is escalated, and not while any of its retry budget could
/// still matter: it must have been quiet for `(max_tries + 1)` cooldowns,
/// and at least a day. A track whose playbook is gone is always idle.
fn idle(track_key: &str, t: &Track, playbooks: &[Playbook], now_ms: i64) -> bool {
    const DAY_MS: i64 = 86_400_000;
    let id = track_key.split('|').next().unwrap_or("");
    let Some(pb) = playbooks.iter().find(|p| p.id == id) else {
        return true;
    };
    if t.tries > pb.max_tries {
        return false;
    }
    let quiet = pb
        .cooldown
        .ms()
        .saturating_mul(i64::from(pb.max_tries).saturating_add(1))
        .max(DAY_MS);
    now_ms.saturating_sub(t.last_ms) >= quiet
}

/// One planner serves every device, so the device is part of the key: one
/// device's cooldown or tries never silence another's (FT-1356 review).
fn track_key(playbook: &str, device: &str, key: &str) -> String {
    format!("{playbook}|{device}|{key}")
}

/// The grouping key of a plan.
pub fn plan_key(pb: &Playbook, event: &Event) -> String {
    if let Some(rule) = &pb.incident
        && let Some(v) = event.field(&rule.field)
    {
        let v: String = v.chars().filter(|c| !c.is_control()).take(128).collect();
        return format!("{}={v}", rule.field);
    }
    event.fingerprint.clone()
}

/// The confirm checks of a playbook for an event, rendered (`unit_failed:x.service`).
/// A check whose arguments could not be filled in is left out.
pub fn rendered_confirms(pb: &Playbook, event: &Event) -> Vec<String> {
    pb.confirm
        .iter()
        .filter_map(|c| {
            let (step, problems) = c.render(event);
            problems.is_empty().then(|| step.to_string())
        })
        .collect()
}

/// The confirm checks, over all playbooks the event matches, that a caller
/// would have to answer to plan for it: what a Tentacle should look up
/// before the event goes out (FT-1367). No state change.
pub fn confirm_checks_for(planner: &Planner, event: &Event, ctx: &PlanContext) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for pb in &planner.playbooks {
        if pb.matcher.matches(event, &ctx.roles) {
            for c in rendered_confirms(pb, event) {
                if !out.contains(&c) {
                    out.push(c);
                }
            }
        }
    }
    out
}

/// The confirm checks of `pb` that ran and failed: the problem is not there
/// any more. A check that was not run or could not be answered is not in
/// the list.
fn gone_checks(pb: &Playbook, event: &Event, ctx: &PlanContext) -> Vec<String> {
    rendered_confirms(pb, event)
        .into_iter()
        .filter(|c| ctx.checks.get(c) == Some(&false))
        .collect()
}

/// Which try of a key a plan is.
struct Try<'a> {
    key: &'a str,
    attempt: u32,
    escalated: bool,
    max_tries: u32,
    /// Confirm checks that ran and failed: the problem is already gone.
    gone: Vec<String>,
}

fn build_plan(
    pb: &Playbook,
    flows: &BTreeMap<String, Flow>,
    event: &Event,
    ctx: &PlanContext,
    t: &Try<'_>,
) -> WouldHave {
    let Try {
        key,
        attempt,
        escalated,
        max_tries,
        ref gone,
    } = *t;
    // a problem that is gone has no escalation either
    let escalated = escalated && gone.is_empty();
    let mut blocked = Vec::new();
    let mut notes = Vec::new();

    let preconditions: Vec<Precondition> = pb
        .confirm
        .iter()
        .map(|c| {
            let (step, problems) = c.render(event);
            blocked.extend(problems);
            let check = step.to_string();
            let outcome = match ctx.checks.get(&check) {
                Some(true) => CheckOutcome::Passed,
                Some(false) => CheckOutcome::Failed,
                None => CheckOutcome::NotRun,
            };
            Precondition { check, outcome }
        })
        .collect();

    let mut actions: Vec<Step> = Vec::new();
    let list: Vec<_> = if escalated {
        pb.escalate.iter().collect()
    } else {
        pb.pause.iter().chain(&pb.remedy).collect()
    };
    for t in list {
        let (step, problems) = t.render(event);
        blocked.extend(problems);
        if step.verb == "run_maintenance" {
            let name = step.args.first().cloned().unwrap_or_default();
            match flows.get(&name) {
                Some(flow) => {
                    let ex = flow.expand(&ctx.was_running);
                    actions.extend(ex.steps);
                    notes.extend(ex.skipped);
                }
                None => blocked.push(format!("run_maintenance: no flow named {name}")),
            }
            continue;
        }
        actions.push(step);
    }
    // were steps of the fix taken out, for whatever reason?
    let mut held_back = false;
    if from_mac(event) {
        let before = actions.len();
        actions.retain(|s| ESCALATE_VERBS.contains(&s.verb.as_str()));
        let refused = before - actions.len();
        if refused > 0 {
            held_back = true;
            blocked.push(format!(
                "macOS: {refused} act or pause steps refused (a Mac is never acted on)"
            ));
            if actions.is_empty() {
                actions.push(Step::new("record", &[pb.id.as_str()]));
            }
        }
    }
    // FT-1354: a step that changes a unit must name one. A metric such as
    // `memory`, or a unit this device does not have, is taken out of the
    // plan (with its `verify:unit_active` for the same name) and the plan
    // is marked blocked with the reason.
    let units_why = |u: &str| -> Option<String> {
        if transient_unit(u) {
            // the failure is still planned and reported; only the restart
            // of a job that no longer exists is left out
            return Some(format!(
                "{u} is a one-off job (a transient unit that is gone); no restart planned"
            ));
        }
        if !plausible_unit(u) {
            return Some(format!("{u} is not a known unit; no restart planned"));
        }
        match &ctx.units {
            Units::Unchecked => None,
            Units::Known(k) if k.contains(u) => None,
            Units::Known(_) => Some(format!(
                "{u} is not a known unit (not loaded on this device); no restart planned"
            )),
            Units::Unknown => Some(format!(
                "{u}: this device's unit list is missing or stale; no restart planned"
            )),
        }
    };
    let bad: BTreeMap<String, String> = actions
        .iter()
        .filter_map(changed_unit)
        .filter_map(|u| units_why(u).map(|w| (u.to_string(), w)))
        .collect();
    if !bad.is_empty() {
        held_back = true;
        let before = actions.len();
        actions.retain(|s| {
            let target = changed_unit(s).or_else(|| {
                (s.verb == "verify" && s.args.first().is_some_and(|k| k == "unit_active"))
                    .then(|| s.args.get(1).map(String::as_str))
                    .flatten()
            });
            !target.is_some_and(|t| bad.contains_key(t))
        });
        blocked.extend(bad.values().cloned());
        let removed = before - actions.len();
        notes.push(format!("{removed} unit steps removed: report only"));
        // Checks that were only there to see the restart worked mean
        // nothing alone. (No step is added: a plan only ever holds verbs of
        // its own playbook, and this one is already marked blocked.)
        if actions.iter().all(|s| s.verb == "verify") {
            actions.clear();
        }
    }
    // FT-830, FT-1371: what may never run is taken out, so no text of the
    // plan promises it
    let pikvm = ctx.roles.contains(PIKVM_ROLE) || ctx.device_roles.contains(PIKVM_ROLE);
    let mut held: BTreeSet<String> = BTreeSet::new();
    let before = actions.len();
    actions.retain(|step| {
        if let Some(u) = changed_unit(step)
            && unit_never_touched(u)
        {
            blocked.push(format!("{step}: {u} is on the never-touch list"));
            held.insert(u.to_string());
            return false;
        }
        if pikvm && PIKVM_UNSAFE_VERBS.contains(&step.verb.as_str()) {
            blocked.push(format!(
                "{step}: never on a PiKVM (it can drop the USB keyboard, mouse and drive of the computer it controls)"
            ));
            return false;
        }
        if !step_can_run(step) {
            blocked.push(format!("{step}: Kora's helper cannot run this"));
        }
        true
    });
    actions.retain(|s| {
        !(s.verb == "verify"
            && s.args.first().is_some_and(|k| k == "unit_active")
            && s.args.get(1).is_some_and(|u| held.contains(u)))
    });
    if actions.len() < before {
        held_back = true;
        notes.push(format!(
            "{} steps removed: report only",
            before - actions.len()
        ));
        if actions.iter().all(|s| s.verb == "verify") {
            actions.clear();
        }
    }
    if escalated {
        // no word of a try: in warn mode nothing is run
        notes.push(format!(
            "reported {max_tries} times and still happening; escalating"
        ));
    } else if pb.count_returns {
        notes.push(RECORD_ONLY_NOTE.into());
    }
    if !gone.is_empty() {
        // FT-1367: the problem went away before Kora looked. A record, no fix.
        actions = vec![Step::new("record", &[pb.id.as_str()])];
        notes.push(format!(
            "already gone: {} no longer holds; nothing to fix, recorded only",
            gone.join(", ")
        ));
    }

    let mut explain = render_text(&pb.explain, event);
    // FT-1863: said only when this device asked its gateway and got an
    // answer; a Mac has no such probe
    if pb.id == "dns_failing" && event.field("gateway_ok") == Some("true") {
        explain = explain.replacen(
            "DNS lookups fail",
            "DNS lookups fail while the gateway answers",
            1,
        );
    }
    // the expectation goes with what is left in the plan: no fix left, after
    // steps were held back or once it only asks for a person, no promise
    let had_fix = pb
        .pause
        .iter()
        .chain(&pb.remedy)
        .any(|t| step_changes(&t.verb));
    let mut expected =
        if (held_back || escalated && had_fix) && !actions.iter().any(|s| step_changes(&s.verb)) {
            HELD_EXPECT.into()
        } else {
            render_text(&pb.expect, event)
        };
    let mut preconditions = preconditions;
    // FT-1356: a record only. Kora counts the failed runs herself and raises
    // one incident when they go on; nothing is restarted.
    if own_updater_failure(event) {
        actions = vec![Step::new("record", &[pb.id.as_str()])];
        preconditions.clear();
        blocked.clear();
        explain = format!(
            "{FLEET_UNIT}, FlynnOS's own updater: {}",
            render_text("{message}", event)
        );
        expected = "nothing is done; the next run is in 30 minutes".into();
        notes = vec!["a failed run of the fleet updater is recorded only".into()];
    }

    let id = hash::id(
        "wh-",
        &[
            &event.device,
            &pb.id,
            key,
            &ctx.now_ms.to_string(),
            &attempt.to_string(),
        ],
    );
    WouldHave {
        v: WOULD_HAVE_V,
        id,
        device: event.device.clone(),
        playbook: pb.id.clone(),
        mode: pb.mode,
        at_ms: ctx.now_ms,
        key: key.to_string(),
        urgency: pb.urgency,
        explain,
        trigger: Evidence::of(event),
        preconditions,
        actions,
        expected,
        attempt,
        escalated,
        blocked,
        notes,
    }
}

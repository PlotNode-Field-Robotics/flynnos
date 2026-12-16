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
//!    not run);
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
//! `pause:unit`) on a unit starting with one of [`NEVER_TOUCH_UNITS`] marks
//! the plan blocked (FT-829: restarting kvmd-otg drops the USB keyboard,
//! mouse and drive of the machine a PiKVM controls).
//!
//! **A Mac is never acted on** (FT-821): for an event with `os = "macos"`
//! every step but `record`, `alert` and `ticket` is taken out of the plan,
//! whatever the playbook says (a Linux playbook with a remedy may match a
//! Mac's journal line), and the plan says so in `blocked`. macOS has no
//! `tentacle-act`; this keeps the plans honest too.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::hash;
use crate::maintenance::Flow;
use crate::playbook::{ESCALATE_VERBS, Playbook, render_text};
use crate::wire::{CheckOutcome, Event, Evidence, Precondition, Step, WOULD_HAVE_V, WouldHave};

/// What the caller knows besides the event.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanContext {
    /// Now, unix ms.
    pub now_ms: i64,
    /// Roles of the device and of the things the event is about (from the
    /// dependency map), for `device_role` matches.
    pub roles: BTreeSet<String>,
    /// Results of confirm checks already run, by rendered check
    /// (`mount_missing:/mnt/media`).
    pub checks: BTreeMap<String, bool>,
    /// Services running before a maintenance run (for flows).
    pub was_running: BTreeSet<String>,
}

/// Unit name prefixes no plan may restart, start, stop, reset or pause.
/// Hard-coded so that editing a playbook cannot lift it. tentacle-act
/// refuses the same units on its side.
pub const NEVER_TOUCH_UNITS: &[&str] = &["kvmd"];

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

/// Is this unit one no plan may change?
pub fn unit_never_touched(unit: &str) -> bool {
    NEVER_TOUCH_UNITS.iter().any(|p| unit.starts_with(p))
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

    /// The problem behind `playbook` and `key` is fixed: forget its tries
    /// and cooldown.
    pub fn resolved(&mut self, playbook: &str, key: &str) {
        self.state.tracks.remove(&track_key(playbook, key));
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
        for i in 0..self.playbooks.len() {
            let pb = &self.playbooks[i];
            if !pb.matcher.matches(event, &ctx.roles) {
                continue;
            }
            let key = plan_key(pb, event);
            let tk = track_key(&pb.id, &key);
            let track = self.state.tracks.get(&tk).copied();
            if let Some(t) = track {
                if t.tries > pb.max_tries {
                    out.suppressed.push(Suppressed {
                        playbook: pb.id.clone(),
                        key,
                        reason: SuppressReason::Escalated,
                    });
                    continue;
                }
                let until = t.last_ms.saturating_add(pb.cooldown.ms());
                if ctx.now_ms < until {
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
            let escalated = tries >= pb.max_tries;
            let next = tries.saturating_add(1);
            let plan = build_plan(pb, &self.flows, event, ctx, &key, next, escalated);
            self.state.tracks.insert(
                tk,
                Track {
                    last_ms: ctx.now_ms,
                    tries: next,
                },
            );
            out.plans.push(plan);
        }
        out
    }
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

fn track_key(playbook: &str, key: &str) -> String {
    format!("{playbook}|{key}")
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

fn build_plan(
    pb: &Playbook,
    flows: &BTreeMap<String, Flow>,
    event: &Event,
    ctx: &PlanContext,
    key: &str,
    attempt: u32,
    escalated: bool,
) -> WouldHave {
    let mut blocked = Vec::new();
    let mut notes = Vec::new();

    let preconditions = pb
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
    if from_mac(event) {
        let before = actions.len();
        actions.retain(|s| ESCALATE_VERBS.contains(&s.verb.as_str()));
        let refused = before - actions.len();
        if refused > 0 {
            blocked.push(format!(
                "macOS: {refused} act or pause steps refused (a Mac is never acted on)"
            ));
            if actions.is_empty() {
                actions.push(Step::new("record", &[pb.id.as_str()]));
            }
        }
    }
    for step in &actions {
        if let Some(u) = changed_unit(step)
            && unit_never_touched(u)
        {
            blocked.push(format!("{step}: {u} is on the never-touch list"));
        }
    }
    if escalated {
        notes.push(format!(
            "tried {} times without a fix; escalating",
            pb.max_tries
        ));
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
        explain: render_text(&pb.explain, event),
        trigger: Evidence::of(event),
        preconditions,
        actions,
        expected: pb.expect.clone(),
        attempt,
        escalated,
        blocked,
        notes,
    }
}

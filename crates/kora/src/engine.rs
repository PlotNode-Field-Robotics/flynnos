//! One namespace's brain: the central planner (warn mode), the incident
//! engine (kora-core's grouper with each device's dependency map, plus
//! cross-device grouping and silence incidents), and what it keeps.
//!
//! The real devices and the Proving Ground lab each get their own
//! [`Engine`] over their own [`Store`], so lab data never mixes with real
//! devices.
//!
//! Nothing here runs anything: a plan is a [`WouldHave`], stored with its
//! evidence. Every verb in it comes from a playbook's fixed lists
//! (kora-core); log text only ever fills checked argument slots.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use kora_core::hash;
use kora_core::incident::{DependencyMap, IncidentGrouper};
use kora_core::planned::Window;
use kora_core::planner::{PlanContext, Planner, PlannerState, SuppressReason, Units};
use kora_core::reality::{DeviceUnits, FIELD_CHECKS, UnitReport, decode_checks};
use kora_core::wire::{
    Cause, Event, Evidence, Mode, Severity, Source, Step, Urgency, WOULD_HAVE_V, WouldHave,
};
use serde::{Deserialize, Serialize};

use crate::model::{IncidentKind, IncidentRecord, Mark, Origin, StoredWouldHave};
use crate::store::Store;

/// Would-haves kept in memory (all are on disk).
pub const RECENT_WOULD_HAVES: usize = 5000;
/// Closed incidents kept in memory (all are on disk).
pub const RECENT_CLOSED: usize = 2000;
/// Evidence lines stored with a would-have.
pub const EVIDENCE_LINES: usize = 12;
/// The message of a silence event. Stable, so the fingerprint (and the
/// planner's cooldown key) is the same every time a device goes quiet.
pub const SILENCE_MESSAGE: &str = "heartbeat missing: the Tentacle stopped sending heartbeats";
/// The device name on Kora's own incidents ([`Engine::open_self`]).
pub const SELF_DEVICE: &str = "kora";
/// The playbook a silence event plans with.
pub const SILENCE_PLAYBOOK: &str = "heartbeat_missing";

/// What the engine needs to know.
#[derive(Debug, Clone)]
pub struct EngineCfg {
    /// `real` or `lab`.
    pub ns: &'static str,
    pub window_ms: i64,
    pub cross_min_devices: usize,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    planner: Option<PlannerState>,
    /// The unit lists devices told her (FT-1367); they age by themselves.
    #[serde(default)]
    units: DeviceUnits,
    /// Silence plans that planned work is holding back: device to
    /// (incident, end of the work). The updates restart ARCADE's own
    /// services too, so this must survive a restart (FT-1367).
    #[serde(default)]
    held_silence: BTreeMap<String, (String, i64)>,
}

#[derive(Debug, Default)]
struct CrossTrack {
    /// device to last time the class was seen there.
    devices: BTreeMap<String, i64>,
    /// The open cross-device incident for this class.
    open: Option<String>,
}

/// What processing one event did.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Outcome {
    /// Incidents opened or changed (ids).
    pub touched: Vec<String>,
    /// Would-haves made (ids).
    pub plans: Vec<String>,
}

/// One namespace.
pub struct Engine {
    pub cfg: EngineCfg,
    pub store: Store,
    planner: Planner,
    grouper: IncidentGrouper,
    maps: BTreeMap<String, DependencyMap>,
    empty: DependencyMap,
    /// The units loaded on each device, when Kora has been told (FT-1354,
    /// FT-1367). A device with no fresh list is `Units::Unknown`: Kora
    /// makes no unit step for it.
    units: DeviceUnits,
    /// Planned work registered on ARCADE ([`crate::windows`], FT-1367):
    /// only used to keep a silence plan quiet while the device's Tentacle
    /// is being replaced. Set by the caller before it processes anything.
    windows: Vec<Window>,
    /// Silence incidents whose plan a window kept quiet, to the end of
    /// that window: if the device is still silent then, the plan is made.
    held_silence: BTreeMap<String, (String, i64)>,
    incidents: BTreeMap<String, IncidentRecord>,
    cross: BTreeMap<String, CrossTrack>,
    would_haves: VecDeque<StoredWouldHave>,
    marks: BTreeMap<String, Mark>,
    dirty: BTreeSet<String>,
    /// Would-haves not written to disk (file at its cap, or an error).
    pub unwritten_would_haves: u64,
}

fn sev_urgency(s: Severity) -> Urgency {
    match s {
        Severity::Critical => Urgency::High,
        Severity::Error => Urgency::Normal,
        _ => Urgency::Low,
    }
}

fn clean(s: &str, max: usize) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect()
}

/// Playbook classes that only record (observe mode). The same one showing
/// on several devices at once is not an outage, so it is low urgency: no
/// phone alert and no ticket of its own (FT-1083), unless the severity is
/// Critical.
pub const OBSERVE_ONLY_CLASSES: &[&str] = &["new_template"];

/// How urgent the same class on several devices at once is. A Critical
/// severity keeps the normal urgency.
pub fn cross_urgency(class: &str, severity: Severity) -> Urgency {
    if OBSERVE_ONLY_CLASSES.contains(&class) && severity != Severity::Critical {
        Urgency::Low
    } else {
        Urgency::Urgent
    }
}

/// The title of a cross-device incident for a playbook class.
pub fn cross_title(class: &str, n: usize) -> (String, Option<String>) {
    match class {
        "dns_failing" => (
            format!("router or DNS down: {n} devices cannot resolve names"),
            Some("router or DNS".into()),
        ),
        "link_flapping" => (
            format!("network down or flapping: {n} devices lost their link"),
            Some("router or switch".into()),
        ),
        "clock_drift" => (
            format!("time source down: {n} devices drifting"),
            Some("NTP server".into()),
        ),
        "vpn_down_qbittorrent" => (
            format!("VPN provider down: {n} devices"),
            Some("VPN".into()),
        ),
        other => (format!("{other} on {n} devices at once"), None),
    }
}

impl Engine {
    /// Open the namespace: load what is on disk.
    pub fn open(cfg: EngineCfg, store: Store, planner: Planner) -> Engine {
        let mut planner = planner;
        let mut units = DeviceUnits::default();
        let mut held_silence = BTreeMap::new();
        if let Some(saved) = store.load_state::<Saved>() {
            if let Some(state) = saved.planner {
                let _ = planner.set_state(state);
            }
            units = saved.units;
            held_silence = saved.held_silence;
        }
        let mut incidents = BTreeMap::new();
        let mut closed: Vec<IncidentRecord> = Vec::new();
        for r in store.load_incidents() {
            if r.is_open() {
                incidents.insert(r.id.clone(), r);
            } else {
                closed.push(r);
            }
        }
        let skip = closed.len().saturating_sub(RECENT_CLOSED);
        for r in closed.into_iter().skip(skip) {
            incidents.insert(r.id.clone(), r);
        }
        let all = store.load_would_haves();
        let skip = all.len().saturating_sub(RECENT_WOULD_HAVES);
        let would_haves: VecDeque<StoredWouldHave> = all.into_iter().skip(skip).collect();
        let mut marks = BTreeMap::new();
        for m in store.load_marks() {
            marks.insert(m.target.clone(), m);
        }
        Engine {
            grouper: IncidentGrouper::new(cfg.window_ms),
            cfg,
            store,
            planner,
            maps: BTreeMap::new(),
            empty: DependencyMap::default(),
            units,
            windows: Vec::new(),
            held_silence,
            incidents,
            cross: BTreeMap::new(),
            would_haves,
            marks,
            dirty: BTreeSet::new(),
            unwritten_would_haves: 0,
        }
    }

    /// Tell Kora which units are loaded on a device. Until she is told, her
    /// own plans for that device hold no unit step (the device's Tentacle
    /// makes its own plans from its own list and Kora keeps those as they
    /// come).
    pub fn set_device_units(&mut self, device: &str, units: BTreeSet<String>) {
        self.units.set_fixed(device, units);
    }

    /// Take the unit report from a device's heartbeat (FT-1367). Only the
    /// device's own heartbeat may be passed here.
    pub fn take_unit_report(&mut self, device: &str, report: &UnitReport, now_ms: i64) {
        self.units.apply(device, report, now_ms);
    }

    /// A device's heartbeat had no unit report (an old Tentacle, a device
    /// without systemd, a rolled-back Tentacle): forget the list she held,
    /// so it is `Unknown` again at once.
    pub fn forget_device_units(&mut self, device: &str) {
        self.units.forget(device);
    }

    /// The planned work Kora knows of (FT-1367), replacing what she had.
    pub fn set_windows(&mut self, windows: Vec<Window>) {
        self.windows = windows;
    }

    /// A silence incident whose plan was kept quiet by planned work that
    /// has now ended, and whose device is still silent (the incident is
    /// still open): make the plan now. Returns the incidents that got one.
    pub fn plan_held_silence(&mut self, now_ms: i64) -> Vec<String> {
        let due: Vec<(String, String)> = self
            .held_silence
            .iter()
            .filter(|(_, (_, end))| *end <= now_ms)
            .map(|(dev, (id, _))| (dev.clone(), id.clone()))
            .collect();
        let mut made = Vec::new();
        for (dev, id) in due {
            self.held_silence.remove(&dev);
            let Some(rec) = self.incidents.get(&id) else {
                continue;
            };
            if !rec.is_open() {
                continue;
            }
            let (opened, quiet_s) = (rec.opened_ms, ((now_ms - rec.opened_ms).max(0) / 1000));
            let e = Event::new(
                &dev,
                Source::App,
                now_ms,
                Severity::Critical,
                SILENCE_MESSAGE,
            )
            .with_field("quiet_s", quiet_s.to_string())
            .with_field("after_planned_work", "yes");
            let ctx = PlanContext {
                now_ms,
                units: self.units_of(&dev, now_ms),
                ..PlanContext::default()
            };
            let plans = self.planner.plan(&e, &ctx).plans;
            let evidence = vec![format!(
                "still silent when the planned work ended (quiet since {}s before the window closed)",
                ((now_ms - opened).max(0) / 1000)
            )];
            for plan in plans {
                if let Some(r) = self.incidents.get_mut(&id) {
                    r.would_haves.push(plan.id.clone());
                }
                let w = StoredWouldHave {
                    ns: self.cfg.ns.to_string(),
                    origin: Origin::Kora,
                    received_ms: now_ms,
                    incident: Some(id.clone()),
                    evidence: evidence.clone(),
                    plan,
                };
                self.keep_would_have(w);
            }
            self.dirty.insert(id.clone());
            made.push(id);
        }
        made
    }

    /// What Kora knows about a device's units.
    fn units_of(&self, device: &str, now_ms: i64) -> Units {
        self.units.units(device, now_ms)
    }

    /// Set a device's dependency map.
    pub fn set_map(&mut self, device: &str, map: DependencyMap) {
        self.maps.insert(device.to_string(), map);
    }

    pub fn incident(&self, id: &str) -> Option<&IncidentRecord> {
        self.incidents.get(id)
    }

    pub fn incident_mut(&mut self, id: &str) -> Option<&mut IncidentRecord> {
        self.dirty.insert(id.to_string());
        self.incidents.get_mut(id)
    }

    /// Incidents in memory: every open one and the recent closed ones.
    pub fn incidents(&self) -> impl Iterator<Item = &IncidentRecord> {
        self.incidents.values()
    }

    /// Would-haves in memory, oldest first.
    pub fn would_haves(&self) -> impl DoubleEndedIterator<Item = &StoredWouldHave> {
        self.would_haves.iter()
    }

    pub fn would_have(&self, id: &str) -> Option<&StoredWouldHave> {
        self.would_haves.iter().find(|w| w.plan.id == id)
    }

    pub fn marks(&self) -> &BTreeMap<String, Mark> {
        &self.marks
    }

    /// Store a mark (the newest per target wins).
    pub fn add_mark(&mut self, m: Mark) -> Result<(), String> {
        self.store.append_mark(&m)?;
        self.marks.insert(m.target.clone(), m);
        Ok(())
    }

    fn keep_would_have(&mut self, w: StoredWouldHave) {
        // past the file's cap, or on a write error, the in-memory copy
        // still serves; the count shows in the health view
        if !matches!(self.store.append_would_have(&w), Ok(true)) {
            self.unwritten_would_haves = self.unwritten_would_haves.saturating_add(1);
        }
        self.would_haves.push_back(w);
        while self.would_haves.len() > RECENT_WOULD_HAVES {
            self.would_haves.pop_front();
        }
    }

    /// Store a would-have a Tentacle sent (its own local rules).
    pub fn take_tentacle_plan(&mut self, plan: WouldHave, now_ms: i64) {
        if self.would_have(&plan.id).is_some() {
            return;
        }
        let w = StoredWouldHave {
            ns: self.cfg.ns.to_string(),
            origin: Origin::Tentacle,
            received_ms: now_ms,
            incident: None,
            evidence: Vec::new(),
            plan,
        };
        self.keep_would_have(w);
    }

    /// Set the mode of every would-have in memory. For tests: no playbook
    /// the starter pack ships runs in `enforce` or `ask`.
    #[doc(hidden)]
    pub fn set_would_have_modes(&mut self, mode: Mode) {
        for w in &mut self.would_haves {
            w.plan.mode = mode;
        }
    }

    /// Does this incident's playbook run for real (`enforce` or `ask`)? This
    /// no longer decides tickets: in warn mode none is opened either way.
    pub fn acting(&self, rec: &IncidentRecord) -> bool {
        rec.would_haves.iter().any(|id| {
            self.would_have(id)
                .is_some_and(|w| matches!(w.plan.mode, Mode::Enforce | Mode::Ask))
        })
    }

    /// Warn mode: record that Kora WOULD have opened a ticket, once per
    /// incident, as an `open_ticket` would-have with the subject she would
    /// have used. Nothing is written to FlynnOS.
    pub fn record_open_ticket(&mut self, rec: &IncidentRecord, subject: &str, now_ms: i64) {
        let id = hash::id("wh-ticket-", &[&rec.id]);
        if self.would_have(&id).is_some() {
            return;
        }
        let device = rec.devices.first().cloned().unwrap_or_default();
        let plan = WouldHave {
            v: WOULD_HAVE_V,
            id,
            device,
            playbook: "open_ticket".into(),
            mode: Mode::Warn,
            at_ms: now_ms,
            key: rec.fingerprint.clone(),
            urgency: rec.urgency,
            explain: format!("Warn mode: Kora would have opened a ticket: {subject}"),
            trigger: Evidence {
                fingerprint: rec.cause.fingerprint.clone(),
                source: Source::Metrics,
                template: None,
                message: rec.cause.message.clone(),
                time_ms: rec.last_ms,
                count: rec.count,
                unit: None,
                container: None,
            },
            preconditions: Vec::new(),
            actions: vec![Step {
                verb: "open_ticket".into(),
                args: Vec::new(),
            }],
            expected: format!("a ticket \"{subject}\" exists"),
            attempt: 1,
            escalated: false,
            blocked: Vec::new(),
            notes: Vec::new(),
        };
        let w = StoredWouldHave {
            ns: self.cfg.ns.to_string(),
            origin: Origin::Kora,
            received_ms: now_ms,
            incident: Some(rec.id.clone()),
            evidence: Self::evidence_of(rec),
            plan,
        };
        self.keep_would_have(w);
    }

    fn evidence_of(rec: &IncidentRecord) -> Vec<String> {
        rec.events
            .iter()
            .take(EVIDENCE_LINES)
            .map(|ie| {
                format!(
                    "{}x {}{}",
                    ie.count,
                    clean(&ie.message, 300),
                    ie.node
                        .as_deref()
                        .map(|n| format!(" [{n}]"))
                        .unwrap_or_default()
                )
            })
            .collect()
    }

    /// Run one event through the planner and the incident engine. `now_ms`
    /// is the planner's clock (receive time for real devices, the event's
    /// own time in a replay).
    pub fn process(&mut self, e: &Event, now_ms: i64) -> Outcome {
        let mut out = Outcome::default();
        let map = self.maps.get(&e.device).unwrap_or(&self.empty);
        let ctx = PlanContext {
            now_ms,
            roles: map.roles_for(e),
            units: self.units_of(&e.device, now_ms),
            // the answers the device's own Tentacle gave, while fresh
            checks: decode_checks(e.field(FIELD_CHECKS), now_ms),
            ..PlanContext::default()
        };
        let matching: Vec<String> = self
            .planner
            .matching(e, &ctx)
            .into_iter()
            .map(str::to_string)
            .collect();
        let planned = self.planner.plan(e, &ctx);
        // chatter is stored raw and goes no further
        if matching.is_empty() && e.severity < Severity::Error {
            return out;
        }
        let core = self.grouper.ingest(map, e).clone();
        let id = core.id.clone();
        let rec = self
            .incidents
            .entry(id.clone())
            .or_insert_with(|| IncidentRecord {
                id: id.clone(),
                fingerprint: format!("dev:{}:{}", e.device, core.cause.fingerprint),
                kind: IncidentKind::Events,
                devices: vec![e.device.clone()],
                title: String::new(),
                urgency: Urgency::Low,
                severity: core.severity,
                opened_ms: core.opened_ms,
                last_ms: core.last_ms,
                closed_ms: None,
                count: 0,
                cause: core.cause.clone(),
                events: Vec::new(),
                playbooks: Vec::new(),
                would_haves: Vec::new(),
                cross: None,
                ticket: None,
                alerted_ms: None,
            });
        rec.opened_ms = core.opened_ms;
        rec.last_ms = core.last_ms;
        rec.count = core.count;
        rec.severity = core.severity;
        rec.cause = core.cause.clone();
        rec.events = core.events.clone();
        rec.closed_ms = None;
        for p in &matching {
            if !rec.playbooks.contains(p) {
                rec.playbooks.push(p.clone());
            }
        }
        let mut urg = rec.urgency.max(sev_urgency(core.severity));
        for p in &planned.plans {
            urg = urg.max(p.urgency);
        }
        rec.urgency = urg;
        let cause = core.cause.suspect.as_deref().map_or_else(
            || clean(&core.cause.message, 120),
            |s| format!("{s} (suspected): {}", clean(&core.cause.message, 100)),
        );
        rec.title = format!("{}: {cause}", e.device);
        let evidence = Self::evidence_of(rec);
        for p in &planned.plans {
            rec.would_haves.push(p.id.clone());
        }
        out.touched.push(id.clone());
        self.dirty.insert(id.clone());
        for plan in planned.plans {
            out.plans.push(plan.id.clone());
            let w = StoredWouldHave {
                ns: self.cfg.ns.to_string(),
                origin: Origin::Kora,
                received_ms: now_ms,
                incident: Some(id.clone()),
                evidence: evidence.clone(),
                plan,
            };
            self.keep_would_have(w);
        }
        // the same problem on several devices at once
        for class in &matching {
            if let Some(x) = self.cross_note(class, &e.device, e.time_ms, e.severity) {
                if let Some(r) = self.incidents.get_mut(&id) {
                    r.cross = Some(x.clone());
                }
                if !out.touched.contains(&x) {
                    out.touched.push(x);
                }
            }
        }
        out
    }

    /// Note `class` (a playbook id) on `device` at `t`; returns the open
    /// cross-device incident it belongs to, if there is one now.
    fn cross_note(&mut self, class: &str, device: &str, t: i64, sev: Severity) -> Option<String> {
        let window = self.cfg.window_ms;
        let min = self.cfg.cross_min_devices.max(2);
        let track = self.cross.entry(class.to_string()).or_default();
        track.devices.insert(device.to_string(), t);
        let newest = track.devices.values().copied().max().unwrap_or(t);
        track.devices.retain(|_, last| newest - *last <= window);
        let n = track.devices.len();
        let devices: Vec<String> = track.devices.keys().cloned().collect();
        if let Some(x) = track.open.clone()
            && self.incidents.get(&x).is_some_and(IncidentRecord::is_open)
        {
            let (title, _) = cross_title(class, n.max(1));
            if let Some(r) = self.incidents.get_mut(&x) {
                for d in &devices {
                    if !r.devices.contains(d) {
                        r.devices.push(d.clone());
                    }
                }
                r.last_ms = r.last_ms.max(t);
                r.count = r.count.saturating_add(1);
                r.severity = r.severity.max(sev);
                r.urgency = r.urgency.max(cross_urgency(class, r.severity));
                r.title = cross_title(class, r.devices.len()).0;
                let _ = title;
            }
            self.dirty.insert(x.clone());
            return Some(x);
        }
        if n < min {
            return None;
        }
        let first = track.devices.values().copied().min().unwrap_or(t);
        let id = hash::id("xinc-", &[class, &first.to_string()]);
        let (title, suspect) = cross_title(class, n);
        let fp = format!("cross:{class}");
        let rec = IncidentRecord {
            id: id.clone(),
            fingerprint: fp.clone(),
            kind: IncidentKind::Cross,
            devices: devices.clone(),
            title: title.clone(),
            urgency: cross_urgency(class, sev),
            severity: sev,
            opened_ms: first,
            last_ms: t,
            closed_ms: None,
            count: n as u64,
            cause: Cause {
                fingerprint: fp,
                node: None,
                message: title,
                suspect,
            },
            events: Vec::new(),
            playbooks: vec![class.to_string()],
            would_haves: Vec::new(),
            cross: None,
            ticket: None,
            alerted_ms: None,
        };
        track.open = Some(id.clone());
        // the per-device incidents of this class join it
        for r in self.incidents.values_mut() {
            if r.kind == IncidentKind::Events
                && r.is_open()
                && r.playbooks.iter().any(|p| p == class)
                && r.devices.iter().any(|d| devices.contains(d))
            {
                r.cross = Some(id.clone());
                self.dirty.insert(r.id.clone());
            }
        }
        self.incidents.insert(id.clone(), rec);
        self.dirty.insert(id.clone());
        Some(id)
    }

    /// A device's Tentacle went quiet: open a silence incident (once) and
    /// plan with the heartbeat playbook. A sleepy device (a laptop that
    /// sleeps or leaves home) gets a high, not urgent, incident and no plan:
    /// its silence is a ticket only, and the heartbeat playbook is written
    /// for Linux boxes. Returns the incident id when one was opened now.
    pub fn open_silence(
        &mut self,
        device: &str,
        now_ms: i64,
        last_ms: i64,
        interval_ms: i64,
        sleepy: bool,
    ) -> Option<String> {
        if self.incidents.values().any(|r| {
            r.kind == IncidentKind::Silence && r.is_open() && r.devices.iter().any(|d| d == device)
        }) {
            return None;
        }
        let quiet_s = (now_ms.saturating_sub(last_ms).max(0) / 1000).to_string();
        let e = Event::new(
            device,
            Source::App,
            now_ms,
            Severity::Critical,
            SILENCE_MESSAGE,
        )
        .with_field("quiet_s", quiet_s.clone())
        .with_field("interval_s", (interval_ms / 1000).to_string());
        let ctx = PlanContext {
            now_ms,
            units: self.units_of(device, now_ms),
            windows: self
                .windows
                .iter()
                .filter(|w| w.device == device)
                .cloned()
                .collect(),
            ..PlanContext::default()
        };
        let (plans, held_until) = if sleepy {
            (Vec::new(), None)
        } else {
            let out = self.planner.plan(&e, &ctx);
            // planned work explains this silence: the incident is still
            // opened, the plan waits for the end of the window
            let until = out.suppressed.iter().find_map(|s| match s.reason {
                SuppressReason::Planned { .. } => ctx
                    .windows
                    .iter()
                    .filter(|w| w.active(now_ms) && w.explains(SILENCE_PLAYBOOK, &e))
                    .map(|w| w.end_ms)
                    .max(),
                _ => None,
            });
            (out.plans, until)
        };
        let id = hash::id("sinc-", &[device, &now_ms.to_string()]);
        if let Some(end) = held_until {
            self.held_silence
                .insert(device.to_string(), (id.clone(), end));
        }
        let quiet_min = now_ms.saturating_sub(last_ms).max(0) / 60_000;
        let title = if sleepy {
            format!(
                "{device}: not seen for {} days (a sleepy device)",
                quiet_min / (24 * 60)
            )
        } else {
            format!("{device}: Tentacle silent, no heartbeat for {quiet_min}m")
        };
        let mut rec = IncidentRecord {
            id: id.clone(),
            fingerprint: format!("silence:{device}"),
            kind: IncidentKind::Silence,
            devices: vec![device.to_string()],
            title: title.clone(),
            urgency: if sleepy {
                Urgency::High
            } else {
                Urgency::Urgent
            },
            severity: Severity::Critical,
            opened_ms: now_ms,
            last_ms: now_ms,
            closed_ms: None,
            count: 1,
            cause: Cause {
                fingerprint: e.fingerprint.clone(),
                node: None,
                message: title.clone(),
                suspect: None,
            },
            events: Vec::new(),
            playbooks: vec![SILENCE_PLAYBOOK.to_string()],
            would_haves: Vec::new(),
            cross: None,
            ticket: None,
            alerted_ms: None,
        };
        let evidence = vec![format!(
            "last heartbeat {quiet_s}s ago, every {}s expected",
            interval_ms / 1000
        )];
        for plan in plans {
            rec.would_haves.push(plan.id.clone());
            let w = StoredWouldHave {
                ns: self.cfg.ns.to_string(),
                origin: Origin::Kora,
                received_ms: now_ms,
                incident: Some(id.clone()),
                evidence: evidence.clone(),
                plan,
            };
            self.keep_would_have(w);
        }
        self.incidents.insert(id.clone(), rec);
        self.dirty.insert(id.clone());
        Some(id)
    }

    /// Kora's own trouble (for example the raw store over its daily cap):
    /// one incident under the fingerprint `kora:<what>`, opened unless one
    /// is open already. It is critical (so it gets a ticket) and not urgent
    /// (no phone alert), and closes once quiet for a window like any events
    /// incident. Returns the id when one was opened now.
    pub fn open_self(&mut self, what: &str, title: &str, now_ms: i64) -> Option<String> {
        let fingerprint = format!("kora:{what}");
        if self
            .incidents
            .values()
            .any(|r| r.fingerprint == fingerprint && r.is_open())
        {
            return None;
        }
        let id = hash::id("kinc-", &[&fingerprint, &now_ms.to_string()]);
        let rec = IncidentRecord {
            id: id.clone(),
            fingerprint: fingerprint.clone(),
            kind: IncidentKind::Events,
            devices: vec![SELF_DEVICE.to_string()],
            title: title.to_string(),
            urgency: Urgency::High,
            severity: Severity::Critical,
            opened_ms: now_ms,
            last_ms: now_ms,
            closed_ms: None,
            count: 1,
            cause: Cause {
                fingerprint,
                node: None,
                message: title.to_string(),
                suspect: Some("Kora on ARCADE".into()),
            },
            events: Vec::new(),
            playbooks: Vec::new(),
            would_haves: Vec::new(),
            cross: None,
            ticket: None,
            alerted_ms: None,
        };
        self.incidents.insert(id.clone(), rec);
        self.dirty.insert(id.clone());
        Some(id)
    }

    /// The device sent a heartbeat again: close its silence incident.
    pub fn close_silence(&mut self, device: &str, now_ms: i64) -> Option<String> {
        let id = self
            .incidents
            .values()
            .find(|r| {
                r.kind == IncidentKind::Silence
                    && r.is_open()
                    && r.devices.iter().any(|d| d == device)
            })?
            .id
            .clone();
        let fp =
            Event::new(device, Source::App, 0, Severity::Critical, SILENCE_MESSAGE).fingerprint;
        self.planner.resolved(SILENCE_PLAYBOOK, device, &fp);
        if let Some(r) = self.incidents.get_mut(&id) {
            r.closed_ms = Some(now_ms);
            r.last_ms = now_ms;
        }
        self.dirty.insert(id.clone());
        Some(id)
    }

    /// Close incidents that have been quiet for a whole window, and forget
    /// the planner's tries for their keys. Returns the closed ids.
    pub fn close_stale(&mut self, now_ms: i64) -> Vec<String> {
        let mut closed = Vec::new();
        for core in self.grouper.close_stale(now_ms) {
            if let Some(r) = self.incidents.get_mut(&core.id)
                && r.is_open()
            {
                r.closed_ms = Some(now_ms);
                closed.push(core.id.clone());
            }
        }
        let window = self.cfg.window_ms;
        for r in self.incidents.values_mut() {
            if r.kind == IncidentKind::Cross
                && r.is_open()
                && now_ms.saturating_sub(r.last_ms) > window
            {
                r.closed_ms = Some(now_ms);
                closed.push(r.id.clone());
            }
            // an events incident no grouper holds (after a restart) closes too
            if r.kind == IncidentKind::Events
                && r.is_open()
                && now_ms.saturating_sub(r.last_ms) > window
            {
                r.closed_ms = Some(now_ms);
                closed.push(r.id.clone());
            }
        }
        closed.sort();
        closed.dedup();
        for id in &closed {
            let keys: Vec<(String, String, String)> = self
                .would_haves
                .iter()
                .filter(|w| w.incident.as_deref() == Some(id.as_str()))
                .map(|w| {
                    (
                        w.plan.playbook.clone(),
                        w.plan.device.clone(),
                        w.plan.key.clone(),
                    )
                })
                .collect();
            for (pb, device, key) in keys {
                self.planner.resolved(&pb, &device, &key);
            }
            self.dirty.insert(id.clone());
        }
        // keep memory bounded: drop the oldest closed incidents
        let closed_ids: Vec<(i64, String)> = self
            .incidents
            .values()
            .filter(|r| !r.is_open())
            .map(|r| (r.closed_ms.unwrap_or(0), r.id.clone()))
            .collect();
        if closed_ids.len() > RECENT_CLOSED {
            let mut v = closed_ids;
            v.sort();
            let drop = v.len() - RECENT_CLOSED;
            for (_, id) in v.into_iter().take(drop) {
                if !self.dirty.contains(&id) {
                    self.incidents.remove(&id);
                }
            }
        }
        closed
    }

    /// Write changed incidents and the planner state.
    pub fn flush(&mut self) -> Result<(), String> {
        let ids: Vec<String> = std::mem::take(&mut self.dirty).into_iter().collect();
        let mut first_err = None;
        for id in ids {
            if let Some(r) = self.incidents.get(&id)
                && let Err(e) = self.store.append_incident(r)
            {
                first_err.get_or_insert(e);
            }
        }
        let saved = Saved {
            planner: Some(self.planner.state().clone()),
            units: self.units.clone(),
            held_silence: self.held_silence.clone(),
        };
        if let Err(e) = self.store.save_state(&saved) {
            first_err.get_or_insert(e);
        }
        first_err.map_or(Ok(()), Err)
    }
}

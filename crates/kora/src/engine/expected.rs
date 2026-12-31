//! What should be running and is not (FT-1374). The list is the device's
//! dependency map (`expect = "running"` or `"off"`); what is active comes in
//! the Tentacle's state report ([`kora_core::expect`]).
//!
//! An item expected running that is missing, not active or not installed in
//! every report over [`MISSING_MS`] gets one record-only `expected_missing`
//! row, counted
//! like a unit's other rows ([`rows`]), and its incident closes when a
//! report has it again. Kora changes nothing.
//!
//! Only reports judge, and only live ones: the timer starts again after a gap
//! in them, within [`BOOT_GRACE_S`] of a boot, during planned work (which
//! also closes nothing) and after an answer of "unknown".
//!
//! The timers are saved with the engine state ([`Kept`]), so a server that is
//! restarted often still sees ten minutes pass. After a restart a timer
//! carries on only through the next report, under the same gap limit:
//! nothing opens from saved state alone.

use super::*;
use kora_core::expect::{
    MAX_ACTIVE_UNITS, MAX_CONTAINERS, MAX_MOUNTS, MAX_ONESHOTS, PLAYBOOK, Section, StateReport,
    container_sent, mount_sent, unit_sent,
};
use kora_core::incident::{Expect, Expected, ItemKind};
use kora_core::planner::plan_key;

/// Missing this long, in every report, is worth a row.
pub(super) const MISSING_MS: i64 = 10 * 60 * 1000;
/// A device up for less than this is still starting.
const BOOT_GRACE_S: u64 = 10 * 60;
/// Reports further apart than this are not one run (they come every two
/// minutes, or with every heartbeat when that is slower).
const GAP_MS: i64 = 6 * 60 * 1000;
/// A unit's own row older than its last sighting running, by more than this,
/// is about an earlier outage.
const COVER_SLACK_MS: i64 = 60 * 1000;
/// A part of the reports unknown this long is said in health.
const BLIND_MS: i64 = 6 * 3600 * 1000;
/// An open item's record is written this often at most.
const SAVE_EVERY_MS: i64 = 3600 * 1000;
/// With no sighting of it running, a unit's own row this recent speaks for
/// the outage.
const COVER_RECENT_MS: i64 = 48 * 3600 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Running,
    Missing,
    /// It cannot be told.
    Unknown,
    NotInstalled,
    OneShot,
    /// Expected off: never judged.
    Off,
}

#[derive(Debug, Clone)]
struct Item {
    status: Status,
    missing_since: Option<i64>,
    /// The last report that had it running.
    present_ms: Option<i64>,
}

impl Default for Item {
    fn default() -> Item {
        Item {
            status: Status::Unknown,
            missing_since: None,
            present_ms: None,
        }
    }
}

/// What the reports of one device have said. [`Kept`] of it is saved.
#[derive(Debug, Default)]
pub(super) struct Watch {
    at_ms: i64,
    gap_ms: i64,
    items: BTreeMap<(ItemKind, String), Item>,
    /// Since when each part the map needs has been unknown.
    unknown_since: BTreeMap<ItemKind, i64>,
    /// The parts that had more than a report carries.
    over: BTreeSet<ItemKind>,
    /// Likewise the unit files.
    installed_over: bool,
}

/// What is saved of a [`Watch`]: the last report's time, the parts that are
/// unknown and since when, and each item's timer and last sighting.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Kept {
    at_ms: i64,
    gap_ms: i64,
    #[serde(default)]
    since: BTreeMap<String, i64>,
    #[serde(default)]
    items: Vec<KeptItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KeptItem {
    kind: String,
    name: String,
    #[serde(default)]
    missing_since: Option<i64>,
    #[serde(default)]
    present_ms: Option<i64>,
}

const KINDS: [ItemKind; 3] = [ItemKind::Unit, ItemKind::Container, ItemKind::Mount];

fn kind_of(s: &str) -> Option<ItemKind> {
    KINDS.into_iter().find(|k| k.as_str() == s)
}

impl Watch {
    pub(super) fn kept(&self) -> Option<Kept> {
        let items: Vec<KeptItem> = self
            .items
            .iter()
            .filter(|(_, i)| i.missing_since.is_some() || i.present_ms.is_some())
            .map(|((kind, name), i)| KeptItem {
                kind: kind.as_str().to_string(),
                name: name.clone(),
                missing_since: i.missing_since,
                present_ms: i.present_ms,
            })
            .collect();
        (!self.unknown_since.is_empty() || !items.is_empty()).then(|| Kept {
            at_ms: self.at_ms,
            gap_ms: self.gap_ms,
            since: self
                .unknown_since
                .iter()
                .map(|(k, t)| (k.as_str().to_string(), *t))
                .collect(),
            items,
        })
    }

    /// The statuses are unknown until the next report.
    pub(super) fn restored(kept: Kept) -> Watch {
        Watch {
            at_ms: kept.at_ms,
            gap_ms: kept.gap_ms,
            unknown_since: kept
                .since
                .iter()
                .filter_map(|(k, t)| kind_of(k).map(|k| (k, *t)))
                .collect(),
            items: kept
                .items
                .into_iter()
                .filter_map(|i| {
                    let item = Item {
                        status: Status::Unknown,
                        missing_since: i.missing_since,
                        present_ms: i.present_ms,
                    };
                    kind_of(&i.kind).map(|k| ((k, i.name), item))
                })
                .collect(),
            ..Watch::default()
        }
    }
}

/// What taking a report did.
#[derive(Debug, Default)]
pub struct StateTaken {
    /// Incidents opened.
    pub touched: Vec<String>,
    /// Lines for the server's log, each said once.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Read,
    /// Unreadable, or not reported at all.
    Unknown,
    /// More than a report carries.
    Over,
}

fn part<T>(section: Option<&Section<T>>, max: usize) -> Part {
    match section {
        Some(s) if s.too_many(max) => Part::Over,
        Some(s) if s.items.is_some() => Part::Read,
        _ => Part::Unknown,
    }
}

fn many(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Unit => "units",
        ItemKind::Container => "containers",
        ItemKind::Mount => "mounts",
    }
}

/// "unit x.service", "container gluetun", "mount /mnt/media".
fn item_text(kind: ItemKind, name: &str) -> String {
    format!("{} {name}", kind.as_str())
}

fn fingerprint(device: &str, kind: ItemKind, name: &str) -> String {
    format!(
        "{}{device}:{PLAYBOOK}:{}:{name}",
        condition::PREFIX,
        kind.as_str()
    )
}

/// Is this the incident of an expected item?
pub(super) fn is_expected(rec_fingerprint: &str) -> bool {
    rec_fingerprint.starts_with(condition::PREFIX)
        && rec_fingerprint
            .split(':')
            .nth(2)
            .is_some_and(|c| c == PLAYBOOK)
}

/// `a@x.service` is installed as the template `a@.service`.
fn template_of(unit: &str) -> Option<String> {
    let (prefix, rest) = unit.split_once('@')?;
    let (_, suffix) = rest.rsplit_once('.')?;
    Some(format!("{prefix}@.{suffix}"))
}

/// The expected items a Tentacle would not send by their names.
pub(super) fn unsent(expected: Vec<Expected>) -> Vec<(ItemKind, String)> {
    kora_core::scrub::on_short_seat(move || {
        let mut scrubber = kora_core::Scrubber::default();
        expected
            .into_iter()
            .filter(|x| match x.kind {
                ItemKind::Unit => !unit_sent(&mut scrubber, &x.name),
                ItemKind::Container => !container_sent(&mut scrubber, &x.name),
                ItemKind::Mount => !mount_sent(&mut scrubber, &x.name),
            })
            .map(|x| (x.kind, x.name))
            .collect()
    })
}

impl Engine {
    /// Take the state report of `device`'s own heartbeat. A report that is
    /// not `live` (it waited before it was sent) judges nothing.
    #[allow(clippy::too_many_arguments)]
    pub fn take_state_report(
        &mut self,
        device: &str,
        report: &StateReport,
        uptime_s: u64,
        interval_ms: i64,
        live: bool,
        now_ms: i64,
    ) -> StateTaken {
        let mut out = StateTaken::default();
        match &report.installed {
            Some(i) => self.installed.apply(device, i, now_ms),
            None => self.installed.forget(device),
        }
        if !live {
            return out;
        }
        self.note_active_units(device, report, now_ms);
        // a map that is missing or refused judges nothing and closes nothing
        let Some(expected) = self.maps.get(device).map(DependencyMap::expected) else {
            return out;
        };
        self.close_unlisted(device, &expected, now_ms);
        let mut watch = self.watch.remove(device).unwrap_or_default();
        if expected.is_empty() {
            return out;
        }
        watch.gap_ms = GAP_MS.max(interval_ms.saturating_mul(5) / 2);
        if !(0..=watch.gap_ms).contains(&now_ms.saturating_sub(watch.at_ms)) {
            for i in watch.items.values_mut() {
                i.missing_since = None;
            }
            watch.unknown_since.clear();
        }
        watch.at_ms = now_ms;
        self.note_parts(device, &expected, report, &mut watch, &mut out, now_ms);
        let held = self
            .windows
            .iter()
            .any(|w| w.device == device && w.active(now_ms));
        for x in &expected {
            let status = self.judge(device, x, report, now_ms);
            let mut item = watch
                .items
                .remove(&(x.kind, x.name.clone()))
                .unwrap_or_default();
            item.status = status;
            let what = item_text(x.kind, &x.name);
            match status {
                Status::OneShot => self.say_once(
                    &mut out,
                    format!(
                        "kora: {device}: {what} is a one-shot service, not watched (expect its timer instead)"
                    ),
                ),
                Status::NotInstalled => self.say_once(
                    &mut out,
                    format!("kora: {device}: {what} is not installed on this device"),
                ),
                _ => {}
            }
            if held {
                item.missing_since = None;
            } else {
                match status {
                    Status::Running => {
                        item.present_ms = Some(now_ms);
                        item.missing_since = None;
                        self.close_expected(&fingerprint(device, x.kind, &x.name), now_ms);
                    }
                    Status::Missing | Status::NotInstalled if uptime_s >= BOOT_GRACE_S => {
                        let since = *item.missing_since.get_or_insert(now_ms);
                        let fp = fingerprint(device, x.kind, &x.name);
                        if let Some(id) = self.open_of(&fp) {
                            // still so: its row was seen now
                            self.count_rows(&id, 0, now_ms);
                            if let Some(r) = self.incidents.get_mut(&id) {
                                // written once an hour, not at every report
                                let due = r.last_ms / SAVE_EVERY_MS != now_ms / SAVE_EVERY_MS;
                                r.last_ms = now_ms;
                                if due {
                                    self.dirty.insert(id);
                                }
                            }
                        } else if now_ms.saturating_sub(since) >= MISSING_MS
                            && !self.covered(device, x, item.present_ms, now_ms)
                        {
                            let installed = status != Status::NotInstalled;
                            out.touched
                                .push(self.open_expected(device, x, installed, since, now_ms));
                        }
                    }
                    Status::OneShot => {
                        item.missing_since = None;
                        self.close_expected(&fingerprint(device, x.kind, &x.name), now_ms);
                    }
                    _ => item.missing_since = None,
                }
            }
            watch.items.insert((x.kind, x.name.clone()), item);
        }
        // only what the map still names
        watch
            .items
            .retain(|(k, n), _| expected.iter().any(|x| x.kind == *k && x.name == *n));
        self.watch.insert(device.to_string(), watch);
        out
    }

    /// Which parts of the report that the list needs could not be had.
    fn note_parts(
        &mut self,
        device: &str,
        expected: &[Expected],
        report: &StateReport,
        watch: &mut Watch,
        out: &mut StateTaken,
        now_ms: i64,
    ) {
        watch.over.clear();
        watch.installed_over = false;
        for kind in [ItemKind::Unit, ItemKind::Container, ItemKind::Mount] {
            if !expected
                .iter()
                .any(|x| x.kind == kind && x.expect == Expect::Running)
            {
                watch.unknown_since.remove(&kind);
                continue;
            }
            let had = match kind {
                ItemKind::Unit if report.oneshot.len() > MAX_ONESHOTS => Part::Over,
                ItemKind::Unit => part(report.units.as_ref(), MAX_ACTIVE_UNITS),
                ItemKind::Container => part(report.containers.as_ref(), MAX_CONTAINERS),
                ItemKind::Mount => part(report.mounts.as_ref(), MAX_MOUNTS),
            };
            if had == Part::Read {
                watch.unknown_since.remove(&kind);
            } else {
                watch.unknown_since.entry(kind).or_insert(now_ms);
            }
            if had == Part::Over {
                watch.over.insert(kind);
                self.say_once(
                    out,
                    format!(
                        "kora: {device}: too many {} in its state report, so they are unknown",
                        many(kind)
                    ),
                );
            }
            if kind == ItemKind::Unit && report.installed_over {
                watch.installed_over = true;
                self.say_once(
                    out,
                    format!(
                        "kora: {device}: too many unit files to send, so what is installed is unknown"
                    ),
                );
            }
        }
    }

    fn say_once(&mut self, out: &mut StateTaken, line: String) {
        if self.said.insert(line.clone()) {
            out.notes.push(line);
        }
    }

    fn judge(&self, device: &str, x: &Expected, report: &StateReport, now_ms: i64) -> Status {
        if x.expect == Expect::Off {
            return Status::Off;
        }
        // a name the Tentacle would not send is never called missing
        let unsent = self
            .unsent
            .get(device)
            .is_some_and(|u| u.iter().any(|(k, n)| *k == x.kind && *n == x.name));
        let has = |found: bool| {
            if found {
                Status::Running
            } else {
                Status::Missing
            }
        };
        match x.kind {
            ItemKind::Unit => {
                if unsent {
                    return Status::Unknown;
                }
                if report.oneshot.contains(&x.name) {
                    return Status::OneShot;
                }
                let Some(active) = report.units.as_ref().and_then(|s| s.read(MAX_ACTIVE_UNITS))
                else {
                    return Status::Unknown;
                };
                if active.contains(&x.name) {
                    return Status::Running;
                }
                match self.installed.units(device, now_ms) {
                    Units::Known(files) => {
                        if files.contains(&x.name)
                            || template_of(&x.name).is_some_and(|t| files.contains(&t))
                        {
                            Status::Missing
                        } else {
                            Status::NotInstalled
                        }
                    }
                    // a loaded unit exists; of any other nothing is known
                    Units::Unknown | Units::Unchecked => match self.units_of(device, now_ms) {
                        Units::Known(loaded) if loaded.contains(&x.name) => Status::Missing,
                        _ => Status::Unknown,
                    },
                }
            }
            ItemKind::Container => {
                let list = report
                    .containers
                    .as_ref()
                    .and_then(|s| s.read(MAX_CONTAINERS));
                match list {
                    Some(list) if !unsent => has(list
                        .iter()
                        .any(|c| c.name == x.name && c.state == "running")),
                    _ => Status::Unknown,
                }
            }
            ItemKind::Mount => {
                let list = report.mounts.as_ref().and_then(|s| s.read(MAX_MOUNTS));
                match list {
                    Some(list) if !unsent => has(list.contains(&x.name)),
                    _ => Status::Unknown,
                }
            }
        }
    }

    fn open_of(&self, fp: &str) -> Option<String> {
        self.incidents
            .values()
            .find(|r| r.is_open() && r.fingerprint == fp)
            .map(|r| r.id.clone())
    }

    /// The item is back (or is no longer watched): close its incident. Its
    /// row counts its quiet from now.
    fn close_expected(&mut self, fp: &str, now_ms: i64) {
        let Some(id) = self.open_of(fp) else {
            return;
        };
        self.count_rows(&id, 0, now_ms);
        if let Some(r) = self.incidents.get_mut(&id) {
            r.closed_ms = Some(now_ms);
            r.last_ms = now_ms;
        }
        self.dirty.insert(id);
    }

    /// At start: close the items of every device whose map no longer expects
    /// them, or has no map, and forget the timers of a device with no map.
    /// `kept`: devices whose map file is there and was refused, which closes
    /// and forgets nothing.
    pub fn close_dropped_expected(&mut self, kept: &BTreeSet<String>, now_ms: i64) {
        // no report of such a device would ever drop them (FT-1880)
        self.watch
            .retain(|d, _| self.maps.contains_key(d) || kept.contains(d));
        let devices: BTreeSet<String> = self
            .incidents
            .values()
            .filter(|r| r.is_open() && is_expected(&r.fingerprint))
            .flat_map(|r| r.devices.iter().cloned())
            .filter(|d| !kept.contains(d))
            .collect();
        for device in devices {
            let expected = self
                .maps
                .get(&device)
                .map(DependencyMap::expected)
                .unwrap_or_default();
            self.close_unlisted(&device, &expected, now_ms);
        }
    }

    /// Close what the map no longer expects running.
    fn close_unlisted(&mut self, device: &str, expected: &[Expected], now_ms: i64) {
        let listed: BTreeSet<String> = expected
            .iter()
            .filter(|x| x.expect == Expect::Running)
            .map(|x| fingerprint(device, x.kind, &x.name))
            .collect();
        let gone: Vec<String> = self
            .incidents
            .values()
            .filter(|r| {
                r.is_open()
                    && is_expected(&r.fingerprint)
                    && r.devices.iter().any(|d| d == device)
                    && !listed.contains(&r.fingerprint)
            })
            .map(|r| r.fingerprint.clone())
            .collect();
        for fp in gone {
            self.close_expected(&fp, now_ms);
        }
    }

    /// Does the unit's or container's own row already say this outage
    /// (`unit_failed`, `container_died`...)?
    fn covered(&self, device: &str, x: &Expected, present_ms: Option<i64>, now_ms: i64) -> bool {
        let key = match x.kind {
            ItemKind::Unit => unit_key(device, Some(&x.name), None, None),
            ItemKind::Container => unit_key(device, None, None, Some(&x.name)),
            ItemKind::Mount => None,
        };
        let Some(key) = key else {
            return false;
        };
        // one older than the last sighting running is about an earlier outage
        let from = present_ms.map_or(now_ms - COVER_RECENT_MS, |t| t - COVER_SLACK_MS);
        let others = || UNIT_PLAYBOOKS.iter().filter(|p| **p != PLAYBOOK);
        let row = others()
            .flat_map(|p| [false, true].map(|gone| rows::row_key(p, gone, &key)))
            .filter_map(|k| self.rows.get(&k))
            .any(|r| r.last_ms >= from);
        row || self.incidents.values().any(|r| {
            ((present_ms.is_none() && r.is_open()) || r.last_ms >= from)
                && r.kind == IncidentKind::Events
                && !is_expected(&r.fingerprint)
                && r.devices.iter().any(|d| d == device)
                && r.playbooks.iter().any(|p| others().any(|o| o == p))
                && self.own_problem(r) == key
        })
    }

    fn open_expected(
        &mut self,
        device: &str,
        x: &Expected,
        installed: bool,
        since: i64,
        now_ms: i64,
    ) -> String {
        let fp = fingerprint(device, x.kind, &x.name);
        let why = x
            .why
            .as_deref()
            .map(|w| format!(" (the map says: {w})"))
            .unwrap_or_default();
        let what = item_text(x.kind, &x.name);
        let state = if installed {
            "is not running"
        } else {
            "is not installed on this device"
        };
        let message = if installed {
            format!("{what} has not been running in any report for 10 minutes{why}")
        } else {
            format!("{what} {state}: not running in any report for 10 minutes{why}")
        };
        let message = clean(&message, 300);
        let mut e = Event::new(
            device,
            Source::App,
            now_ms,
            Severity::Warning,
            message.clone(),
        )
        .with_field(FIELD_EXPECTED, "missing")
        .with_field("item", what.clone());
        e = match x.kind {
            ItemKind::Unit => e.with_unit(x.name.clone()),
            ItemKind::Container => e.with_container(x.name.clone()),
            ItemKind::Mount => e,
        };
        // every outage is planned: the ten minutes are the cooldown
        let keys: Vec<String> = self
            .planner
            .playbooks()
            .iter()
            .filter(|p| p.id == PLAYBOOK)
            .map(|p| plan_key(p, &e))
            .collect();
        for key in keys {
            self.planner.resolved(PLAYBOOK, device, &key);
        }
        let ctx = PlanContext {
            now_ms,
            units: self.units_of(device, now_ms),
            ..PlanContext::default()
        };
        let mut plans = self.planner.plan(&e, &ctx).plans;
        plans.retain(|p| p.playbook == PLAYBOOK);
        // the same item again carries on its record
        let old = self
            .incidents
            .values()
            .filter(|r| !r.is_open() && r.fingerprint == fp)
            .max_by(|a, b| a.closed_ms.cmp(&b.closed_ms).then(a.id.cmp(&b.id)))
            .cloned();
        let id = old.as_ref().map_or_else(
            || hash::id("cinc-", &[&fp, &now_ms.to_string()]),
            |r| r.id.clone(),
        );
        let urgency = plans
            .iter()
            .map(|p| p.urgency)
            .fold(Urgency::Normal, Ord::max);
        let mut rec = IncidentRecord {
            id: id.clone(),
            fingerprint: fp,
            kind: IncidentKind::Events,
            devices: vec![device.to_string()],
            title: clean(&format!("{device}: {what} {state}"), 150),
            urgency,
            severity: Severity::Warning,
            opened_ms: now_ms,
            last_ms: now_ms,
            closed_ms: None,
            count: old.as_ref().map_or(1, |r| r.count.saturating_add(1)),
            cause: Cause {
                fingerprint: e.fingerprint.clone(),
                node: None,
                message: message.clone(),
                suspect: None,
            },
            events: vec![IncidentEvent {
                fingerprint: e.fingerprint.clone(),
                node: None,
                first_ms: since,
                last_ms: now_ms,
                count: 1,
                message,
            }],
            playbooks: vec![PLAYBOOK.to_string()],
            would_haves: old
                .as_ref()
                .map(|r| r.would_haves.clone())
                .unwrap_or_default(),
            cross: None,
            ticket: old.as_ref().and_then(|r| r.ticket.clone()),
            alerted_ms: old.as_ref().and_then(|r| r.alerted_ms),
            reopens: old.as_ref().map_or(0, |r| r.reopens),
            returned_ms: old
                .as_ref()
                .map(|r| r.returned_ms.clone())
                .unwrap_or_default(),
            unheard: Default::default(),
            units: e
                .unit
                .iter()
                .map(|u| (e.fingerprint.clone(), u.clone()))
                .collect(),
        };
        if old.is_some() {
            rec.came_back(now_ms);
        }
        let evidence = vec![format!(
            "not running in any report since {} UTC",
            crate::utc_time(since)
        )];
        self.incidents.insert(id.clone(), rec);
        self.dirty.insert(id.clone());
        for plan in plans {
            let w = StoredWouldHave {
                ns: self.cfg.ns.to_string(),
                on_row: false,
                on_row_of: None,
                seen: None,
                job_notes: Vec::new(),
                origin: Origin::Kora,
                received_ms: now_ms,
                before_ms: None,
                before_at_ms: None,
                incident: Some(id.clone()),
                evidence: evidence.clone(),
                plan,
            };
            let row = self.keep_plan(w, None);
            self.list_plan(&id, row);
        }
        id
    }

    /// What `get @kora/health` says about a device's list; `None` when its
    /// map expects nothing.
    pub fn expected_health(&self, device: &str, now_ms: i64) -> Option<serde_json::Value> {
        let expected = self.maps.get(device)?.expected();
        if expected.is_empty() {
            return None;
        }
        let watch = self
            .watch
            .get(device)
            .filter(|w| (0..=w.gap_ms).contains(&now_ms.saturating_sub(w.at_ms)));
        let (mut listed, mut off, mut running, mut missing, mut unknown) = (0, 0, 0, 0, 0);
        let (mut not_installed, mut one_shot) = (Vec::new(), Vec::new());
        for x in &expected {
            if x.expect == Expect::Off {
                off += 1;
                continue;
            }
            listed += 1;
            let status = watch
                .and_then(|w| w.items.get(&(x.kind, x.name.clone())))
                .map_or(Status::Unknown, |i| i.status);
            match status {
                Status::Running => running += 1,
                Status::Missing => missing += 1,
                Status::NotInstalled => not_installed.push(clean(&x.name, 128)),
                Status::OneShot => one_shot.push(clean(&x.name, 128)),
                Status::Unknown | Status::Off => unknown += 1,
            }
        }
        let mut notes = Vec::new();
        if let Some(w) = watch {
            for (kind, since) in &w.unknown_since {
                if w.over.contains(kind) {
                    notes.push(format!("unknown: too many {}", many(*kind)));
                } else if now_ms.saturating_sub(*since) >= BLIND_MS {
                    notes.push(format!(
                        "{} have been unknown for 6 hours or more: nothing listed there is being watched",
                        many(*kind)
                    ));
                }
            }
            if w.installed_over {
                notes.push("unknown: too many unit files to say what is installed".to_string());
            }
        }
        Some(serde_json::json!({
            "notes": notes,
            "expected": listed,
            "running": running,
            "missing": missing,
            "off": off,
            "unknown": unknown,
            "not_installed": not_installed,
            "one_shot_ignored": one_shot,
        }))
    }
}

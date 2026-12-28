//! One row per failing unit (FT-1864): for the playbooks about a unit or a
//! container ([`UNIT_PLAYBOOKS`]), a repeat counts on the row already there,
//! while the problem is open. A new row comes when the problem was really
//! over (no incident of it open and nothing seen of it for
//! [`PROBLEM_QUIET_MS`]) or the urgency went up. For a unit playbook that only
//! records, two quiet days are enough, as after an ask. Every other playbook
//! keeps a row per plan: a second login or a new sudo user is never an old row.
//!
//! Only Kora's own plans start and count on rows: she knows the unit's scope
//! (a user's `x.service` is not the system's). The device's copy of an event
//! counted here is dropped; any other copy of it is stored as sent.
//!
//! Only what is stored changes: the planner has already run. A later try or
//! the escalation (FT-1372) is said on the row that is there. A row that
//! starts to ask for a person takes the escalation's time and urgency and is
//! listed first again. A scored row is not changed, so an escalation then
//! gets its own. A device's own request for a person is dropped only when the
//! row already asks for one.
//!
//! Every plan in `enforce` or `ask`, any plan while tickets are on, and every
//! one in the lab, is kept as a row of its own.
//!
//! Rows stored before this version are not taken over: a stored plan says no
//! scope. A unit still failing gets one new row, once.

use std::collections::HashMap;

use super::problems::unit_key;
use super::*;
use crate::score::pair_key;

/// Most rows remembered; the one unseen longest goes first.
const MAX_ROWS: usize = 2000;
/// Most incidents and folded events kept for a row (the newest).
const MAX_KEPT: usize = 64;
/// Most planner tries kept for repeats.
const MAX_FOLDED: usize = 4000;

/// A planner key an incident used with no row of its own: (incident,
/// playbook, device, key), forgotten when the incident closes. Held apart
/// from the rows, so a row replaced or dropped takes none with it.
pub(super) type Folded = (String, String, String, String);

/// The row of one failing unit.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Row {
    /// Its would-have.
    #[serde(default)]
    pub(super) wh: String,
    #[serde(default)]
    pub(super) count: u64,
    #[serde(default)]
    pub(super) last_ms: i64,
    #[serde(default)]
    pub(super) urgency: Option<Urgency>,
    #[serde(default)]
    pub(super) incidents: Vec<String>,
    /// A refused sudo's row ([`sudo`]): the programs it names.
    #[serde(default)]
    pub(super) programs: Vec<String>,
    /// And whether they are Caddy's certificate one.
    #[serde(default)]
    pub(super) caddy: sudo::CaddyTee,
    /// [`pair_key`]s of sightings counted here without a row, so the
    /// device's copy of one is not listed either.
    #[serde(default)]
    counted: Vec<String>,
}

fn keep_newest<T: PartialEq>(list: &mut Vec<T>, item: T, most: usize) {
    list.retain(|x| *x != item);
    list.push(item);
    let over = list.len().saturating_sub(most);
    list.drain(..over);
}

/// The row of `playbook` for a unit. A record that the unit was already fine
/// (`gone`) is its own row, never the row of a unit that is failing.
pub(super) fn row_key(playbook: &str, gone: bool, unit: &str) -> String {
    format!("{playbook}|{}|{unit}", u8::from(gone))
}

fn plan_row(p: &WouldHave, scope: Option<&str>) -> Option<String> {
    // an expected item is a row by itself (a mount has no unit to name it)
    if p.playbook == kora_core::expect::PLAYBOOK {
        let item = format!("{}|{}", p.device, p.key);
        return Some(row_key(&p.playbook, false, &item));
    }
    let t = &p.trigger;
    let unit = unit_key(&p.device, t.unit.as_deref(), scope, t.container.as_deref())?;
    let gone = p
        .preconditions
        .iter()
        .any(|c| c.outcome == CheckOutcome::Failed);
    Some(row_key(&p.playbook, gone, &unit))
}

impl Engine {
    /// Is Kora opening tickets? Then every row is kept.
    pub fn set_tickets_live(&mut self, on: bool) {
        self.tickets_live = on;
    }

    fn folds(&self, p: &WouldHave) -> bool {
        self.cfg.ns == crate::model::REAL
            && !self.tickets_live
            && p.mode == Mode::Warn
            && UNIT_PLAYBOOKS.contains(&p.playbook.as_str())
    }

    /// The row of `key`, while its problem is not over.
    pub(super) fn open_row(&self, key: &str, incident: Option<&str>, now_ms: i64) -> Option<&Row> {
        let row = self.rows.get(key)?;
        let w = self.would_have(&row.wh)?;
        // an ask for a person ends the episode: after a long enough quiet,
        // what comes next is new. A unit's record has nothing to ask about
        // by count, so the quiet alone ends it (FT-1872)
        let counting = UNIT_PLAYBOOKS.contains(&w.plan.playbook.as_str());
        let quiet = self.episode_quiet_ms(&w.plan.playbook, counting);
        let ends = w.plan.escalated || (counting && self.record_only(&w.plan.playbook));
        if ends && now_ms.saturating_sub(row.last_ms) > quiet {
            return None;
        }
        let others = || {
            row.incidents
                .iter()
                .filter(|i| Some(i.as_str()) != incident)
                .filter_map(|i| self.incidents.get(i))
        };
        let still_open = others().any(IncidentRecord::is_open);
        let last = others()
            .filter_map(|r| r.closed_ms)
            .fold(row.last_ms, i64::max);
        (still_open || now_ms.saturating_sub(last) <= PROBLEM_QUIET_MS).then_some(row)
    }

    fn stored(&self, pair: &str, origin: Origin) -> bool {
        self.would_haves
            .iter()
            .any(|w| w.origin == origin && pair_key(w) == pair)
    }

    fn new_row(&mut self, key: String, w: &StoredWouldHave) {
        // a replaced row's sightings still have their device copies coming
        let counted = self.rows.remove(&key).map_or_else(Vec::new, |r| {
            self.retire(&r);
            r.counted
        });
        let row = Row {
            wh: w.plan.id.clone(),
            count: 1,
            last_ms: w.received_ms,
            urgency: Some(w.plan.urgency),
            incidents: w.incident.iter().cloned().collect(),
            counted,
            ..Row::default()
        };
        self.insert_row(key, row);
    }

    /// The row of a new report of a refused sudo.
    pub(super) fn new_sudo_row(
        &mut self,
        key: String,
        plan: &WouldHave,
        incident: &str,
        programs: Vec<String>,
        caddy: sudo::CaddyTee,
    ) {
        let row = Row {
            wh: plan.id.clone(),
            count: 1,
            last_ms: plan.at_ms,
            urgency: Some(plan.urgency),
            incidents: vec![incident.to_string()],
            programs,
            caddy,
            ..Row::default()
        };
        self.insert_row(key, row);
    }

    /// A row is about to lose its would-have: write on it how often, and
    /// when last, it was seen (FT-1873).
    pub(super) fn keep_seen(&mut self, wh: &str, count: u64, last_ms: i64) {
        let Some(mut w) = self.would_have(wh).cloned() else {
            return;
        };
        let seen = Some((count, last_ms));
        if w.seen == seen || (count <= 1 && last_ms <= w.received_ms) {
            return;
        }
        w.seen = seen;
        self.replace_would_have(w);
    }

    /// A row is going: write what it saw on its would-have, and keep the
    /// incidents counted on it, so that their returns stay with it.
    fn retire(&mut self, row: &Row) {
        self.keep_seen(&row.wh, row.count, row.last_ms);
        if row.incidents.is_empty() {
            return;
        }
        let kept = self.past_rows.entry(row.wh.clone()).or_default();
        for i in &row.incidents {
            keep_newest(kept, i.clone(), MAX_KEPT);
        }
    }

    fn insert_row(&mut self, key: String, row: Row) {
        if let Some(old) = self.rows.insert(key, row) {
            self.retire(&old);
        }
        while self.rows.len() > MAX_ROWS {
            let Some(oldest) = self
                .rows
                .iter()
                .min_by_key(|(_, r)| r.last_ms)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(old) = self.rows.remove(&oldest) {
                self.retire(&old);
            }
        }
    }

    /// Store a plan, or count it on the open row of its unit. Gives the id of
    /// the would-have that stands for it.
    pub(super) fn keep_plan(&mut self, w: StoredWouldHave, scope: Option<&str>) -> String {
        let id = w.plan.id.clone();
        if !self.folds(&w.plan) {
            self.keep_would_have(w);
            return id;
        }
        let pair = pair_key(&w);
        // a device's copy says no scope, so it never picks a row
        if w.origin == Origin::Tentacle {
            if w.plan.escalated {
                self.device_asks(w, pair);
            } else if !self.rows.values().any(|r| r.counted.contains(&pair)) {
                self.keep_would_have(w);
            }
            return id;
        }
        let Some(key) = plan_row(&w.plan, scope) else {
            self.keep_would_have(w);
            return id;
        };
        // the device's copy came first: a row's first sighting is listed and
        // pairs with it
        let pairs = self.stored(&pair, Origin::Tentacle) && !self.stored(&pair, Origin::Kora);
        let now_ms = w.received_ms;
        let open = self
            .open_row(&key, w.incident.as_deref(), now_ms)
            .filter(|r| w.plan.escalated || r.urgency.is_some_and(|u| w.plan.urgency <= u))
            .map(|r| r.wh.clone())
            .filter(|wh| !w.plan.escalated || self.mark_history(wh).is_empty());
        // a later one whose device copy came first counts too, and that
        // copy is taken off the list (FT-1872)
        let count_it = open
            .as_deref()
            .is_some_and(|row| !pairs || self.take_off_copy(&pair, row));
        match open {
            Some(row) if count_it => {
                if let Some(r) = self.rows.get_mut(&key) {
                    r.count = r.count.saturating_add(1);
                    r.last_ms = r.last_ms.max(now_ms);
                    keep_newest(&mut r.counted, pair, MAX_KEPT);
                    if let Some(i) = w.incident {
                        keep_newest(&mut r.incidents, i.clone(), MAX_KEPT);
                        let p = w.plan.clone();
                        keep_newest(
                            &mut self.folded,
                            (i, p.playbook, p.device, p.key),
                            MAX_FOLDED,
                        );
                    }
                }
                self.say_on_row(&row, &w.plan, now_ms);
                let t = &w.plan.trigger;
                self.note_repeat(&row, &w.plan.device, t.unit.as_deref(), t.time_ms);
                row
            }
            open => {
                if open.is_none() {
                    self.new_row(key, &w);
                } else if w.plan.escalated
                    && let Some(old) = self.rows.get(&key).cloned()
                {
                    // the row is the one that asks
                    self.retire(&old);
                    if let Some(r) = self.rows.get_mut(&key) {
                        r.wh.clone_from(&id);
                        r.urgency = r.urgency.max(Some(w.plan.urgency));
                    }
                }
                self.keep_would_have(w);
                id
            }
        }
    }

    /// The device's copy of a sighting just counted on a row was stored
    /// before Kora had its line: take it off the list. One that asks for a
    /// person, or was scored, stays.
    fn take_off_copy(&mut self, pair: &str, row: &str) -> bool {
        let copy = self
            .would_haves
            .iter()
            .find(|w| {
                w.origin == Origin::Tentacle
                    && !w.on_row
                    && !w.plan.escalated
                    && pair_key(w) == pair
                    && self.mark_history(&w.plan.id).is_empty()
            })
            .cloned();
        let Some(mut w) = copy else {
            return false;
        };
        w.on_row = true;
        w.on_row_of = Some(row.to_string());
        self.replace_would_have(w);
        true
    }

    /// The row that counted the sighting `pair` ([`pair_key`]).
    pub(crate) fn row_holding(&self, pair: &str) -> Option<&str> {
        self.rows
            .values()
            .find(|r| r.counted.iter().any(|c| c == pair))
            .map(|r| r.wh.as_str())
    }

    /// A device's own plan asks for a person. It is dropped only when Kora's
    /// row for the problem already does; else that row is raised, or one is
    /// made when there is none or it was scored.
    fn device_asks(&mut self, mut w: StoredWouldHave, pair: String) {
        // the row it raises or makes is dated by this server's clock, and
        // says what Kora's own ask says
        w.plan.at_ms = w.received_ms;
        tries::say_tries(&mut w.plan);
        let counted = self
            .rows
            .iter()
            .find(|(_, r)| r.counted.contains(&pair))
            .map(|(k, _)| k.clone());
        // Kora's own plan for the same event, listed with this one
        let own = self
            .would_haves
            .iter()
            .find(|o| o.origin == Origin::Kora && pair_key(o) == pair)
            .map(|o| o.plan.id.clone());
        let key = counted.clone().or_else(|| {
            let own = own.as_ref()?;
            self.rows
                .iter()
                .find(|(_, r)| r.wh == *own)
                .map(|(k, _)| k.clone())
        });
        // a plan says no scope, so a unit's name alone never picks a row: the
        // ask for a line Kora neither counted nor planned is listed by itself
        let Some(key) = key else {
            self.keep_would_have(w);
            return;
        };
        let row = self
            .open_row(&key, None, w.received_ms)
            .and_then(|r| self.would_have(&r.wh))
            .map(|o| (o.plan.id.clone(), o.plan.escalated));
        match row {
            Some((_, true)) => {}
            Some((wh, false)) if self.mark_history(&wh).is_empty() => {
                self.say_on_row(&wh, &w.plan, w.received_ms);
                if let Some(r) = self.rows.get_mut(&key) {
                    r.last_ms = r.last_ms.max(w.received_ms);
                    keep_newest(&mut r.counted, pair, MAX_KEPT);
                }
            }
            _ => {
                self.new_row(key, &w);
                self.keep_would_have(w);
                return;
            }
        }
        // the row asks; this copy is kept only to be listed with Kora's plan
        // of the same event, where that one asks too
        if own
            .and_then(|id| self.would_have(&id))
            .is_some_and(|o| o.plan.escalated)
        {
            self.keep_would_have(w);
        }
    }

    /// A later try, or the escalation, is said on the row that is there (same
    /// id). A scored row is left as scored. A row that starts to ask for a
    /// person is new again: the escalation's time and urgency, listed first.
    fn say_on_row(&mut self, row: &str, plan: &WouldHave, now_ms: i64) {
        let Some(mut w) = self.would_have(row).cloned() else {
            return;
        };
        let asks = plan.escalated && !w.plan.escalated;
        let later = asks || (!w.plan.escalated && plan.attempt > w.plan.attempt);
        if !later || !self.mark_history(row).is_empty() {
            return;
        }
        w.plan.attempt = plan.attempt;
        w.plan.escalated = plan.escalated;
        w.plan.explain.clone_from(&plan.explain);
        w.plan.expected.clone_from(&plan.expected);
        w.plan.actions.clone_from(&plan.actions);
        w.plan.preconditions.clone_from(&plan.preconditions);
        w.plan.blocked.clone_from(&plan.blocked);
        w.plan.notes.clone_from(&plan.notes);
        if !asks {
            self.replace_would_have(w);
            return;
        }
        w.before_at_ms = Some(w.plan.at_ms);
        w.plan.at_ms = plan.at_ms;
        w.plan.urgency = w.plan.urgency.max(plan.urgency);
        w.before_ms = Some(w.received_ms);
        w.received_ms = now_ms;
        if let Some(r) = self.rows.values_mut().find(|r| r.wh == row) {
            r.urgency = r.urgency.max(Some(w.plan.urgency));
        }
        self.would_haves.retain(|o| o.plan.id != row);
        self.keep_would_have(w);
    }

    /// A line of a unit the planner made nothing for (its cooldown, or it has
    /// escalated): the problem is still seen.
    pub(super) fn count_suppressed(
        &mut self,
        e: &Event,
        suppressed: &[Suppressed],
        incident: Option<&str>,
        now_ms: i64,
    ) {
        let Some(unit) = unit_key(
            &e.device,
            e.unit.as_deref(),
            e.field("unit_scope"),
            e.container.as_deref(),
        ) else {
            return;
        };
        for s in suppressed {
            if !matches!(
                s.reason,
                SuppressReason::Cooldown { .. }
                    | SuppressReason::Escalated
                    | SuppressReason::Repeat
            ) || !UNIT_PLAYBOOKS.contains(&s.playbook.as_str())
            {
                continue;
            }
            let key = row_key(&s.playbook, false, &unit);
            if self.open_row(&key, incident, now_ms).is_none() {
                continue;
            }
            let pair = format!(
                "{}|{}|{}|{}",
                e.device, s.playbook, e.fingerprint, e.time_ms
            );
            let mut row = None;
            if let Some(r) = self.rows.get_mut(&key) {
                r.count = r.count.saturating_add(1);
                r.last_ms = r.last_ms.max(now_ms);
                keep_newest(&mut r.counted, pair.clone(), MAX_KEPT);
                if let Some(i) = incident {
                    keep_newest(&mut r.incidents, i.to_string(), MAX_KEPT);
                }
                row = Some(r.wh.clone());
            }
            if let Some(row) = row {
                self.note_repeat(&row, &e.device, e.unit.as_deref(), e.time_ms);
                if !self.stored(&pair, Origin::Kora) {
                    self.take_off_copy(&pair, &row);
                }
            }
        }
    }

    /// An incident that only counts (no output of its own) was said again.
    pub(super) fn count_rows(&mut self, incident: &str, n: u64, now_ms: i64) {
        for r in self.rows.values_mut() {
            if r.incidents.iter().any(|i| i == incident) {
                r.count = r.count.saturating_add(n);
                r.last_ms = r.last_ms.max(now_ms);
            }
        }
    }

    /// The planner keys a closing incident used that no row lists.
    pub(super) fn folded_tries(&mut self, incident: &str) -> Vec<(String, String, String)> {
        let (done, left): (Vec<_>, Vec<_>) = std::mem::take(&mut self.folded)
            .into_iter()
            .partition(|t| t.0 == incident);
        self.folded = left;
        done.into_iter().map(|t| (t.1, t.2, t.3)).collect()
    }

    /// The incidents counted on each row, by its would-have, besides the
    /// one the would-have names: a unit's row (also one since replaced) and
    /// a problem's.
    pub(crate) fn counted_incidents(&self) -> HashMap<&str, Vec<&str>> {
        let mut out: HashMap<&str, Vec<&str>> = HashMap::new();
        for r in self.rows.values() {
            out.entry(r.wh.as_str())
                .or_default()
                .extend(r.incidents.iter().map(String::as_str));
        }
        for (wh, incidents) in &self.past_rows {
            out.entry(wh.as_str())
                .or_default()
                .extend(incidents.iter().map(String::as_str));
        }
        for (wh, incidents) in self.problems.iter().filter_map(|p| p.counted_on_row()) {
            out.entry(wh)
                .or_default()
                .extend(incidents.iter().map(String::as_str));
        }
        out
    }

    /// How often, and when last, the problem of a suggestion was seen.
    pub fn seen_of(&self, would_have: &str) -> Option<(u64, i64)> {
        if let Some(p) = self.problem_of(would_have) {
            return Some((p.count, p.last_ms));
        }
        self.rows
            .values()
            .find(|r| r.wh == would_have)
            .map(|r| (r.count, r.last_ms))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level};

    const T0: i64 = 1_800_000_000_000;
    const DAY: i64 = 86_400_000;

    struct Dir;

    impl DeviceDirectory for Dir {
        fn device(&self, _: &str) -> Option<DeviceInfo> {
            None
        }
    }

    #[test]
    fn a_replaced_row_keeps_the_returns_of_the_incidents_counted_on_it() {
        let dir = std::env::temp_dir().join(format!("kora-rows-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = KoraConfig {
            enabled: true,
            ..KoraConfig::default()
        };
        let log: crate::Log = Arc::new(|_: Level, _: &str| {});
        let day = Arc::new(crate::store::utc_day);
        let kora = Kora::open(cfg, &dir, Arc::new(Dir), day, log, T0).unwrap();
        kora.with_real_mut(|e| {
            let line = Event::new(
                "DV-4",
                Source::Systemd,
                T0,
                Severity::Error,
                "nightly-report.service: Failed with result 'exit-code'.",
            )
            .with_unit("nightly-report.service");
            e.process(&line, T0);
            let (key, row) = e
                .rows
                .iter()
                .next()
                .map(|(k, r)| (k.clone(), r.wh.clone()))
                .expect("a row");
            // another incident counted on it, which came back
            if let Some(r) = e.rows.get_mut(&key) {
                r.incidents.push("cinc-other".into());
            }
            e.returns.insert("cinc-other".into(), vec![T0 + 1000]);
            let mut next = e.would_have(&row).cloned().expect("its would-have");
            next.plan.id = "wh-next".into();
            next.received_ms = T0 + 3 * DAY;
            e.new_row(key, &next);
            e.keep_would_have(next);
            let (groups, _) = crate::score::groups(e);
            let occ = crate::score::occurrences(e, &groups);
            assert_eq!(occ[row.as_str()].since(), Some(T0 + 1000));
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_row_taken_over_by_an_escalation_counts_no_return_twice() {
        let dir = std::env::temp_dir().join(format!("kora-rows-esc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = KoraConfig {
            enabled: true,
            ..KoraConfig::default()
        };
        let log: crate::Log = Arc::new(|_: Level, _: &str| {});
        let day = Arc::new(crate::store::utc_day);
        let kora = Kora::open(cfg, &dir, Arc::new(Dir), day, log, T0).unwrap();
        kora.with_real_mut(|e| {
            let line = Event::new(
                "DV-4",
                Source::Systemd,
                T0,
                Severity::Error,
                "nightly-report.service: Failed with result 'exit-code'.",
            )
            .with_unit("nightly-report.service");
            e.process(&line, T0);
            let (key, row) = e
                .rows
                .iter()
                .next()
                .map(|(k, r)| (k.clone(), r.wh.clone()))
                .expect("a row");
            if let Some(r) = e.rows.get_mut(&key) {
                r.incidents.push("cinc-other".into());
            }
            // the device's copy of the ask is here first and asks too, so
            // Kora's ask is a would-have of its own that takes the row over
            let mut ask = e.would_have(&row).cloned().expect("its would-have");
            ask.plan.id = "wh-ask".into();
            ask.plan.escalated = true;
            ask.plan.trigger.time_ms = T0 + DAY;
            ask.received_ms = T0 + DAY;
            let mut copy = ask.clone();
            copy.plan.id = "wh-copy".into();
            copy.origin = Origin::Tentacle;
            e.keep_would_have(copy);
            assert_eq!(e.keep_plan(ask, None), "wh-ask");
            assert_eq!(e.rows[&key].wh, "wh-ask");
            let folded = e.counted_incidents();
            for wh in [row.as_str(), "wh-ask"] {
                assert!(folded[wh].contains(&"cinc-other"), "{folded:?}");
            }
            drop(folded);
            // one return before the ask, one after: each on one row only
            e.returns
                .insert("cinc-other".into(), vec![T0 + 1000, T0 + 2 * DAY]);
            let (groups, _) = crate::score::groups(e);
            let occ = crate::score::occurrences(e, &groups);
            assert_eq!(occ[row.as_str()].since(), Some(T0 + 1000));
            assert_eq!(occ["wh-ask"].since(), Some(T0 + 2 * DAY));
            let listed: Vec<_> = groups
                .iter()
                .filter(|g| g.ids.contains(&"wh-ask"))
                .collect();
            assert_eq!(listed.len(), 1);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! One playbook suggestion per problem (FT-1864), the rule of [`problems`]
//! for the playbooks' own rows: while a problem is open its row counts up and
//! no new row is made. A new row comes when the problem was really over (no
//! incident of it open and nothing seen of it for [`PROBLEM_QUIET_MS`]) or
//! the urgency went up.
//!
//! Only what is stored changes. The planner has already run, so cooldowns,
//! tries and escalation are as before. Act mode keeps every row: an `enforce`
//! or `ask` plan is never folded, nor any plan while tickets are on, and the
//! lab keeps every row too.

use super::*;
use crate::score::pair_key;

/// Most rows remembered; the one unseen longest goes first.
const MAX_ROWS: usize = 2000;
/// Most incidents, folded events and tries kept for a row (the newest).
const MAX_KEPT: usize = 64;

/// The row of one problem.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Row {
    /// Its would-have.
    #[serde(default)]
    wh: String,
    #[serde(default)]
    count: u64,
    #[serde(default)]
    last_ms: i64,
    /// When the planner last planned for it.
    #[serde(default)]
    plan_ms: i64,
    #[serde(default)]
    urgency: Option<Urgency>,
    #[serde(default)]
    incidents: Vec<String>,
    /// [`pair_key`]s of sightings counted here without a row, so the
    /// device's copy of one is not counted again.
    #[serde(default)]
    counted: Vec<String>,
    /// Planner keys used by incidents that have no row of their own:
    /// (incident, playbook, device, key), forgotten when it closes.
    #[serde(default)]
    tries: Vec<(String, String, String, String)>,
}

fn keep_newest<T: PartialEq>(list: &mut Vec<T>, item: T) {
    list.retain(|x| *x != item);
    list.push(item);
    let over = list.len().saturating_sub(MAX_KEPT);
    list.drain(..over);
}

/// The problem a plan's row is about. A record that the problem was already
/// gone is its own row, never the row of a problem that is there.
fn row_key(p: &WouldHave, scope: Option<&str>) -> String {
    let gone = p
        .preconditions
        .iter()
        .any(|c| c.outcome == CheckOutcome::Failed);
    format!(
        "{}|{}|{}",
        p.playbook,
        u8::from(gone),
        problems::plan_problem(p, scope)
    )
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
            && p.playbook != "open_ticket"
            && p.playbook != crate::model::NOTE_PLAYBOOK
    }

    /// The row of `key`, while its problem is not over.
    fn open_row(&self, key: &str, incident: Option<&str>, now_ms: i64) -> Option<&Row> {
        let row = self.rows.get(key)?;
        self.would_have(&row.wh)?;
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
        let row = Row {
            wh: w.plan.id.clone(),
            count: 1,
            last_ms: w.received_ms,
            plan_ms: w.plan.at_ms,
            urgency: Some(w.plan.urgency),
            incidents: w.incident.iter().cloned().collect(),
            ..Row::default()
        };
        self.rows.insert(key, row);
        while self.rows.len() > MAX_ROWS {
            let Some(oldest) = self
                .rows
                .iter()
                .min_by_key(|(_, r)| r.last_ms)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.rows.remove(&oldest);
        }
    }

    /// Store a plan, or count it on the open row of its problem. Gives the id
    /// of the would-have that stands for it.
    pub(super) fn keep_plan(&mut self, w: StoredWouldHave, scope: Option<&str>) -> String {
        let id = w.plan.id.clone();
        if !self.folds(&w.plan) {
            self.keep_would_have(w);
            return id;
        }
        let key = row_key(&w.plan, scope);
        let pair = pair_key(&w);
        let device = w.origin == Origin::Tentacle;
        let other = if device {
            Origin::Kora
        } else {
            Origin::Tentacle
        };
        // the other side's copy of the same event is stored: this one pairs
        // with it and makes no new row
        let pairs = self.stored(&pair, other) && !self.stored(&pair, w.origin);
        if device && pairs {
            self.keep_would_have(w);
            return id;
        }
        if device
            && self
                .rows
                .get(&key)
                .is_some_and(|r| r.counted.contains(&pair))
        {
            return id;
        }
        let now_ms = w.received_ms;
        let open = self
            .open_row(&key, w.incident.as_deref(), now_ms)
            .filter(|r| r.urgency.is_some_and(|u| w.plan.urgency <= u))
            .map(|r| r.wh.clone());
        match (open, pairs) {
            (Some(row), false) => {
                if let Some(r) = self.rows.get_mut(&key) {
                    r.count = r.count.saturating_add(1);
                    r.last_ms = r.last_ms.max(now_ms);
                    r.plan_ms = r.plan_ms.max(w.plan.at_ms);
                    keep_newest(&mut r.counted, pair);
                    if let Some(i) = w.incident {
                        keep_newest(&mut r.incidents, i.clone());
                        keep_newest(
                            &mut r.tries,
                            (i, w.plan.playbook, w.plan.device, w.plan.key),
                        );
                    }
                }
                row
            }
            (open, _) => {
                if open.is_some() {
                    // Kora's copy of a row the device started: now hers
                    if let Some(r) = self.rows.get_mut(&key) {
                        r.wh.clone_from(&id);
                        if let Some(i) = &w.incident {
                            keep_newest(&mut r.incidents, i.clone());
                        }
                    }
                } else {
                    self.new_row(key, &w);
                }
                self.keep_would_have(w);
                id
            }
        }
    }

    /// A matching line the planner made nothing for (its cooldown, or it
    /// has escalated): the problem is still seen.
    pub(super) fn count_suppressed(
        &mut self,
        e: &Event,
        suppressed: &[Suppressed],
        incident: Option<&str>,
        now_ms: i64,
    ) {
        for s in suppressed {
            if !matches!(
                s.reason,
                SuppressReason::Cooldown { .. } | SuppressReason::Escalated
            ) {
                continue;
            }
            let pair = format!(
                "{}|{}|{}|{}",
                e.device, s.playbook, e.fingerprint, e.time_ms
            );
            let unit = UNIT_PLAYBOOKS
                .contains(&s.playbook.as_str())
                .then(|| {
                    problems::unit_key(
                        &e.device,
                        e.unit.as_deref(),
                        e.field("unit_scope"),
                        e.container.as_deref(),
                    )
                })
                .flatten();
            let problem = unit.unwrap_or_else(|| match condition::standing_of(e) {
                Some((pb, subject)) => format!("{}{}:{pb}:{subject}", condition::PREFIX, e.device),
                None => format!("{}|{}|{}", e.device, s.playbook, s.key),
            });
            let key = format!("{}|0|{problem}", s.playbook);
            if self.open_row(&key, incident, now_ms).is_none() {
                continue;
            }
            if let Some(r) = self.rows.get_mut(&key) {
                r.count = r.count.saturating_add(1);
                r.last_ms = r.last_ms.max(now_ms);
                keep_newest(&mut r.counted, pair);
                if let Some(i) = incident {
                    keep_newest(&mut r.incidents, i.to_string());
                }
            }
        }
    }

    /// An incident that only counts (a condition's reminder) was said again.
    pub(super) fn count_rows(&mut self, incident: &str, n: u64, now_ms: i64) {
        for r in self.rows.values_mut() {
            if r.incidents.iter().any(|i| i == incident) {
                r.count = r.count.saturating_add(n);
                r.last_ms = r.last_ms.max(now_ms);
            }
        }
    }

    /// A standing line Kora had already planned for was said as a new
    /// incident: count it on that suggestion's row.
    pub(super) fn count_on_row(&mut self, would_have: &str, incident: &str, now_ms: i64) {
        if let Some(r) = self.rows.values_mut().find(|r| r.wh == would_have) {
            r.count = r.count.saturating_add(1);
            r.last_ms = r.last_ms.max(now_ms);
            keep_newest(&mut r.incidents, incident.to_string());
        }
    }

    /// The planner keys an incident used that are counted on another's row.
    pub(super) fn folded_tries(&self, incident: &str) -> Vec<(String, String, String)> {
        self.rows
            .values()
            .flat_map(|r| &r.tries)
            .filter(|t| t.0 == incident)
            .map(|t| (t.1.clone(), t.2.clone(), t.3.clone()))
            .collect()
    }

    /// When the planner last planned for this row, its repeats included.
    pub(super) fn planned_at(&self, w: &StoredWouldHave) -> i64 {
        self.rows
            .values()
            .filter(|r| r.wh == w.plan.id)
            .fold(w.plan.at_ms, |t, r| t.max(r.plan_ms))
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

    /// The first start of this version: the rows on disk are the rows of
    /// their problems.
    pub(super) fn seed_rows(&mut self) {
        let mut rows: Vec<StoredWouldHave> = self
            .would_haves
            .iter()
            .filter(|w| self.folds(&w.plan))
            .cloned()
            .collect();
        // Kora's copy of an event is the row people see: it goes last
        rows.sort_by_key(|w| w.origin == Origin::Kora);
        for w in rows {
            self.new_row(row_key(&w.plan, None), &w);
        }
    }
}

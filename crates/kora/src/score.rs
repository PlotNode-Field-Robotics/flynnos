//! The warn-mode scorecard (design v2 section 5): every would-have can be
//! marked **agreed** (a person or Claude later did the same fix), **wrong**
//! (it would have acted but should not have) or **noise** (nobody needed
//! it); **missed** records a problem Kora had no plan for, with or without
//! an incident behind it. A daily summary is computed from the would-haves
//! and the newest mark of each, per home time zone day, and feeds the
//! two-week review (FT-789).
//!
//! FT-1363, so an agent can score her and the proof means something:
//!
//! * **Who marked.** A Portal mark is Flynn's. An agent's mark (through the
//!   MCP `plan`/`apply` ops `kora_score` and `kora_miss`) is stored with the
//!   agent name and door the connection came through, as [`Who::Agent`]. It
//!   is shown and counted apart, Flynn's mark on the same row always wins,
//!   and every mark stays in `marks.jsonl` (a correction keeps its history).
//! * **A key is used once (FT-1877).** A plan id is a random number, so no
//!   restart hands the same one out again, and the keys already applied are
//!   kept in `score_keys.json`: the same key with the same plan answers the
//!   first result again, with another plan it is refused, also after a
//!   restart. The kernel asks too ([`Kora::score_key_used`]), so an item
//!   write cannot take such a key, one of a cut-off apply included. The
//!   limit (FT-1880): only the last 1000 keys applied are kept, and none
//!   from before the file was added; a forgotten key is accepted again,
//!   with a different plan too, and by an item write (unless the apply left
//!   its comment in the ledger).
//! * **Once per event.** The device and Kora each store a plan for the same
//!   event. They are paired by device, playbook, the triggering event's
//!   fingerprint and its own time (never by text alone) and count once.
//! * **Each occurrence apart (FT-1402).** An incident that comes back is a
//!   new occurrence: a `missed` record names the incident and which time it
//!   was, so two returns are two records and one return marked twice is one.
//!   A suggestion's row is scored the same way: each return that has no row
//!   of its own is one more occurrence of the row, scored and counted beside
//!   the earlier ones, which keep their marks. Within one occurrence Flynn's
//!   mark wins; a mark never reaches another occurrence.
//! * **No notes.** A new log line (`new_template`) is a note, not a
//!   suggestion: on real devices it is no longer stored and the old rows
//!   are left out of every count.
//! * **Proof is evidence, never permission.** Enough proof is at least
//!   [`PROOF_AGREED`] agreed, no wrong, over [`PROOF_DAYS`] days, per
//!   playbook and device. Turning an action on stays the owner's decision
//!   (RL-55); nothing here reads a mark to act.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Mutex;

use kora_core::hash;
use ring::rand::SecureRandom;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::engine::Engine;
use crate::model::{
    IncidentRecord, MAX_NOTE, MISS_PREFIX, Mark, NOTE_PLAYBOOK, Origin, REAL, StoredWouldHave,
    Verdict, Who,
};
use crate::store::{DAY_MS, parse_day};
use crate::{DayFn, Inner, Kora, lock, utc_time};

/// The longest `by` name kept.
pub const MAX_BY: usize = 64;
/// Enough proof, part one: agreed marks at least this many.
pub const PROOF_AGREED: u64 = 10;
/// Enough proof, part two: between the first and the last agreed row at
/// least this many days.
pub const PROOF_DAYS: i64 = 14;
/// Enough proof, part three: the agreed rows fall on at least this many
/// different days, so one burst plus one late row is not 14 days.
pub const PROOF_SPREAD_DAYS: usize = 3;
/// One op, and one whole plan, covers at most this many rows.
const MAX_ROWS: usize = 500;
/// What one agent may write in 24 hours: marks, and missed records.
const MAX_MARKS_PER_AGENT_DAY: u64 = 2000;
const MAX_MISSES_PER_AGENT_DAY: u64 = 50;
/// Ops in one plan.
const MAX_OPS: usize = 20;
/// How long a plan lives.
const PLAN_TTL_MS: i64 = 15 * 60_000;
/// Plans waiting, and finished keys remembered.
const MAX_PLANS: usize = 50;
const MAX_DONE: usize = 1000;
/// Where the finished keys are kept, in Kora's folder.
const KEYS_FILE: &str = "score_keys.json";
/// A [`KEYS_FILE`] that could not be read, moved aside.
pub(crate) const KEYS_BAD_FILE: &str = "score_keys.json.bad";

// ---------------------------------------------------------------- pairing

/// One suggestion as people see it: the Kora copy (or, when only the device
/// has one, the device's), with the ids of every copy of the same event.
pub struct Group<'a> {
    pub head: &'a StoredWouldHave,
    /// The head's id first, then the paired copy's.
    pub ids: Vec<&'a str>,
}

/// What pairing found.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Pairing {
    /// Rows counted (notes left out).
    pub rows: u64,
    /// Device copies merged into a Kora copy.
    pub merged: u64,
    /// Kora rows with no device copy (silence, tickets, her own plans).
    pub kora_only: u64,
    /// Device rows no Kora row matched: they stay as their own row.
    pub tentacle_only: u64,
    /// Old `new_template` rows left out.
    pub notes_left_out: u64,
}

/// The note of a copy that is not merged with the other one of its event:
/// only the device's asks for a person.
pub(crate) const APART: &str = "kept apart: only one copy of this event asks for a person";

/// The key two copies of one event share: the device, the playbook, the
/// triggering event's fingerprint and the event's own time. The attempt and
/// the id differ between the copies (each side counts its own).
pub fn pair_key(w: &StoredWouldHave) -> String {
    let p = &w.plan;
    format!(
        "{}|{}|{}|{}",
        p.device, p.playbook, p.trigger.fingerprint, p.trigger.time_ms
    )
}

/// Every counted suggestion of `eng`, oldest first, one per event.
pub fn groups(eng: &Engine) -> (Vec<Group<'_>>, Pairing) {
    let skip_notes = eng.cfg.ns == REAL;
    let mut pairing = Pairing::default();
    let mut rows: Vec<&StoredWouldHave> = Vec::new();
    for w in eng.would_haves() {
        if w.on_row {
            continue;
        }
        if skip_notes && w.plan.playbook == NOTE_PLAYBOOK {
            pairing.notes_left_out += 1;
        } else {
            rows.push(w);
        }
    }
    pairing.rows = rows.len() as u64;
    // (position of the first copy, the group, has a device copy)
    let mut gs: Vec<(usize, Group<'_>, bool)> = Vec::new();
    let mut by_key: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, &w) in rows.iter().enumerate() {
        if w.origin == Origin::Kora {
            by_key.entry(pair_key(w)).or_default().push(gs.len());
            gs.push((
                i,
                Group {
                    head: w,
                    ids: vec![w.plan.id.as_str()],
                },
                false,
            ));
        }
    }
    for (i, &w) in rows.iter().enumerate() {
        if w.origin != Origin::Tentacle {
            continue;
        }
        let apart = |w: &StoredWouldHave| w.plan.notes.iter().any(|n| n == APART);
        let free = by_key.get(&pair_key(w)).and_then(|v| {
            v.iter()
                .copied()
                .find(|gi| !gs[*gi].2 && !apart(gs[*gi].1.head) && !apart(w))
        });
        match free {
            Some(gi) => {
                gs[gi].1.ids.push(w.plan.id.as_str());
                gs[gi].2 = true;
                pairing.merged += 1;
            }
            None => {
                gs.push((
                    i,
                    Group {
                        head: w,
                        ids: vec![w.plan.id.as_str()],
                    },
                    true,
                ));
                pairing.tentacle_only += 1;
            }
        }
    }
    pairing.kora_only = gs
        .iter()
        .filter(|(_, g, has_dev)| g.head.origin == Origin::Kora && !*has_dev)
        .count() as u64;
    gs.sort_by_key(|(i, _, _)| *i);
    (gs.into_iter().map(|(_, g, _)| g).collect(), pairing)
}

/// The mark that counts among those of one occurrence of a suggestion,
/// oldest first: Flynn's newest mark if there is one (it wins over every
/// agent). Else an agent's `wrong` that stands: nobody else can wash it out.
/// A `wrong` is only retired by Flynn, or by the same agent in the same
/// session marking the row again (with a note). Else the newest agent mark.
fn counting<'a>(all: &[&'a Mark]) -> Option<&'a Mark> {
    if let Some(f) = all.iter().rev().find(|m| m.who == Who::Flynn) {
        return Some(f);
    }
    for (i, m) in all.iter().enumerate() {
        if m.verdict == Verdict::Wrong
            && !all[i + 1..]
                .iter()
                .any(|l| l.by == m.by && l.session == m.session)
        {
            return Some(m);
        }
    }
    all.last().copied()
}

// ------------------------------------------------------------- occurrences

/// One occurrence of a suggestion's row.
pub(crate) struct Occurrence<'a> {
    /// The return that started it; None for the first.
    pub since: Option<i64>,
    /// The mark that counts for it.
    pub mark: Option<&'a Mark>,
}

impl Occurrence<'_> {
    /// What names it, in a row and in a mark: the return's time, 0 for the
    /// first.
    pub fn value(&self) -> i64 {
        self.since.unwrap_or(0)
    }
}

/// A row's scored occurrences, oldest first, and last the one it is in now,
/// scored or not.
pub(crate) struct Occurrences<'a> {
    list: Vec<Occurrence<'a>>,
    /// Returns since the last scored occurrence, when the current one is not
    /// scored; 0 otherwise.
    pub back: u32,
}

impl<'a> Occurrences<'a> {
    pub fn all(&self) -> &[Occurrence<'a>] {
        &self.list
    }

    /// The mark of the occurrence it is in now.
    pub fn current(&self) -> Option<&'a Mark> {
        self.list.last().and_then(|o| o.mark)
    }

    /// The return that started the occurrence it is in now.
    pub fn since(&self) -> Option<i64> {
        self.list.last().and_then(|o| o.since)
    }

    /// The mark of the occurrence `of` (as [`Occurrence::value`] names it);
    /// the outer None: the row has no such occurrence.
    pub fn at(&self, of: i64) -> Option<Option<&'a Mark>> {
        self.list.iter().find(|o| o.value() == of).map(|o| o.mark)
    }

    pub fn scored(&self) -> bool {
        self.list.iter().any(|o| o.mark.is_some())
    }
}

/// The occurrences of every row, by the head's id.
///
/// A return of a row's incident belongs to the row that was the newest of
/// that incident and playbook when it came: a return that got a row of its
/// own is that row, not an occurrence of the older one. Which occurrence a
/// mark is of is written on it; one that says none is of the latest return
/// known from before it was made, else of the first. The scored ones come
/// from the marks alone, so none goes away when the engine forgets a return
/// or an incident.
pub(crate) fn occurrences<'a>(
    eng: &'a Engine,
    gs: &[Group<'a>],
) -> HashMap<&'a str, Occurrences<'a>> {
    let folded = eng.counted_incidents();
    let incidents_of = |w: &'a StoredWouldHave| {
        let mut ids: Vec<&'a str> = w.incident.as_deref().into_iter().collect();
        ids.extend(folded.get(w.plan.id.as_str()).into_iter().flatten());
        ids.sort_unstable();
        ids.dedup();
        ids
    };
    // when each row of an incident and playbook was received
    let mut rows: HashMap<(&str, &str), BTreeSet<i64>> = HashMap::new();
    for g in gs {
        let w = g.head;
        for i in incidents_of(w) {
            rows.entry((i, w.plan.playbook.as_str()))
                .or_default()
                .insert(w.received_ms);
        }
    }
    let mut out = HashMap::new();
    for g in gs {
        let w = g.head;
        let mut returns: Vec<i64> = Vec::new();
        for i in incidents_of(w) {
            let next = rows
                .get(&(i, w.plan.playbook.as_str()))
                .and_then(|at| at.range(w.received_ms.saturating_add(1)..).next().copied());
            returns.extend(
                eng.returns_of(i)
                    .into_iter()
                    .filter(|t| *t > w.received_ms && next.is_none_or(|n| *t < n)),
            );
        }
        returns.sort_unstable();
        returns.dedup();
        let mut marks: Vec<&Mark> = g.ids.iter().flat_map(|id| eng.mark_history(id)).collect();
        marks.sort_by_key(|m| m.at_ms);
        let mut by: BTreeMap<Option<i64>, Vec<&Mark>> = BTreeMap::new();
        for m in marks {
            let of = match m.of_return_ms {
                Some(0) => None,
                Some(t) => Some(t),
                None => returns.iter().rev().find(|t| **t <= m.at_ms).copied(),
            };
            by.entry(of).or_default().push(m);
        }
        let marked = by.keys().next_back().copied();
        let now = returns.last().copied().max(marked.flatten());
        let mut list: Vec<Occurrence<'a>> = by
            .into_iter()
            .map(|(since, ms)| Occurrence {
                since,
                mark: counting(&ms),
            })
            .collect();
        let mut back = 0;
        if marked != Some(now) {
            list.push(Occurrence {
                since: now,
                mark: None,
            });
            if let Some(last) = marked {
                let n = returns.iter().filter(|t| Some(**t) > last).count();
                back = u32::try_from(n).unwrap_or(u32::MAX);
            }
        }
        out.insert(w.plan.id.as_str(), Occurrences { list, back });
    }
    out
}

/// Does `m`, stored under an id of `inc`, speak of the occurrence `inc` is
/// in now? A mark stored before occurrences were named does, unless a return
/// was recorded after it was made.
fn of_this_occurrence(m: &Mark, inc: &IncidentRecord) -> bool {
    match m.occurrence {
        Some(n) => n == inc.occurrence(),
        None => inc.returned_ms.last().is_none_or(|t| m.at_ms >= *t),
    }
}

/// The id the `missed` mark of the current occurrence of `inc` is stored
/// under: the one that already has it (a `miss-` record, or the incident id
/// a Portal mark used), else a new record's.
fn occurrence_record(eng: &Engine, ns: &str, inc: &IncidentRecord) -> String {
    // the first occurrence keeps the id records had before (the open time)
    let first = hash::id(
        MISS_PREFIX,
        &[ns, "incident", &inc.id, &inc.opened_ms.to_string()],
    );
    let new = if inc.reopens == 0 {
        first.clone()
    } else {
        hash::id(
            MISS_PREFIX,
            &[ns, "incident", &inc.id, "return", &inc.reopens.to_string()],
        )
    };
    [new.as_str(), first.as_str(), inc.id.as_str()]
        .into_iter()
        .find(|id| {
            eng.marks()
                .get(*id)
                .is_some_and(|m| of_this_occurrence(m, inc))
        })
        .map_or_else(|| new.clone(), str::to_string)
}

/// The record of the occurrence `n` of `inc`: the current one's, else the
/// stored one that names it. None: that occurrence was not marked in its time.
fn record_of(eng: &Engine, ns: &str, inc: &IncidentRecord, n: u32) -> Option<String> {
    if n == inc.occurrence() {
        return Some(occurrence_record(eng, ns, inc));
    }
    eng.marks()
        .values()
        .find(|m| m.incident.as_deref() == Some(inc.id.as_str()) && m.occurrence == Some(n))
        .map(|m| m.target.clone())
}

/// Which occurrence a mark of one row or incident is to be of.
#[derive(Clone, Copy)]
enum Named {
    /// The one it is in now.
    Current,
    /// What a page sent with the mark.
    Page(Option<i64>),
}

/// The `missed` mark of the current occurrence of `inc`, without its writer.
fn occurrence_mark(
    ns: &str,
    target: String,
    inc: &IncidentRecord,
    note: &str,
    now_ms: i64,
) -> Mark {
    Mark {
        ns: ns.to_string(),
        target,
        verdict: Verdict::Missed,
        by: String::new(),
        at_ms: now_ms,
        note: note.to_string(),
        who: Who::Agent,
        undo: false,
        door: None,
        session: None,
        device: inc.devices.first().cloned(),
        event_ms: Some(inc.last_ms),
        playbook: inc.playbooks.first().cloned(),
        template: Some(inc.fingerprint.clone()),
        incident: Some(inc.id.clone()),
        occurrence: Some(inc.occurrence()),
        of_return_ms: None,
    }
}

// ------------------------------------------------------------------ counts

fn vi(v: Verdict) -> usize {
    match v {
        Verdict::Agreed => 0,
        Verdict::Wrong => 1,
        Verdict::Noise => 2,
        Verdict::Missed => 3,
    }
}

#[derive(Default, Clone)]
struct Row {
    would_haves: u64,
    /// agreed, wrong, noise, missed
    n: [u64; 4],
    /// the same, of which an agent marked
    ag: [u64; 4],
    unscored: u64,
    /// Of `unscored`: rows scored before, whose problem came back (FT-1402).
    returned: u64,
}

fn four(a: &[u64; 4]) -> Value {
    json!({"agreed": a[0], "wrong": a[1], "noise": a[2], "missed": a[3]})
}

impl Row {
    fn add(&mut self, m: Option<&Mark>) {
        self.would_haves += 1;
        match m {
            Some(m) => self.put(m),
            None => self.unscored += 1,
        }
    }

    fn put(&mut self, m: &Mark) {
        let i = vi(m.verdict);
        self.n[i] += 1;
        if m.who == Who::Agent {
            self.ag[i] += 1;
        }
    }

    fn scored(&self) -> u64 {
        self.n.iter().sum()
    }

    fn json(&self) -> Value {
        let mut v = json!({"would_haves": self.would_haves, "agreed": self.n[0],
               "wrong": self.n[1], "noise": self.n[2], "missed": self.n[3],
               "unscored": self.unscored, "scored": self.scored(), "by_agent": four(&self.ag)});
        self.say_returned(&mut v);
        v
    }

    /// Only when there are any.
    fn say_returned(&self, v: &mut Value) {
        if self.returned > 0 {
            v["returned_since_score"] = json!(self.returned);
        }
    }
}

/// One side of the proof: the agreed rows by one kind of marker.
#[derive(Default, Clone)]
struct Side {
    agreed: u64,
    first_ms: Option<i64>,
    last_ms: Option<i64>,
    days: BTreeSet<String>,
}

impl Side {
    fn add(&mut self, at_ms: i64, day: String) {
        self.agreed += 1;
        self.first_ms = Some(self.first_ms.map_or(at_ms, |x| x.min(at_ms)));
        self.last_ms = Some(self.last_ms.map_or(at_ms, |x| x.max(at_ms)));
        self.days.insert(day);
    }

    fn span_days(&self) -> i64 {
        match (self.first_ms, self.last_ms) {
            (Some(a), Some(b)) => (b - a).max(0) / DAY_MS,
            _ => 0,
        }
    }

    fn json(&self, wrong: u64) -> Value {
        json!({"agreed": self.agreed, "span_days": self.span_days(),
               "days_with_rows": self.days.len(), "rule_met": self.rule_met(wrong)})
    }

    /// At least [`PROOF_AGREED`] agreed, none wrong, over [`PROOF_DAYS`]
    /// days, on at least [`PROOF_SPREAD_DAYS`] different days.
    fn rule_met(&self, wrong: u64) -> bool {
        self.agreed >= PROOF_AGREED
            && wrong == 0
            && self.span_days() >= PROOF_DAYS
            && self.days.len() >= PROOF_SPREAD_DAYS
    }
}

/// The proof for one playbook on one device. `wrong` counts every row whose
/// counting mark is wrong, an agent's standing `wrong` too. Only rows Flynn
/// marked right count toward `ready_to_discuss`; agents' right marks show as progress.
#[derive(Default, Clone)]
struct Proof {
    flynn: Side,
    agents: Side,
    wrong: u64,
    noise: u64,
}

impl Proof {
    /// Ready to talk about with Flynn: his own marks pass the rule. This is
    /// a reason to have the talk, never a go-ahead: nothing reads it to turn
    /// an action on or change a mode or gate (RL-55). Agents alone never get
    /// here.
    fn ready_to_discuss(&self) -> bool {
        self.flynn.rule_met(self.wrong)
    }

    fn json(&self, pb: &str, dev: &str) -> Value {
        json!({"playbook": pb, "device": dev, "wrong": self.wrong, "noise": self.noise,
               "ready_to_discuss": self.ready_to_discuss(),
               "with_flynn": self.flynn.json(self.wrong),
               "agents_only": self.agents.json(self.wrong),
               "agents_only_note": "progress by agents; progress only, not ready to discuss: going live is decided together with Flynn, on the proof, and needs his yes"})
    }
}

struct Computed {
    by_day: BTreeMap<String, Row>,
    by_pb: BTreeMap<String, Row>,
    total: Row,
    proof: BTreeMap<(String, String), Proof>,
    pairing: Pairing,
    free_misses: u64,
}

fn busiest(by_pb: &BTreeMap<String, Row>) -> Vec<(&String, &Row)> {
    let mut pbs: Vec<(&String, &Row)> = by_pb.iter().collect();
    pbs.sort_by(|a, b| {
        (b.1.scored() + b.1.unscored)
            .cmp(&(a.1.scored() + a.1.unscored))
            .then(a.0.cmp(b.0))
    });
    pbs
}

fn ready(c: &Computed) -> Vec<String> {
    c.proof
        .iter()
        .filter(|(_, p)| p.ready_to_discuss())
        .map(|((pb, dev), _)| format!("{pb}@{dev}"))
        .collect()
}

/// Agents' marks alone pass the rule here: progress, not ready to discuss.
fn agents_progress(c: &Computed) -> Vec<String> {
    c.proof
        .iter()
        .filter(|(_, p)| p.agents.rule_met(p.wrong) && !p.ready_to_discuss())
        .map(|((pb, dev), _)| format!("{pb}@{dev}"))
        .collect()
}

fn compute(day: &DayFn, eng: &Engine) -> Computed {
    let marks = eng.marks();
    let (gs, pairing) = groups(eng);
    let mut c = Computed {
        by_day: BTreeMap::new(),
        by_pb: BTreeMap::new(),
        total: Row::default(),
        proof: BTreeMap::new(),
        pairing,
        free_misses: 0,
    };
    let mut known: HashSet<&str> = HashSet::new();
    let occ = occurrences(eng, &gs);
    for g in &gs {
        let w = g.head;
        known.extend(g.ids.iter().copied());
        let Some(of) = occ.get(w.plan.id.as_str()) else {
            continue;
        };
        // a row is one right towards the proof, however often it came back;
        // every wrong counts (FT-1402)
        let (mut flynn_right, mut agent_right) = (false, false);
        for o in of.all() {
            // a later occurrence counts when it came back
            let t = o.since.unwrap_or(w.plan.at_ms);
            let returned = u64::from(o.mark.is_none() && of.back > 0);
            for row in [
                c.by_day.entry(day(t)).or_default(),
                c.by_pb.entry(w.plan.playbook.clone()).or_default(),
                &mut c.total,
            ] {
                row.add(o.mark);
                row.returned += returned;
            }
            let p = c
                .proof
                .entry((w.plan.playbook.clone(), w.plan.device.clone()))
                .or_default();
            match o.mark.map(|m| (m.verdict, m.who)) {
                Some((Verdict::Agreed, Who::Flynn)) => flynn_right = true,
                Some((Verdict::Agreed, Who::Agent)) => agent_right = true,
                Some((Verdict::Wrong, _)) => p.wrong += 1,
                Some((Verdict::Noise, _)) => p.noise += 1,
                _ => {}
            }
        }
        if flynn_right || agent_right {
            let p = c
                .proof
                .entry((w.plan.playbook.clone(), w.plan.device.clone()))
                .or_default();
            let t = w.plan.at_ms;
            let side = if flynn_right {
                &mut p.flynn
            } else {
                &mut p.agents
            };
            side.add(t, day(t));
        }
    }
    for m in marks.values() {
        // a would-have's own mark was counted above; an old note row is
        // left out
        if m.verdict != Verdict::Missed
            || known.contains(m.target.as_str())
            || eng.would_have(&m.target).is_some()
        {
            continue;
        }
        if m.is_miss_record() {
            // a free-standing miss counts on the day it happened
            let t = m.event_ms.unwrap_or(m.at_ms);
            c.by_day.entry(day(t)).or_default().put(m);
            c.by_pb
                .entry(m.playbook.clone().unwrap_or_else(|| "(none)".into()))
                .or_default()
                .put(m);
            c.free_misses += 1;
        } else {
            // a miss on an incident counts on the day it was marked
            c.by_day.entry(day(m.at_ms)).or_default().put(m);
        }
        c.total.put(m);
    }
    c
}

fn pairing_json(p: &Pairing) -> Value {
    json!({"rows_counted": p.rows, "device_copies_merged": p.merged,
           "kora_only": p.kora_only, "device_only_unpaired": p.tentacle_only,
           "old_notes_left_out": p.notes_left_out})
}

/// The counted would-haves of today, and how many of all are to score: the
/// occurrence they are in has no mark. The scorecard's `unscored` is the
/// same number.
pub(crate) fn counts(eng: &Engine, today: &str, day: &DayFn) -> (u64, u64) {
    let (gs, _) = groups(eng);
    let (mut today_n, mut unscored) = (0u64, 0u64);
    let occ = occurrences(eng, &gs);
    for g in &gs {
        if day(g.head.plan.at_ms) == today {
            today_n += 1;
        }
        if occ
            .get(g.head.plan.id.as_str())
            .is_some_and(|o| o.current().is_none())
        {
            unscored += 1;
        }
    }
    (today_n, unscored)
}

/// The brief's short score block: the totals and the busiest playbooks in
/// one line each.
pub(crate) fn brief_block(eng: &Engine, day: &DayFn) -> Value {
    let c = compute(day, eng);
    let lines: Vec<String> = busiest(&c.by_pb)
        .iter()
        .take(6)
        .map(|(p, r)| {
            format!(
                "{p}: {} right, {} wrong, {} noise, {} missed, {} unscored",
                r.n[0], r.n[1], r.n[2], r.n[3], r.unscored
            )
        })
        .collect();
    json!({"scored": c.total.scored(), "right": c.total.n[0], "wrong": c.total.n[1],
           "noise": c.total.n[2], "missed": c.total.n[3],
           "scored_by_agent": c.total.ag.iter().sum::<u64>(),
           "by_playbook": lines, "ready_to_discuss_with_flynn": ready(&c),
           "agents_only_progress": agents_progress(&c),
           "proof_note": "ready_to_discuss_with_flynn means: worth talking through with Flynn, on the proof. It needs Flynn's own marks, changes no mode or gate and permits nothing; going live is decided together with him. Agents alone are progress only",
           "more": "get @kora/score"})
}

impl Kora {
    /// The scorecard for `ns`: one row per day (newest first, at most
    /// `days`), totals, and per playbook, and the proof per playbook and
    /// device. Agent marks show apart (`by_agent`). Lab adds the Proving
    /// Ground results.
    pub fn scorecard(&self, ns: &str, days: usize) -> Value {
        let g = lock(&self.inner);
        let eng = if ns == crate::model::LAB {
            &g.lab
        } else {
            &g.real
        };
        let c = compute(&self.day, eng);
        let daily: Vec<Value> = c
            .by_day
            .iter()
            .rev()
            .take(days)
            .map(|(d, r)| {
                let mut v = r.json();
                v["day"] = json!(d);
                v
            })
            .collect();
        // a playbook shows evidence only when EVERY device with marks on it
        // passes: one device's proof never hides another's wrong
        let mut discuss_pb: BTreeSet<&str> = BTreeSet::new();
        for (pb, _) in c.proof.keys() {
            let marked: Vec<&Proof> = c
                .proof
                .iter()
                .filter(|((q, _), p)| {
                    q == pb && p.flynn.agreed + p.agents.agreed + p.wrong + p.noise > 0
                })
                .map(|(_, p)| p)
                .collect();
            if !marked.is_empty() && marked.iter().all(|p| p.ready_to_discuss()) {
                discuss_pb.insert(pb.as_str());
            }
        }
        let playbooks: Vec<Value> = c
            .by_pb
            .iter()
            .map(|(p, r)| {
                let mut v = r.json();
                v["playbook"] = json!(p);
                // evidence only: the owner turns an action on (RL-55)
                v["discuss_with_flynn"] = json!(discuss_pb.contains(p.as_str()));
                v
            })
            .collect();
        let proof: Vec<Value> = c
            .proof
            .iter()
            .filter(|(_, p)| p.flynn.agreed + p.agents.agreed + p.wrong + p.noise > 0)
            .map(|((pb, dev), p)| p.json(pb, dev))
            .collect();
        let mut out = json!({
            "ns": ns,
            "mode": "warn",
            "totals": c.total.json(),
            "daily": daily,
            "playbooks": playbooks,
            "proof": proof,
            "proof_rule": {"agreed_at_least": PROOF_AGREED, "wrong": 0, "over_days": PROOF_DAYS,
                "on_at_least_days": PROOF_SPREAD_DAYS, "per": "playbook and device",
                "counts": "ready_to_discuss counts only rows Flynn marked right; any wrong counts, an agent's too, until Flynn or the same agent in the same session corrects it; agents alone show as agents_only progress",
                "note": "evidence only; turning an action on is the owner's decision (RL-55)"},
            "pairing": pairing_json(&c.pairing),
            "verdicts": Verdict::ALL.iter().map(|v| v.as_str()).collect::<Vec<_>>(),
            "review": "FT-789",
        });
        if ns == crate::model::LAB {
            out["lab"] = crate::lab::summary(&g.lab_results);
        }
        out
    }

    /// The short summary the daily check uses: scored, right, wrong, noise,
    /// missed, per playbook, and which playbook and device are ready to discuss with Flynn.
    pub fn score_summary(&self, ns: &str) -> Value {
        let g = lock(&self.inner);
        let eng = if ns == crate::model::LAB {
            &g.lab
        } else {
            &g.real
        };
        let c = compute(&self.day, eng);
        let line = |r: &Row| {
            let mut v = json!({"scored": r.scored(), "right": r.n[0], "wrong": r.n[1],
                   "noise": r.n[2], "missed": r.n[3], "unscored": r.unscored,
                   "scored_by_agent": r.ag.iter().sum::<u64>()});
            r.say_returned(&mut v);
            v
        };
        let by_playbook: Vec<Value> = busiest(&c.by_pb)
            .iter()
            .map(|(p, r)| {
                let mut v = line(r);
                v["playbook"] = json!(p);
                v
            })
            .collect();
        let mut out = line(&c.total);
        out["ns"] = json!(ns);
        out["by_playbook"] = json!(by_playbook);
        out["ready_to_discuss_with_flynn"] = json!(ready(&c));
        out["agents_only_progress"] = json!(agents_progress(&c));
        out["proof_note"] = json!(
            "ready_to_discuss_with_flynn means: worth talking through with Flynn, on the proof. It needs Flynn's own marks, changes no mode or gate and permits nothing; going live is decided together with him. Agents alone are progress only"
        );
        out["missed_records"] = json!(c.free_misses);
        out["pairing"] = pairing_json(&c.pairing);
        out["note"] = json!(
            "right = agreed. Agent marks count here and show in scored_by_agent; Flynn's mark wins over an agent's. Evidence only: the owner turns an action on."
        );
        out
    }
}

// ------------------------------------------------------------------ marking

impl Kora {
    /// Mark a would-have (or, for `missed`, an incident) in namespace `ns`
    /// (`real` or `lab`) as Flynn (the Portal). The newest mark for a
    /// target wins.
    pub fn mark(
        &self,
        ns: &str,
        target: &str,
        verdict: Verdict,
        note: &str,
        by: &str,
        now_ms: i64,
    ) -> Result<Mark, String> {
        self.mark_as(ns, target, verdict, note, by, Who::Flynn, None, now_ms)
    }

    /// [`Kora::mark`] from a page, which names the occurrence it showed
    /// (FT-1402). One that names none is refused for a row that came back and
    /// is not scored since: it may have been loaded before that.
    #[allow(clippy::too_many_arguments)]
    pub fn mark_shown(
        &self,
        ns: &str,
        target: &str,
        verdict: Verdict,
        note: &str,
        by: &str,
        occurrence: Option<i64>,
        now_ms: i64,
    ) -> Result<Mark, String> {
        let at = Named::Page(occurrence);
        self.mark_at(ns, target, verdict, note, by, Who::Flynn, None, at, now_ms)
    }

    /// The owner takes back his newest mark of a row (the Portal only).
    /// `occurrence` is the one the page showed.
    pub fn unmark(
        &self,
        ns: &str,
        target: &str,
        by: &str,
        occurrence: Option<i64>,
        now_ms: i64,
    ) -> Result<Mark, String> {
        let mut g = lock(&self.inner);
        let eng = match ns {
            crate::model::REAL => &mut g.real,
            crate::model::LAB => &mut g.lab,
            _ => return Err("ns is real or lab".into()),
        };
        let gs = groups(eng).0;
        let row = gs
            .iter()
            .find(|g| g.ids.contains(&target))
            .ok_or_else(|| format!("no would-have {target:.64} in {ns}"))?;
        let of = occurrence.unwrap_or(0);
        let mut m = row
            .ids
            .iter()
            .flat_map(|id| eng.mark_history(id))
            .filter(|m| m.who == Who::Flynn && m.of_return_ms.unwrap_or(0) == of)
            .max_by_key(|m| m.at_ms)
            .cloned()
            .ok_or("there is no mark of yours to undo")?;
        m.undo = true;
        m.by = crate::enrol_safe(by, MAX_BY);
        m.at_ms = now_ms;
        eng.add_mark(m.clone())?;
        Ok(m)
    }

    /// [`Kora::mark`] with who made it and the door it came through. A mark
    /// on a suggestion is stored on the Kora copy of the event.
    #[allow(clippy::too_many_arguments)]
    pub fn mark_as(
        &self,
        ns: &str,
        target: &str,
        verdict: Verdict,
        note: &str,
        by: &str,
        who: Who,
        door: Option<&str>,
        now_ms: i64,
    ) -> Result<Mark, String> {
        let at = Named::Current;
        self.mark_at(ns, target, verdict, note, by, who, door, at, now_ms)
    }

    #[allow(clippy::too_many_arguments)]
    fn mark_at(
        &self,
        ns: &str,
        target: &str,
        verdict: Verdict,
        note: &str,
        by: &str,
        who: Who,
        door: Option<&str>,
        at: Named,
        now_ms: i64,
    ) -> Result<Mark, String> {
        let target = target.trim();
        if target.is_empty()
            || target.len() > 64
            || !target
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("name a would-have id (wh-...) or an incident id".into());
        }
        let mut g = lock(&self.inner);
        let eng = match ns {
            crate::model::REAL => &mut g.real,
            crate::model::LAB => &mut g.lab,
            _ => return Err("ns is real or lab".into()),
        };
        let mut m = Mark {
            ns: ns.to_string(),
            target: target.to_string(),
            verdict,
            by: crate::enrol_safe(by, MAX_BY),
            at_ms: now_ms,
            note: crate::enrol_safe(note, MAX_NOTE),
            who,
            undo: false,
            door: door.map(|d| crate::enrol_safe(d, 16)),
            session: None,
            device: None,
            event_ms: None,
            playbook: None,
            template: None,
            incident: None,
            occurrence: None,
            of_return_ms: None,
        };
        if target.starts_with(MISS_PREFIX) {
            if matches!(at, Named::Page(Some(_))) {
                return Err("a missed record is one occurrence: send no occurrence".into());
            }
            let old = eng
                .marks()
                .get(target)
                .filter(|o| o.is_miss_record())
                .ok_or_else(|| format!("no missed record {target} in {ns}"))?;
            if !matches!(verdict, Verdict::Missed | Verdict::Noise) {
                return Err("a missed record stays missed, or noise to withdraw it".into());
            }
            m.device = old.device.clone();
            m.event_ms = old.event_ms;
            m.playbook = old.playbook.clone();
            m.template = old.template.clone();
            m.incident = old.incident.clone();
            m.occurrence = old.occurrence;
        } else {
            // a device's copy counted on a row is not listed: a mark on it
            // would be seen nowhere
            if let Some(w) = eng.would_have(target).filter(|w| w.on_row) {
                // the row that counted it; a copy stored before FT-1873
                // does not say, so the row holding its sighting is named
                let row = w
                    .on_row_of
                    .as_deref()
                    .or_else(|| eng.row_holding(&pair_key(w)))
                    .map_or_else(String::new, |r| format!(" {r}"));
                return Err(format!(
                    "{target} is a device's copy counted on another row: mark that row{row}"
                ));
            }
            let gs = groups(eng).0;
            let row = gs.iter().find(|g| g.ids.contains(&target));
            // a mark on a row is of the occurrence it names, else of the one
            // the row is in now
            let occ = occurrences(eng, &gs);
            if let Some(of) = row.and_then(|g| occ.get(g.head.plan.id.as_str())) {
                let now = of.since().unwrap_or(0);
                m.of_return_ms = Some(match at {
                    Named::Page(Some(v)) if of.at(v).is_some() => v,
                    Named::Page(Some(v)) => {
                        return Err(format!("{target} has no occurrence {v}: reload"));
                    }
                    Named::Page(None) if now != 0 && of.current().is_none() => {
                        return Err(format!(
                            "this came back, reload: {target} has a return that is not scored, and the mark does not say which occurrence it is of"
                        ));
                    }
                    Named::Page(None) | Named::Current => now,
                });
            }
            let head = row
                .map(|g| g.head.plan.id.clone())
                .or_else(|| eng.would_have(target).map(|w| w.plan.id.clone()));
            let inc = eng.incident(target);
            let known_inc = inc.is_some();
            match verdict {
                Verdict::Missed if !known_inc && head.is_none() => {
                    return Err(format!("no incident or would-have {target} in {ns}"));
                }
                Verdict::Agreed | Verdict::Wrong | Verdict::Noise if head.is_none() => {
                    return Err(format!("no would-have {target} in {ns}"));
                }
                _ => {}
            }
            if let Some(h) = head {
                m.target = h;
            } else if let Some(inc) = inc.filter(|_| verdict == Verdict::Missed) {
                // a miss on an incident is of the occurrence it names, else
                // of the one it is in now; a first one is stored under the
                // incident's own id, as before
                let n = match at {
                    Named::Page(Some(v)) => u32::try_from(v).unwrap_or(0),
                    _ => inc.occurrence(),
                };
                let id = record_of(eng, ns, inc, n)
                    .ok_or_else(|| format!("no record of occurrence {n} of {target}: reload"))?;
                let old = eng.marks().get(&id);
                let stored =
                    old.is_some_and(|o| n != inc.occurrence() || of_this_occurrence(o, inc));
                m.incident = Some(inc.id.clone());
                m.occurrence = Some(n);
                if n != inc.occurrence() {
                    if let Some(old) = old {
                        m.device = old.device.clone();
                        m.event_ms = old.event_ms;
                        m.playbook = old.playbook.clone();
                        m.template = old.template.clone();
                    }
                    m.target = id;
                } else if stored || inc.reopens > 0 {
                    m.target = id;
                    if m.is_miss_record() {
                        let of = occurrence_mark(ns, String::new(), inc, "", now_ms);
                        m.device = of.device;
                        m.event_ms = of.event_ms;
                        m.playbook = of.playbook;
                        m.template = of.template;
                    }
                }
            }
        }
        eng.add_mark(m.clone())?;
        Ok(m)
    }
}

/// One occurrence as `plan` shows it: the one `inc` is in, whether it is
/// marked, and the earlier ones that have a record.
fn occurrence_json(eng: &Engine, inc: &IncidentRecord, record: &str) -> Value {
    let marked = eng
        .marks()
        .get(record)
        .filter(|m| of_this_occurrence(m, inc));
    let mut earlier: Vec<(u32, &Mark)> = eng
        .marks()
        .values()
        .filter(|m| m.incident.as_deref() == Some(inc.id.as_str()))
        .filter_map(|m| Some((m.occurrence?, m)))
        .filter(|(n, _)| *n != inc.occurrence())
        .collect();
    earlier.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    let earlier: Vec<Value> = earlier
        .iter()
        .take(crate::model::MAX_RETURNS)
        .map(|(n, m)| {
            json!({"occurrence": n, "record": m.target, "verdict": m.verdict.as_str(),
                   "who": m.who.as_str()})
        })
        .collect();
    let mut v = json!({"incident": inc.id, "record": record, "occurrence": inc.occurrence(),
        "opened": utc_time(inc.opened_ms), "last": utc_time(inc.last_ms),
        "open": inc.is_open(), "already_marked": marked.map(|m| m.verdict.as_str()),
        "recorded_earlier": earlier});
    // not known for a return from before the times were kept
    if let Some(t) = inc.returned_ms.last() {
        v["came_back"] = json!(utc_time(*t));
    }
    v
}

// -------------------------------------------------- MCP: plan, then apply

/// How many of the marks just stored count: all but those on an occurrence,
/// or a record, that Flynn has marked.
fn counted_of(eng: &Engine, stored: &[Mark]) -> u64 {
    let (gs, _) = groups(eng);
    let occ = occurrences(eng, &gs);
    let counts = |m: &&Mark| {
        let row = gs
            .iter()
            .find(|g| g.ids.contains(&m.target.as_str()))
            .and_then(|g| occ.get(g.head.plan.id.as_str()));
        match row {
            Some(o) => o
                .all()
                .iter()
                .find(|o| o.value() == m.of_return_ms.unwrap_or(0))
                .and_then(|o| o.mark)
                .is_some_and(|x| x.who != Who::Flynn),
            None => eng.marks().get(&m.target) == Some(*m),
        }
    };
    stored.iter().filter(counts).count() as u64
}

/// The first id of `ops` whose row or incident is in another occurrence than
/// when it was planned.
fn came_back_since(g: &Inner, ops: &[Planned]) -> Option<String> {
    for op in ops {
        let Planned::Score {
            ns,
            targets,
            misses,
            ..
        } = op
        else {
            continue;
        };
        let eng = if *ns == crate::model::LAB {
            &g.lab
        } else {
            &g.real
        };
        let planned = misses
            .iter()
            .filter(|m| m.current)
            .filter_map(|m| m.mark.incident.as_deref().zip(m.mark.occurrence));
        for (id, planned) in planned {
            // one that has only left memory has not come back
            if eng.incident(id).is_some_and(|i| i.occurrence() > planned) {
                return Some(id.to_string());
            }
        }
        let (gs, _) = groups(eng);
        let occ = occurrences(eng, &gs);
        for t in targets.iter().filter(|t| t.current) {
            let now = gs
                .iter()
                .find(|g| g.ids.contains(&t.id.as_str()))
                .and_then(|g| occ.get(g.head.plan.id.as_str()));
            if now.is_some_and(|o| Some(o.since().unwrap_or(0)) > t.of) {
                return Some(t.id.clone());
            }
        }
    }
    None
}

/// Who is calling through the MCP: the agent name and the door come from
/// the connection (the transport), never from the call's arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub agent: String,
    pub session: String,
    pub door: String,
}

/// Why a plan or apply was refused: one of the MCP's error codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

fn bad(m: impl Into<String>) -> Refusal {
    Refusal {
        code: "invalid_argument",
        message: m.into(),
    }
}

enum Planned {
    Score {
        ns: &'static str,
        verdict: Verdict,
        note: String,
        targets: Vec<Target>,
        /// `missed` on an incident: one record for the occurrence it was in
        /// when planned (FT-1402).
        misses: Vec<Miss>,
    },
    Miss {
        ns: &'static str,
        mark: Box<Mark>,
    },
}

/// One id a `kora_score` op writes a mark on.
struct Target {
    /// A would-have (the Kora copy) or a `miss-` record kept or withdrawn.
    id: String,
    /// For a would-have: the occurrence of its row the mark is of.
    of: Option<i64>,
    /// It is the one the row was in when planned, not one that was named.
    current: bool,
}

/// One miss record a `kora_score` op writes.
struct Miss {
    mark: Mark,
    /// Of the occurrence the incident was in when planned, not a named one.
    current: bool,
}

struct PlanRec {
    caller: Caller,
    expires_ms: i64,
    ops: Vec<Planned>,
    /// Rows the plan covers in all: `apply` must say the same number.
    rows: u64,
    /// A short digest of the plan's rows and verdicts, for the ledger
    /// comment.
    digest: String,
    /// The order the plans were made in (their numbers are random).
    made: u64,
}

impl Planned {
    /// What this op would write, one line per row: id, verdict and note.
    fn marks_as_text(&self) -> Vec<String> {
        let line = |id: &str, v: Verdict, note: &str| format!("{id}\n{}\n{note}", v.as_str());
        match self {
            Planned::Score {
                verdict,
                note,
                targets,
                misses,
                ..
            } => targets
                .iter()
                .map(|t| line(&t.id, *verdict, note))
                .chain(
                    misses
                        .iter()
                        .map(|m| line(&m.mark.target, m.mark.verdict, &m.mark.note)),
                )
                .collect(),
            Planned::Miss { mark, .. } => vec![line(&mark.target, mark.verdict, &mark.note)],
        }
    }

    /// The ids this op writes marks on.
    fn ids(&self) -> Vec<&str> {
        match self {
            Planned::Score {
                targets, misses, ..
            } => targets
                .iter()
                .map(|t| t.id.as_str())
                .chain(misses.iter().map(|m| m.mark.target.as_str()))
                .collect(),
            Planned::Miss { mark, .. } => vec![mark.target.as_str()],
        }
    }
}

/// The plans waiting and the keys already applied.
#[derive(Default)]
pub struct Book {
    /// Plans made since this start, for [`PlanRec::made`].
    made: u64,
    open: BTreeMap<u64, PlanRec>,
    /// The keys applied, oldest first; also in [`KEYS_FILE`]. One whose
    /// result is null is reserved: its marks were being written.
    done: VecDeque<Done>,
    /// The (agent, key) pairs being applied by a call that still runs.
    running: BTreeSet<(String, String)>,
}

/// One applied key: whose, for which plan, and the result it gave.
#[derive(Serialize, Deserialize)]
struct Done {
    agent: String,
    key: String,
    plan: String,
    result: Value,
}

impl Book {
    /// The keys applied before this start. A missing file is an empty book;
    /// one that cannot be read is too, and the second value says so.
    /// With it, whether the unread file was moved aside.
    pub(crate) fn load(dir: &Path) -> (Book, Option<(String, bool)>) {
        let mut book = Book::default();
        let path = dir.join(KEYS_FILE);
        let read = crate::files::read_capped(&path, 16 << 20)
            .map(|b| serde_json::from_slice::<VecDeque<Done>>(&b));
        let warning = match read {
            Ok(Ok(done)) => {
                book.done = done;
                None
            }
            Ok(Err(e)) => Some(e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => Some(e.to_string()),
        };
        let warning = warning.map(|e| {
            // kept aside, so the next save does not write over it
            let kept = std::fs::rename(&path, dir.join(KEYS_BAD_FILE)).is_ok();
            let aside = if kept {
                format!("; kept as {KEYS_BAD_FILE} (delete it to clear this)")
            } else {
                String::new()
            };
            (format!("kora: {KEYS_FILE} not read: {e}{aside}"), kept)
        });
        (book, warning)
    }

    fn save(&self, dir: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(&self.done).map_err(std::io::Error::other)?;
        crate::files::write_atomic(&dir.join(KEYS_FILE), &bytes)
    }

    /// Drop the reservation of a call that wrote nothing.
    fn unreserve(&mut self, agent: &str, key: &str) {
        self.done
            .retain(|d| !(d.agent == agent && d.key == key && d.result.is_null()));
    }

    /// A plan number no restart hands out again: random, 48 bits, never 0.
    fn number(&self) -> Result<u64, Refusal> {
        let rng = ring::rand::SystemRandom::new();
        for _ in 0..8 {
            let mut raw = [0u8; 8];
            if rng.fill(&mut raw[2..]).is_err() {
                break;
            }
            let n = u64::from_be_bytes(raw);
            if n != 0 && !self.open.contains_key(&n) {
                return Ok(n);
            }
        }
        Err(Refusal {
            code: "internal_error",
            message: "no random source for a plan number; no plan was made".into(),
        })
    }
}

/// The kinds of op [`Kora::score_plan`] takes.
pub const OPS: [&str; 2] = ["kora_score", "kora_miss"];

/// Is every op of this batch a Kora scoring op?
pub fn is_batch(ops: &Value) -> bool {
    ops.as_array().is_some_and(|a| {
        !a.is_empty()
            && a.iter()
                .all(|o| o["op"].as_str().is_some_and(|n| OPS.contains(&n)))
    })
}

fn ns_of(o: &serde_json::Map<String, Value>) -> Result<&'static str, Refusal> {
    match o.get("ns").map(Value::as_str) {
        None | Some(Some("real")) => Ok(crate::model::REAL),
        Some(Some("lab")) => Ok(crate::model::LAB),
        _ => Err(bad("ns is real or lab")),
    }
}

fn only(o: &serde_json::Map<String, Value>, allowed: &[&str]) -> Result<(), Refusal> {
    for k in o.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(bad(format!(
                "unknown key {k:.30}; allowed here: {}. Who marked it is set from your connection, never by a key",
                allowed.join(", ")
            )));
        }
    }
    Ok(())
}

fn safe_name(v: &Value, what: &str) -> Result<String, Refusal> {
    let s = v.as_str().ok_or_else(|| bad(format!("{what} is text")))?;
    if s.is_empty()
        || s.len() > 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err(bad(format!("{what} is up to 64 letters, digits, - _ . :")));
    }
    Ok(s.to_string())
}

fn note_of(o: &serde_json::Map<String, Value>, key: &str) -> Result<String, Refusal> {
    let s = o
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad(format!("{key} is required: say why, in a few words")))?;
    if s.chars().count() > MAX_NOTE {
        return Err(bad(format!("{key} is at most {MAX_NOTE} characters")));
    }
    // an agent's words can carry a pasted secret: the log scrubber runs on
    // them before anything is stored
    let clean = kora_core::scrub::Scrubber::new().clean(s);
    Ok(crate::enrol_safe(&clean, MAX_NOTE))
}

/// `YYYY-MM-DD HH:MM[:SS]` (a `T` or a trailing `Z` is fine), UTC, as ms.
pub fn parse_time(s: &str) -> Option<i64> {
    let s = s.trim().trim_end_matches('Z');
    let (d, t) = s.split_once([' ', 'T'])?;
    let day = parse_day(d)?;
    let mut it = t.split(':');
    let h: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let sec: i64 = it.next().map_or(Some(0), |x| x.parse().ok())?;
    let ok = it.next().is_none()
        && (0..24).contains(&h)
        && (0..60).contains(&m)
        && (0..60).contains(&sec);
    ok.then_some(day * DAY_MS + (h * 3600 + m * 60 + sec) * 1000)
}

fn time_of(o: &serde_json::Map<String, Value>) -> Result<Option<i64>, Refusal> {
    match (o.get("time_ms"), o.get("time")) {
        (Some(_), Some(_)) => Err(bad("send time or time_ms, not both")),
        (Some(v), None) => v
            .as_i64()
            .filter(|t| *t > 0)
            .map(Some)
            .ok_or_else(|| bad("time_ms is a number of milliseconds")),
        (None, Some(v)) => v
            .as_str()
            .and_then(parse_time)
            .map(Some)
            .ok_or_else(|| bad("time is UTC like 2026-12-21 09:30")),
        (None, None) => Ok(None),
    }
}

fn count_into(map: &mut BTreeMap<String, u64>, k: &str) {
    *map.entry(k.to_string()).or_default() += 1;
}

fn lock_book(m: &Mutex<Book>) -> std::sync::MutexGuard<'_, Book> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Says that a call is applying this (agent, key); dropping it, in a panic
/// too, ends that. The reservation in [`Book::done`] stays: what such a call
/// wrote cannot be told.
struct Running<'a> {
    book: &'a Mutex<Book>,
    id: (String, String),
}

impl<'a> Running<'a> {
    /// `book` is locked by the caller: nothing here locks it until the drop.
    fn new(book: &'a Mutex<Book>, held: &mut Book, agent: &str, key: &str) -> Running<'a> {
        let id = (agent.to_string(), key.to_string());
        held.running.insert(id.clone());
        Running { book, id }
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        lock_book(self.book).running.remove(&self.id);
    }
}

impl Kora {
    /// Is `key` of `agent` one an apply of Kora's used, or started to use?
    /// The kernel refuses it then (FT-1880): after a cut-off apply nothing
    /// in the ledger says so.
    pub fn score_key_used(&self, agent: &str, key: &str) -> bool {
        lock_book(&self.score_plans)
            .done
            .iter()
            .any(|d| d.agent == agent && d.key == key)
    }

    /// `plan` with Kora scoring ops. Nothing is written: the answer says how
    /// many rows each op covers, and holds the plan for [`Kora::score_apply`].
    ///
    /// `kora_score`: `{"op","verdict","note"}` and one of `target` (one id),
    /// `targets` (a list) or `where` (`playbook`, `device`, `day`, at least
    /// one; only unscored rows unless `include_scored`). `kora_miss`:
    /// `{"op","device","time"|"time_ms","what"}`, optional `playbook`, `id`
    /// to correct one, `ns`.
    pub fn score_plan(&self, ops: &Value, caller: &Caller, now_ms: i64) -> Result<Value, Refusal> {
        let list = ops
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= MAX_OPS);
        let Some(list) = list else {
            return Err(bad(format!("send 1 to {MAX_OPS} Kora ops")));
        };
        let by = crate::enrol_safe(&caller.agent, MAX_BY);
        let door = crate::enrol_safe(&caller.door, 16);
        // the notes are scrubbed before Kora's lock is taken
        let notes: Vec<Result<String, Refusal>> = list
            .iter()
            .map(|op| match op.as_object() {
                Some(o) if o.get("op").and_then(Value::as_str) == Some("kora_miss") => {
                    note_of(o, "what")
                }
                Some(o) => note_of(o, "note"),
                None => Err(bad("an op is an object")),
            })
            .collect();
        let g = lock(&self.inner);
        let mut planned: Vec<Planned> = Vec::new();
        let mut preview: Vec<Value> = Vec::new();
        let mut total_rows = 0usize;
        for (i, (op, note)) in list.iter().zip(notes).enumerate() {
            let at = |r: Refusal| Refusal {
                message: format!("ops[{i}]: {}", r.message),
                ..r
            };
            let Some(o) = op.as_object() else {
                return Err(at(bad("an op is an object")));
            };
            let (p, v) = match o.get("op").and_then(Value::as_str) {
                Some("kora_score") => self.plan_score(&g, o, note, caller, now_ms).map_err(at)?,
                Some("kora_miss") => {
                    Self::plan_miss(&g, o, note, caller, &door, now_ms).map_err(at)?
                }
                _ => return Err(at(bad("op is kora_score or kora_miss"))),
            };
            total_rows += v["rows"].as_u64().unwrap_or(0) as usize;
            planned.push(p);
            preview.push(v);
        }
        drop(g);
        if total_rows > MAX_ROWS {
            return Err(Refusal {
                code: "too_many",
                message: format!(
                    "{total_rows} rows in all: a plan covers at most {MAX_ROWS}. Split it or narrow it down"
                ),
            });
        }
        // two ops on one row would write two marks for it, the second
        // quietly replacing the first
        let mut seen: HashSet<&str> = HashSet::new();
        for (i, p) in planned.iter().enumerate() {
            for id in p.ids() {
                if !seen.insert(id) {
                    return Err(bad(format!(
                        "ops overlap: {id:.64} is covered twice (found again in ops[{i}]). Make each row belong to one op"
                    )));
                }
            }
        }
        let plan_digest = {
            let mut marks: Vec<String> = planned.iter().flat_map(Planned::marks_as_text).collect();
            marks.sort_unstable();
            hash::id("", &marks.iter().map(String::as_str).collect::<Vec<_>>())
        };
        let mut book = lock_book(&self.score_plans);
        book.open.retain(|_, p| p.expires_ms > now_ms);
        while book.open.len() >= MAX_PLANS {
            let oldest = book.open.iter().min_by_key(|(_, p)| p.made);
            let Some(oldest) = oldest.map(|(n, _)| *n) else {
                break;
            };
            book.open.remove(&oldest);
        }
        let n = book.number()?;
        book.made += 1;
        let made = book.made;
        book.open.insert(
            n,
            PlanRec {
                caller: caller.clone(),
                expires_ms: now_ms + PLAN_TTL_MS,
                ops: planned,
                rows: total_rows as u64,
                digest: plan_digest.clone(),
                made,
            },
        );
        drop(book);
        let pid = format!("pl-k{n}");
        let digest = hash::id("", &[&pid, &plan_digest, &by]);

        Ok(json!({
            "plan_id": pid,
            "expires_in_s": PLAN_TTL_MS / 1000,
            "rows": total_rows,
            "ops": preview,
            "marked_as": {"who": "agent", "by": by, "door": door,
                "note": "taken from your connection; shown and counted apart from Flynn's marks, and Flynn's mark on a row wins"},
            "guarantee": "each row is stored on its own; every earlier mark stays in the history",
            "next_call": {"tool": "apply", "arguments": {"plan_id": pid,
                "idempotency_key": format!("k-{pid}-{digest}"), "expect_rows": total_rows}},
            "expect_rows": "apply must send expect_rows equal to rows above, so what you apply is what you saw",
        }))
    }

    fn plan_score(
        &self,
        g: &Inner,
        o: &serde_json::Map<String, Value>,
        note: Result<String, Refusal>,
        caller: &Caller,
        now_ms: i64,
    ) -> Result<(Planned, Value), Refusal> {
        only(
            o,
            &[
                "op",
                "ns",
                "target",
                "targets",
                "where",
                "occurrence",
                "verdict",
                "note",
            ],
        )?;
        let ns = ns_of(o)?;
        let verdict = match o.get("verdict").and_then(Value::as_str) {
            Some("right") => Verdict::Agreed,
            Some(v) => Verdict::parse(v)
                .ok_or_else(|| bad("verdict is right (agreed), wrong, noise or missed"))?,
            None => return Err(bad("verdict is required: right, wrong, noise or missed")),
        };
        let note = note?;
        let eng = if ns == crate::model::LAB {
            &g.lab
        } else {
            &g.real
        };
        let marks = eng.marks();
        let (gs, _) = groups(eng);
        let me = |m: &Mark| {
            m.who == Who::Agent
                && m.by == caller.agent
                && m.session.as_deref() == Some(caller.session.as_str())
        };
        let picked = usize::from(o.contains_key("target"))
            + usize::from(o.contains_key("targets"))
            + usize::from(o.contains_key("where"));
        if picked != 1 {
            return Err(bad("send exactly one of target, targets or where"));
        }
        if o.contains_key("occurrence") && !o.contains_key("target") {
            return Err(bad(
                "occurrence goes with target; in targets give {id, occurrence}",
            ));
        }
        let occ = occurrences(eng, &gs);
        let current = |g: &Group<'_>| {
            occ.get(g.head.plan.id.as_str())
                .and_then(Occurrences::current)
        };
        let since = |g: &Group<'_>| {
            occ.get(g.head.plan.id.as_str())
                .and_then(Occurrences::since)
                .unwrap_or(0)
        };
        // each row with the occurrence it is marked for, and whether that is
        // the current one by default
        let mut rows: Vec<(&Group<'_>, i64, bool)> = Vec::new();
        let mut incident_targets: Vec<(String, Option<i64>)> = Vec::new();
        if let Some(w) = o.get("where") {
            let w = w
                .as_object()
                .ok_or_else(|| bad("where is an object: playbook, device, day, include_scored"))?;
            only(w, &["playbook", "device", "day", "include_scored"])?;
            let pb = w
                .get("playbook")
                .map(|v| safe_name(v, "playbook"))
                .transpose()?;
            let dev = w
                .get("device")
                .map(|v| safe_name(v, "device"))
                .transpose()?;
            let day = match w.get("day") {
                None => None,
                Some(v) => Some(
                    v.as_str()
                        .filter(|s| parse_day(s).is_some())
                        .ok_or_else(|| bad("day is YYYY-MM-DD, in the home time zone"))?
                        .to_string(),
                ),
            };
            if pb.is_none() && dev.is_none() && day.is_none() {
                return Err(bad("where needs at least one of playbook, device, day"));
            }
            let all = w.get("include_scored").and_then(Value::as_bool) == Some(true);
            for grp in &gs {
                let p = &grp.head.plan;
                if pb.as_deref().is_some_and(|x| x != p.playbook)
                    || dev.as_deref().is_some_and(|x| x != p.device)
                    || day.as_deref().is_some_and(|x| x != (self.day)(p.at_ms))
                    || (!all && current(grp).is_some())
                {
                    continue;
                }
                rows.push((grp, since(grp), true));
            }
        } else {
            let named = |v: Option<&Value>| match v {
                None => Ok(None),
                Some(v) => v
                    .as_i64()
                    .filter(|n| *n >= 0)
                    .map(Some)
                    .ok_or_else(|| bad("occurrence is the number the row or the plan shows")),
            };
            let ids: Vec<(&str, Option<i64>)> = match (o.get("target"), o.get("targets")) {
                (Some(t), None) => vec![(
                    t.as_str().ok_or_else(|| bad("target is an id"))?,
                    named(o.get("occurrence"))?,
                )],
                (None, Some(ts)) => {
                    let a = ts
                        .as_array()
                        .filter(|a| !a.is_empty() && a.len() <= 200)
                        .ok_or_else(|| bad("targets is a list of 1 to 200 ids"))?;
                    a.iter()
                        .map(|t| match t.as_object() {
                            Some(t) => {
                                only(t, &["id", "occurrence"])?;
                                let id = t.get("id").and_then(Value::as_str);
                                Ok((
                                    id.ok_or_else(|| bad("targets are ids"))?,
                                    named(t.get("occurrence"))?,
                                ))
                            }
                            None => Ok((t.as_str().ok_or_else(|| bad("targets are ids"))?, None)),
                        })
                        .collect::<Result<_, Refusal>>()?
                }
                _ => return Err(bad("send exactly one of target, targets or where")),
            };
            for (id, named) in ids {
                let id = id.trim();
                if let Some(grp) = gs.iter().find(|x| x.ids.contains(&id)) {
                    let of = named.unwrap_or_else(|| since(grp));
                    if named.is_some()
                        && occ
                            .get(grp.head.plan.id.as_str())
                            .and_then(|o| o.at(of))
                            .is_none()
                    {
                        return Err(Refusal {
                            code: "not_found",
                            message: format!("{id:.64} has no occurrence {of}"),
                        });
                    }
                    if !rows.iter().any(|r| std::ptr::eq(r.0, grp) && r.1 == of) {
                        rows.push((grp, of, named.is_none()));
                    }
                } else if (verdict == Verdict::Missed && eng.incident(id).is_some())
                    || (id.starts_with(MISS_PREFIX)
                        && matches!(verdict, Verdict::Missed | Verdict::Noise)
                        && marks.get(id).is_some_and(Mark::is_miss_record))
                {
                    // an incident, or a missed record kept (missed) or
                    // withdrawn (noise)
                    let one = (id.to_string(), named);
                    if !incident_targets.contains(&one) {
                        incident_targets.push(one);
                    }
                } else {
                    return Err(Refusal {
                        code: "not_found",
                        message: format!(
                            "no counted would-have {id:.64} in {ns} (an old note row is left out; a missed record of an incident needs the incident id)"
                        ),
                    });
                }
            }
        }
        // the preview shows 5 rows of a `where`: this get lists all of them
        let list_all = o.get("where").and_then(Value::as_object).map(|w| {
            let mut id = String::from("@kora/would-haves?");
            for k in ["playbook", "device", "day"] {
                if let Some(v) = w.get(k).and_then(Value::as_str) {
                    id.push_str(&format!("{k}={v}&"));
                }
            }
            if w.get("include_scored").and_then(Value::as_bool) != Some(true) {
                id.push_str("unscored&");
            }
            if ns == crate::model::LAB {
                id.push_str("ns=lab&");
            }
            id.pop();
            format!("get {{\"ids\":[\"{id}\"]}}")
        });
        let n = rows.len() + incident_targets.len();
        if n == 0 {
            return Err(Refusal {
                code: "not_found",
                message: "no rows match: nothing to score (rows already scored are left out unless include_scored is true)".into(),
            });
        }
        if n > MAX_ROWS {
            return Err(Refusal {
                code: "too_many",
                message: format!("{n} rows in one op: narrow it down to at most {MAX_ROWS}"),
            });
        }
        let mut by_pb: BTreeMap<String, u64> = BTreeMap::new();
        let mut by_dev: BTreeMap<String, u64> = BTreeMap::new();
        let mut by_day: BTreeMap<String, u64> = BTreeMap::new();
        let (mut flynn_won, mut replaces_own, mut other_agents, mut copies) =
            (0u64, 0u64, 0u64, 0u64);
        let mut other_wrongs_stand = 0u64;
        let came_back = rows
            .iter()
            .filter(|(g, _, current)| {
                *current && occ.get(g.head.plan.id.as_str()).is_some_and(|o| o.back > 0)
            })
            .count();
        for (grp, of, _) in &rows {
            let p = &grp.head.plan;
            count_into(&mut by_pb, &p.playbook);
            count_into(&mut by_dev, &p.device);
            count_into(&mut by_day, &(self.day)(p.at_ms));
            copies += grp.ids.len() as u64 - 1;
            let marked = occ.get(p.id.as_str()).and_then(|o| o.at(*of));
            match marked.flatten() {
                Some(m) if m.who == Who::Flynn => flynn_won += 1,
                Some(m) if me(m) => replaces_own += 1,
                Some(m) => {
                    other_agents += 1;
                    // another agent's wrong is not washed out by a new mark
                    if m.verdict == Verdict::Wrong {
                        other_wrongs_stand += 1;
                    }
                }
                None => {}
            }
        }
        let sample: Vec<Value> = rows
            .iter()
            .take(5)
            .map(|(grp, of, _)| {
                let p = &grp.head.plan;
                let mut v = json!({"id": p.id, "device": p.device, "playbook": p.playbook,
                       "time": utc_time(p.at_ms)});
                if *of != 0 {
                    v["occurrence"] = json!(of);
                }
                v
            })
            .collect();
        let mut targets: Vec<Target> = rows
            .iter()
            .map(|(grp, of, current)| Target {
                id: grp.head.plan.id.clone(),
                of: Some(*of),
                current: *current,
            })
            .collect();
        let mut misses: Vec<Miss> = Vec::new();
        let mut occurrences: Vec<Value> = Vec::new();
        for (t, named) in &incident_targets {
            match eng.incident(t) {
                Some(inc) if !t.starts_with(MISS_PREFIX) => {
                    let n =
                        named.map_or_else(|| inc.occurrence(), |v| u32::try_from(v).unwrap_or(0));
                    let id = record_of(eng, ns, inc, n)
                        .filter(|_| n >= 1)
                        .ok_or_else(|| Refusal {
                            code: "not_found",
                            message: format!(
                                "no record of occurrence {n} of {t:.64}: it was not marked in its time"
                            ),
                        })?;
                    let mut mark = occurrence_mark(ns, id.clone(), inc, &note, now_ms);
                    if n == inc.occurrence() {
                        occurrences.push(occurrence_json(eng, inc, &id));
                    } else {
                        // an earlier one keeps what its record says
                        let old = eng.marks().get(&id);
                        mark.device = old.and_then(|m| m.device.clone());
                        mark.event_ms = old.and_then(|m| m.event_ms);
                        mark.playbook = old.and_then(|m| m.playbook.clone());
                        mark.template = old.and_then(|m| m.template.clone());
                        mark.occurrence = Some(n);
                        occurrences
                            .push(json!({"incident": inc.id, "record": id, "occurrence": n}));
                    }
                    misses.push(Miss {
                        mark,
                        current: named.is_none(),
                    });
                }
                _ if named.is_some() => {
                    return Err(bad("a missed record is one occurrence: send no occurrence"));
                }
                _ => targets.push(Target {
                    id: t.clone(),
                    of: None,
                    current: false,
                }),
            }
        }
        let preview = json!({
            "op": "kora_score", "ns": ns, "verdict": verdict.as_str(), "rows": n,
            "incident_rows": incident_targets.len(),
            "occurrences": occurrences,
            "occurrence_note": "a record is for one occurrence of the incident, the one it is in now (1 when it opened, one more per return); a later return is not covered and is scored again. recorded_earlier lists the earlier ones that have a record: send its occurrence to correct one. One that was not marked in its time cannot be marked now; a mark stored before occurrences were named is not listed",
            "rows_back_since_scored": came_back,
            "device_copies_covered": copies,
            "by_playbook": by_pb, "by_device": by_dev, "by_day": by_day,
            "flynn_already_marked": flynn_won,
            "replaces_your_earlier_mark": replaces_own,
            "other_agents_marks_on_these_rows": other_agents,
            "other_agents_wrongs_that_stay": other_wrongs_stand,
            "history_note": "your mark is added to the history; Flynn's mark of the same occurrence wins over yours, and another agent's wrong stays counted until Flynn or that agent in its own session corrects it",
            "sample": sample,
            "planned_at": utc_time(now_ms),
        });
        let mut preview = preview;
        if let Some(l) = list_all {
            preview["list_all"] = json!(l);
        }
        Ok((
            Planned::Score {
                ns,
                verdict,
                note,
                targets,
                misses,
            },
            preview,
        ))
    }

    fn plan_miss(
        g: &Inner,
        o: &serde_json::Map<String, Value>,
        what: Result<String, Refusal>,
        caller: &Caller,
        door: &str,
        now_ms: i64,
    ) -> Result<(Planned, Value), Refusal> {
        let by = crate::enrol_safe(&caller.agent, MAX_BY);
        only(
            o,
            &[
                "op", "ns", "id", "device", "time", "time_ms", "what", "playbook", "template",
            ],
        )?;
        let ns = ns_of(o)?;
        let eng = if ns == crate::model::LAB {
            &g.lab
        } else {
            &g.real
        };
        let what = what?;
        let old = match o.get("id") {
            None => None,
            Some(v) => {
                let id = v.as_str().unwrap_or("");
                let m = eng
                    .marks()
                    .get(id)
                    .filter(|m| m.is_miss_record())
                    .ok_or_else(|| Refusal {
                        code: "not_found",
                        message: format!("no missed record {id:.64} in {ns}"),
                    })?;
                Some(m)
            }
        };
        let device = match (o.get("device"), old.and_then(|m| m.device.clone())) {
            (Some(v), _) => safe_name(v, "device")?,
            (None, Some(d)) => d,
            (None, None) => return Err(bad("device is required (like DV-13)")),
        };
        let event_ms = match (time_of(o)?, old.and_then(|m| m.event_ms)) {
            (Some(t), _) | (None, Some(t)) => t,
            (None, None) => return Err(bad("time is required: when it happened, UTC")),
        };
        if event_ms > now_ms + 3_600_000 {
            return Err(bad("time is in the future"));
        }
        if event_ms < now_ms - 400 * DAY_MS {
            return Err(bad("time is more than a year ago"));
        }
        let playbook = match (o.get("playbook"), old.and_then(|m| m.playbook.clone())) {
            (Some(v), _) => Some(safe_name(v, "playbook")?),
            (None, p) => p,
        };
        let template = match (o.get("template"), old.and_then(|m| m.template.clone())) {
            (Some(v), _) => Some(safe_name(v, "template")?),
            (None, t) => t,
        };
        let id = match old {
            Some(m) => m.target.clone(),
            None => {
                let norm: String = what
                    .to_lowercase()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                hash::id(
                    MISS_PREFIX,
                    &[
                        ns,
                        &device,
                        &(event_ms / 60_000).to_string(),
                        template.as_deref().unwrap_or(""),
                        &norm,
                    ],
                )
            }
        };
        let existing = eng.marks().get(&id).filter(|m| m.is_miss_record());
        let already = existing.is_some_and(|m| {
            m.verdict == Verdict::Missed && m.note == what && m.event_ms == Some(event_ms)
        });
        let mark = Mark {
            ns: ns.to_string(),
            target: id.clone(),
            verdict: Verdict::Missed,
            by: by.clone(),
            at_ms: now_ms,
            note: what.clone(),
            who: Who::Agent,
            undo: false,
            door: Some(door.to_string()),
            session: Some(crate::enrol_safe(&caller.session, MAX_BY)),
            device: Some(device.clone()),
            event_ms: Some(event_ms),
            playbook: playbook.clone(),
            template: template.clone(),
            incident: old.and_then(|m| m.incident.clone()),
            occurrence: old.and_then(|m| m.occurrence),
            of_return_ms: None,
        };
        let preview = json!({
            "op": "kora_miss", "ns": ns, "id": id, "rows": 1,
            "device": device, "time": utc_time(event_ms), "what": what, "playbook": playbook,
            "template": template,
            "correction": old.is_some(),
            "already_recorded": already,
        });
        let mark = Box::new(mark);
        Ok((Planned::Miss { ns, mark }, preview))
    }

    /// `apply` of a plan [`Kora::score_plan`] made: writes the marks. Only
    /// the caller that made the plan can apply it; a retry under the same
    /// key gives the first result again, also after a restart, and the key
    /// with another plan is refused.
    ///
    /// The key is reserved before the marks are written. A retry that finds
    /// it reserved answers `"unknown": true`: the first call still runs, or
    /// ended without saying what it wrote. The last [`MAX_DONE`] keys are
    /// remembered.
    pub fn score_apply(
        &self,
        plan_id: &str,
        key: &str,
        expect_rows: Option<u64>,
        caller: &Caller,
        now_ms: i64,
    ) -> Result<Value, Refusal> {
        // declared first, so dropped after every lock below is released
        let _running;
        let not_found = || {
            Refusal {
            code: "plan_not_found",
            message: "no such plan for you: it was never made, already used, or the server restarted; this call wrote nothing".into(),
        }
        };
        let n = plan_id
            .strip_prefix("pl-k")
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or_else(not_found)?;
        let rec = {
            let mut book = lock_book(&self.score_plans);
            let used = book
                .done
                .iter()
                .find(|d| d.agent == caller.agent && d.key == key);
            if let Some(d) = used {
                if d.plan != plan_id {
                    return Err(Refusal {
                        code: "idempotency_key_reused",
                        message: format!(
                            "idempotency_key {key:?} was already used for another plan; nothing was written. Use a new key."
                        ),
                    });
                }
                if d.result.is_null() {
                    let running = book
                        .running
                        .contains(&(caller.agent.clone(), key.to_string()));
                    let note = if running {
                        "This plan is being applied right now by an earlier call with this key; this call wrote nothing. Send it again a little later, with the same key."
                    } else {
                        "An earlier call with this key started this plan and did not say how it ended, so it cannot be told what it wrote: all, some or none of the marks may be stored. This call wrote nothing. Read the rows (get @kora/would-haves, @kora/score) and, for what is not marked, plan again with a new key."
                    };
                    return Ok(json!({"unknown": true, "in_progress": running,
                        "plan": plan_id, "note": note}));
                }
                let mut r = d.result.clone();
                r["replayed"] = json!(true);
                return Ok(r);
            }
            match book.open.get(&n) {
                Some(p) if p.caller.agent == caller.agent && p.caller.session == caller.session => {
                    // what is applied must be what was seen: the plan stays
                    // for a retry with the right number
                    if expect_rows != Some(p.rows) {
                        return Err(Refusal {
                            code: "invalid_argument",
                            message: format!(
                                "expect_rows must be {}, the rows the plan covers (you sent {}); nothing was written and the plan is still there",
                                p.rows,
                                expect_rows.map_or("none".to_string(), |v| v.to_string())
                            ),
                        });
                    }
                }
                _ => return Err(not_found()),
            }
            let rec = book.open.remove(&n).ok_or_else(not_found)?;
            if rec.expires_ms <= now_ms {
                return Err(Refusal {
                    code: "plan_expired",
                    message: "the plan expired; plan again. Nothing was done.".into(),
                });
            }
            // reserved under the same lock as the lookup, and saved before
            // anything is written
            book.done.push_back(Done {
                agent: caller.agent.clone(),
                key: key.to_string(),
                plan: plan_id.to_string(),
                result: Value::Null,
            });
            while book.done.len() > MAX_DONE {
                book.done.pop_front();
            }
            _running = Running::new(&self.score_plans, &mut book, &caller.agent, key);
            // a key that cannot be saved is remembered until the next
            // restart, and the log says so
            if let Err(e) = book.save(&self.dir) {
                self.log(
                    crate::Level::Warn,
                    &format!("kora: {KEYS_FILE} not saved: {e}"),
                );
            }
            rec
        };
        // gives the reservation up: `wrote` says whether marks were stored
        let give_up = |wrote: u64| {
            let mut book = lock_book(&self.score_plans);
            if wrote == 0 {
                book.unreserve(&caller.agent, key);
                if let Err(e) = book.save(&self.dir) {
                    self.log(
                        crate::Level::Warn,
                        &format!("kora: {KEYS_FILE} not saved: {e}"),
                    );
                }
            }
        };
        let by = crate::enrol_safe(&caller.agent, MAX_BY);
        let door = crate::enrol_safe(&caller.door, 16);
        let session = crate::enrol_safe(&caller.session, MAX_BY);
        let mut g = lock(&self.inner);
        // what one agent may write in a day (rolling 24 hours), both stores
        let (mut day_marks, mut day_misses) = (0u64, 0u64);
        for eng in [&g.real, &g.lab] {
            let (a, b) = eng.agent_marks_since(&by, now_ms - DAY_MS);
            day_marks += a;
            day_misses += b;
        }
        // what was planned must still be the occurrence that is marked: a
        // return in between is not covered unseen (FT-1402)
        if let Some(what) = came_back_since(&g, &rec.ops) {
            drop(g);
            give_up(0);
            return Err(Refusal {
                code: "conflict",
                message: format!(
                    "{what:.64} came back since the plan, plan again. Nothing was written"
                ),
            });
        }
        let mut new_misses = 0u64;
        let mut new_marks = 0u64;
        for op in &rec.ops {
            match op {
                Planned::Score {
                    targets, misses, ..
                } => {
                    new_marks += (targets.len() + misses.len()) as u64;
                    new_misses += misses.len() as u64;
                }
                Planned::Miss { .. } => {
                    new_marks += 1;
                    new_misses += 1;
                }
            }
        }
        if day_marks + new_marks > MAX_MARKS_PER_AGENT_DAY
            || day_misses + new_misses > MAX_MISSES_PER_AGENT_DAY
        {
            drop(g);
            give_up(0);
            return Err(Refusal {
                code: "too_many",
                message: format!(
                    "{by} wrote {day_marks} marks and {day_misses} missed records in the last 24 hours; the daily limits are {MAX_MARKS_PER_AGENT_DAY} and {MAX_MISSES_PER_AGENT_DAY}. Nothing was written"
                ),
            });
        }
        let (mut written, mut counted, mut misses, mut skipped) = (0u64, 0u64, 0u64, 0u64);
        let mut verdicts: BTreeMap<&'static str, u64> = BTreeMap::new();
        // one batch per store: one open of the file
        for ns in [crate::model::REAL, crate::model::LAB] {
            let eng = if ns == crate::model::LAB {
                &mut g.lab
            } else {
                &mut g.real
            };
            let mut batch: Vec<Mark> = Vec::new();
            for op in rec.ops.iter() {
                let (op_ns, marks): (&str, Vec<Mark>) = match op {
                    Planned::Score {
                        ns,
                        verdict,
                        note,
                        targets,
                        misses,
                    } => (
                        *ns,
                        misses
                            .iter()
                            .map(|m| m.mark.clone())
                            // the record is looked up again: Flynn may have
                            // marked this occurrence since the plan
                            .map(|mut m| {
                                if let Some(inc) =
                                    m.incident.as_deref().and_then(|i| eng.incident(i))
                                    && let Some(n) = m.occurrence
                                    && let Some(id) = record_of(eng, ns, inc, n)
                                {
                                    m.target = id;
                                }
                                m
                            })
                            .chain(targets.iter().map(|t| Mark {
                                ns: (*ns).to_string(),
                                target: t.id.clone(),
                                verdict: *verdict,
                                by: String::new(),
                                at_ms: now_ms,
                                note: note.clone(),
                                who: Who::Agent,
                                undo: false,
                                door: None,
                                session: None,
                                device: None,
                                event_ms: None,
                                playbook: None,
                                template: None,
                                incident: None,
                                occurrence: None,
                                of_return_ms: t.of,
                            }))
                            .collect(),
                    ),
                    Planned::Miss { ns, mark } => (*ns, vec![(**mark).clone()]),
                };
                if op_ns != ns {
                    continue;
                }
                for mut m in marks {
                    m.by = by.clone();
                    m.door = Some(door.clone());
                    m.session = Some(session.clone());
                    m.at_ms = now_ms;
                    let is_miss = m.is_miss_record();
                    // a missed record keeps its device, time and playbook
                    // when it is re-marked by id
                    if is_miss
                        && m.device.is_none()
                        && let Some(old) = eng.marks().get(&m.target)
                    {
                        m.device = old.device.clone();
                        m.event_ms = old.event_ms;
                        m.playbook = old.playbook.clone();
                        m.template = old.template.clone();
                        m.incident = old.incident.clone();
                        m.occurrence = old.occurrence;
                    }
                    // the row must still be there (it can age out of memory)
                    if !is_miss
                        && eng.would_have(&m.target).is_none()
                        && eng.incident(&m.target).is_none()
                    {
                        skipped += 1;
                        continue;
                    }
                    *verdicts.entry(m.verdict.as_str()).or_default() += 1;
                    if is_miss {
                        misses += 1;
                    }
                    batch.push(m);
                }
            }
            if batch.is_empty() {
                continue;
            }
            let n_batch = batch.len() as u64;
            let copy = batch.clone();
            if let Err(e) = eng.add_marks(batch) {
                drop(g);
                give_up(written);
                let kept = if written == 0 {
                    "nothing of this plan was kept in memory".to_string()
                } else {
                    format!("{written} mark(s) of the other store were stored")
                };
                return Err(Refusal {
                    code: "internal_error",
                    message: format!("could not store the marks: {e}; {kept}. Plan again"),
                });
            }
            written += n_batch;
            counted += counted_of(eng, &copy);
        }
        drop(g);
        let res = json!({
            "marked": written, "counted": counted,
            "kept_as_history_only": written - counted,
            "missed_records": misses, "skipped_gone": skipped,
            "marked_as": {"who": "agent", "by": by, "door": door, "session": session},
            "note": "history_only: Flynn's mark on that occurrence wins, yours stays in the history",
            "audit": {"agent": by, "session": session, "door": door,
                "plan": plan_id, "plan_digest": rec.digest, "rows": rec.rows,
                "marked": written, "verdicts": verdicts},
        });
        let mut book = lock_book(&self.score_plans);
        if let Some(d) = book
            .done
            .iter_mut()
            .find(|d| d.agent == caller.agent && d.key == key)
        {
            d.result = res.clone();
        }
        if let Err(e) = book.save(&self.dir) {
            self.log(
                crate::Level::Warn,
                &format!("kora: {KEYS_FILE} not saved: {e}"),
            );
        }
        Ok(res)
    }
}

#[cfg(test)]
mod running_tests {
    use super::*;

    #[test]
    fn a_panic_during_an_apply_does_not_leave_the_key_being_applied() {
        let book = Mutex::new(Book::default());
        let hit = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _running = {
                let mut held = lock_book(&book);
                Running::new(&book, &mut held, "desk", "k-1")
            };
            assert_eq!(lock_book(&book).running.len(), 1);
            panic!("in the middle of an apply");
        }));
        assert!(hit.is_err());
        assert!(lock_book(&book).running.is_empty());
    }
}

//! The board of who is doing what and what waits (lane 3B), shared by
//! `get @now`, the Portal and the PM's pack.
//!
//! The shape:
//!
//! ```text
//! {"waiting_on_you": {"count", "frees", "rows": [{"item", "title", "frees"}]},
//!  "rows": [{"session", "work", "item", "title", "role", "model", "state",
//!            "wait": {"on", "ref", "then", "since_ms", "met"} | null,
//!            "red", "last_write_ms", "holds": [..]}],
//!  "at_ms"}
//! ```
//!
//! A row of `waiting_on_you` is one thing Flynn can answer: an open question,
//! or a ticket that waits on him with no question. Its `frees` counts the open
//! tickets the answer lets move; `count` is the number of rows and the top
//! `frees` counts each ticket once. `met` is `null` when nobody can tell.
//!
//! A row of `rows` is a work order, a session holding a claim outside one, or
//! a ticket under way that nobody holds. It is red when its wait is already
//! met, or when a ticket is under way, nobody live is on it and it waits for
//! nothing.
//!
//! An item is named only if its kind is not hidden (people, RL-53), it is not
//! voided and it has a title the kind does not mark sensitive.
//!
//! [`board_of`] reads only the view it is given and never takes the store's
//! lock, so it may be called under [`flynnos_items::store::ItemReader::read`].
//! [`board`] takes the lock itself and must not be.

use crate::core::{Core, Ident};
use crate::overview::live_claims;
use crate::wait::{On, WaitCx, WaitState, Wake, item_id, wait_of};
use flynnos_items::ids::{display, make_id, scrub_person_ids};
use flynnos_items::model::{HIDDEN_KINDS, ItemState, View, id_of_ref};
use flynnos_items::schema::is_sensitive;
use flynnos_sextant::{Session, SessionStatus};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The statuses that say a ticket is being worked on now.
const UNDER_WAY: [&str; 3] = ["doing", "fixing", "researching"];
/// A work order this young and not yet taken is not idle.
const FRESH_MS: i64 = 30 * 60 * 1000;
/// How far back a session's last write is looked for.
const WRITE_LOOKBACK_MS: i64 = 7 * 24 * 3600 * 1000;
const TITLE_MAX: usize = 160;
const TEXT_MAX: usize = 200;

type Wait = Option<(Wake, WaitState, i64)>;

fn text(s: &str) -> String {
    scrub_person_ids(s).chars().take(TEXT_MAX).collect()
}

fn field<'a>(it: &'a ItemState, name: &str) -> Option<&'a str> {
    it.fields.get(name).and_then(Value::as_str)
}

fn under_way(it: &ItemState) -> bool {
    it.closed.is_none() && field(it, "status").is_some_and(|s| UNDER_WAY.contains(&s))
}

struct Board<'a, S: disc::Store> {
    core: &'a Core<S>,
    v: &'a View,
    now: i64,
    /// The sessions that have not ended. `None`: this core keeps none.
    sessions: Option<BTreeMap<String, (Session, SessionStatus)>>,
    /// The wait of each open item that has one.
    waits: BTreeMap<u64, (Wake, WaitState, i64)>,
}

impl<S: disc::Store> Board<'_, S>
where
    S::Error: std::fmt::Debug,
{
    /// The title of an item that may be shown; `None`: it may not be named.
    fn title(&self, id: u64) -> Option<String> {
        let it = self.v.items.get(&id)?;
        let schema = self.core.store.schema();
        if it.voided
            || HIDDEN_KINDS.contains(&it.kind.as_str())
            || schema.hidden_unless(it).is_some()
        {
            return None;
        }
        let spec = schema.kind(&it.kind)?;
        ["title", "subject", "name"].iter().find_map(|f| {
            if spec.field(f).is_some_and(|s| is_sensitive(&s.ty)) {
                return None;
            }
            Some(field(it, f)?.chars().take(TITLE_MAX).collect())
        })
    }

    fn names(&self, ids: impl IntoIterator<Item = u64>) -> Vec<String> {
        ids.into_iter()
            .filter(|i| self.title(*i).is_some())
            .map(display)
            .collect()
    }

    /// Is the session at work? With no session records nobody can tell, so
    /// nothing is called idle.
    fn live(&self, session: &str) -> bool {
        self.sessions.as_ref().is_none_or(|m| {
            m.get(session)
                .is_some_and(|(_, st)| *st == SessionStatus::Live)
        })
    }

    fn held_live(&self, id: u64) -> bool {
        self.v
            .live_claim(id, self.now)
            .is_some_and(|c| self.live(&c.holder.session))
    }

    fn wait_json(&self, w: Option<&(Wake, WaitState, i64)>) -> Value {
        let Some((w, state, since)) = w else {
            return Value::Null;
        };
        let hidden = item_id(&w.reff)
            .is_some_and(|i| self.v.items.contains_key(&i) && self.title(i).is_none());
        let reff = if hidden { String::new() } else { text(&w.reff) };
        let met = match state {
            WaitState::Met => Some(true),
            WaitState::Waiting => Some(false),
            WaitState::Unknown => None,
        };
        json!({"on": w.on.as_str(), "ref": reff, "then": text(&w.then), "since_ms": since, "met": met})
    }

    /// Red: the wait is over, or work under way that nobody is on waits for
    /// nothing. An unknown wait is never red.
    fn red(wait: Option<&(Wake, WaitState, i64)>, under_way: bool, busy: bool) -> bool {
        match wait {
            Some((_, state, _)) => *state == WaitState::Met,
            None => under_way && !busy,
        }
    }

    fn work_name(n: u64) -> Option<String> {
        make_id("CP", n).map(display)
    }

    /// One row per work order still out, then per other session holding a
    /// claim, then per ticket under way that neither covers.
    fn rows(&self) -> Vec<Value> {
        let claims = live_claims(self.v, self.now);
        let mut held: BTreeMap<&str, BTreeSet<u64>> = BTreeMap::new();
        for (c, items) in &claims {
            held.entry(c.holder.session.as_str())
                .or_default()
                .extend(items.iter().copied());
        }
        let mut rows = Vec::new();
        let mut covered: BTreeSet<u64> = BTreeSet::new();
        let mut ordered: BTreeSet<&str> = BTreeSet::new();
        for it in self.v.items.values() {
            if it.kind != "handoff" || it.voided || it.closed.is_some() {
                continue;
            }
            let state = field(it, "state").unwrap_or("open");
            if !matches!(state, "open" | "accepted" | "returned") {
                continue;
            }
            let ticket = field(it, "item").and_then(item_id);
            let title = ticket.and_then(|t| self.title(t));
            // its ticket may not be named, or is finished
            if ticket.is_some_and(|t| title.is_none() || !self.v.is_open(t)) {
                continue;
            }
            let by = field(it, "accepted_by");
            let own_live = state == "accepted" && by.is_some_and(|s| self.live(s));
            let fresh = state == "open" && self.now - it.created.t < FRESH_MS;
            let busy = own_live || fresh || ticket.is_some_and(|t| self.held_live(t));
            let word = match state {
                "open" => "not accepted",
                "returned" => "returned",
                _ if self.sessions.is_none() => "accepted",
                _ if own_live => "doing",
                _ => "idle",
            };
            let mut holds = Vec::new();
            if let Some((session, ids)) = by
                .filter(|_| state == "accepted")
                .and_then(|s| held.get_key_value(s))
            {
                ordered.insert(session);
                covered.extend(ids.iter().copied());
                holds = self.names(ids.iter().copied());
            } else if let Some(s) = by.filter(|_| state == "accepted") {
                ordered.insert(s);
            }
            holds.extend(
                it.fields
                    .get("paths")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(text),
            );
            covered.extend(ticket);
            let wait = ticket.and_then(|t| self.waits.get(&t));
            let active = ticket
                .and_then(|t| self.v.items.get(&t))
                .is_some_and(under_way);
            let session_model = by
                .and_then(|s| self.sessions.as_ref()?.get(s))
                .and_then(|(s, _)| s.model.as_deref());
            rows.push(json!({
                "session": by.map(text),
                "work": display(it.id),
                "item": ticket.map(display),
                "title": title,
                "role": field(it, "role").map(text),
                "model": field(it, "model").or(session_model).map(text),
                "state": word,
                "wait": self.wait_json(wait),
                "red": Self::red(wait, active, busy),
                "last_write_ms": null,
                "holds": holds,
            }));
        }
        for (session, ids) in &held {
            if ordered.contains(session) {
                continue;
            }
            let live = self.live(session);
            let active = |i: u64| self.v.items.get(&i).is_some_and(under_way);
            // the row names the ticket that most needs a look
            let Some(main) = ids
                .iter()
                .copied()
                .filter(|i| self.title(*i).is_some())
                .min_by_key(|i| {
                    let wait = self.waits.get(i);
                    let red = Self::red(wait, active(*i), live);
                    (!red, wait.is_none(), !active(*i), *i)
                })
            else {
                continue;
            };
            covered.extend(ids.iter().copied());
            let wait = self.waits.get(&main);
            let record = self.sessions.as_ref().and_then(|m| m.get(*session));
            rows.push(json!({
                "session": text(session),
                "work": record.and_then(|(s, _)| s.work).and_then(Self::work_name),
                "item": display(main),
                "title": self.title(main),
                "role": null,
                "model": record.and_then(|(s, _)| s.model.as_deref()).map(text),
                "state": if live { "doing" } else { "idle" },
                "wait": self.wait_json(wait),
                "red": Self::red(wait, active(main), live),
                "last_write_ms": null,
                "holds": self.names(ids.iter().copied()),
            }));
        }
        for it in self.v.items.values() {
            if it.voided
                || it.closed.is_some()
                || covered.contains(&it.id)
                || matches!(it.kind.as_str(), "handoff" | "question")
                || self.v.live_claim(it.id, self.now).is_some()
            {
                continue;
            }
            let wait = self.waits.get(&it.id);
            let active = under_way(it);
            if !active && !wait.is_some_and(|w| w.1 == WaitState::Met) {
                continue;
            }
            let Some(title) = self.title(it.id) else {
                continue;
            };
            // a parent is being worked on when something under it is
            let busy = self
                .v
                .descendants(it.id)
                .into_iter()
                .any(|d| self.held_live(d));
            rows.push(json!({
                "session": null,
                "work": null,
                "item": display(it.id),
                "title": title,
                "role": null,
                "model": null,
                "state": if busy { "doing" } else { "idle" },
                "wait": self.wait_json(wait),
                "red": Self::red(wait, active, busy),
                "last_write_ms": null,
                "holds": [],
            }));
        }
        self.fill_last_write(&mut rows);
        // red first; otherwise the order above
        rows.sort_by_key(|r| r["red"] != true);
        rows
    }

    /// When each row's session last wrote, from the newest writes.
    fn fill_last_write(&self, rows: &mut [Value]) {
        let mut wanted: BTreeSet<String> = rows
            .iter()
            .filter_map(|r| r["session"].as_str().map(str::to_owned))
            .collect();
        let mut found: BTreeMap<String, i64> = BTreeMap::new();
        for j in self.v.journal.values().rev() {
            if wanted.is_empty() || j.meta.t < self.now - WRITE_LOOKBACK_MS {
                break;
            }
            if wanted.remove(&j.meta.session) {
                found.insert(j.meta.session.clone(), j.meta.t);
            }
        }
        for r in rows {
            if let Some(t) = r["session"].as_str().and_then(|s| found.get(s)) {
                r["last_write_ms"] = json!(t);
            }
        }
    }

    /// The open items an answer about `id` lets move: those it blocks.
    fn blocked_by(&self, id: u64) -> BTreeSet<u64> {
        self.v
            .links_out(id)
            .into_iter()
            .filter(|l| l.ty == "blocks")
            .filter_map(|l| id_of_ref(&l.to))
            .filter(|t| self.v.is_open(*t) && self.title(*t).is_some())
            .collect()
    }

    fn waiting_on_you(&self) -> Value {
        let question = |i: u64| {
            self.v
                .items
                .get(&i)
                .is_some_and(|q| q.kind == "question" && q.closed.is_none() && !q.voided)
        };
        // what to answer -> the tickets it frees
        let mut asks: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
        for id in self.v.items.keys().copied().filter(|i| question(*i)) {
            asks.entry(id).or_default().extend(self.blocked_by(id));
        }
        for (&id, (w, state, _)) in &self.waits {
            if w.on != On::Flynn || *state == WaitState::Met || question(id) {
                continue;
            }
            match item_id(&w.reff).filter(|q| question(*q)) {
                Some(q) => {
                    asks.entry(q).or_default().insert(id);
                }
                None => {
                    let freed = asks.entry(id).or_default();
                    freed.extend(self.blocked_by(id));
                    freed.insert(id);
                }
            }
        }
        let mut rows: Vec<(u64, String, BTreeSet<u64>)> = asks
            .into_iter()
            .filter_map(|(id, mut freed)| {
                freed.retain(|t| self.title(*t).is_some());
                Some((id, self.title(id)?, freed))
            })
            .collect();
        // stable: of two that free as much, the earlier stays first
        rows.sort_by_key(|(_, _, freed)| std::cmp::Reverse(freed.len()));
        let all: BTreeSet<u64> = rows.iter().flat_map(|r| r.2.iter().copied()).collect();
        let shown: Vec<Value> = rows
            .iter()
            .map(|(id, title, freed)| json!({"item": display(*id), "title": title, "frees": freed.len()}))
            .collect();
        json!({"count": shown.len(), "frees": all.len(), "rows": shown})
    }
}

fn build<S: disc::Store>(core: &Core<S>, v: &View, cx: &WaitCx<'_>) -> Value
where
    S::Error: std::fmt::Debug,
{
    let sessions = core.sextant.as_ref().map(|sx| {
        sx.registry()
            .into_iter()
            .map(|(s, st)| (s.id.clone(), (s, st)))
            .collect()
    });
    let waits = v
        .items
        .keys()
        .filter_map(|&id| {
            let wait: Wait = wait_of(v, cx, id);
            Some((id, wait?))
        })
        .collect();
    let board = Board {
        core,
        v,
        now: cx.now,
        sessions,
        waits,
    };
    json!({"waiting_on_you": board.waiting_on_you(), "rows": board.rows(), "at_ms": cx.now})
}

/// The board over a view already read: for a caller that holds the store's
/// lock. `core` gives the schema, the sessions and what the waits are checked
/// against; the store is not read through it.
pub fn board_of<S: disc::Store>(core: &Core<S>, v: &View, now: i64) -> Value
where
    S::Error: std::fmt::Debug,
{
    build(core, v, &WaitCx::of(core, now))
}

/// [`board_of`] over the store as it is now. Takes the store's lock.
pub fn board<S: disc::Store>(core: &Core<S>) -> Value
where
    S::Error: std::fmt::Debug,
{
    core.store.read(|v, now| board_of(core, v, now))
}

/// The fields of `get @now`: the board, with rows cut from the end when it
/// does not fit `max_bytes`.
pub(crate) fn registry<S: disc::Store>(core: &Core<S>, _who: &Ident, max_bytes: usize) -> Value
where
    S::Error: std::fmt::Debug,
{
    let mut out = board(core);
    // kept back for what stands around the fields
    let room = max_bytes.saturating_sub(400);
    let mut cut = 0;
    while out.to_string().len() > room {
        let longest = if out["rows"].as_array().is_some_and(|r| !r.is_empty()) {
            &mut out["rows"]
        } else {
            &mut out["waiting_on_you"]["rows"]
        };
        if longest.as_array_mut().and_then(Vec::pop).is_none() {
            break;
        }
        cut += 1;
    }
    if cut > 0 {
        out["rows_left_out"] = json!(cut);
    }
    out
}

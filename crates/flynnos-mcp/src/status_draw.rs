//! `get @status`: a status drawn from the ledger (FT-1913).
//!
//! A status update stores a ledger range (`from_m` to `to_m`) and the
//! writer's judgement. The body is worked out here when it is read, so no
//! fact in it was typed from memory, and every line names the record it came
//! from. Nothing is stored. A body somebody typed is shown as written.
//!
//! - `@status`: what happened since the newest update (a draft for the next),
//!   or in the last [`SPAN`] records when there is none;
//! - `@status/all`: what happened in the whole ledger;
//! - `@status/SU-n`: what happened since `SU-n`;
//! - `@status/SU-n/body`: `SU-n` itself, with its own range drawn.
//!
//! A range is read as of its end: a ticket closed after `to_m` is still open
//! there, so a written update draws the same way later.

use crate::core::{Core, Ident, norm_id};
use crate::wait::{On, WaitCx, WaitState, Wake, wait_of};
use flynnos_items::ids::{display, make_id};
use flynnos_items::model::{Event, HistEntry, ItemState, View, id_of_ref};
use flynnos_items::plan::parse_id;
use flynnos_items::schema::{Schema, is_sensitive};
use flynnos_links::Ref;
use flynnos_records::kinds::{STATUS_UPDATE, STATUS_UPDATE_PREFIX};
use flynnos_tickets::computed::names_owner;
use flynnos_tickets::kinds::{Group, def};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The sections, in the order a reader needs them. When an answer is too long
/// rows go from the last section first.
const SECTIONS: &[(&str, &str)] = &[
    ("waiting_on_flynn", "Waiting on Flynn"),
    ("scope_cuts", "Scope cuts"),
    ("corrections", "Corrections"),
    ("done", "Done"),
    ("decided", "Decided"),
    ("in_progress", "In progress"),
    ("blocked", "Blocked"),
    ("dropped", "Dropped"),
];

/// The most rows a section lists and the most lines a row lists. What is left
/// out is counted in `more`.
const ROWS: usize = 25;
const LINES: usize = 6;
const TEXT: usize = 160;
const TITLE: usize = 120;
/// Kept back from `max_bytes` for what stands around the sections.
const AROUND: usize = 900;
/// With no earlier update to start from, `@status` draws this many of the
/// newest records.
const SPAN: u64 = 2000;
/// The comments `@said` is read with.
const SAID_BYTES: usize = 200_000;

/// The kinds that are counted and never named.
const HIDDEN: [&str; 2] = flynnos_items::model::HIDDEN_KINDS;

/// What the drawing needs from outside the ledger.
pub struct DrawCx<'a> {
    /// The time now (ms): at the head of the ledger a claim is held only if
    /// it has not lapsed by now.
    pub now: i64,
    /// An instant (ms) as home-zone text.
    pub local: &'a dyn Fn(i64) -> String,
    /// What a ticket waits for now, as [`wait_of`] says it. Asked only when
    /// the range ends at the head of the ledger.
    pub wait: &'a dyn Fn(u64) -> Option<(Wake, WaitState, i64)>,
}

fn clip(s: &str, max: usize) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= max {
        return one;
    }
    one.chars().take(max - 3).collect::<String>() + "..."
}

/// An item as it stood at the end of the range.
struct At<'a> {
    it: &'a ItemState,
    fields: BTreeMap<&'a str, &'a Value>,
    /// The close that stands, if it is closed.
    closed: Option<(Option<&'a str>, &'a HistEntry)>,
    voided: bool,
}

/// `it` as it stood after record `to`; `None` if it did not exist yet.
fn at(it: &ItemState, to: u64) -> Option<At<'_>> {
    let mut a = At {
        it,
        fields: BTreeMap::new(),
        closed: None,
        voided: false,
    };
    let mut any = false;
    for h in it.history.iter().filter(|h| h.seq <= to) {
        any = true;
        match &h.ev {
            Event::Created { fields, .. } => {
                a.fields.extend(fields.iter().map(|(k, v)| (k.as_str(), v)));
            }
            Event::Patched { set, unset, .. } | Event::KindChanged { set, unset, .. } => {
                for k in unset {
                    a.fields.remove(k.as_str());
                }
                a.fields.extend(set.iter().map(|(k, v)| (k.as_str(), v)));
            }
            Event::Closed { resolution } => a.closed = Some((resolution.as_deref(), h)),
            Event::Reopened { .. } => a.closed = None,
            Event::Voided {} => a.voided = true,
            Event::Unvoided {} => a.voided = false,
            _ => {}
        }
    }
    any.then_some(a)
}

/// The write that last set `field`, up to `to`.
fn set_at<'a>(it: &'a ItemState, field: &str, to: u64) -> Option<&'a HistEntry> {
    it.history
        .iter()
        .rev()
        .filter(|h| h.seq <= to)
        .find(|h| match &h.ev {
            Event::Created { fields, .. } => fields.contains_key(field),
            Event::Patched { set, .. } | Event::KindChanged { set, .. } => set.contains_key(field),
            _ => false,
        })
}

fn is_ticket(id: u64) -> bool {
    display(id).starts_with("FT-")
}

impl<'a> At<'a> {
    /// A field a read may show: never one the kind marks sensitive.
    fn get(&self, schema: &dyn Schema, name: &str) -> Option<&'a Value> {
        let sensitive = schema
            .kind(&self.it.kind)
            .and_then(|k| k.field(name))
            .is_some_and(|f| is_sensitive(&f.ty));
        self.fields.get(name).copied().filter(|_| !sensitive)
    }

    fn text(&self, schema: &dyn Schema, name: &str) -> Option<&'a str> {
        self.get(schema, name).and_then(Value::as_str)
    }

    fn title(&self, schema: &dyn Schema) -> String {
        ["title", "subject", "name", "objective"]
            .iter()
            .find_map(|f| self.text(schema, f))
            .map(|t| clip(t, TITLE))
            .unwrap_or_default()
    }

    fn status(&self) -> Option<&'a str> {
        self.fields.get("status").and_then(|v| v.as_str())
    }

    fn group(&self) -> Option<Group> {
        let s = self.status()?;
        def(&self.it.kind)?
            .statuses
            .iter()
            .find(|(n, _)| *n == s)
            .map(|(_, g)| *g)
    }

    fn open(&self) -> bool {
        self.closed.is_none() && !self.voided
    }
}

/// The rows of every section, each row one item with its lines.
#[derive(Default)]
struct Rows {
    /// section -> (rank, item id) -> (row id, title, lines). A lower rank is
    /// listed first.
    by: BTreeMap<&'static str, BTreeMap<u64, Row>>,
}

struct Row {
    rank: (i64, i64),
    id: String,
    title: String,
    lines: Vec<Value>,
}

impl Rows {
    fn add(
        &mut self,
        section: &'static str,
        item: u64,
        title: &str,
        rank: (i64, i64),
        text: String,
        rf: String,
    ) {
        let row = self
            .by
            .entry(section)
            .or_default()
            .entry(item)
            .or_insert_with(|| Row {
                rank,
                id: display(item),
                title: title.to_owned(),
                lines: Vec::new(),
            });
        row.rank = row.rank.min(rank);
        row.lines.push(json!({"text": text, "ref": rf}));
    }

    fn into_json(mut self) -> (Value, Vec<Value>) {
        let mut counts = Map::new();
        let mut out = Vec::new();
        for (key, title) in SECTIONS {
            let Some(rows) = self.by.remove(key) else {
                continue;
            };
            counts.insert((*key).to_owned(), json!(rows.len()));
            let total = rows.len();
            let mut rows: Vec<Row> = rows.into_values().collect();
            rows.sort_by(|a, b| a.rank.cmp(&b.rank).then_with(|| a.id.cmp(&b.id)));
            let rows: Vec<Value> = rows
                .into_iter()
                .take(ROWS)
                .map(|mut r| {
                    let lines = r.lines.len();
                    r.lines.truncate(LINES);
                    let mut row = json!({"id": r.id, "title": r.title, "lines": r.lines});
                    if lines > LINES {
                        row["more"] = json!(lines - LINES);
                    }
                    row
                })
                .collect();
            let mut s = json!({"key": key, "title": title, "rows": rows});
            if total > ROWS {
                s["more"] = json!(total - ROWS);
            }
            out.push(s);
        }
        (Value::Object(counts), out)
    }
}

/// The time of record `seq`: that of the write it is part of.
fn time_of(v: &View, seq: u64) -> i64 {
    v.journal
        .values()
        .rev()
        .find(|j| j.first_seq <= seq)
        .map_or(0, |j| j.meta.t)
}

/// What happened to a ticket or other item inside the range: done, dropped,
/// decided and the corrections its own history shows.
fn events(v: &View, schema: &dyn Schema, from: u64, to: u64, rows: &mut Rows) {
    for it in v.items.values() {
        if HIDDEN.contains(&it.kind.as_str()) || it.kind == "handoff" {
            continue;
        }
        let inside = |h: &HistEntry| h.seq >= from && h.seq <= to;
        if !it.history.iter().any(inside) {
            continue;
        }
        let Some(now) = at(it, to) else { continue };
        let title = now.title(schema);
        for h in it.history.iter().filter(|h| inside(h)) {
            let rc = format!("rc-{}", h.meta.rc);
            let rank = (-h.meta.t, 0);
            match &h.ev {
                Event::Voided {} if now.voided => {
                    let text = "voided: it no longer counts".to_owned();
                    rows.add("corrections", it.id, "", rank, text, rc);
                }
                Event::Reopened { was } if !now.voided => {
                    let was = was.as_deref().unwrap_or("done");
                    let text = format!("reopened: it had been closed as {was}");
                    rows.add("corrections", it.id, &title, rank, text, rc);
                }
                Event::Patched { .. } if it.kind == STATUS_UPDATE && !now.voided => {
                    let text = "this status update was rewritten".to_owned();
                    rows.add("corrections", it.id, &title, rank, text, rc);
                }
                _ => {}
            }
        }
        if now.voided {
            continue;
        }
        if it.kind == "decision"
            && now.status() == Some("decided")
            && let Some(h) = set_at(it, "status", to).filter(|h| inside(h))
        {
            let rf = format!("rc-{}", h.meta.rc);
            rows.add(
                "decided",
                it.id,
                &title,
                (-h.meta.t, 0),
                "decided".into(),
                rf,
            );
        }
        let Some((resolution, h)) = now.closed.filter(|(_, h)| inside(h)) else {
            continue;
        };
        if !is_ticket(it.id) {
            continue;
        }
        let rf = format!("rc-{}", h.meta.rc);
        let rank = (-h.meta.t, 0);
        match resolution {
            None | Some("done") => {
                let prs = prs_of(v, it.id, to);
                let text = if prs.is_empty() {
                    "done; no PR linked".to_owned()
                } else {
                    format!("done; {}", prs.join(", "))
                };
                rows.add("done", it.id, &title, rank, text, rf.clone());
                let unmet = now
                    .get(schema, "acceptance")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|a| a["done"] != true)
                    .filter_map(|a| a["text"].as_str());
                for line in unmet {
                    let text = format!("closed with this line unmet: {}", clip(line, TEXT));
                    rows.add("scope_cuts", it.id, &title, rank, text, rf.clone());
                }
            }
            Some(r) => rows.add("dropped", it.id, &title, rank, format!("closed: {r}"), rf),
        }
    }
}

/// The pull requests (and issues) linked to `item` by record `to`.
fn prs_of(v: &View, item: u64, to: u64) -> Vec<String> {
    let mut out = BTreeSet::new();
    for r in v.links.records().filter(|r| r.live() && r.seq <= to) {
        if let Ref::Gh { repo, n } = &r.to
            && id_of_ref(&r.from) == Some(item)
        {
            out.insert(format!("gh:{repo}#{n}"));
        }
    }
    out.into_iter().collect()
}

/// Lines a helper returned unmet, under the ticket of its work order.
fn returns(v: &View, schema: &dyn Schema, from: u64, to: u64, rows: &mut Rows) {
    for it in v.items.values().filter(|i| i.kind == "handoff") {
        let Some(h) = set_at(it, "returned", to).filter(|h| h.seq >= from) else {
            continue;
        };
        let Some(now) = at(it, to).filter(|a| !a.voided) else {
            continue;
        };
        let ticket = now
            .text(schema, "item")
            .and_then(|s| parse_id(schema, s).ok())
            .and_then(|id| v.items.get(&id))
            .filter(|t| !HIDDEN.contains(&t.kind.as_str()))
            .and_then(|t| at(t, to))
            .filter(|t| !t.voided);
        let (id, title) = match &ticket {
            Some(t) => (t.it.id, t.title(schema)),
            None => (it.id, now.title(schema)),
        };
        let lines = now.get(schema, "remaining").and_then(Value::as_array);
        let unmet = now
            .get(schema, "returned")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|r| r["met"] == false);
        for r in unmet {
            let line = r["n"]
                .as_u64()
                .and_then(|n| usize::try_from(n.checked_sub(1)?).ok())
                .and_then(|n| lines?.get(n)?.as_str())
                .unwrap_or("a line of the work order");
            let why = r["why"].as_str().unwrap_or("no reason given");
            let text = format!("not met: {} (why: {})", clip(line, TEXT), clip(why, TEXT));
            rows.add(
                "scope_cuts",
                id,
                &title,
                (-h.meta.t, 0),
                text,
                display(it.id),
            );
        }
    }
}

/// Statements taken back by another record: a `supersedes` or `corrects` link,
/// or a receipt that says what it `reverses`.
fn taken_back(v: &View, schema: &dyn Schema, from: u64, to: u64, rows: &mut Rows) {
    let shown = |id: u64| -> Option<String> {
        let it = v.items.get(&id)?;
        let a = at(it, to).filter(|a| !a.voided && !HIDDEN.contains(&it.kind.as_str()))?;
        Some(a.title(schema))
    };
    for r in v.links.records() {
        if !r.live() || r.seq < from || r.seq > to {
            continue;
        }
        // needs lane 8A: the `corrects` link type
        let how = match r.ty.as_str() {
            "supersedes" => "superseded by",
            "corrects" => "corrected by",
            _ => continue,
        };
        let (Some(newer), Some(older)) = (id_of_ref(&r.from), id_of_ref(&r.to)) else {
            continue;
        };
        if let (Some(title), Some(_)) = (shown(older), shown(newer)) {
            let text = if crate::impact::stands(v, &display(older), r.seq) {
                format!("disputed by {}, still in force", display(newer))
            } else {
                format!("{how} {}", display(newer))
            };
            rows.add("corrections", older, &title, (-r.at, 0), text, r.display());
        }
    }
    // needs lane 8D: the `reverses` receipt key
    for j in v.journal.values() {
        if j.first_seq < from || j.first_seq > to {
            continue;
        }
        let reverses = j.blob.str("reverses");
        let Some(what) = reverses.as_deref() else {
            continue;
        };
        let item = if let Some(no) = what.strip_prefix("cm-").and_then(|n| n.parse::<u64>().ok()) {
            v.comments
                .values()
                .flatten()
                .find(|c| c.no == no)
                .map(|c| c.item)
        } else {
            what.strip_prefix("rc-")
                .and_then(|n| n.parse::<u64>().ok())
                .and_then(|no| v.journal.get(&no))
                .and_then(|j| j.touched.keys().next().copied())
        };
        if let Some(id) = item
            && let Some(title) = shown(id)
        {
            let text = if crate::impact::stands(v, what, j.first_seq) {
                format!("{what} is disputed, still in force")
            } else {
                format!("{what} was withdrawn")
            };
            let rf = format!("rc-{}", j.no);
            rows.add("corrections", id, &title, (-j.meta.t, 0), text, rf);
        }
    }
}

/// What Flynn said inside the range, under the item it was said on.
fn said(v: &View, schema: &dyn Schema, from: u64, to: u64, cx: &DrawCx<'_>, rows: &mut Rows) {
    let seq: BTreeMap<u64, u64> = v
        .comments
        .values()
        .flatten()
        .map(|c| (c.no, c.seq))
        .collect();
    // `@said` lists a page at a time, newest first: start at the range's end
    let after = seq
        .iter()
        .filter(|(_, s)| **s > to)
        .map(|(no, _)| *no)
        .min();
    let mut id = after.map_or_else(
        || crate::said::REGISTRY.to_owned(),
        |no| format!("{}/cm-{no}", crate::said::REGISTRY),
    );
    loop {
        let Some(page) = crate::said::read(v, &id, SAID_BYTES, display, cx.local) else {
            return;
        };
        let mut last = None;
        for r in page["said"].as_array().into_iter().flatten() {
            let Some(no) = r["comment"]
                .as_str()
                .and_then(|c| c.strip_prefix("cm-")?.parse::<u64>().ok())
            else {
                continue;
            };
            if seq.get(&no).is_none_or(|s| *s < from) {
                return;
            }
            last = Some(no);
            // words he has disputed are not something he said
            let label = r["label"].as_str();
            if label == Some("disputed") {
                continue;
            }
            let Some(item) = r["item"]
                .as_str()
                .and_then(|s| parse_id(schema, s).ok())
                .and_then(|n| v.items.get(&n))
                .filter(|i| !HIDDEN.contains(&i.kind.as_str()))
                .and_then(|i| at(i, to))
            else {
                continue;
            };
            let who = match label {
                Some("relayed") => "Flynn (relayed)",
                _ => "Flynn",
            };
            let mut text = format!(
                "{who}: \"{}\"",
                clip(r["words"].as_str().unwrap_or(""), TEXT)
            );
            for q in r["qs"].as_array().into_iter().flatten() {
                if let (Some(asked), Some(choice)) = (q["q"].as_str(), q["choice"].as_str()) {
                    text.push_str(&format!("; {} -> {choice}", clip(asked, TITLE)));
                }
            }
            let title = item.title(schema);
            let rank = (-i64::try_from(no).unwrap_or(i64::MAX), 0);
            rows.add(
                "decided",
                item.it.id,
                &title,
                rank,
                text,
                format!("cm-{no}"),
            );
        }
        match (page.get("older"), last) {
            (Some(_), Some(no)) => id = format!("{}/cm-{no}", crate::said::REGISTRY),
            _ => return,
        }
    }
}

/// How things stood at the end of the range: what waits on Flynn, what is
/// being worked on and what is blocked.
fn standing(v: &View, schema: &dyn Schema, to: u64, cx: &DrawCx<'_>, rows: &mut Rows) {
    let live = v.any_entry && to >= v.last_seq;
    // a claim lapses with time, not with a record: at the head that is now
    let t_end = if live { cx.now } else { time_of(v, to) };
    // the claim that held each item when the range ended
    let mut held: BTreeMap<u64, &flynnos_items::model::ClaimRec> = BTreeMap::new();
    for c in v.claims.values() {
        let gone = c.ended.as_ref().is_some_and(|e| e.seq <= to);
        if c.seq <= to && !gone && c.expires_ms > t_end {
            for item in c.items.keys() {
                let e = held.entry(*item).or_insert(c);
                if e.seq < c.seq {
                    *e = c;
                }
            }
        }
    }
    let open = |id: u64| {
        v.items
            .get(&id)
            .and_then(|i| at(i, to))
            .is_some_and(|a| a.open())
    };
    let mut blocks: BTreeMap<u64, Vec<(u64, String)>> = BTreeMap::new();
    let mut blocked: BTreeMap<u64, Vec<(u64, String)>> = BTreeMap::new();
    for r in v.links.records() {
        if r.ty != "blocks" || !r.live() || r.seq > to {
            continue;
        }
        if let (Some(a), Some(b)) = (id_of_ref(&r.from), id_of_ref(&r.to))
            && open(a)
            && open(b)
        {
            blocks.entry(a).or_default().push((b, r.display()));
            blocked.entry(b).or_default().push((a, r.display()));
        }
    }
    for it in v.items.values() {
        if !is_ticket(it.id) || HIDDEN.contains(&it.kind.as_str()) {
            continue;
        }
        let Some(now) = at(it, to).filter(At::open) else {
            continue;
        };
        let title = now.title(schema);
        let changed = it.history.iter().rev().find(|h| h.seq <= to);
        let (last_t, last_rc) = changed.map_or((0, 0), |h| (h.meta.t, h.meta.rc));
        let status = now.status().unwrap_or("open");
        let waiting_on = now.text(schema, "waiting_on");

        // what Flynn has to answer: a ticket that waits on him, or an open
        // question, which needs no `waiting_on`
        // at the head, what the board says of it: his answer ends a wait on him
        let wait = if live { (cx.wait)(it.id) } else { None };
        let on_him = wait.as_ref().filter(|w| w.0.on == On::Flynn);
        let answered = it.kind != "question" && on_him.is_some_and(|w| w.1 == WaitState::Met);
        let asks = waiting_on
            .filter(|w| names_owner(w))
            .map(|w| (clip(w, TEXT), "waiting_on"))
            .or_else(|| (it.kind == "question").then(|| ("an open question".to_owned(), "status")))
            .or_else(|| {
                // a wait on him stated on a release or a comment; one that
                // names a question is listed as that question
                let (w, _, _) = on_him.filter(|w| !w.0.reff.starts_with("FT-"))?;
                Some((clip(&format!("waits on Flynn: {}", w.then), TEXT), "status"))
            })
            .filter(|_| !answered);
        if let Some((what, field)) = asks {
            let (since, rc) =
                set_at(it, field, to).map_or((last_t, last_rc), |h| (h.meta.t, h.meta.rc));
            let frees = blocks.get(&it.id).map_or(0, Vec::len);
            let mut text = format!("{what}; since {}", (cx.local)(since));
            if frees > 0 {
                text.push_str(&format!("; frees {frees}"));
            }
            let rank = (-i64::try_from(frees).unwrap_or(0), since);
            rows.add(
                "waiting_on_flynn",
                it.id,
                &title,
                rank,
                text,
                format!("rc-{rc}"),
            );
        }

        // an epic is "active" for as long as it lasts: only a claim says
        // somebody is on it
        let claim = held.get(&it.id);
        let active = now.group() == Some(Group::Active) && it.kind != "epic";
        if claim.is_some() || active {
            let (holder, rc) = match claim {
                Some(c) => (
                    format!("held by {} ({})", c.holder.agent, c.holder.session),
                    c.rc,
                ),
                None => ("nobody holds it".to_owned(), last_rc),
            };
            let mut text = format!("{status}; {holder}");
            if let Some(w) = wait.as_ref().and_then(|(w, state, _)| wait_line(w, *state)) {
                text.push_str(&format!("; {w}"));
            }
            rows.add(
                "in_progress",
                it.id,
                &title,
                (-last_t, 0),
                text,
                format!("rc-{rc}"),
            );
        }

        for (by, lk) in blocked.get(&it.id).into_iter().flatten() {
            let text = format!("blocked by {}", display(*by));
            rows.add("blocked", it.id, &title, (-last_t, 0), text, lk.clone());
        }
        if now.group() == Some(Group::Waiting)
            && let Some(w) = waiting_on.filter(|w| !names_owner(w))
        {
            let rc = set_at(it, "waiting_on", to).map_or(last_rc, |h| h.meta.rc);
            let text = format!("{status}; waiting on {}", clip(w, TEXT));
            rows.add(
                "blocked",
                it.id,
                &title,
                (-last_t, 0),
                text,
                format!("rc-{rc}"),
            );
        }
    }
}

/// The body drawn for the records `from` to `to`, both included:
/// `{from_m, to_m, ended, counts, sections: [{key, title, rows: [{id, title,
/// lines: [{text, ref}]}]}]}`. Empty sections are left out.
pub fn draw(v: &View, schema: &dyn Schema, from: u64, to: u64, cx: &DrawCx<'_>) -> Value {
    let mut rows = Rows::default();
    if v.any_entry && from <= to {
        events(v, schema, from, to, &mut rows);
        returns(v, schema, from, to, &mut rows);
        taken_back(v, schema, from, to, &mut rows);
        said(v, schema, from, to, cx, &mut rows);
        standing(v, schema, to, cx, &mut rows);
    }
    let (counts, sections) = rows.into_json();
    json!({"from_m": from, "to_m": to, "ended": (cx.local)(time_of(v, to)),
        "counts": counts, "sections": sections})
}

/// What an in-progress ticket's wait says. A wait that has been met is over;
/// one the watcher cannot judge is not mentioned.
fn wait_line(w: &Wake, state: WaitState) -> Option<String> {
    let what = format!("{} {}", w.on.as_str(), w.reff);
    let line = match state {
        WaitState::Waiting => format!("waits on {what}"),
        WaitState::Met => format!("the wait on {} is over", what.trim_end()),
        WaitState::Unknown => return None,
    };
    Some(clip(&line, TEXT))
}

/// What the waits of one draw are judged with. PERISCOPE's state file is read
/// here, once and before the store lock is taken.
fn waits_cx<S: disc::Store>(core: &Core<S>, now: i64) -> WaitCx<'_> {
    let cx = WaitCx::of(core, now);
    cx.load();
    cx
}

/// Drops rows, last section first, until `out` fits in `max` bytes. The
/// counts stay whole.
pub fn fit(out: &mut Value, max: usize) {
    let max = max.saturating_sub(AROUND);
    while out.to_string().len() > max {
        let Some(sections) = out["sections"].as_array_mut() else {
            return;
        };
        let Some(s) = sections.last_mut() else {
            return;
        };
        let more = s["more"].as_u64().unwrap_or(0) + 1;
        let empty = s["rows"].as_array_mut().is_none_or(|r| {
            r.pop();
            r.is_empty()
        });
        if empty {
            sections.pop();
        } else {
            s["more"] = json!(more);
        }
        out["cut"] = json!("rows left out to fit; the counts are whole");
    }
}

/// The live status update numbered `n`.
fn update(v: &View, n: u64) -> Option<&ItemState> {
    v.items
        .get(&make_id(STATUS_UPDATE_PREFIX, n)?)
        .filter(|i| i.kind == STATUS_UPDATE && !i.voided)
}

fn marker(it: &ItemState, field: &str) -> Option<u64> {
    it.fields.get(field).and_then(Value::as_u64)
}

/// The first record after what `su` covers.
fn after(v: &View, su: &ItemState) -> u64 {
    if let Some(to) = marker(su, "to_m") {
        return to.saturating_add(1);
    }
    // no range written: everything up to the write that made it
    v.journal
        .get(&su.created.rc)
        .map_or(0, |j| j.first_seq + u64::from(j.count))
}

/// Where a draft with no update to start from begins, and what that leaves
/// out.
fn newest_span(head: u64) -> (u64, Option<String>) {
    let from = head.saturating_sub(SPAN - 1);
    let note = (from > 0).then(|| {
        format!(
            "records before m:{from} are not drawn, as there is no status update to start from; get @status/all draws them"
        )
    });
    (from, note)
}

/// An update as written: what the writer said, never redrawn.
fn written(su: &ItemState, local: &dyn Fn(i64) -> String) -> Value {
    let mut out = json!({"id": display(su.id), "at": local(su.created.t), "by": su.created.agent});
    for key in ["title", "health", "judgement", "from_m", "to_m"] {
        if let Some(x) = su.fields.get(key) {
            out[key] = x.clone();
        }
    }
    out
}

/// The fields of `get @status` and `get @status/<SU-n>`; `id` is the whole id
/// asked for. `None`: not found.
pub(crate) fn registry<S: disc::Store>(
    core: &Core<S>,
    id: &str,
    _who: &Ident,
    max_bytes: usize,
) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let rest = id.strip_prefix("@status")?;
    let all = rest == "/all";
    let (named, own) = match rest.strip_prefix('/') {
        None if rest.is_empty() => (None, false),
        Some("all") => (None, false),
        None => return None,
        Some(r) => {
            let (su, own) = match r.strip_suffix("/body") {
                Some(su) => (su, true),
                None => (r, false),
            };
            let n: u64 = norm_id(su).strip_prefix("SU-")?.parse().ok()?;
            (Some(n), own)
        }
    };
    let schema = core.store.schema().clone();
    let local = |t: i64| core.local(t);
    let now = core.store.read(|_, now| now);
    let waits = waits_cx(core, now);
    core.store.read(|v, _| -> Option<Value> {
        let head = if v.any_entry { v.last_seq } else { 0 };
        let wait = |ticket: u64| wait_of(v, &waits, ticket);
        let cx = DrawCx {
            now,
            local: &local,
            wait: &wait,
        };
        let su = match named {
            Some(n) => Some(update(v, n)?),
            None if all => None,
            None => flynnos_records::status_updates(v, None).next(),
        };
        if own {
            let su = su?;
            let mut out = written(su, &local);
            if let Some(body) = su.fields.get("body") {
                out["body"] = body.clone();
            }
            if let (Some(from), Some(to)) = (marker(su, "from_m"), marker(su, "to_m")) {
                let mut drawn = draw(v, &*schema, from, to.min(head), &cx);
                let typed = out.get("body").map_or(0, |b| b.to_string().len());
                fit(&mut drawn, max_bytes.saturating_sub(typed));
                out["drawn"] = drawn;
            } else {
                out["note"] = json!("no from_m and to_m, so nothing is drawn for this update");
            }
            return Some(out);
        }
        let (from, left_out) = match su {
            Some(s) => (after(v, s), None),
            None if all => (0, None),
            None => newest_span(head),
        };
        let mut out = draw(v, &*schema, from, head, &cx);
        if let Some(note) = left_out {
            out["left_out"] = json!(note);
        }
        if let Some(s) = su {
            out["since"] = written(s, &local);
            out["since"]["own_body"] = json!(format!("get @status/{}/body", display(s.id)));
        }
        // the range to write the next update with: add a title, health and
        // judgement
        if from <= head && v.any_entry {
            out["write"] = json!({"from_m": from, "to_m": head});
        }
        fit(&mut out, max_bytes);
        Some(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, Core};
    use flynnos_items::model::Actor;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_sextant::Door;
    use flynnos_tron::{Tron, TronConfig};
    use std::sync::Arc;

    #[test]
    fn regression_review_a_first_draft_draws_the_newest_records_and_says_so() {
        assert_eq!(newest_span(10), (0, None));
        let (from, note) = newest_span(SPAN + 500);
        assert_eq!(from, 501);
        assert!(note.unwrap().contains("get @status/all"));
    }

    #[test]
    fn the_watcher_file_is_read_once_and_before_the_store_lock() {
        let zone = flynnos_platform::HomeZone::default();
        let tron = Tron::boot(
            disc_store_file::MemStore::new(),
            crate::default_plugins(&zone).expect("the plugins load"),
            TronConfig::default(),
            Arc::new(ManualClock::new(1_800_000_000_000)),
            Arc::new(CounterRng::default()),
        )
        .expect("the kernel boots");
        let mut core = Core::new(
            Arc::new(tron),
            Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: zone,
            },
        );
        let state = std::env::temp_dir().join(format!(
            "flynnos-mcp-status-draw-{}.json",
            std::process::id()
        ));
        let merged = json!({"periscope": 2,
            "repos": [{"repo": "example/app", "team": "core", "main": "main"}],
            "state": {"example/app": {"polled": 1_800_000_000_000i64}},
            "events": [{"repo": "example/app", "team": "core", "at": 1_800_000_000_000i64,
                "kind": "merged", "pr": 3, "title": "glue", "refs": []}],
            "tracks": []});
        std::fs::write(&state, merged.to_string()).unwrap();
        core.brief_cfg.periscope_state = Some(state.clone());
        let who = Ident {
            actor: Some(Actor {
                agent: "a".into(),
                session: "a-conn".into(),
            }),
            door: Door::Local,
            scopes: None,
        };
        let call = |tool: &str, args: Value| {
            let r = core.call(tool, args.as_object().cloned(), &who);
            assert!(!r.is_error.unwrap_or(false), "{tool}: {r:?}");
            r.structured_content.clone().unwrap_or(Value::Null)
        };
        let plan = call(
            "plan",
            json!({"ops":[{"op":"create","kind":"task","fields":{"subject":"alpha"}}]}),
        );
        call(
            "apply",
            json!({"plan_id": plan["plan_id"], "idempotency_key": "k-sd-unit-1"}),
        );
        let held = call(
            "claim",
            json!({"ids":["FT-1"],"idempotency_key":"k-sd-unit-2"}),
        );
        call(
            "release",
            json!({"claim": held["data"]["claim"], "token": held["data"]["token"],
                "disposition": "waiting", "wake": {"on":"merge","ref":"#3","then":"go on"},
                "idempotency_key": "k-sd-unit-3"}),
        );
        let waits = waits_cx(&core, core.store.read(|_, now| now));
        // gone: what was read above is all there is to judge with
        std::fs::remove_file(&state).unwrap();
        let ticket = parse_id(&**core.store.schema(), "FT-1").unwrap();
        for _ in 0..2 {
            let (_, state, _) = core
                .store
                .read(|v, _| wait_of(v, &waits, ticket))
                .expect("a wait");
            assert_eq!(state, WaitState::Met);
        }
    }
}

//! What Home needs from the store and the machine (Portal stage 3).
//!
//! * The digest ("since you last looked", F-057.1): worked out from the item
//!   store's read model, the same history the MCP `brief` reads its
//!   "changes since" from, but rendered for a person. Finished work comes
//!   first (closed tickets, status updates, decisions), then the other changes
//!   grouped by workstream (the category's own label, else the kind in words),
//!   never by agent, and readings and checkpoints are only counted (FT-1677).
//!   Many small changes become one line per outcome (shipped, reported,
//!   decided, proposed, opened, stuck, updated), with a few titles and a count. Claims
//!   and link records are bookkeeping and
//!   are left out. The owner's own changes are not news to the owner and are
//!   left out. With no "caught up" mark and no look-back asked for, no change
//!   is listed: nothing is invented (RL-16, F-054).
//!   What needs the owner and the open loops are the current state, not
//!   activity, so they are listed whatever the mark is.
//!   Copied from `brief` on purpose, not shared: `brief.rs` is being edited in
//!   another lane (its positions are the same: a change is "after" a mark `P`
//!   when its ledger seq is at least `P`, and the head is the last seq plus
//!   one, 0 for an empty ledger, the convention of the item index).
//! * The one "caught up" mark, kept across devices (so what was seen on the
//!   phone is not news on the Mac): a TRON setting (`portal_seen`, in
//!   `flynnos_tron::settings`), written with who, when and why, forward only,
//!   and rebuilt from the ledger when the daemon opens, so a restore brings
//!   back the mark that history had.
//! * The health strip: RECOGNIZER's last reading of this machine, this
//!   daemon's build, and the Up board (every watched device, worst first).

use crate::portal_find::{HIDDEN_KINDS, Labels, TITLE_FIELDS, clip, plain_str};
use flynnos_auth::portal_session::{Principal as WhoPrincipal, Stamp};
use flynnos_devices::health::{Board, Level, State};
use flynnos_items::ids::display;
use flynnos_items::model::{Event, FieldMap, ItemState, Meta, View};
use flynnos_items::schema::{Schema, is_sensitive};
use flynnos_mcp::waiting::{Marks, OWNER, in_lane, on_flynn, standing_ask};
use flynnos_portal_api::{BuildInfo, CaughtUpError, DigestQuery, HomeSource};
use flynnos_tickets::computed::{group_of, names_owner};
use flynnos_tickets::kinds::{self, Group, is_ticket, parent_code};
use flynnos_tron::{Principal, Tron};
use recognizer::SystemStatus;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The name the owner's own writes carry.
/// The most groups, lines' sample titles and rows in the answer.
const MAX_GROUPS: usize = 12;
const SAMPLE: usize = 3;
const MAX_ROWS: usize = 20;
/// The most rows a Focus group lists; its total counts them all.
const FOCUS_ROWS: usize = 5;
const MAX_TITLE: usize = 120;
/// Statuses that make a changed item "stuck".
const STUCK: [&str; 3] = ["waiting", "blocked", "waiting_parts"];
/// Statuses of an item that was closed but not shipped.
const NOT_SHIPPED: [&str; 5] = ["canceled", "skipped", "dropped", "wont_fix", "rejected"];
/// A reading of this machine older than this is "stale".
const STALE_S: i64 = 300;

/// What happened to an item, best news first (also the order of the lines).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    Shipped,
    /// A new status update (only in the finished lines).
    Reported,
    /// A decision whose status became `decided`.
    Decided,
    /// A decision still being talked over.
    Proposed,
    Opened,
    Stuck,
    Updated,
}

impl Outcome {
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Shipped => "shipped",
            Outcome::Reported => "reported",
            Outcome::Decided => "decided",
            Outcome::Proposed => "proposed",
            Outcome::Opened => "opened",
            Outcome::Stuck => "stuck",
            Outcome::Updated => "updated",
        }
    }
}

/// The ledger position now: last seq plus one, 0 for an empty ledger.
fn head_of(v: &View) -> u64 {
    if v.any_entry { v.last_seq + 1 } else { 0 }
}

fn title_of(spec: Option<&flynnos_items::schema::KindSpec>, it: &ItemState) -> Option<String> {
    let spec = spec?;
    TITLE_FIELDS
        .iter()
        .find_map(|f| plain_str(spec, it, f))
        .map(|t| clip(t, MAX_TITLE))
}

fn status_of<'a>(
    spec: Option<&flynnos_items::schema::KindSpec>,
    it: &'a ItemState,
) -> Option<&'a str> {
    plain_str(spec?, it, "status")
}

/// The outcome of `it` for changes at or after `from` by anyone but the
/// owner, or `None` when there are none worth a line. `comments` are the
/// item's comments.
pub fn outcome_of(
    spec: Option<&flynnos_items::schema::KindSpec>,
    it: &ItemState,
    comments: &[(u64, &Meta)],
    from: u64,
) -> Option<Outcome> {
    let fresh = |seq: u64, m: &Meta| seq >= from && m.agent != OWNER;
    let status = status_of(spec, it);
    let decision = it.kind == flynnos_records::kinds::DECISION;
    let says_decided = |f: &FieldMap| f.get("status").and_then(Value::as_str) == Some("decided");
    let mut best: Option<Outcome> = None;
    let mut note = |o: Outcome| best = Some(best.map_or(o, |b| b.min(o)));
    for h in it.history.iter().filter(|h| fresh(h.seq, &h.meta)) {
        match &h.ev {
            Event::Created { fields, .. } => note(if decision {
                match status {
                    Some("decided") if says_decided(fields) => Outcome::Decided,
                    None | Some("proposed" | "discussing") => Outcome::Proposed,
                    _ => Outcome::Updated,
                }
            } else {
                Outcome::Opened
            }),
            Event::Closed { .. } => note(if status.is_some_and(|s| NOT_SHIPPED.contains(&s)) {
                Outcome::Updated
            } else {
                Outcome::Shipped
            }),
            Event::Patched { set, .. } => note(
                if decision && status == Some("decided") && says_decided(set) {
                    Outcome::Decided
                } else if set.contains_key("status") && status.is_some_and(|s| STUCK.contains(&s)) {
                    Outcome::Stuck
                } else {
                    Outcome::Updated
                },
            ),
            Event::Moved { .. }
            | Event::Reopened { .. }
            | Event::Tagged { .. }
            | Event::KindChanged { .. } => note(Outcome::Updated),
            // claims, link records and the rest are bookkeeping, not news
            _ => {}
        }
    }
    if comments.iter().any(|(seq, m)| fresh(*seq, m)) {
        note(Outcome::Updated);
    }
    best
}

/// A code or a kind name in words, for one with no label: `open_loop` is
/// `Open loop`, `home.roof_work` is `Home · Roof work`.
fn words(code: &str) -> String {
    let part = |p: &str| {
        let p = p.replace(['_', '-'], " ");
        let mut c = p.chars();
        c.next()
            .map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
    };
    code.split('.')
        .map(part)
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

/// A workstream's name for a person: the category records' labels (area
/// first), never the raw code.
fn group_name(labels: &Labels, code: &str) -> String {
    let label = |c: &str| labels.get(c).map_or_else(|| words(c), str::to_owned);
    match parent_code(code) {
        // a category nobody labelled says its area in the words already
        Some(area) if labels.get(code).is_some() => {
            format!("{} \u{b7} {}", label(area), label(code))
        }
        _ => label(code),
    }
}

// outcome -> (id number, display id, title)
type Lines = BTreeMap<Outcome, Vec<(u64, String, Option<String>)>>;

fn lines_json(lines: Lines) -> Vec<Value> {
    lines
        .into_iter()
        .map(|(o, mut items)| {
            // newest items first
            items.sort_by_key(|(n, _, _)| std::cmp::Reverse(*n));
            let count = items.len();
            let sample: Vec<Value> = items
                .into_iter()
                .take(SAMPLE)
                .map(|(_, id, title)| json!({"id": id, "title": title}))
                .collect();
            json!({"outcome": o.name(), "count": count, "items": sample})
        })
        .collect()
}

/// The digest body for changes at or after `from` (`None`: list no changes).
pub fn build_digest(v: &View, schema: &dyn Schema, from: Option<u64>) -> Value {
    use flynnos_records::kinds::{CHECKPOINT, DECISION, STATUS_UPDATE};
    let mut finished = Lines::new();
    let mut groups: BTreeMap<String, Lines> = BTreeMap::new();
    let (mut readings, mut checkpoints) = (0usize, 0usize);
    let mut changed = 0usize;
    if let Some(from) = from {
        let labels = Labels::of(v, schema);
        for (n, it) in &v.items {
            if it.voided || HIDDEN_KINDS.contains(&it.kind.as_str()) {
                continue;
            }
            let spec = schema.kind(&it.kind);
            let cs: Vec<(u64, &Meta)> = v
                .comments
                .get(n)
                .map(|l| l.iter().map(|c| (c.seq, &c.meta)).collect())
                .unwrap_or_default();
            let Some(o) = outcome_of(spec, it, &cs, from) else {
                continue;
            };
            changed += 1;
            // there are hundreds of these: a count says enough
            if it.kind == flynnos_assets::kinds::READING {
                readings += 1;
                continue;
            }
            if it.kind == CHECKPOINT {
                checkpoints += 1;
                continue;
            }
            let row = (*n, display(*n), title_of(spec, it));
            let done = match o {
                Outcome::Shipped if is_ticket(&it.kind) => Some(o),
                Outcome::Opened if it.kind == STATUS_UPDATE => Some(Outcome::Reported),
                Outcome::Decided if it.kind == DECISION => Some(o),
                _ => None,
            };
            if let Some(o) = done {
                finished.entry(o).or_default().push(row);
                continue;
            }
            let group = spec
                .and_then(|s| plain_str(s, it, "category"))
                .map_or_else(|| words(&it.kind), |c| group_name(&labels, c));
            groups
                .entry(clip(&group, 60))
                .or_default()
                .entry(o)
                .or_default()
                .push(row);
        }
    }
    let mut rows: Vec<(String, usize, usize, Lines)> = groups
        .into_iter()
        .map(|(name, lines)| {
            let news: usize = lines
                .iter()
                .filter(|(o, _)| **o != Outcome::Updated)
                .map(|(_, l)| l.len())
                .sum();
            let all: usize = lines.values().map(Vec::len).sum();
            (name, news, all, lines)
        })
        .collect();
    // the workstreams with the most news first, then the busiest, then by name
    rows.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)).then(a.0.cmp(&b.0)));
    let hidden_groups = rows.len().saturating_sub(MAX_GROUPS);
    let groups_json: Vec<Value> = rows
        .into_iter()
        .take(MAX_GROUPS)
        .map(|(name, _, total, lines)| {
            json!({"name": name, "total": total, "lines": lines_json(lines)})
        })
        .collect();
    json!({"finished": lines_json(finished), "groups": groups_json,
           "rolled": {"readings": readings, "checkpoints": checkpoints},
           "hidden_groups": hidden_groups, "changed_total": changed})
}

/// Rows of "needs you" with the titles run through the same sensitivity
/// filter as everything else (`plain_str`: never a field the kind marks
/// sensitive), and rows of hidden kinds (people) dropped. The plugin's own
/// title is not used. Returns the rows and how many were dropped.
pub fn clean_needs(v: &View, schema: &dyn Schema, rows: &[Value]) -> (Vec<Value>, usize) {
    let mut out = Vec::new();
    let mut dropped = 0;
    for r in rows {
        let item = r
            .get("id")
            .and_then(Value::as_str)
            .and_then(|s| flynnos_items::plan::parse_id(schema, s).ok())
            .and_then(|n| v.items.get(&n).map(|it| (n, it)));
        let Some((n, it)) = item else {
            dropped += 1;
            continue;
        };
        if it.voided || HIDDEN_KINDS.contains(&it.kind.as_str()) {
            dropped += 1;
            continue;
        }
        out.push(json!({
            "id": display(n),
            "kind": it.kind,
            "title": title_of(schema.kind(&it.kind), it),
        }));
    }
    (out, dropped)
}

/// The most choices of a question a row carries.
const MAX_CHOICES: usize = 8;

/// `waiting_on` as the one line of what he has to do: the leading "owner" or
/// "Flynn" and its punctuation taken off. `None` when nothing is left, so the
/// page says it has no note instead of making one up (RL-16).
fn ask_of(waiting_on: &str) -> Option<String> {
    if !names_owner(waiting_on) {
        return None;
    }
    let rest = waiting_on
        .trim_start()
        .trim_start_matches(|c: char| c.is_ascii_alphabetic())
        .trim_start_matches(|c: char| c.is_whitespace() || ":;,.-\u{2013}\u{2014}".contains(c))
        .trim_end();
    let mut chars = rest.chars();
    let first = chars.next()?;
    Some(clip(
        &first.to_uppercase().chain(chars).collect::<String>(),
        MAX_TITLE,
    ))
}

/// Since when the item has named the owner in `waiting_on` without a break;
/// for one that never did (an asked question), since it was made.
fn waiting_since(it: &ItemState) -> i64 {
    let named = |m: &FieldMap| {
        m.get("waiting_on")
            .and_then(Value::as_str)
            .is_some_and(names_owner)
    };
    let mut since = None;
    for h in it.history.iter().rev() {
        let (set, unset, before) = match &h.ev {
            Event::Patched { set, unset, before } => (set, unset, before),
            Event::KindChanged {
                set, unset, before, ..
            } => (set, unset, before),
            Event::Created { fields, .. } => {
                if named(fields) {
                    since = Some(h.meta.t);
                }
                break;
            }
            _ => continue,
        };
        if unset.iter().any(|f| f == "waiting_on") {
            break;
        }
        if set.contains_key("waiting_on") {
            if !named(set) {
                break;
            }
            since = Some(h.meta.t);
            if !named(before) {
                break;
            }
        }
    }
    since.unwrap_or(it.created.t)
}

/// The status a waiting ticket goes back to when it stops waiting: the one it
/// had before, else its kind's usual open one. `None` when it is not waiting.
fn status_back(it: &ItemState) -> Option<String> {
    if group_of(it) != Some(Group::Waiting) {
        return None;
    }
    let def = kinds::def(&it.kind)?;
    let open = |s: &str| {
        matches!(
            def.group_of(s),
            Some(Group::Backlog | Group::Todo | Group::Active)
        )
    };
    let now = it.fields.get("status").and_then(Value::as_str);
    let before = it.history.iter().rev().find_map(|h| match &h.ev {
        Event::Patched { set, before, .. } if set.get("status").and_then(Value::as_str) == now => {
            before.get("status").and_then(Value::as_str)
        }
        _ => None,
    });
    Some(
        before
            .filter(|s| open(s))
            .unwrap_or_else(|| def.open_status())
            .to_owned(),
    )
}

/// What a row of the Portal's waiting list needs beyond its title (FT-2022):
/// the version to write against, what he has to do, since when, the status to
/// hand it back in, and an asked question's choices. A field the kind marks
/// sensitive is never read.
fn add_waiting_detail(v: &View, schema: &dyn Schema, marks: &Marks, row: &mut Value, now: i64) {
    let Some((n, it)) = row
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| flynnos_items::plan::parse_id(schema, s).ok())
        .and_then(|n| v.items.get(&n).map(|it| (n, it)))
    else {
        return;
    };
    // he cleared its notice at this version and comment; a later change or
    // comment shows it again
    let talk = v
        .comments
        .get(&n)
        .and_then(|c| c.last())
        .map_or(0, |c| c.no);
    if talk > 0 {
        row["comment_no"] = json!(talk);
    }
    // what the buttons can do: "Done" takes his name off `waiting_on`, so a
    // ticket that only a release hands him has none; another kind only opens
    if !is_ticket(&it.kind) {
        row["acts"] = json!("open");
    } else if !in_lane(v, schema, it, now) {
        row["acts"] = json!("later");
    }
    let no = v.wait_no(n);
    if no > 0 {
        row["wait_no"] = json!(no);
        if let Some(then) = standing_ask(v, n) {
            row["ask"] = json!(clip_words(
                &flynnos_items::ids::scrub_person_ids(&then),
                MAX_TITLE
            ));
        }
    }
    if marks.cleared(v, it) {
        row["cleared"] = json!(true);
    }
    let spec = schema.kind(&it.kind);
    let plain = |f: &str| spec.and_then(|s| plain_str(s, it, f));
    row["v"] = json!(format!("v:{}", it.version));
    row["since_ms"] = json!(waiting_since(it));
    if let Some(a) = plain("waiting_on").and_then(ask_of) {
        row["ask"] = json!(a);
    }
    if let Some(back) = status_back(it) {
        row["back"] = json!(back);
    }
    if let Some(s) = plain("start") {
        row["start"] = json!(s);
    }
    if it.kind == "question" && plain("status") == Some("asked") {
        row["asked"] = json!(true);
        let secret = spec
            .and_then(|s| s.field("choices"))
            .is_some_and(|f| is_sensitive(&f.ty));
        if let Some(Value::Array(c)) = it.fields.get("choices").filter(|_| !secret) {
            row["choices"] = json!(c.iter().take(MAX_CHOICES).collect::<Vec<_>>());
        }
    }
}

/// The Home screen's Focus groups (FT-2022): the owner's own open tickets,
/// those being worked on, and those blocked or waiting. The lane is the
/// tickets plugin's own computed field, the one behind the brief and the bell,
/// so they cannot disagree. What needs him is `needs_flynn`, not repeated
/// here. Newest change first.
fn focus(v: &View, schema: &dyn Schema, now: i64) -> Value {
    let (mut asks, mut doing, mut waiting) = (Vec::new(), Vec::new(), Vec::new());
    let mut open: Vec<(&u64, &ItemState)> = v
        .items
        .iter()
        .filter(|(_, it)| !it.voided && it.closed.is_none() && is_ticket(&it.kind))
        .collect();
    open.sort_by_key(|(n, it)| std::cmp::Reverse((it.updated.t, **n)));
    for (n, it) in open {
        let computed = schema.computed(v, it, now);
        let lane = computed.get("lane").and_then(Value::as_str);
        if lane == Some("done") {
            continue;
        }
        let row = json!({"id": display(*n)});
        if it.created.agent == OWNER {
            asks.push(row.clone());
        }
        match lane {
            Some("in_progress") => doing.push(row),
            Some("blocked_waiting") => waiting.push(row),
            _ => {}
        }
    }
    let group = |rows: Vec<Value>| {
        let (mut rows, _) = clean_needs(v, schema, &rows);
        let total = rows.len();
        rows.truncate(FOCUS_ROWS);
        json!({"total": total, "rows": rows})
    };
    json!({"asks": group(asks), "doing": group(doing), "waiting": group(waiting)})
}

/// What needs the owner ([`on_flynn`], the list Now, Work and the brief give)
/// and the open loops. A row he cleared is marked, for the bell, and counts
/// here like any other; every one of them is sent, so the bell can say how
/// many and show them.
fn needs_and_loops(v: &View, schema: &dyn Schema, marks: &Marks, now: i64) -> (Value, Value) {
    let asked: Vec<Value> = on_flynn(v, schema, now)
        .into_iter()
        .map(|n| json!({"id": display(n)}))
        .collect();
    let (mut rows, _) = clean_needs(v, schema, &asked);
    let total = rows.len();
    for r in &mut rows {
        add_waiting_detail(v, schema, marks, r, now);
    }
    let mut open = 0;
    rows.retain(|r| {
        r["cleared"] == json!(true) || {
            open += 1;
            open <= MAX_ROWS
        }
    });
    let mut loops: Vec<(i64, u64, Value)> = v
        .items
        .iter()
        .filter(|(_, it)| it.kind == flynnos_records::kinds::OPEN_LOOP)
        .filter(|(_, it)| it.closed.is_none() && !it.voided)
        .filter(|(_, it)| {
            it.fields
                .get("state")
                .and_then(Value::as_str)
                .is_none_or(|s| s == "open")
        })
        .filter_map(|(n, it)| {
            let spec = schema.kind(&it.kind);
            let text = spec.and_then(|s| plain_str(s, it, "text")).unwrap_or("");
            // an agent's wake note is for whoever picks the work up: the brief
            // and the loops page keep it, Home leaves it out. One owed by
            // anyone else stays, without the marker
            let text = match text.trim_start().strip_prefix("WAKE:") {
                Some(_) if owed_by_agent(spec, it) => return None,
                Some(rest) => rest.trim_start(),
                None => text,
            };
            Some((
                it.created.t,
                *n,
                json!({"id": display(*n), "text": clip_words(text, MAX_TITLE)}),
            ))
        })
        .collect();
    loops.sort_by_key(|(t, n, _)| std::cmp::Reverse((*t, *n)));
    let loops_total = loops.len();
    (
        json!({"total": total, "rows": rows}),
        json!({"total": loops_total,
               "rows": loops.into_iter().take(MAX_ROWS).map(|(_, _, j)| j).collect::<Vec<_>>()}),
    )
}

fn owed_by_agent(spec: Option<&flynnos_items::schema::KindSpec>, it: &ItemState) -> bool {
    spec.and_then(|s| plain_str(s, it, "owes"))
        .is_some_and(|o| o.starts_with("agent:"))
}

/// Home's data over the store, RECOGNIZER and the Up board.
pub struct StoreHome<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    tron: Arc<Tron<S>>,
    system: Arc<SystemStatus>,
    up: Board,
    build: BuildInfo,
}

impl<S: disc::Store> StoreHome<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(tron: Arc<Tron<S>>, system: Arc<SystemStatus>, up: Board, build: BuildInfo) -> Self {
        StoreHome {
            tron,
            system,
            up,
            build,
        }
    }
}

impl<S: disc::Store> StoreHome<S>
where
    S::Error: std::fmt::Debug,
{
    /// Move the mark as the person `writer` on `session`: a person on the
    /// web (the ledger records who, when and why), as the command route does.
    pub fn caught_up_as(
        &self,
        writer: &str,
        session: &str,
        head: u64,
    ) -> Result<Value, CaughtUpError> {
        let me = Principal::web_human(writer, session);
        match self
            .tron
            .mark_portal_seen(&me, head, "caught up on Home (Portal)")
        {
            Ok((since, at)) => Ok(json!({"ok": true, "since": since, "since_ms": at})),
            Err(f) if f.code == "ahead_of_ledger" => Err(CaughtUpError::Ahead),
            Err(f) => Err(CaughtUpError::Failed(f.message)),
        }
    }
}

/// The position of the oldest change (by anyone) made at or after `cutoff_ms`,
/// or `head` when nothing was.
fn position_for_cutoff(v: &View, cutoff_ms: i64) -> u64 {
    let hist = v
        .items
        .values()
        .flat_map(|it| it.history.iter().map(|h| (h.seq, h.meta.t)));
    let coms = v.comments.values().flatten().map(|c| (c.seq, c.meta.t));
    hist.chain(coms)
        .filter(|(_, t)| *t >= cutoff_ms)
        .map(|(s, _)| s)
        .min()
        .unwrap_or_else(|| head_of(v))
}

fn now_ms() -> i64 {
    crate::up::now_ms()
}

impl<S: disc::Store + Send + Sync + 'static> HomeSource for StoreHome<S>
where
    S::Error: std::fmt::Debug,
{
    fn digest(&self, q: &DigestQuery) -> Value {
        let reader = self.tron.reader();
        let schema = reader.schema().clone();
        let mark = self.tron.portal_seen(OWNER);
        // read before the read model: marking takes these two the other way round
        let marks = Marks::read(&self.tron);
        reader.read(|v, now| {
            let head = head_of(v);
            // which window: a look-back asked for, else the one mark, else none
            let (mode, from, since_ms) = if let Some(s) = q.since {
                ("since", Some(s.min(head)), None)
            } else if let Some(h) = q.hours {
                let cutoff = now - i64::from(h) * 3_600_000;
                ("hours", Some(position_for_cutoff(v, cutoff)), Some(cutoff))
            } else {
                // a mark ahead of the ledger belongs to a history that is
                // gone (a restore): it is no mark
                match mark.filter(|(p, _)| *p <= head) {
                    Some((p, at)) => ("mark", Some(p), Some(at)),
                    None => ("none", None, None),
                }
            };
            let mut out = build_digest(v, &*schema, from);
            let (needs, loops) = needs_and_loops(v, &*schema, &marks, now);
            let o = out.as_object_mut().expect("object");
            if let Some(p) = crate::portal_proposal::waiting(v, &*schema) {
                o.insert("proposals".into(), p);
            }
            o.insert("mode".into(), json!(mode));
            o.insert("head".into(), json!(head));
            o.insert("since".into(), json!(from));
            o.insert("since_ms".into(), json!(since_ms));
            o.insert("needs_flynn".into(), needs);
            o.insert("open_loops".into(), loops);
            o.insert("focus".into(), focus(v, &*schema, now));
            out
        })
    }

    fn caught_up(&self, who: &Stamp, head: u64) -> Result<Value, CaughtUpError> {
        let WhoPrincipal::Portal(p) = who.principal() else {
            return Err(CaughtUpError::Failed("not a portal session".into()));
        };
        self.caught_up_as(
            who.writer_name(),
            &format!("portal:{}", p.session_id()),
            head,
        )
    }

    fn health(&self) -> Value {
        let now = now_ms();
        let head = self.tron.reader().read(|v, _| head_of(v));
        json!({
            "at_ms": now,
            "arcade": arcade_json(&self.system.json(false), now),
            "portal": {
                "server": self.build.server,
                "web": self.build.web_build(),
                "ledger_head": head,
            },
            "devices": devices_json(&self.up, now),
        })
    }
}

/// At most `max` characters; a longer text ends at a whole word and says
/// that there is more.
fn clip_words(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let head = clip(s, max.saturating_sub(1));
    let whole = head
        .rsplit_once(char::is_whitespace)
        .map_or(&*head, |(a, _)| a);
    format!("{}…", whole.trim_end())
}

fn pick(snap: &Value, ptr: &str) -> Value {
    snap.pointer(ptr).cloned().unwrap_or(Value::Null)
}

/// The machine's own readings, with a plain state. A value nobody collected
/// stays `null`; a snapshot with no tick yet is `unknown`.
pub fn arcade_json(snap: &Value, now_ms: i64) -> Value {
    let at = snap.get("at_ms").and_then(Value::as_i64).filter(|t| *t > 0);
    let age_s = at.map(|t| (now_ms - t).max(0) / 1000);
    let cpu = pick(snap, "/cpu/pct");
    let mem = pick(snap, "/memory/pct");
    let disk = pick(snap, "/disk/pct");
    let temp = pick(snap, "/temp/soc_c");
    let failed = pick(snap, "/failed_units/count");
    let clock = pick(snap, "/clock/synced");
    let mut why: Vec<&str> = Vec::new();
    if failed.as_u64().is_some_and(|n| n > 0) {
        why.push("a service has failed");
    }
    if clock == json!(false) {
        why.push("the clock is not in sync");
    }
    if disk.as_f64().is_some_and(|p| p >= 95.0) {
        why.push("the disk is almost full");
    }
    if temp.as_f64().is_some_and(|t| t >= 80.0) {
        why.push("it is running hot");
    }
    if pick(snap, "/power/ok") == json!(false) {
        why.push("power is low or throttled");
    }
    let mut why: Vec<String> = why.into_iter().map(String::from).collect();
    why.extend(recognizer::limits::warnings(snap));
    let state = match age_s {
        None => "unknown",
        Some(a) if a > STALE_S => "stale",
        Some(_) if !why.is_empty() => "needs",
        Some(_) => "up",
    };
    json!({
        "state": state,
        "why": why,
        "source": snap.get("source").cloned().unwrap_or(Value::Null),
        "age_s": age_s,
        "cpu_pct": cpu,
        "memory_pct": mem,
        "disk_pct": disk,
        "temp_c": temp,
        "uptime_s": snap.get("uptime_s").cloned().unwrap_or(Value::Null),
        "failed_units": failed,
        "clock_synced": clock,
        "updates_pending": pick(snap, "/updates/pending"),
        "backup_ms": pick(snap, "/backup/modified_ms"),
    })
}

/// Every watched device that is switched on, worst first, as the Up board has
/// them. A switched-off watch (the shipped examples are) is only counted in
/// `off`: Home must not draw it as a device that is off (FT-1670).
pub fn devices_json(board: &Board, now_ms: i64) -> Value {
    let mut all = board.snapshot();
    // switched off in the file only: a silent Off one has a why (FT-1798)
    let off = all
        .iter()
        .filter(|s| s.state == State::Off && s.why.is_none())
        .count();
    all.retain(|s| s.state != State::Off);
    // the always-on devices that are down, each machine once: its own silent
    // targets give way to it
    for d in board.devices() {
        if d.status.state != State::Down {
            continue;
        }
        all.retain(|s| !(s.failed == Some(Level::Reachable) && d.targets.contains(&s.id)));
        all.push(d.status);
    }
    all.sort_by(|a, b| (a.state, &a.name).cmp(&(b.state, &b.name)));
    let checked = all.len();
    let worst = all.first().map(|s| s.state);
    let targets: Vec<Value> = all
        .iter()
        .map(|s| {
            let j = s.to_json(now_ms);
            // only what the strip shows: no device or asset ids, no version
            let mut o = serde_json::Map::new();
            for k in [
                "id",
                "name",
                "state",
                "word",
                "important",
                "why",
                "checked_s_ago",
                "seen_s_ago",
            ] {
                if let Some(x) = j.get(k) {
                    o.insert(k.into(), x.clone());
                }
            }
            Value::Object(o)
        })
        .collect();
    json!({"worst": worst.map(|s| s.as_str()), "checked": checked, "off": off, "targets": targets})
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_devices::health::TargetStatus;
    use flynnos_items::TestSchema;
    use flynnos_items::model::HistEntry;
    use flynnos_items::schema::{FieldSpec, FieldType, KindSpec};
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_tron::{Plugins, Principal, Tron, TronConfig};

    fn meta(agent: &str) -> Meta {
        Meta {
            rc: 1,
            t: 1_000,
            agent: agent.into(),
            session: "s".into(),
            wv: 0,
        }
    }

    fn spec() -> KindSpec {
        KindSpec {
            name: "task".into(),
            prefix: "FT".into(),
            parent_kinds: vec![],
            fields: vec![
                FieldSpec::new("title", FieldType::Text { max: 200 }, true, "title"),
                FieldSpec::new("status", FieldType::Text { max: 20 }, false, "status"),
                FieldSpec::new(
                    "secret",
                    FieldType::Sensitive(Box::new(FieldType::Text { max: 200 })),
                    false,
                    "secret",
                ),
            ],
        }
    }

    struct Kinds(Vec<KindSpec>);

    impl Schema for Kinds {
        fn name(&self) -> &str {
            "home-test/1"
        }
        fn kinds(&self) -> &[KindSpec] {
            &self.0
        }
        fn link_types(&self) -> &[flynnos_items::schema::LinkType] {
            &[]
        }
        fn summary_fields(&self) -> &[&str] {
            &[]
        }
    }

    fn fields(v: Value) -> FieldMap {
        v.as_object().unwrap().clone()
    }

    fn hist(seq: u64, agent: &str, ev: Event) -> HistEntry {
        HistEntry {
            version: 1,
            seq,
            meta: meta(agent),
            ev,
        }
    }

    fn created() -> Event {
        Event::Created {
            kind: "task".into(),
            prefix: "FT".into(),
            fields: FieldMap::new(),
            parent: None,
            links: vec![],
        }
    }

    fn patched(status: &str) -> Event {
        Event::Patched {
            set: fields(json!({"status": status})),
            unset: vec![],
            before: FieldMap::new(),
        }
    }

    fn item(status: &str, history: Vec<HistEntry>) -> ItemState {
        ItemState {
            id: 1,
            kind: "task".into(),
            fields: fields(json!({"title": "synthetic thing", "status": status,
                                  "secret": "hunter2-synthetic"})),
            parent: None,
            links: vec![],
            closed: None,
            voided: false,
            version: 3,
            created: meta("desk-a"),
            updated: meta("desk-a"),
            history,
        }
    }

    #[test]
    fn an_outcome_is_the_best_news_and_skips_the_owners_own_changes() {
        let s = spec();
        // created by an agent at seq 5
        let it = item("todo", vec![hist(5, "desk-a", created())]);
        assert_eq!(outcome_of(Some(&s), &it, &[], 5), Some(Outcome::Opened));
        // before the mark: nothing (seq 5 is before position 6)
        assert_eq!(outcome_of(Some(&s), &it, &[], 6), None);
        // the owner's own change is not news
        let own = item("todo", vec![hist(7, OWNER, created())]);
        assert_eq!(outcome_of(Some(&s), &own, &[], 0), None);
        // closed (done) beats opened
        let done = item(
            "done",
            vec![
                hist(5, "desk-a", created()),
                hist(8, "desk-b", Event::Closed { resolution: None }),
            ],
        );
        assert_eq!(outcome_of(Some(&s), &done, &[], 0), Some(Outcome::Shipped));
        // closed as canceled is not "shipped"
        let canceled = item(
            "canceled",
            vec![hist(8, "desk-b", Event::Closed { resolution: None })],
        );
        assert_eq!(
            outcome_of(Some(&s), &canceled, &[], 0),
            Some(Outcome::Updated)
        );
    }

    #[test]
    fn stuck_follows_the_status_now_and_bookkeeping_is_not_news() {
        let s = spec();
        let stuck = item("waiting", vec![hist(9, "desk-a", patched("waiting"))]);
        assert_eq!(outcome_of(Some(&s), &stuck, &[], 0), Some(Outcome::Stuck));
        // it was set to waiting and then moved on: only an update
        let moved_on = item(
            "doing",
            vec![
                hist(9, "desk-a", patched("waiting")),
                hist(10, "desk-a", patched("doing")),
            ],
        );
        assert_eq!(
            outcome_of(Some(&s), &moved_on, &[], 0),
            Some(Outcome::Updated)
        );
        // a claim is bookkeeping
        let claimed = item(
            "todo",
            vec![hist(
                9,
                "desk-a",
                Event::ClaimAcquired {
                    claim: 1,
                    items: vec![(1, 1)],
                    token_hash: "x".into(),
                    ttl_ms: 1,
                    expires_ms: 2,
                    note: None,
                },
            )],
        );
        assert_eq!(outcome_of(Some(&s), &claimed, &[], 0), None);
        // a comment by someone else is an update; by the owner it is not
        let m = meta("desk-a");
        let own = meta(OWNER);
        let quiet = item("todo", vec![]);
        assert_eq!(
            outcome_of(Some(&s), &quiet, &[(4, &m)], 0),
            Some(Outcome::Updated)
        );
        assert_eq!(outcome_of(Some(&s), &quiet, &[(4, &own)], 0), None);
    }

    #[test]
    fn a_decision_is_finished_only_when_its_status_became_decided() {
        let s = spec();
        let decision = |status: &str, events: Vec<(u64, Event)>| {
            let mut it = item(
                status,
                events
                    .into_iter()
                    .map(|(seq, e)| hist(seq, "desk-a", e))
                    .collect(),
            );
            it.kind = "decision".into();
            it
        };
        let made = |status: &str| Event::Created {
            kind: "decision".into(),
            prefix: "F".into(),
            fields: fields(json!({"status": status})),
            parent: None,
            links: vec![],
        };
        let of = |it: &ItemState, from| outcome_of(Some(&s), it, &[], from);
        let proposed = decision("proposed", vec![(5, made("proposed"))]);
        assert_eq!(of(&proposed, 0), Some(Outcome::Proposed));
        let born = decision("decided", vec![(5, made("decided"))]);
        assert_eq!(of(&born, 0), Some(Outcome::Decided));
        // decided later by a status edit, the create being before the mark
        let later = decision(
            "decided",
            vec![(5, made("proposed")), (9, patched("decided"))],
        );
        assert_eq!(of(&later, 6), Some(Outcome::Decided));
        assert_eq!(of(&later, 0), Some(Outcome::Decided));
        // taken back since: not finished
        let back = decision(
            "withdrawn",
            vec![(5, made("decided")), (9, patched("withdrawn"))],
        );
        assert_eq!(of(&back, 0), Some(Outcome::Updated));
    }

    fn tron() -> Arc<Tron<MemStore>> {
        Arc::new(
            Tron::boot(
                MemStore::new(),
                Plugins::schema_only(Arc::new(TestSchema::default().with_capture())),
                TronConfig::default(),
                Arc::new(ManualClock::new(10_000_000)),
                Arc::new(CounterRng::default()),
            )
            .unwrap(),
        )
    }

    fn capture<S: disc::Store>(t: &Tron<S>, who: &Principal, subject: &str, key: &str)
    where
        S::Error: std::fmt::Debug,
    {
        t.apply_inline(who, &json!([{"op": "capture", "title": subject}]), key)
            .unwrap();
    }

    fn home<S: disc::Store>(t: &Arc<Tron<S>>) -> StoreHome<S>
    where
        S::Error: std::fmt::Debug,
    {
        StoreHome::new(
            Arc::clone(t),
            Arc::new(SystemStatus::platform()),
            Board::new(),
            BuildInfo {
                server: "flynnosd test".into(),
                web_dir: None,
            },
        )
    }

    const SESSION: &str = "portal:s-test-1";

    #[test]
    fn finished_work_comes_first_and_readings_and_checkpoints_are_counted() {
        let mut v = View::default();
        let mut put = |n: u64, kind: &str, category: Option<&str>, events: Vec<Event>| {
            let mut it = item(
                "done",
                events.into_iter().map(|e| hist(9, "desk-a", e)).collect(),
            );
            it.id = n;
            it.kind = kind.into();
            if let Some(c) = category {
                it.fields.insert("category".into(), json!(c));
            }
            v.items.insert(n, it);
        };
        let closed = || Event::Closed { resolution: None };
        put(1, "task", Some("home.roof_work"), vec![created(), closed()]);
        put(2, "status_update", None, vec![created()]);
        put(3, "decision", None, vec![created()]);
        put(4, "task", Some("home.roof_work"), vec![created()]);
        put(5, "open_loop", None, vec![created()]);
        put(6, "reading", None, vec![created()]);
        put(7, "reading", None, vec![created()]);
        put(8, "checkpoint", None, vec![created()]);
        let kinds = [
            "task",
            "status_update",
            "decision",
            "open_loop",
            "reading",
            "checkpoint",
        ];
        let cats = Kinds(
            kinds
                .iter()
                .map(|name| {
                    let mut k = spec();
                    k.name = (*name).into();
                    k.fields.push(FieldSpec::new(
                        "category",
                        FieldType::Text { max: 81 },
                        false,
                        "category",
                    ));
                    k
                })
                .collect(),
        );
        v.items
            .get_mut(&3)
            .unwrap()
            .fields
            .insert("status".into(), json!("decided"));
        v.items
            .get_mut(&3)
            .unwrap()
            .history
            .push(hist(10, "desk-a", patched("decided")));
        let d = build_digest(&v, &cats, Some(0));
        let finished: Vec<(&str, u64)> = d["finished"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| (l["outcome"].as_str().unwrap(), l["count"].as_u64().unwrap()))
            .collect();
        assert_eq!(finished, [("shipped", 1), ("reported", 1), ("decided", 1)]);
        assert_eq!(d["rolled"], json!({"readings": 2, "checkpoints": 1}));
        // the rest, under names in words: no codes, no readings, no checkpoints
        let names: Vec<&str> = d["groups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["Home \u{b7} Roof work", "Open loop"]);
        assert_eq!(d["changed_total"], 8);
    }

    fn all_lines(d: &Value) -> usize {
        d["groups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["lines"].as_array().unwrap().len())
            .sum()
    }

    #[test]
    fn with_no_mark_the_digest_lists_no_changes_and_with_one_it_lists_what_followed() {
        let t = tron();
        let agent = Principal::mcp("desk-a", "desk-a-s1");
        let me = Principal::human("flynn", "portal:test");
        capture(&t, &agent, "before the mark", "key-home-0001");
        let h = home(&t);

        // no mark, no look-back: no activity is invented
        let d = h.digest(&DigestQuery::default());
        assert_eq!(d["mode"], "none");
        assert_eq!(d["since"], Value::Null);
        assert_eq!(all_lines(&d), 0);
        assert_eq!(d["changed_total"], 0);
        let head = d["head"].as_u64().unwrap();
        assert!(head > 0);

        // the owner marks caught up at the head; then others write
        let r = h.caught_up_as(OWNER, SESSION, head).unwrap();
        assert_eq!(r["since"], head);
        capture(&t, &agent, "after the mark", "key-home-0002");
        capture(&t, &me, "the owner's own", "key-home-0003");

        let d = h.digest(&DigestQuery::default());
        assert_eq!(d["mode"], "mark");
        assert_eq!(d["since"], head);
        // one item by an agent (the owner's own is not news), one line
        assert_eq!(d["changed_total"], 1);
        assert_eq!(all_lines(&d), 1);
        let line = &d["groups"][0]["lines"][0];
        assert_eq!(line["outcome"], "opened");
        assert_eq!(line["count"], 1);
        assert_eq!(line["items"][0]["title"], "after the mark");

        // a look-back from the start shows both agent items' worth
        let d = h.digest(&DigestQuery {
            since: Some(0),
            hours: None,
        });
        assert_eq!(d["mode"], "since");
        assert_eq!(d["changed_total"], 2);
        // and does not move the mark
        assert_eq!(h.digest(&DigestQuery::default())["since"], head);
    }

    #[test]
    fn the_mark_only_moves_forward_and_never_past_the_ledger() {
        let t = tron();
        let agent = Principal::mcp("desk-a", "desk-a-s1");
        capture(&t, &agent, "one", "key-home-0011");
        capture(&t, &agent, "two", "key-home-0012");
        let h = home(&t);
        let head = h.digest(&DigestQuery::default())["head"].as_u64().unwrap();
        assert!(head >= 2);
        assert_eq!(
            h.caught_up_as(OWNER, SESSION, head + 1),
            Err(CaughtUpError::Ahead)
        );
        assert_eq!(h.caught_up_as(OWNER, SESSION, head).unwrap()["since"], head);
        // a stale tab marks an older position: the mark stays where it was
        assert_eq!(
            h.caught_up_as(OWNER, SESSION, head - 1).unwrap()["since"],
            head
        );
        assert_eq!(t.portal_seen(OWNER).unwrap().0, head);
    }

    #[test]
    fn a_position_ahead_of_the_ledger_is_refused_and_writes_nothing() {
        let t = tron();
        let h = home(&t);
        assert_eq!(
            h.caught_up_as(OWNER, SESSION, 50),
            Err(CaughtUpError::Ahead)
        );
        assert_eq!(t.portal_seen(OWNER), None);
        assert_eq!(h.digest(&DigestQuery::default())["mode"], "none");
    }

    #[test]
    fn the_mark_is_a_ledger_record_and_a_fresh_open_rebuilds_it() {
        use disc_store_file::{FileStore, Recovery, SyncPolicy};
        let dir = std::env::temp_dir().join(format!("fos-home-rebuild-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ledger.disc");
        let boot = || {
            Tron::boot(
                FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap(),
                Plugins::schema_only(Arc::new(TestSchema::default().with_capture())),
                TronConfig::default(),
                Arc::new(ManualClock::new(10_000_000)),
                Arc::new(CounterRng::default()),
            )
            .unwrap()
        };
        let agent = Principal::mcp("desk-a", "desk-a-s1");
        let marked = {
            let t = Arc::new(boot());
            capture(&t, &agent, "before", "key-home-0021");
            let h = StoreHome::new(
                Arc::clone(&t),
                Arc::new(SystemStatus::platform()),
                Board::new(),
                BuildInfo {
                    server: "flynnosd test".into(),
                    web_dir: None,
                },
            );
            let head = h.digest(&DigestQuery::default())["head"].as_u64().unwrap();
            h.caught_up_as(OWNER, SESSION, head).unwrap();
            // the write is in the ledger with who and why, not in a side file
            let (who, why) = t.reader().read(|v, _| {
                let j = v
                    .journal
                    .values()
                    .rfind(|j| j.blob.str("ns").as_deref() == Some("portal_seen"))
                    .expect("the mark is journaled");
                (
                    j.meta.agent.clone(),
                    j.blob.at("why").as_str().unwrap().to_owned(),
                )
            });
            assert_eq!(who, OWNER);
            assert!(why.contains("caught up"));
            t.sync().unwrap();
            t.portal_seen(OWNER).unwrap()
        };
        // a new process: the mark comes back from the ledger alone
        let t = Arc::new(boot());
        assert_eq!(t.portal_seen(OWNER), Some(marked));
        capture(&t, &agent, "after", "key-home-0022");
        let h = home(&t);
        let d = h.digest(&DigestQuery::default());
        assert_eq!(d["mode"], "mark");
        assert_eq!(d["since"], marked.0);
        assert_eq!(d["changed_total"], 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_person_record_never_appears_in_the_digest_or_in_needs_you() {
        // a synthetic person, created by an agent after the mark: the strictest
        // privacy class (RL-53), never listed
        let mut person = item("", vec![hist(9, "desk-a", created())]);
        person.id = 7;
        person.kind = "person".into();
        person.fields =
            fields(json!({"full_name": "Synthetic Person", "title": "Synthetic Person"}));
        let mut task = item("todo", vec![hist(9, "desk-a", created())]);
        task.id = 8;
        let mut v = View::default();
        v.items.insert(7, person);
        v.items.insert(8, task);
        let schema = TestSchema::default();
        let d = build_digest(&v, &schema, Some(0));
        let text = d.to_string();
        assert!(!text.contains("Synthetic Person"), "{text}");
        assert!(!text.contains(&display(7)), "{text}");
        // the task is still there (the filter is the kind, not the whole digest)
        assert_eq!(d["changed_total"], 1);
        // and a person row handed in by the plugin's needs list is dropped
        let rows = vec![
            json!({"id": display(7), "kind": "person", "title": "Synthetic Person"}),
            json!({"id": display(8), "kind": "task", "title": "plugin title"}),
        ];
        let (out, dropped) = clean_needs(&v, &schema, &rows);
        assert_eq!(dropped, 1);
        assert_eq!(out.len(), 1);
        assert!(!json!(out).to_string().contains("Synthetic Person"));
    }

    #[test]
    fn needs_you_titles_never_use_a_sensitive_field() {
        // the kind marks `title` sensitive and it is the only title field
        let mut sp = spec();
        sp.fields[0] = FieldSpec::new(
            "title",
            FieldType::Sensitive(Box::new(FieldType::Text { max: 200 })),
            true,
            "title",
        );
        let mut it = item("todo", vec![]);
        it.id = 8;
        it.fields = fields(json!({"title": "hunter2-synthetic", "status": "todo"}));
        let mut v = View::default();
        v.items.insert(8, it);
        struct One(Vec<KindSpec>);
        impl Schema for One {
            fn name(&self) -> &str {
                "one/1"
            }
            fn kinds(&self) -> &[KindSpec] {
                &self.0
            }
            fn link_types(&self) -> &[flynnos_items::schema::LinkType] {
                &[]
            }
            fn summary_fields(&self) -> &[&str] {
                &[]
            }
        }
        let schema = One(vec![sp]);
        let rows = vec![json!({"id": display(8), "kind": "task", "title": "hunter2-synthetic"})];
        let (out, dropped) = clean_needs(&v, &schema, &rows);
        assert_eq!(dropped, 0);
        assert_eq!(out[0]["title"], Value::Null);
        assert!(!json!(out).to_string().contains("hunter2"));
    }

    #[test]
    fn a_long_loop_text_ends_at_a_word() {
        assert_eq!(clip_words("copy the new file", 40), "copy the new file");
        assert_eq!(
            clip_words("copy the new tentacle file", 16),
            "copy the new…"
        );
        assert_eq!(clip_words("abcdefghij", 5), "abcd…");
    }

    #[test]
    fn the_arcade_reading_is_real_values_or_null_with_a_plain_state() {
        // nothing collected yet
        let a = arcade_json(&json!({"at_ms": 0, "source": "linux"}), 10_000);
        assert_eq!(a["state"], "unknown");
        assert_eq!(a["cpu_pct"], Value::Null);
        assert_eq!(a["age_s"], Value::Null);
        let snap = json!({
            "at_ms": 9_000, "source": "linux",
            "cpu": {"pct": 12.5}, "memory": {"pct": 40.0}, "disk": {"pct": 50.0},
            "temp": {"soc_c": 51.0}, "uptime_s": 99,
            "failed_units": {"count": 0, "names": []},
            "clock": {"synced": true}, "updates": {"pending": 2},
            "backup": {"date": "x", "modified_ms": 5}
        });
        let a = arcade_json(&snap, 10_000);
        assert_eq!(a["state"], "up");
        assert_eq!(a["age_s"], 1);
        assert_eq!(a["cpu_pct"], 12.5);
        assert_eq!(a["updates_pending"], 2);
        assert_eq!(a["backup_ms"], 5);
        // old reading: stale, and a problem: needs
        assert_eq!(arcade_json(&snap, 9_000 + 400_000)["state"], "stale");
        let mut bad = snap.clone();
        bad["failed_units"] = json!({"count": 2, "names": ["a", "b"]});
        bad["clock"] = json!({"synced": false});
        let a = arcade_json(&bad, 10_000);
        assert_eq!(a["state"], "needs");
        assert_eq!(a["why"].as_array().unwrap().len(), 2);
        let mut near = snap.clone();
        near["service_limits"] = json!({"tasks": {"current": 52, "max": 64}});
        let a = arcade_json(&near, 10_000);
        assert_eq!(a["state"], "needs");
        assert_eq!(
            a["why"],
            json!(["FlynnOS is using 52 of 64 tasks: close to its limit"])
        );
    }

    fn target(id: &str, name: &str, state: State) -> TargetStatus {
        TargetStatus {
            id: id.into(),
            name: name.into(),
            state,
            why: None,
            failed: None,
            latency_ms: Some(3),
            version: Some("1.0".into()),
            important: false,
            device: Some("dev-secret-synthetic".into()),
            asset: Some("AS-1".into()),
            last_check_ms: Some(9_000),
            last_seen_ms: Some(9_000),
            last_change_ms: None,
            fails: 0,
        }
    }

    #[test]
    fn devices_are_worst_first_off_left_out_and_only_the_strips_fields_go_out() {
        let b = Board::new();
        assert_eq!(devices_json(&b, 10_000)["targets"], json!([]));
        b.publish(vec![
            target("a", "Alpha", State::Up),
            target("o", "Omega", State::Off),
            target("d", "Delta", State::Down),
            target("s", "Sigma", State::Stale),
        ]);
        let d = devices_json(&b, 10_000);
        let ids: Vec<&str> = d["targets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["d", "s", "a"]);
        assert_eq!(d["worst"], "down");
        assert_eq!(d["checked"], 3);
        assert_eq!(d["off"], 1);
        let text = d.to_string();
        assert!(!text.contains("dev-secret-synthetic") && !text.contains("AS-1"));
        assert_eq!(d["targets"][0]["checked_s_ago"], 1);
    }

    /// FT-1798: an always-on device that is down counts beside the targets.
    #[test]
    fn a_down_always_on_device_is_in_the_strip() {
        let b = Board::new();
        let mut silent = target("s", "Sigma", State::Down);
        silent.failed = Some(Level::Reachable);
        // it did not answer at its last check
        silent.last_seen_ms = Some(1_000);
        let mut off = target("o", "Omega", State::Off);
        off.why = Some("timed out".into());
        b.publish(vec![target("a", "Alpha", State::Up), silent, off]);
        b.publish_devices(vec![flynnos_devices::health::WatchedDevice {
            status: target("DV-1", "bench", State::Down),
            targets: vec!["s".into()],
        }]);
        let d = devices_json(&b, 10_000);
        // the silent target of the same machine is not counted beside it, and
        // a silent Off one is not "switched off in the file"
        assert_eq!(d["targets"][0]["id"], "DV-1");
        assert_eq!(d["worst"], "down");
        assert_eq!((&d["checked"], &d["off"]), (&json!(2), &json!(0)));
    }

    #[test]
    fn what_he_has_to_do_drops_the_owner_word_and_nothing_else() {
        for (w, ask) in [
            ("owner: plug the lamp in", Some("Plug the lamp in")),
            ("Flynn - pick a colour", Some("Pick a colour")),
            ("owner", None),
            ("flynn:", None),
            ("part", None),
        ] {
            assert_eq!(ask_of(w).as_deref(), ask, "{w:?}");
        }
    }

    #[test]
    fn a_waiting_row_says_what_to_do_since_when_and_where_it_goes_back() {
        let clock = Arc::new(ManualClock::new(1_000_000));
        let mut b = Plugins::builder();
        b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
            .unwrap();
        let t = Arc::new(
            Tron::boot(
                MemStore::new(),
                b.build(),
                TronConfig::default(),
                clock.clone(),
                Arc::new(CounterRng::default()),
            )
            .unwrap(),
        );
        let who = Principal::mcp("desk-a", "desk-a-s1");
        let run = |key: &str, ops: Value| {
            let p = t
                .plan(&who, &ops, None)
                .unwrap_or_else(|r| panic!("{:?}", r.problems));
            t.apply(&who, p.n, key).unwrap();
        };
        run(
            "key-wait-0001",
            json!([{"op":"create","kind":"task","fields":{"subject":"lamp","status":"doing"}}]),
        );
        clock.advance(1_000_000);
        run(
            "key-wait-0002",
            json!([{"op":"update","id":"FT-1","expected_version":"v:1",
                    "set":{"status":"waiting","waiting_on":"owner: plug it in"}}]),
        );
        // a later rewording does not start the wait again
        clock.advance(1_000_000);
        run(
            "key-wait-0003",
            json!([{"op":"update","id":"FT-1","expected_version":"v:2",
                    "set":{"waiting_on":"owner: plug the lamp in"}}]),
        );
        let rows = home(&t).digest(&DigestQuery::default())["needs_flynn"]["rows"].clone();
        assert_eq!(rows[0]["ask"], "Plug the lamp in");
        assert_eq!(rows[0]["since_ms"], 2_000_000);
        assert_eq!(rows[0]["back"], "doing");
        assert_eq!(rows[0]["v"], "v:3");
        assert!(rows[0].get("cleared").is_none());
        // clearing its notice marks the row and changes neither the count nor the item
        let flynn = Principal::web_human(OWNER, "portal:s-test-1");
        t.mark_seen(&flynn, &[(1, Some(3))]).unwrap();
        let needs = home(&t).digest(&DigestQuery::default())["needs_flynn"].clone();
        assert_eq!(needs["total"], 1);
        assert_eq!(needs["rows"][0]["cleared"], true);
        assert_eq!(needs["rows"][0]["v"], "v:3");
        // a later change brings the notice back
        clock.advance(1_000_000);
        run(
            "key-wait-0004",
            json!([{"op":"update","id":"FT-1","expected_version":"v:3",
                    "set":{"waiting_on":"owner: plug the other lamp in"}}]),
        );
        let rows = home(&t).digest(&DigestQuery::default())["needs_flynn"]["rows"].clone();
        assert!(rows[0].get("cleared").is_none());

        // regression_2022_comment_brings_back_cleared: a comment changes no
        // version, and still shows a cleared notice again
        t.mark_seen(&flynn, &[(1, Some(4))]).unwrap();
        t.apply_inline(
            &who,
            &json!([{"op":"comment","id":"FT-1","body":"still need you, synthetic"}]),
            "key-wait-0005",
        )
        .unwrap();
        let cleared = || {
            home(&t).digest(&DigestQuery::default())["needs_flynn"]["rows"][0]["cleared"].clone()
        };
        assert_ne!(cleared(), json!(true));
        // and clearing it again, at the same version, holds
        t.mark_seen(&flynn, &[(1, Some(4))]).unwrap();
        assert_eq!(cleared(), json!(true));

        // cleared with no comment on screen, written after one was made: the
        // page says 0, so the comment is not taken as seen
        run(
            "key-wait-0006",
            json!([{"op":"create","kind":"task","fields":
                {"subject":"fan","status":"waiting","waiting_on":"owner"}}]),
        );
        t.apply_inline(
            &who,
            &json!([{"op":"comment","id":"FT-2","body":"made before the write, synthetic"}]),
            "key-wait-0007",
        )
        .unwrap();
        t.mark_seen_inline(
            &flynn,
            &json!([{"op":"mark_seen","items":{"FT-2":"v:1"},"comments":{"FT-2":0}}]),
            "key-wait-0008",
        )
        .unwrap();
        let rows = home(&t).digest(&DigestQuery::default())["needs_flynn"]["rows"].clone();
        assert_eq!(rows[1]["id"], "FT-2");
        assert!(rows[1].get("cleared").is_none());
    }

    /// FT-2022: "Not now" takes a ticket and a question out of the digest and
    /// out of its count, on the server's own rule.
    #[test]
    fn a_ticket_put_off_leaves_the_digest_and_its_count() {
        let t = Arc::new(
            Tron::boot(
                MemStore::new(),
                flynnos_mcp::default_plugins(&flynnos_platform::HomeZone::default()).unwrap(),
                TronConfig::default(),
                Arc::new(ManualClock::new(1_800_000_000_000)),
                Arc::new(CounterRng::default()),
            )
            .unwrap(),
        );
        let agent = Principal::mcp("desk-a", "desk-a-s1");
        let run = |ops: Value, key: &str| {
            let p = t.plan(&agent, &ops, None).unwrap();
            let done = t.apply(&agent, p.n, key).unwrap();
            assert!(matches!(done, flynnos_tron::Done::Applied(_)), "{done:?}");
        };
        run(
            json!([{"op":"create","kind":"task","fields":
                {"subject":"synthetic lamp","status":"waiting","waiting_on":"owner"}}]),
            "key-off-0001",
        );
        run(
            json!([{"op":"ask","subject":"Which synthetic colour?"}]),
            "key-off-0002",
        );
        let h = home(&t);
        let waiting = || {
            let d = h.digest(&DigestQuery::default());
            let n = &d["needs_flynn"];
            (
                n["total"].as_u64().unwrap(),
                n["rows"].as_array().unwrap().len(),
            )
        };
        assert_eq!(waiting(), (2, 2));
        run(
            json!([
                {"op":"update","id":"FT-1","expected_version":"v:1","set":{"start":"2999-01-01"}},
                {"op":"update","id":"FT-2","expected_version":"v:1","set":{"start":"2999-01-01"}},
            ]),
            "key-off-0003",
        );
        assert_eq!(waiting(), (0, 0));
        run(
            json!([
                {"op":"update","id":"FT-1","expected_version":"v:2","unset":["start"]},
                {"op":"update","id":"FT-2","expected_version":"v:2","unset":["start"]},
            ]),
            "key-off-0004",
        );
        assert_eq!(waiting(), (2, 2));
    }

    #[test]
    fn focus_groups_follow_the_lanes_and_his_own_tickets() {
        let mut b = Plugins::builder();
        b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
            .unwrap();
        let t = Arc::new(
            Tron::boot(
                MemStore::new(),
                b.build(),
                TronConfig::default(),
                Arc::new(ManualClock::new(1_000_000)),
                Arc::new(CounterRng::default()),
            )
            .unwrap(),
        );
        let run = |who: &Principal, key: &str, ops: Value| {
            let p = t
                .plan(who, &ops, None)
                .unwrap_or_else(|r| panic!("{:?}", r.problems));
            t.apply(who, p.n, key).unwrap();
        };
        let flynn = Principal::web_human(OWNER, "portal:s-test-1");
        let agent = Principal::mcp("desk-a", "desk-a-s1");
        run(
            &flynn,
            "key-focus-0001",
            json!([{"op":"create","kind":"task","fields":{"subject":"his ask","status":"todo"}}]),
        );
        run(
            &agent,
            "key-focus-0002",
            json!([
                {"op":"create","kind":"task","fields":{"subject":"being done","status":"doing"}},
                {"op":"create","kind":"task","fields":{"subject":"on a part","status":"waiting","waiting_on":"part"}},
                {"op":"create","kind":"task","fields":{"subject":"on him","status":"waiting","waiting_on":"owner"}},
            ]),
        );
        let d = home(&t).digest(&DigestQuery::default());
        let ids = |g: &str| {
            d["focus"][g]["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("asks"), ["FT-1"]);
        assert_eq!(ids("doing"), ["FT-2"]);
        assert_eq!(ids("waiting"), ["FT-3"]);
        assert_eq!(d["needs_flynn"]["total"], 1);
    }
}

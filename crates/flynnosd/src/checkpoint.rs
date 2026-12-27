//! The mechanical checkpoint (Stage 3, FT-164): a session that wrote and then
//! went quiet gets one `checkpoint` record, built only from that session's own
//! writes.
//!
//! - A task asks the sextant for sessions that wrote and have been quiet for
//!   `[records].quiet_min`, and builds one record per session from the ledger
//!   history stamped with the session's handle (`Meta.session`). Other
//!   sessions' writes, and a read-only session, never enter it.
//! - The daemon writes it as the service agent `sextant` through the normal
//!   plan and apply path, with a reason on the op. The record is never changed
//!   afterwards (RC-014).
//! * It is filed under a project when [`crate::filing`] can tell which
//!   (FT-1677).
//! - It is idempotent two ways. The apply key is `cp-<session>-<to_m>`, so a
//!   rerun with the same history is refused as a repeat. And the builder looks
//!   for a checkpoint of the same session that already covers its last write
//!   (a mechanical one, or one the session wrote itself), so a restart that
//!   forgot the key index still writes nothing twice.

use crate::filing::Filing;
use crate::logging;
use flynnos_items::ids::display;
use flynnos_items::model::{Event, ItemState, View, id_of_ref};
use flynnos_platform::Shutdown;
use flynnos_sextant::Sextant;
use flynnos_sextant::model::Session;
use flynnos_tickets::kinds::{Group, KINDS};
use flynnos_tron::{ApplyErr, Done, Principal, Tron};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// The agent name the daemon writes checkpoints as (C-24).
pub const AGENT: &str = "sextant";
/// The session text on the daemon's own writes.
pub const SESSION: &str = "checkpoint";
/// How often the task looks for quiet sessions.
pub const TICK: Duration = Duration::from_secs(300);
/// A session quiet for longer than this is not looked at: a first start does
/// not reach back through the whole retention window.
pub const MAX_AGE_MS: i64 = 48 * 3_600_000;
/// The most entries in a list field, and the most characters in one entry.
const MAX_ITEMS: usize = 20;
const MAX_CHARS: usize = 200;

const CHECKPOINT: &str = "checkpoint";
const HANDOFF: &str = "handoff";
const DECISION: &str = "decision";
const OPEN_LOOP: &str = "open_loop";

/// What one session's checkpoint holds. Every list is already capped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub session: String,
    /// The project it is filed under, when the items say (`PJ-n`).
    pub project: Option<String>,
    pub summary: String,
    pub done: Vec<String>,
    pub decided: Vec<String>,
    pub next: Vec<String>,
    pub blocked: Vec<String>,
    pub loops: Vec<String>,
    pub from_m: u64,
    pub to_m: u64,
}

impl Draft {
    /// The idempotency key: the session and the last write it covers.
    pub fn key(&self) -> String {
        format!("cp-{}-{}", self.session, self.to_m)
    }

    /// The create op, with the reason the ledger records.
    pub fn op(&self) -> Value {
        let mut fields = json!({
            "summary": self.summary,
            "from_m": self.from_m,
            "to_m": self.to_m,
            "session": self.session,
            "by_kind": "mechanical",
        });
        if let Some(p) = &self.project {
            fields["project"] = json!(p);
        }
        for (k, v) in [
            ("done", &self.done),
            ("decided", &self.decided),
            ("next", &self.next),
            ("blocked", &self.blocked),
            ("loops", &self.loops),
        ] {
            if !v.is_empty() {
                fields[k] = json!(v);
            }
        }
        json!({
            "op": "create",
            "kind": CHECKPOINT,
            "fields": fields,
            "reason": format!(
                "mechanical checkpoint: session {} wrote, then went quiet (markers {}..{})",
                self.session, self.from_m, self.to_m
            ),
        })
    }
}

/// One write the session made: where it sits in the ledger and the write it
/// belongs to (`None` for a link record, which has no receipt number here).
struct Write {
    seq: u64,
    rc: Option<u64>,
}

fn clip(s: &str) -> String {
    s.chars().take(MAX_CHARS).collect()
}

fn title_of(it: &ItemState) -> String {
    ["subject", "title", "summary", "text", "name"]
        .iter()
        .find_map(|k| it.fields.get(*k).and_then(Value::as_str))
        .unwrap_or("")
        .to_owned()
}

/// `FT-12 the title`, clipped.
fn row(it: &ItemState) -> String {
    let t = title_of(it);
    if t.is_empty() {
        clip(&display(it.id))
    } else {
        clip(&format!("{} {t}", display(it.id)))
    }
}

fn status_group(kind: &str, status: &str) -> Option<Group> {
    KINDS
        .iter()
        .find(|k| k.name == kind)
        .and_then(|k| k.group_of(status))
}

fn cap(mut v: Vec<String>) -> Vec<String> {
    v.truncate(MAX_ITEMS);
    v
}

fn is_open(it: &ItemState) -> bool {
    it.closed.is_none() && !it.voided
}

/// The last marker already covered by a checkpoint of `sid`: a mechanical one
/// covers up to its `to_m`; one the session wrote itself covers everything
/// up to the moment it was written.
fn covered_upto(view: &View, sid: &str) -> Option<u64> {
    view.items
        .values()
        .filter(|it| it.kind == CHECKPOINT && !it.voided)
        .filter(|it| {
            it.fields.get("session").and_then(Value::as_str) == Some(sid)
                || it.created.session == sid
        })
        .map(|it| {
            let made = it.history.first().map_or(0, |h| h.seq);
            match it.fields.get("to_m").and_then(Value::as_u64) {
                Some(m)
                    if it.fields.get("by_kind").and_then(Value::as_str) == Some("mechanical") =>
                {
                    m
                }
                Some(m) => m.max(made),
                None => made,
            }
        })
        .max()
}

/// Build the checkpoint for session `sid` from its own writes in `view`, or
/// `None` when it has no write that no checkpoint covers yet. Pure: nothing
/// outside the session's own stamped history is read into the record.
pub fn draft(view: &View, sid: &str) -> Option<Draft> {
    let covered = covered_upto(view, sid);
    // marker 0 is a real write, so "nothing covered" is `None`, not 0
    let fresh = |seq: u64| covered.is_none_or(|c| seq > c);
    let mut writes: Vec<Write> = Vec::new();
    let mut touched: BTreeSet<u64> = BTreeSet::new();
    let mut closed: BTreeSet<u64> = BTreeSet::new();
    let mut decided: BTreeSet<u64> = BTreeSet::new();
    let mut active: BTreeSet<u64> = BTreeSet::new();
    let mut waiting: BTreeSet<u64> = BTreeSet::new();
    let mut loops: BTreeSet<u64> = BTreeSet::new();
    let mut claimed: BTreeSet<u64> = BTreeSet::new();
    // blocked item -> the item that blocks it
    let mut blocks: BTreeMap<u64, u64> = BTreeMap::new();

    for it in view.items.values() {
        // a checkpoint or handoff summarises work; it is not work itself
        if it.kind == CHECKPOINT || it.kind == HANDOFF {
            continue;
        }
        for h in &it.history {
            if h.meta.session != sid || !fresh(h.seq) {
                continue;
            }
            writes.push(Write {
                seq: h.seq,
                rc: Some(h.meta.rc),
            });
            touched.insert(it.id);
            // a status given at create counts like one set later
            let status = match &h.ev {
                Event::Created { fields, .. } => fields.get("status"),
                Event::Patched { set, .. } => set.get("status"),
                _ => None,
            }
            .and_then(Value::as_str);
            if let Some(st) = status {
                if it.kind == DECISION && st == "decided" {
                    decided.insert(it.id);
                }
                match status_group(&it.kind, st) {
                    Some(Group::Active) => {
                        active.insert(it.id);
                    }
                    Some(Group::Waiting) => {
                        waiting.insert(it.id);
                    }
                    _ => {}
                }
            }
            match &h.ev {
                Event::Created { kind, .. } => {
                    if kind == DECISION {
                        decided.insert(it.id);
                    }
                    if kind == OPEN_LOOP {
                        loops.insert(it.id);
                    }
                }
                Event::Closed { .. } => {
                    closed.insert(it.id);
                }
                _ => {}
            }
        }
    }
    for c in view.claims.values() {
        if c.holder.session == sid && fresh(c.seq) {
            writes.push(Write {
                seq: c.seq,
                rc: Some(c.rc),
            });
            for id in c.items.keys() {
                touched.insert(*id);
                claimed.insert(*id);
            }
        }
    }
    for list in view.comments.values() {
        for c in list {
            if c.meta.session == sid && fresh(c.seq) {
                writes.push(Write {
                    seq: c.seq,
                    rc: Some(c.meta.rc),
                });
                touched.insert(c.item);
            }
        }
    }
    for l in view.links.records() {
        if l.session == sid && fresh(l.seq) {
            writes.push(Write {
                seq: l.seq,
                rc: None,
            });
            if let Some(from) = id_of_ref(&l.from) {
                touched.insert(from);
            }
            if l.ty == "blocks"
                && l.removed.is_none()
                && let (Some(by), Some(to)) = (id_of_ref(&l.from), id_of_ref(&l.to))
            {
                blocks.insert(to, by);
            }
        }
    }
    let from_m = writes.iter().map(|w| w.seq).min()?;
    let to_m = writes.iter().map(|w| w.seq).max()?;
    let receipts: BTreeSet<u64> = writes.iter().filter_map(|w| w.rc).collect();
    let n_writes = receipts.len() + writes.iter().filter(|w| w.rc.is_none()).count();

    let item = |id: &u64| view.items.get(id).filter(|i| !i.voided);

    let done: Vec<String> = closed
        .iter()
        .filter_map(item)
        .filter(|i| i.closed.is_some())
        .map(row)
        .collect();
    let decided_ids: Vec<String> = decided
        .iter()
        .filter_map(item)
        .map(|i| clip(&display(i.id)))
        .collect();
    let blocked: Vec<String> = waiting
        .iter()
        .filter_map(item)
        .filter(|i| {
            is_open(i) && matches!(status_group(&i.kind, status_of(i)), Some(Group::Waiting))
        })
        .map(|i| {
            let on = i
                .fields
                .get("waiting_on")
                .and_then(Value::as_str)
                .unwrap_or("");
            if on.is_empty() {
                row(i)
            } else {
                clip(&format!("{} (waiting on {on})", row(i)))
            }
        })
        .chain(blocks.iter().filter_map(|(to, by)| {
            let t = item(to).filter(|i| is_open(i))?;
            Some(clip(&format!("{} (blocked by {})", row(t), display(*by))))
        }))
        .collect();
    let blocked_ids: BTreeSet<u64> = waiting.iter().chain(blocks.keys()).copied().collect();
    let next: Vec<String> = active
        .iter()
        .filter(|id| {
            item(id)
                .is_some_and(|i| matches!(status_group(&i.kind, status_of(i)), Some(Group::Active)))
        })
        .chain(claimed.iter())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|id| !blocked_ids.contains(id))
        .filter_map(item)
        .filter(|i| is_open(i))
        .map(row)
        .collect();
    let loop_ids: Vec<String> = loops
        .iter()
        .filter_map(item)
        .filter(|i| {
            is_open(i)
                && matches!(
                    i.fields.get("state").and_then(Value::as_str),
                    None | Some("open")
                )
        })
        .map(|i| clip(&display(i.id)))
        .collect();

    Some(Draft {
        session: sid.to_owned(),
        project: None,
        summary: format!("mechanical: {n_writes} writes, {} items", touched.len()),
        done: cap(done),
        decided: cap(decided_ids),
        next: cap(next),
        blocked: cap(blocked),
        loops: cap(loop_ids),
        from_m,
        to_m,
    })
}

fn status_of(it: &ItemState) -> &str {
    it.fields
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// What one pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pass {
    /// Checkpoints written.
    pub written: usize,
    /// Quiet sessions with nothing new to cover.
    pub covered: usize,
    /// Sessions whose checkpoint was refused or failed (logged).
    pub failed: usize,
}

/// The task: the sextant (who is quiet), the kernel (history and the write).
pub struct Task<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    tron: Arc<Tron<S>>,
    sextant: Arc<Sextant>,
    quiet_ms: i64,
    who: Principal,
    /// session -> the `last_call_ms` it was last looked at with, so a quiet
    /// session is not scanned again until it makes another call.
    seen: BTreeMap<String, i64>,
}

impl<S: disc::Store> Task<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(tron: Arc<Tron<S>>, sextant: Arc<Sextant>, quiet_ms: i64) -> Task<S> {
        Task {
            tron,
            sextant,
            quiet_ms,
            who: Principal::cli(AGENT, SESSION),
            seen: BTreeMap::new(),
        }
    }

    /// Look once: write a checkpoint for every quiet session that has
    /// uncovered writes.
    pub fn pass(&mut self) -> Pass {
        let mut out = Pass::default();
        let quiet: Vec<Session> = self.sextant.quiet_sessions(self.quiet_ms, MAX_AGE_MS);
        let ids: BTreeSet<&str> = quiet.iter().map(|s| s.id.as_str()).collect();
        self.seen.retain(|k, _| ids.contains(k.as_str()));
        for s in quiet {
            if self.seen.get(&s.id) == Some(&s.last_call_ms) {
                continue;
            }
            let reader = self.tron.reader();
            let schema = reader.schema().clone();
            let filed = reader.read(|v, _| {
                let mut d = draft(v, &s.id)?;
                let lines = [&d.done, &d.decided, &d.next, &d.blocked, &d.loops];
                let lines = lines.into_iter().flatten().map(String::as_str);
                let p = Filing::writing(v, &*schema).file(lines, &s.id, d.from_m, d.to_m);
                d.project = p.map(display);
                Some(d)
            });
            let Some(d) = filed else {
                out.covered += 1;
                self.seen.insert(s.id.clone(), s.last_call_ms);
                continue;
            };
            match self.write(&d) {
                Ok(true) => out.written += 1,
                Ok(false) => out.covered += 1,
                Err(why) => {
                    out.failed += 1;
                    logging::warn(
                        "mechanical checkpoint not written",
                        &[("session", &s.id), ("why", &why)],
                    );
                    // look again next time; a refusal may clear
                    continue;
                }
            }
            self.seen.insert(s.id.clone(), s.last_call_ms);
        }
        out
    }

    /// Plan and apply one draft. `Ok(true)` when it was written now,
    /// `Ok(false)` when the key says it already was.
    fn write(&self, d: &Draft) -> Result<bool, String> {
        let ops = json!([d.op()]);
        let planned = self.tron.plan(&self.who, &ops, None).map_err(|r| {
            format!(
                "refused: {:?}",
                r.problems.iter().map(|p| p.code).collect::<Vec<_>>()
            )
        })?;
        match self.tron.apply(&self.who, planned.n, &d.key()) {
            Ok(Done::Applied(_)) => {
                logging::info(
                    "mechanical checkpoint written",
                    &[("session", &d.session), ("to_m", &d.to_m.to_string())],
                );
                Ok(true)
            }
            Ok(Done::Replay { .. } | Done::Reused { .. }) => Ok(false),
            Err(ApplyErr::Failed { failure, .. }) => {
                Err(format!("{}: {}", failure.code, failure.message))
            }
            Err(e) => Err(format!("{e:?}")),
        }
    }
}

/// Run the task every [`TICK`] until `shutdown`; the first look is at start.
pub fn spawn<S>(
    tron: Arc<Tron<S>>,
    sextant: Arc<Sextant>,
    quiet_ms: i64,
    shutdown: Shutdown,
) -> std::io::Result<JoinHandle<()>>
where
    S: disc::Store + Send + Sync + 'static,
    S::Error: std::fmt::Debug,
{
    std::thread::Builder::new()
        .name("checkpoint".into())
        .spawn(move || {
            let mut task = Task::new(tron, sextant, quiet_ms);
            loop {
                let p = task.pass();
                if p.written + p.failed > 0 {
                    logging::info(
                        "checkpoint pass",
                        &[
                            ("written", &p.written.to_string()),
                            ("failed", &p.failed.to_string()),
                        ],
                    );
                }
                if shutdown.sleep(TICK) {
                    break;
                }
            }
        })
}

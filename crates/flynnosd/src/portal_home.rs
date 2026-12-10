//! What Home needs from the store and the machine (Portal stage 3).
//!
//! * The digest ("since you last looked", F-057.1): worked out from the item
//!   store's read model, the same history the MCP `brief` reads its
//!   "changes since" from, but rendered for a person. Grouped by workstream
//!   (the item's category, else its kind), never by agent. Many small changes
//!   become one line per outcome (shipped, decided, opened, stuck, updated),
//!   with a few titles and a count. Claims and link records are bookkeeping and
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
//!   phone is not news on the Mac): a small file `portal-seen.json` in the data
//!   directory. It is interface state (a bookmark), not a record, so it does
//!   not go through TRON; it never holds item data.
//! * The health strip: RECOGNIZER's last reading of this machine, this
//!   daemon's build, and the Up board (every watched device, worst first).

use crate::portal_find::{HIDDEN_KINDS, TITLE_FIELDS, clip, plain_str};
use flynnos_devices::health::{Board, State};
use flynnos_items::ids::display;
use flynnos_items::model::{Event, ItemState, Meta, View};
use flynnos_items::schema::Schema;
use flynnos_items::store::ItemReader;
use flynnos_portal_api::{BuildInfo, CaughtUpError, DigestQuery, HomeSource};
use recognizer::SystemStatus;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The file (in the data directory) holding the owner's one "caught up" mark.
pub const SEEN_FILE: &str = "portal-seen.json";
/// The name the owner's own writes carry.
const OWNER: &str = "flynn";
/// The most groups, lines' sample titles and rows in the answer.
const MAX_GROUPS: usize = 12;
const SAMPLE: usize = 3;
const MAX_ROWS: usize = 20;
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
    Decided,
    Opened,
    Stuck,
    Updated,
}

impl Outcome {
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Shipped => "shipped",
            Outcome::Decided => "decided",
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
    let mut best: Option<Outcome> = None;
    let mut note = |o: Outcome| best = Some(best.map_or(o, |b| b.min(o)));
    for h in it.history.iter().filter(|h| fresh(h.seq, &h.meta)) {
        match &h.ev {
            Event::Created { .. } => note(if it.kind == flynnos_records::kinds::DECISION {
                Outcome::Decided
            } else {
                Outcome::Opened
            }),
            Event::Closed { .. } => note(if status.is_some_and(|s| NOT_SHIPPED.contains(&s)) {
                Outcome::Updated
            } else {
                Outcome::Shipped
            }),
            Event::Patched { set, .. } => note(
                if set.contains_key("status") && status.is_some_and(|s| STUCK.contains(&s)) {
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

/// The digest body for changes at or after `from` (`None`: list no changes).
pub fn build_digest(v: &View, schema: &dyn Schema, from: Option<u64>) -> Value {
    // group -> outcome -> (id number, display id, title)
    type Lines = BTreeMap<Outcome, Vec<(u64, String, Option<String>)>>;
    let mut groups: BTreeMap<String, Lines> = BTreeMap::new();
    let mut changed = 0usize;
    if let Some(from) = from {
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
            let group = spec
                .and_then(|s| plain_str(s, it, "category"))
                .map_or_else(|| it.kind.clone(), |c| clip(c, 60));
            groups
                .entry(group)
                .or_default()
                .entry(o)
                .or_default()
                .push((*n, display(*n), title_of(spec, it)));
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
            let lines: Vec<Value> = lines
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
                .collect();
            json!({"name": name, "total": total, "lines": lines})
        })
        .collect();
    json!({"groups": groups_json, "hidden_groups": hidden_groups, "changed_total": changed})
}

/// What needs the owner (from the tickets plugin's own computation, through
/// the schema's public `brief`) and the open loops.
fn needs_and_loops(v: &View, schema: &dyn Schema, now: i64) -> (Value, Value) {
    let sections = schema.brief(v, now, MAX_ROWS, None);
    let total = sections
        .get("needs_flynn_total")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let rows: Vec<Value> = sections
        .get("needs_flynn")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|r| {
                    json!({
                        "id": r.get("id").cloned().unwrap_or(Value::Null),
                        "kind": r.get("kind").cloned().unwrap_or(Value::Null),
                        "title": r.get("title").and_then(Value::as_str).map(|t| clip(t, MAX_TITLE)),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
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
        .map(|(n, it)| {
            let spec = schema.kind(&it.kind);
            let text = spec.and_then(|s| plain_str(s, it, "text")).unwrap_or("");
            (
                it.created.t,
                *n,
                json!({"id": display(*n), "text": clip(text, MAX_TITLE)}),
            )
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

/// The owner's one "caught up" mark, in a file.
pub struct SeenMark {
    path: PathBuf,
    lock: Mutex<()>,
}

impl SeenMark {
    pub fn new(path: PathBuf) -> SeenMark {
        SeenMark {
            path,
            lock: Mutex::new(()),
        }
    }

    /// `(head, at_ms)` of the mark, if there is a readable one.
    pub fn load(&self) -> Option<(u64, i64)> {
        let text = std::fs::read_to_string(&self.path).ok()?;
        let v: Value = serde_json::from_str(&text).ok()?;
        Some((v.get("head")?.as_u64()?, v.get("at_ms")?.as_i64()?))
    }

    /// Save a mark, atomically (a temp file renamed over the old one).
    fn save(&self, head: u64, at_ms: i64) -> std::io::Result<()> {
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, json!({"head": head, "at_ms": at_ms}).to_string())?;
        std::fs::rename(&tmp, &self.path)
    }
}

/// Home's data over the store, RECOGNIZER and the Up board.
pub struct StoreHome<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
    seen: SeenMark,
    system: Arc<SystemStatus>,
    up: Board,
    build: BuildInfo,
}

impl<S: disc::Store> StoreHome<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(
        reader: ItemReader<S>,
        seen: SeenMark,
        system: Arc<SystemStatus>,
        up: Board,
        build: BuildInfo,
    ) -> Self {
        StoreHome {
            reader,
            seen,
            system,
            up,
            build,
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
        let schema = self.reader.schema().clone();
        let mark = self.seen.load();
        self.reader.read(|v, now| {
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
            let (needs, loops) = needs_and_loops(v, &*schema, now);
            let o = out.as_object_mut().expect("object");
            o.insert("mode".into(), json!(mode));
            o.insert("head".into(), json!(head));
            o.insert("since".into(), json!(from));
            o.insert("since_ms".into(), json!(since_ms));
            o.insert("needs_flynn".into(), needs);
            o.insert("open_loops".into(), loops);
            out
        })
    }

    fn caught_up(&self, head: u64) -> Result<Value, CaughtUpError> {
        let _g = self.seen.lock.lock().unwrap_or_else(|e| e.into_inner());
        let now_head = self.reader.read(|v, _| head_of(v));
        if head > now_head {
            return Err(CaughtUpError::Ahead);
        }
        // the mark only moves forward: a stale tab cannot bring old news back
        let (keep, at) = match self.seen.load().filter(|(p, _)| *p <= now_head) {
            Some((p, at)) if p >= head => (p, at),
            _ => (head, now_ms()),
        };
        self.seen
            .save(keep, at)
            .map_err(|e| CaughtUpError::Failed(e.to_string()))?;
        Ok(json!({"ok": true, "since": keep, "since_ms": at}))
    }

    fn health(&self) -> Value {
        let now = now_ms();
        let head = self.reader.read(|v, _| head_of(v));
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

/// Every watched device, worst first, as the Up board has them.
pub fn devices_json(board: &Board, now_ms: i64) -> Value {
    let mut all = board.snapshot();
    all.sort_by(|a, b| {
        (a.state == State::Off, a.state, &a.name).cmp(&(b.state == State::Off, b.state, &b.name))
    });
    let checked = all.iter().filter(|s| s.state != State::Off).count();
    let off = all.len() - checked;
    let worst = all
        .iter()
        .map(|s| s.state)
        .filter(|s| *s != State::Off)
        .min();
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
    use flynnos_items::model::{FieldMap, HistEntry};
    use flynnos_items::schema::{FieldSpec, FieldType, KindSpec};
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_tron::{Plugins, Principal, Tron, TronConfig};

    fn meta(agent: &str) -> Meta {
        Meta {
            rc: 1,
            t: 1_000,
            agent: agent.into(),
            session: "s".into(),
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

    fn tron() -> Tron<MemStore> {
        Tron::boot(
            MemStore::new(),
            Plugins::schema_only(Arc::new(TestSchema::default().with_capture())),
            TronConfig::default(),
            Arc::new(ManualClock::new(10_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap()
    }

    fn capture(t: &Tron<MemStore>, who: &Principal, subject: &str, key: &str) {
        t.apply_inline(who, &json!([{"op": "capture", "title": subject}]), key)
            .unwrap();
    }

    fn home(t: &Tron<MemStore>, tag: &str) -> StoreHome<MemStore> {
        let dir = std::env::temp_dir().join(format!("fos-home-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        StoreHome::new(
            t.reader(),
            SeenMark::new(dir.join("portal-seen.json")),
            Arc::new(SystemStatus::platform()),
            Board::new(),
            BuildInfo {
                server: "flynnosd test".into(),
                web_dir: None,
            },
        )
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
        let h = home(&t, "mark");

        // no mark, no look-back: no activity is invented
        let d = h.digest(&DigestQuery::default());
        assert_eq!(d["mode"], "none");
        assert_eq!(d["since"], Value::Null);
        assert_eq!(all_lines(&d), 0);
        assert_eq!(d["changed_total"], 0);
        let head = d["head"].as_u64().unwrap();
        assert!(head > 0);

        // the owner marks caught up at the head; then others write
        let r = h.caught_up(head).unwrap();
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
        let h = home(&t, "fwd");
        let head = h.digest(&DigestQuery::default())["head"].as_u64().unwrap();
        assert!(head >= 2);
        assert_eq!(h.caught_up(head + 1), Err(CaughtUpError::Ahead));
        assert_eq!(h.caught_up(head).unwrap()["since"], head);
        // a stale tab marks an older position: the mark stays where it was
        assert_eq!(h.caught_up(head - 1).unwrap()["since"], head);
        assert_eq!(h.seen.load().unwrap().0, head);
    }

    #[test]
    fn a_mark_ahead_of_the_ledger_is_no_mark() {
        let t = tron();
        let h = home(&t, "ahead");
        h.seen.save(50, 1).unwrap();
        let d = h.digest(&DigestQuery::default());
        assert_eq!(d["mode"], "none");
        // and a caught-up does not keep it
        assert_eq!(h.caught_up(0).unwrap()["since"], 0);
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
    fn devices_are_worst_first_off_last_and_only_the_strips_fields_go_out() {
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
        assert_eq!(ids, ["d", "s", "a", "o"]);
        assert_eq!(d["worst"], "down");
        assert_eq!(d["checked"], 3);
        assert_eq!(d["off"], 1);
        let text = d.to_string();
        assert!(!text.contains("dev-secret-synthetic") && !text.contains("AS-1"));
        assert_eq!(d["targets"][0]["checked_s_ago"], 1);
    }
}

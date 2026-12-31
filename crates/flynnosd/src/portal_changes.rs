//! Recent changes for the Portal (stage 5, F-065.2, F-024.6): the daemon's
//! side of `GET /api/v1/changes` and the check before
//! `POST /api/v1/changes/undo`.
//!
//! A change set is one TRON receipt (`rc-N`): the batch a plan or an inline
//! apply wrote in one go. The list reads them from the ledger's journal,
//! newest first, for the last [`LOOK_BACK_MS`] and at most [`MAX_ROWS`]:
//!
//! * who: the writer's name and the role TRON stamped on the write;
//! * when: the write's time and its age;
//! * why: the reason(s) recorded with the batch (`null`: none was given);
//! * what: how many (visible) items it touched, a few titles, and the kinds
//!   of change it made (update, close, tag, ...);
//! * `undo`: whether *this session's person* may undo it now, and when not
//!   the plain reason: too late (the window is TRON's
//!   [`UNDO_WINDOW_MS`](flynnos_tron::UNDO_WINDOW_MS)), someone else's write,
//!   already undone (it names the undo), or a kind of change undo does not
//!   cover. The writer and owner rule and the window come from TRON itself
//!   ([`flynnos_tron::undo::undo_refusal`], the very code the planner runs),
//!   not from a copy here. A Portal person is not the owner (the role the
//!   gates see is `human`, never `owner`), so an agent's change shows
//!   "only its writer or the owner may undo it": the list shows that and
//!   offers no button. Nothing here widens who may undo what.
//! * `v`: a version of the row: a hash of the receipt and the current
//!   version of every item it touched plus the undo that took it back, if
//!   any. A row whose items moved on, or that was undone, has a new `v`, so
//!   an undo click made on a stale page is a conflict, not a surprise.
//!
//! **Neither `v` nor "it is listed" is authorisation.** They only make sure the
//! person is acting on what they were shown. The decision to undo is TRON's,
//! made again at apply time (writer or owner, the window, every item's
//! version); a stale or replayed click is refused there too.
//!
//! What a row may say is limited the way the item page limits it: a reason is
//! free text, so it is sent only from a write that ties reasons to items
//! (`reasons_at`), only for items that are shown (not a hidden kind, not
//! voided), and only when the change touched plain, known fields. A change
//! set that also touched a hidden record (a person) is described by its shown
//! items only and offers no Undo here.
//!
//! The undo itself is not here: the route checks with [`ChangeSource::check`]
//! (the receipt must be in the list now, with the `v` the person saw) and
//! then runs one `undo` op through the same runner as every Portal write, so
//! TRON's undo is the only undo.

use crate::portal_find::{HIDDEN_KINDS, TITLE_FIELDS, clip, plain_str};
use crate::portal_item::reasons_may_show;
use flynnos_auth::portal_session::{Principal as WhoPrincipal, Stamp};
use flynnos_items::ids::display;
use flynnos_items::model::{Event, JournalRec, View};
use flynnos_items::schema::Schema;
use flynnos_items::store::reasons_of;
use flynnos_portal_api::{ChangeRefusal, ChangeSource, StatusCode};
use flynnos_tron::{Principal, Tron, UNDO_WINDOW_MS};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// How far back the list reaches (a day: long enough to see why something
/// shows "too late").
pub const LOOK_BACK_MS: i64 = 24 * 60 * 60 * 1000;
/// The most rows in the list.
pub const MAX_ROWS: usize = 30;
/// This many entries in a row older than the window end the walk back through
/// the journal. More than one, because a clock that was wrong for a while
/// (a board with no battery, before it has the time) stamps some entries old.
const OLD_RUN: usize = 256;
/// Sample titles per row.
const SAMPLE: usize = 3;
const MAX_TITLE: usize = 100;
const MAX_WHY: usize = 200;

/// One listed change set and its verdict for the asking person.
struct Row {
    no: u64,
    version: String,
    json: Value,
    /// `Ok`: may be undone now. `Err((code, plain reason))`.
    undo: Result<(), (&'static str, String)>,
}

pub struct StoreChanges<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    tron: Arc<Tron<S>>,
}

impl<S: disc::Store> StoreChanges<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(tron: Arc<Tron<S>>) -> Self {
        StoreChanges { tron }
    }
}

/// FNV-1a over `bytes`: a short change detector, not a security hash.
fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The newest journal entries, newest first, back to where the window ends:
/// the walk stops after more than [`OLD_RUN`] old entries in a row, so its
/// cost does not grow with the ledger's age. A few old ones are still in it.
fn recent(v: &View, now: i64) -> impl Iterator<Item = &JournalRec> {
    let mut old = 0;
    v.journal.values().rev().take_while(move |j| {
        old = if now - j.meta.t > LOOK_BACK_MS {
            old + 1
        } else {
            0
        };
        old <= OLD_RUN
    })
}

/// Which receipts were undone, and by which receipt (the newest wins).
/// `newest_first` is [`recent`]: an undo is newer than what it undoes.
fn undone_map(newest_first: &[&JournalRec]) -> BTreeMap<u64, u64> {
    let mut m = BTreeMap::new();
    for j in newest_first {
        let Some(Value::Array(list)) = j.blob.get("undoes") else {
            continue;
        };
        for rc in list
            .iter()
            .filter_map(Value::as_str)
            .filter_map(|s| s.strip_prefix("rc-"))
            .filter_map(|s| s.parse::<u64>().ok())
        {
            m.entry(rc).or_insert(j.no);
        }
    }
    m
}

/// Is this one of the changes TRON's undo covers?
fn covered(ev: &Event) -> bool {
    matches!(
        ev,
        Event::Patched { .. }
            | Event::Closed { .. }
            | Event::Reopened { .. }
            | Event::Tagged { .. }
            | Event::LinkAdded { .. }
            | Event::LinkRemoved { .. }
    )
}

/// The reasons recorded with a batch that may be shown, joined; `None` when
/// there are none. A reason is free text: it is sent only
///
/// * from a record that ties reasons to items (`reasons_at`; an older write
///   has one pool of reasons that cannot be told apart, so none is sent),
/// * for an item that is shown (not a hidden kind, not voided), and
/// * when everything that item's change touched is a plain, known field.
fn why_of(
    schema: &dyn Schema,
    j: &JournalRec,
    shown: &[(u64, &flynnos_items::model::ItemState)],
) -> Option<String> {
    if !j.blob.get("reasons_at").is_some_and(|r| r.is_object()) {
        return None;
    }
    let blob = j.blob.parse();
    let mut seen: Vec<String> = Vec::new();
    for (id, it) in shown {
        let spec = schema.kind(&it.kind);
        let ok = it
            .history
            .iter()
            .rev()
            .take_while(|h| h.seq >= j.first_seq)
            .filter(|h| h.meta.rc == j.no)
            .all(|h| reasons_may_show(spec, &h.ev));
        if !ok {
            continue;
        }
        for r in reasons_of(&blob, *id) {
            if !seen.contains(&r) {
                seen.push(r);
            }
        }
    }
    (!seen.is_empty()).then(|| clip(&seen.join("; "), MAX_WHY))
}

fn title_of(schema: &dyn Schema, it: &flynnos_items::model::ItemState) -> Option<String> {
    let spec = schema.kind(&it.kind)?;
    TITLE_FIELDS
        .iter()
        .find_map(|f| plain_str(spec, it, f))
        .map(|t| clip(t, MAX_TITLE))
}

/// The row for `j`, or `None` when it is not a change set worth listing
/// (a claim, an upload, a settings write) or only touched hidden items.
fn row_of(
    v: &View,
    schema: &dyn Schema,
    now: i64,
    me: &Principal,
    j: &JournalRec,
    undone: &BTreeMap<u64, u64>,
) -> Option<Row> {
    if j.blob.str("op").as_deref() != Some("apply") || j.blob.has("settings") {
        return None;
    }
    // the touched items that may be shown, with what this batch did to each;
    // actions come from shown items only. A hidden kind (a person record)
    // among the touched items is never described, and blocks undo here.
    let mut shown: Vec<(u64, &flynnos_items::model::ItemState)> = Vec::new();
    let mut actions: Vec<&'static str> = Vec::new();
    let mut all_covered = true;
    let mut touched_hidden = false;
    for id in j.touched.keys() {
        let Some(it) = v.items.get(id) else { continue };
        // a quiet kind (a mark, FT-715) is not shown or counted, and a batch
        // that also touched one is not undone from here: the undo would take
        // the mark back too, which the page never showed
        if schema.quiet(&it.kind) {
            touched_hidden = true;
            continue;
        }
        if HIDDEN_KINDS.contains(&it.kind.as_str()) {
            touched_hidden = true;
            continue;
        }
        if it.voided {
            continue;
        }
        let mine = it
            .history
            .iter()
            .rev()
            .take_while(|h| h.seq >= j.first_seq)
            .filter(|h| h.meta.rc == j.no);
        for h in mine {
            all_covered &= covered(&h.ev);
            if !actions.contains(&h.ev.name()) {
                actions.push(h.ev.name());
            }
        }
        shown.push((*id, it));
    }
    if shown.is_empty() {
        return None;
    }
    let age = now - j.meta.t;
    let undone_by = undone.get(&j.no).copied();
    // the version: this receipt, each touched item's current version, and
    // the undo that took it back
    let mut seed = format!("rc-{}", j.no);
    for id in j.touched.keys() {
        seed.push_str(&format!(
            "|{id}:{}",
            v.items.get(id).map_or(0, |i| i.version)
        ));
    }
    if let Some(u) = undone_by {
        seed.push_str(&format!("|undone:{u}"));
    }
    let version = format!("cv-{:016x}", fnv(seed.as_bytes()));
    let undo = if let Some(u) = undone_by {
        Err((
            "already_undone",
            format!("Already undone by rc-{u}. Undo that one to put it back."),
        ))
    } else if age > UNDO_WINDOW_MS {
        Err((
            "too_late",
            format!(
                "Too late: undo works for {} minutes after a change, and this one is {} minutes old.",
                UNDO_WINDOW_MS / 60_000,
                age / 60_000
            ),
        ))
    } else if touched_hidden {
        Err((
            "touches_hidden",
            "This change also touched records the Portal doesn't show; undo it from a desk session.".to_string(),
        ))
    } else if let Some((code, msg)) = flynnos_tron::undo::undo_refusal(v, now, me, j.no) {
        let code: &'static str = match code.as_str() {
            "not_permitted" => "not_permitted",
            "not_supported" => "not_supported",
            "illegal_state" => "too_late",
            _ => "not_undoable",
        };
        Err((code, msg))
    } else if !all_covered {
        Err((
            "not_supported",
            "Undo covers edits, closes, reopens, tags and links. This change created, moved or removed something.".to_string(),
        ))
    } else {
        Ok(())
    };
    let sample: Vec<Value> = shown
        .iter()
        .take(SAMPLE)
        .map(|(id, it)| json!({"id": display(*id), "title": title_of(schema, it)}))
        .collect();
    let role = j.blob.str("role");
    let undone = j.blob.get("undoes");
    let undoes: Vec<&str> = undone
        .as_ref()
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let json = json!({
        "receipt": format!("rc-{}", j.no),
        "v": version,
        "who": {"name": j.meta.agent, "role": role},
        "at_ms": j.meta.t,
        "age_s": age.max(0) / 1000,
        "why": why_of(schema, j, &shown),
        "items": {"count": shown.len(), "sample": sample},
        "actions": actions,
        "undoes": undoes,
        "undone_by": undone_by.map(|u| format!("rc-{u}")),
        "undo": match &undo {
            Ok(()) => json!({
                "allowed": true,
                "expires_in_s": (UNDO_WINDOW_MS - age).max(0) / 1000,
            }),
            Err((code, msg)) => json!({"allowed": false, "code": code, "reason": msg}),
        },
    });
    Some(Row {
        no: j.no,
        version,
        json,
        undo,
    })
}

/// The listed rows for `me`, newest first.
fn rows(v: &View, schema: &dyn Schema, now: i64, me: &Principal) -> Vec<Row> {
    let walked: Vec<&JournalRec> = recent(v, now).collect();
    let undone = undone_map(&walked);
    walked
        .into_iter()
        .filter(|j| now - j.meta.t <= LOOK_BACK_MS)
        .filter_map(|j| row_of(v, schema, now, me, j, &undone))
        .take(MAX_ROWS)
        .collect()
}

/// The person on the web the route's stamp stands for.
fn person(who: &Stamp) -> Option<Principal> {
    let WhoPrincipal::Portal(p) = who.principal() else {
        return None;
    };
    Some(Principal::web_human(
        who.writer_name(),
        format!("portal:{}", p.session_id()),
    ))
}

impl<S: disc::Store> StoreChanges<S>
where
    S::Error: std::fmt::Debug,
{
    /// The list for the person `me` (the route's session, made by [`person`]).
    pub fn list_as(&self, me: &Principal) -> Value {
        let reader = self.tron.reader();
        let schema = reader.schema().clone();
        reader.read(|v, now| {
            let changes: Vec<Value> = rows(v, &*schema, now, me)
                .into_iter()
                .map(|r| r.json)
                .collect();
            json!({
                "now_ms": now,
                "window_s": UNDO_WINDOW_MS / 1000,
                "changes": changes,
            })
        })
    }

    /// The check before an undo, for the person `me`.
    pub fn check_as(
        &self,
        me: &Principal,
        receipt: &str,
        version: &str,
    ) -> Result<(), ChangeRefusal> {
        let no = receipt
            .strip_prefix("rc-")
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0);
        let reader = self.tron.reader();
        let schema = reader.schema().clone();
        let found = reader.read(|v, now| {
            rows(v, &*schema, now, me)
                .into_iter()
                .find(|r| r.no == no)
                .map(|r| (r.version, r.undo))
        });
        let Some((v, undo)) = found else {
            return Err(ChangeRefusal {
                status: StatusCode::NOT_FOUND,
                code: "not_listed",
                message:
                    "That change is not in the list (it may be too old). Refresh and look again."
                        .into(),
            });
        };
        if v != version {
            return Err(ChangeRefusal {
                status: StatusCode::CONFLICT,
                code: "changed_since_listed",
                message: "That change has changed since the list was loaded (it may already have been undone), so nothing was done this time. See the refreshed list.".into(),
            });
        }
        undo.map_err(|(code, message)| ChangeRefusal {
            status: match code {
                "not_permitted" => StatusCode::FORBIDDEN,
                _ => StatusCode::CONFLICT,
            },
            code,
            message,
        })
    }
}

fn not_a_person() -> ChangeRefusal {
    ChangeRefusal {
        status: StatusCode::FORBIDDEN,
        code: "not_permitted",
        message: "Only a signed-in person can undo a change.".into(),
    }
}

impl<S: disc::Store + Send + Sync + 'static> ChangeSource for StoreChanges<S>
where
    S::Error: std::fmt::Debug,
{
    fn list(&self, who: &Stamp) -> Value {
        match person(who) {
            Some(me) => self.list_as(&me),
            None => json!({"now_ms": 0, "window_s": UNDO_WINDOW_MS / 1000, "changes": []}),
        }
    }

    fn check(&self, who: &Stamp, receipt: &str, version: &str) -> Result<(), ChangeRefusal> {
        let me = person(who).ok_or_else(not_a_person)?;
        self.check_as(&me, receipt, version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_items::schema::{FieldType, KindSpec};
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_platform::HomeZone;
    use flynnos_tron::TronConfig;
    use flynnos_tron::interim::{ApplyOk, Done};

    struct T {
        tron: Arc<Tron<MemStore>>,
        clock: Arc<ManualClock>,
        src: StoreChanges<MemStore>,
    }

    fn boot() -> T {
        let clock = Arc::new(ManualClock::new(1_800_000_000_000));
        let tron = Arc::new(
            Tron::boot(
                MemStore::new(),
                flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
                TronConfig::default(),
                clock.clone(),
                Arc::new(CounterRng::default()),
            )
            .unwrap(),
        );
        T {
            src: StoreChanges::new(Arc::clone(&tron)),
            tron,
            clock,
        }
    }

    fn agent() -> Principal {
        Principal::mcp("helper-a", "s-agent-1")
    }

    fn flynn() -> Principal {
        Principal::web_human("flynn", "portal:sess-1")
    }

    impl T {
        /// Write `ops` inline as `who`; the receipt.
        fn write(&self, who: &Principal, ops: Value, key: &str) -> u64 {
            match self.run(who, &ops, key) {
                Ok(Done::Applied(a)) => a.committed.no,
                other => panic!("write refused: {:?}", other.map(|_| ())),
            }
        }

        /// The way the Portal runs a write: one update of one item goes in
        /// one call (apply, FT-343); anything else (an undo, a batch of
        /// updates) is planned first and then applied.
        fn run(&self, who: &Principal, ops: &Value, key: &str) -> Result<Done<ApplyOk>, String> {
            if Tron::<MemStore>::is_inline_update(ops) {
                return self
                    .tron
                    .apply_inline(who, ops, key)
                    .map_err(|e| format!("{e:?}"));
            }
            let planned = self
                .tron
                .plan(who, ops, None)
                .map_err(|e| format!("plan refused: {e:?}"))?;
            self.tron
                .apply(who, planned.n, key)
                .map_err(|e| format!("{e:?}"))
        }

        fn create(&self, who: &Principal, subject: &str, key: &str) -> (String, String) {
            let ops = json!([{"op": "capture", "kind": "task", "subject": subject}]);
            match self.tron.apply_inline(who, &ops, key) {
                Ok(Done::Applied(a)) => {
                    let id = display(a.committed.created[0].0);
                    let v = self.version_of(&id);
                    (id, v)
                }
                other => panic!("create refused: {:?}", other.map(|_| ())),
            }
        }

        fn version_of(&self, id: &str) -> String {
            let reader = self.tron.reader();
            let n = flynnos_items::plan::parse_id(&**reader.schema(), id).unwrap();
            reader.read(|v, _| format!("v:{}", v.items[&n].version))
        }

        fn list(&self) -> Vec<Value> {
            self.src.list_as(&flynn())["changes"]
                .as_array()
                .unwrap()
                .clone()
        }

        fn row(&self, rc: u64) -> Value {
            self.list()
                .into_iter()
                .find(|r| r["receipt"] == format!("rc-{rc}"))
                .unwrap_or_else(|| panic!("rc-{rc} not listed"))
        }
    }

    fn update(id: &str, v: &str, status: &str, reason: &str) -> Value {
        json!([{"op": "update", "id": id, "expected_version": v,
                "set": {"status": status}, "reason": reason}])
    }

    #[test]
    fn the_list_shows_who_when_why_and_how_many_and_only_real_writes() {
        let t = boot();
        let (a, va) = t.create(&agent(), "Synthetic task one", "mk-agent-0001");
        let (b, vb) = t.create(&agent(), "Synthetic task two", "mk-agent-0002");
        t.clock.advance(60_000);
        let rc = t.write(
            &agent(),
            json!([
                {"op": "update", "id": a, "expected_version": va, "set": {"status": "doing"}, "reason": "starting both"},
                {"op": "update", "id": b, "expected_version": vb, "set": {"status": "doing"}, "reason": "starting both"},
            ]),
            "up-agent-0001",
        );
        let rows = t.list();
        // newest first; a claim or settings write is not a change set
        assert_eq!(rows[0]["receipt"], format!("rc-{rc}"));
        let r = &rows[0];
        assert_eq!(r["who"]["name"], "helper-a");
        assert_eq!(r["who"]["role"], "agent");
        assert_eq!(r["why"], "starting both");
        assert_eq!(r["items"]["count"], 2);
        assert_eq!(r["items"]["sample"][0]["title"], "Synthetic task one");
        assert_eq!(r["actions"], json!(["update"]));
        assert_eq!(r["age_s"], 0);
        assert!(r["v"].as_str().unwrap().starts_with("cv-"));
        assert_eq!(t.src.list_as(&flynn())["window_s"], 900);
    }

    /// FT-715: a mark is no part of a change set. A batch of only marks gives
    /// no row, and in a mixed batch a mark is not counted or named, and the batch
    /// is not offered for undo.
    #[test]
    fn marks_are_not_in_recent_changes_alone_or_in_a_mixed_batch() {
        let t = boot();
        let mark = |q: &str| {
            json!({"op": "create", "kind": "mark", "fields": {
            "target": "gem:item-kind/bug", "style": "yellow", "quote": q}})
        };
        let (a, va) = t.create(&flynn(), "Synthetic task", "mk-flynn-0001");
        let before = t.list().len();
        // only marks: no row at all
        t.write(&flynn(), json!([mark("one"), mark("two")]), "mk-flynn-0002");
        assert_eq!(t.list().len(), before);
        // a mark with a ticket change: the ticket is the whole row
        let rc = t.write(
            &flynn(),
            json!([
                {"op": "update", "id": a, "expected_version": va, "set": {"status": "doing"}},
                mark("three"),
            ]),
            "mk-flynn-0003",
        );
        let r = t.row(rc);
        assert_eq!(r["items"]["count"], 1, "{r}");
        assert_eq!(r["actions"], json!(["update"]));
        assert_eq!(r["undo"]["allowed"], false, "{r}");
        assert_eq!(r["undo"]["code"], "touches_hidden", "{r}");
        let text = r.to_string();
        assert!(!text.contains("MK-") && !text.contains("three"), "{text}");
    }

    #[test]
    fn an_agents_change_shows_the_rights_reason_and_offers_no_undo() {
        let t = boot();
        let (a, va) = t.create(&agent(), "Synthetic task", "mk-agent-0003");
        let rc = t.write(&agent(), update(&a, &va, "doing", "r"), "up-agent-0002");
        let r = t.row(rc);
        assert_eq!(r["undo"]["allowed"], false);
        assert_eq!(r["undo"]["code"], "not_permitted");
        assert!(
            r["undo"]["reason"]
                .as_str()
                .unwrap()
                .contains("only its writer or the owner may undo it"),
            "{r}"
        );
        // and the check refuses it, with nothing widened
        let err = t
            .src
            .check_as(&flynn(), &format!("rc-{rc}"), r["v"].as_str().unwrap())
            .unwrap_err();
        assert_eq!(err.code, "not_permitted");
        assert_eq!(err.status, StatusCode::FORBIDDEN);
        // a creation is not an undoable kind of change either
        let first = t.list().into_iter().last().unwrap();
        assert_eq!(first["actions"], json!(["create"]));
        assert_eq!(first["undo"]["allowed"], false);
    }

    #[test]
    fn the_persons_own_change_can_be_undone_inside_the_window_and_is_recorded_with_who_and_why() {
        let t = boot();
        let (a, va) = t.create(&agent(), "Synthetic task", "mk-agent-0004");
        let rc = t.write(
            &flynn(),
            update(&a, &va, "doing", "taking it"),
            "up-flynn-0001",
        );
        let r = t.row(rc);
        assert_eq!(r["who"]["name"], "flynn");
        assert_eq!(r["undo"]["allowed"], true);
        assert!(r["undo"]["expires_in_s"].as_u64().unwrap() > 800);
        t.src
            .check_as(&flynn(), &format!("rc-{rc}"), r["v"].as_str().unwrap())
            .unwrap();
        // run the undo the way the route does: one inline undo op, as the
        // person, with the default reason
        let undo_rc = t.write(
            &flynn(),
            json!([{"op": "undo", "receipt": format!("rc-{rc}"), "reason": flynnos_portal_api::DEFAULT_REASON}]),
            "undo-flynn-0001",
        );
        // the undo is itself a listed change set: who, why, and what it undid
        let u = t.row(undo_rc);
        assert_eq!(u["who"]["name"], "flynn");
        assert_eq!(u["who"]["role"], "human");
        assert_eq!(u["why"], flynnos_portal_api::DEFAULT_REASON);
        assert_eq!(u["undoes"], json!([format!("rc-{rc}")]));
        // the original now says so, and is no longer offered
        let r2 = t.row(rc);
        assert_eq!(r2["undone_by"], format!("rc-{undo_rc}"));
        assert_eq!(r2["undo"]["allowed"], false);
        assert_eq!(r2["undo"]["code"], "already_undone");
        assert_ne!(r2["v"], r["v"]);
        // the old page's click is a conflict, not a second undo
        let err = t
            .src
            .check_as(&flynn(), &format!("rc-{rc}"), r["v"].as_str().unwrap())
            .unwrap_err();
        assert_eq!(err.code, "changed_since_listed");
        assert_eq!(err.status, StatusCode::CONFLICT);
        // undoing the undo (a redo) is offered, as TRON allows it
        assert_eq!(u["undo"]["allowed"], true);
    }

    #[test]
    fn after_the_window_it_is_too_late_and_says_why() {
        let t = boot();
        let (a, va) = t.create(&agent(), "Synthetic task", "mk-agent-0005");
        let rc = t.write(&flynn(), update(&a, &va, "doing", "r"), "up-flynn-0002");
        let v = t.row(rc)["v"].as_str().unwrap().to_string();
        t.clock.advance(UNDO_WINDOW_MS + 60_000);
        let r = t.row(rc);
        assert_eq!(r["undo"]["allowed"], false);
        assert_eq!(r["undo"]["code"], "too_late");
        let reason = r["undo"]["reason"].as_str().unwrap();
        assert!(reason.starts_with("Too late"), "{reason}");
        assert!(reason.contains("15 minutes"), "{reason}");
        // the version did not move: the answer is still "too late", not "conflict"
        assert_eq!(r["v"], v);
        let err = t
            .src
            .check_as(&flynn(), &format!("rc-{rc}"), &v)
            .unwrap_err();
        assert_eq!(err.code, "too_late");
        // and TRON itself refuses it the same way
        let ops = json!([{"op": "undo", "receipt": format!("rc-{rc}")}]);
        let e = t.run(&flynn(), &ops, "undo-flynn-0002").unwrap_err();
        assert!(e.starts_with("plan refused"), "{e}");
        assert!(e.contains("illegal_state"), "{e}");
        assert!(e.contains("undo works for 15 minutes"), "{e}");
    }

    #[test]
    fn a_later_edit_to_the_same_item_changes_the_version_and_the_check_conflicts() {
        let t = boot();
        let (a, va) = t.create(&agent(), "Synthetic task", "mk-agent-0006");
        let rc = t.write(&flynn(), update(&a, &va, "doing", "r"), "up-flynn-0003");
        let seen = t.row(rc)["v"].as_str().unwrap().to_string();
        let vb = t.version_of(&a);
        t.write(
            &agent(),
            update(&a, &vb, "todo", "moved on"),
            "up-agent-0003",
        );
        let err = t
            .src
            .check_as(&flynn(), &format!("rc-{rc}"), &seen)
            .unwrap_err();
        assert_eq!(err.code, "changed_since_listed");
        // with the new version it passes the list check and TRON refuses on
        // the field that moved (never a partial undo)
        let now_v = t.row(rc)["v"].as_str().unwrap().to_string();
        t.src
            .check_as(&flynn(), &format!("rc-{rc}"), &now_v)
            .unwrap();
        let ops = json!([{"op": "undo", "receipt": format!("rc-{rc}")}]);
        let e = t.run(&flynn(), &ops, "undo-flynn-0003").unwrap_err();
        assert!(e.starts_with("plan refused"), "{e}");
        assert!(e.contains("code: \"conflict\""), "{e}");
        assert!(e.contains("status"), "{e}");
        assert!(e.contains("nothing was undone"), "{e}");
    }

    #[test]
    fn a_receipt_that_was_never_listed_is_refused() {
        let t = boot();
        let (a, va) = t.create(&flynn(), "Synthetic task", "mk-flynn-0001");
        let rc = t.write(&flynn(), update(&a, &va, "doing", "r"), "up-flynn-0004");
        let v = t.row(rc)["v"].as_str().unwrap().to_string();
        for bad in ["rc-9999", "rc-0", "nonsense"] {
            let err = t.src.check_as(&flynn(), bad, &v).unwrap_err();
            assert_eq!(err.code, "not_listed", "{bad}");
            assert_eq!(err.status, StatusCode::NOT_FOUND);
        }
        // older than the look-back: out of the list, so not undoable here
        t.clock.advance(LOOK_BACK_MS + 1);
        assert!(t.list().is_empty());
        let err = t
            .src
            .check_as(&flynn(), &format!("rc-{rc}"), &v)
            .unwrap_err();
        assert_eq!(err.code, "not_listed");
    }

    #[test]
    fn the_list_is_capped_and_newest_first() {
        let t = boot();
        let (a, mut v) = t.create(&flynn(), "Synthetic task", "mk-flynn-0002");
        let mut last = 0;
        for i in 0..(MAX_ROWS + 5) {
            let st = if i % 2 == 0 { "doing" } else { "todo" };
            last = t.write(&flynn(), update(&a, &v, st, "r"), &format!("up-cap-{i:04}"));
            v = t.version_of(&a);
        }
        let rows = t.list();
        assert_eq!(rows.len(), MAX_ROWS);
        assert_eq!(rows[0]["receipt"], format!("rc-{last}"));
    }

    // ---- what a row may say (hand-built views) ----

    use flynnos_items::model::{HistEntry, ItemState, Meta};
    use flynnos_items::schema::{FieldSpec, LinkType};

    struct Sch(Vec<KindSpec>);

    impl Schema for Sch {
        fn name(&self) -> &str {
            "changes-test/1"
        }
        fn kinds(&self) -> &[KindSpec] {
            &self.0
        }
        fn link_types(&self) -> &[LinkType] {
            &[]
        }
        fn summary_fields(&self) -> &[&str] {
            &[]
        }
    }

    fn text(name: &str) -> FieldSpec {
        FieldSpec::new(name, FieldType::Text { max: 4000 }, false, "text")
    }

    fn schema() -> Sch {
        Sch(vec![
            KindSpec {
                name: "note".into(),
                prefix: "FT".into(),
                parent_kinds: vec![],
                fields: vec![
                    FieldSpec::new("title", FieldType::Text { max: 200 }, true, "title"),
                    text("body"),
                    FieldSpec::new(
                        "secret",
                        FieldType::Sensitive(Box::new(FieldType::Text { max: 4000 })),
                        false,
                        "sensitive",
                    ),
                ],
            },
            KindSpec {
                name: "person".into(),
                prefix: "PE".into(),
                parent_kinds: vec![],
                fields: vec![text("title")],
            },
        ])
    }

    fn meta(rc: u64, agent: &str) -> Meta {
        Meta {
            rc,
            t: 1_000,
            agent: agent.into(),
            session: "s".into(),
            wv: 0,
        }
    }

    fn item(n: u64, kind: &str, voided: bool, ev: Vec<(u64, Event)>) -> ItemState {
        ItemState {
            id: n,
            kind: kind.into(),
            fields: json!({"title": format!("Synthetic {kind} {n}")})
                .as_object()
                .unwrap()
                .clone(),
            parent: None,
            links: Vec::new(),
            closed: None,
            voided,
            version: 2,
            created: meta(1, "desk-a"),
            updated: meta(2, "desk-a"),
            history: ev
                .into_iter()
                .map(|(seq, ev)| HistEntry {
                    version: 2,
                    seq,
                    meta: meta(RC, "desk-a"),
                    ev,
                })
                .collect(),
        }
    }

    const RC: u64 = 7;

    fn patched(set: Value) -> Event {
        Event::Patched {
            set: set.as_object().unwrap().clone(),
            unset: vec![],
            before: serde_json::Map::new(),
        }
    }

    /// One apply by an agent over `items`, with the given reasons record.
    fn view_with(items: Vec<ItemState>, reasons: Value, reasons_at: Option<Value>) -> View {
        let mut v = View::default();
        let mut blob = json!({"interim": 1, "op": "apply", "role": "agent", "reasons": reasons});
        if let Some(at) = reasons_at {
            blob["reasons_at"] = at;
        }
        let touched = items.iter().map(|i| (i.id, 2)).collect();
        for i in items {
            v.items.insert(i.id, i);
        }
        v.journal.insert(
            RC,
            JournalRec {
                no: RC,
                meta: meta(RC, "desk-a"),
                blob: blob.into(),
                touched,
                first_seq: 10,
                count: 3,
            },
        );
        v
    }

    fn listed(v: &View) -> Vec<Value> {
        rows(v, &schema(), 1_000, &flynn())
            .into_iter()
            .map(|r| r.json)
            .collect()
    }

    fn id_of(n: u64) -> String {
        display(n)
    }

    /// FT-1472: the list does not walk the whole journal, and a few entries
    /// stamped with a wrong clock do not end the walk early.
    #[test]
    fn the_walk_back_stops_where_the_window_ends() {
        let now = 10 * LOOK_BACK_MS;
        let mut v = View::default();
        let mut add = |no: u64, t: i64, blob: Value| {
            v.journal.insert(
                no,
                JournalRec {
                    no,
                    meta: Meta {
                        t,
                        ..meta(no, "desk-a")
                    },
                    blob: blob.into(),
                    touched: BTreeMap::new(),
                    first_seq: no,
                    count: 1,
                },
            );
        };
        for no in 1..=1_000 {
            add(no, 1_000, json!({}));
        }
        add(1_001, now, json!({}));
        // two undos of rc-1001 stamped by a wrong clock
        add(1_002, 1_000, json!({"undoes": ["rc-1001"]}));
        add(1_003, 1_000, json!({"undoes": ["rc-1001"]}));
        add(1_004, now, json!({}));
        let walked: Vec<&JournalRec> = recent(&v, now).collect();
        assert_eq!(walked.len(), 4 + OLD_RUN);
        assert_eq!(walked[0].no, 1_004);
        // the newest undo wins
        assert_eq!(undone_map(&walked).get(&1_001), Some(&1_003));
    }

    #[test]
    fn reasons_of_an_old_multi_item_write_are_not_sent() {
        // a write from before `reasons_at`: one pool of reasons, about a
        // person record and about the shown item, with no way to tell which
        let v = view_with(
            vec![item(
                1,
                "note",
                false,
                vec![(11, patched(json!({"body": "y"})))],
            )],
            json!({"0": "synthetic-old-person-reason-8812", "1": "synthetic-old-own-reason-8813"}),
            None,
        );
        let rows = listed(&v);
        assert_eq!(rows.len(), 1);
        let text = rows[0].to_string();
        assert!(!text.contains("synthetic-old-person-reason-8812"), "{text}");
        assert!(!text.contains("synthetic-old-own-reason-8813"), "{text}");
        assert!(rows[0]["why"].is_null(), "{text}");
    }

    #[test]
    fn a_reason_for_a_change_to_a_sensitive_or_unknown_field_is_not_sent() {
        let reason = "rotated to synthetic-reason-secret-4417";
        for set in [
            json!({"secret": "x"}),
            json!({"body": "x", "secret": "x"}),
            json!({"not_in_schema": "x"}),
        ] {
            let at = json!({ id_of(1): [0] });
            let v = view_with(
                vec![item(1, "note", false, vec![(11, patched(set.clone()))])],
                json!({"0": reason}),
                Some(at),
            );
            let rows = listed(&v);
            let text = rows[0].to_string();
            assert!(
                !text.contains("synthetic-reason-secret-4417"),
                "{set}: {text}"
            );
            assert!(rows[0]["why"].is_null(), "{set}");
        }
        // the same reason on a change of plain fields only is sent
        let v = view_with(
            vec![item(
                1,
                "note",
                false,
                vec![(11, patched(json!({"body": "z"})))],
            )],
            json!({"0": reason}),
            Some(json!({ id_of(1): [0] })),
        );
        assert_eq!(listed(&v)[0]["why"], reason);
    }

    #[test]
    fn a_person_record_in_a_mixed_batch_is_not_described_and_blocks_undo() {
        let v = view_with(
            vec![
                item(
                    1,
                    "note",
                    false,
                    vec![(11, Event::Closed { resolution: None })],
                ),
                item(
                    2,
                    "person",
                    false,
                    vec![(12, patched(json!({"title": "synthetic-person-edit"})))],
                ),
                item(3, "note", true, vec![(13, patched(json!({"body": "v"})))]),
            ],
            json!({"0": "synthetic-own-reason-1", "1": "synthetic-person-reason-2", "2": "synthetic-voided-reason-3"}),
            Some(json!({ id_of(1): [0], id_of(2): [1], id_of(3): [2] })),
        );
        let rows = listed(&v);
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        let text = r.to_string();
        assert!(!text.contains("synthetic-person-reason-2"), "{text}");
        assert!(!text.contains("synthetic-voided-reason-3"), "{text}");
        assert!(!text.contains("Synthetic person 2"), "{text}");
        assert!(!text.contains(&id_of(2)), "{text}");
        assert!(!text.contains(&id_of(3)), "{text}");
        assert_eq!(r["why"], "synthetic-own-reason-1");
        // counts, sample and actions come from the shown item only
        assert_eq!(r["items"]["count"], 1);
        assert_eq!(r["items"]["sample"].as_array().unwrap().len(), 1);
        assert_eq!(r["actions"], json!(["close"]));
        // and no Undo is offered from the Portal
        assert_eq!(r["undo"]["allowed"], false);
        assert_eq!(r["undo"]["code"], "touches_hidden");
        assert!(
            r["undo"]["reason"]
                .as_str()
                .unwrap()
                .contains("undo it from a desk session"),
            "{r}"
        );
    }

    #[test]
    fn a_change_that_only_touched_a_person_record_is_not_listed() {
        let v = view_with(
            vec![item(
                2,
                "person",
                false,
                vec![(12, patched(json!({"title": "x"})))],
            )],
            json!({"0": "synthetic-person-reason-2"}),
            Some(json!({ id_of(2): [0] })),
        );
        assert!(listed(&v).is_empty());
    }

    #[test]
    fn a_retry_with_the_same_key_after_success_replays_and_the_check_message_is_neutral() {
        let t = boot();
        let (a, va) = t.create(&flynn(), "Synthetic task", "mk-flynn-0009");
        let rc = t.write(&flynn(), update(&a, &va, "doing", "r"), "up-flynn-0009");
        let v = t.row(rc)["v"].as_str().unwrap().to_string();
        t.src.check_as(&flynn(), &format!("rc-{rc}"), &v).unwrap();
        let ops = json!([{"op": "undo", "receipt": format!("rc-{rc}"), "reason": "again"}]);
        let key = "undo-retry-0001";
        let planned = t.tron.plan(&flynn(), &ops, None).unwrap();
        assert!(matches!(
            t.tron.apply(&flynn(), planned.n, key),
            Ok(Done::Applied(_))
        ));
        // the page never heard the answer and sends the same click again: the
        // list check no longer matches, and its words do not claim "moved on
        // by someone else"
        let err = t
            .src
            .check_as(&flynn(), &format!("rc-{rc}"), &v)
            .unwrap_err();
        assert_eq!(err.code, "changed_since_listed");
        assert!(
            err.message.contains("may already have been undone"),
            "{}",
            err.message
        );
        // TRON itself replays the same key and the same request: nothing is
        // written twice
        let head = t.tron.reader().head();
        assert!(matches!(
            t.tron.apply(&flynn(), planned.n, key),
            Ok(Done::Replay { .. })
        ));
        assert_eq!(t.tron.reader().head(), head);
    }
}

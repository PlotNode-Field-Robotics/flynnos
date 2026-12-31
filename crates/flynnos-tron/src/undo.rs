//! Interim `undo {receipt}` (tickets spec §8.2.3, F-021 #5, #109).
//!
//! An `undo` op in a plan names a receipt (`rc-N`, the journal number of an
//! earlier write). TRON reads that write's records from the ledger and turns
//! them into ordinary inverse ops, which then go through the same planner,
//! CLU judgement and apply as any other op: previewed, all or nothing, with
//! their own receipt (so undoing an undo redoes).
//!
//! | In the receipt | Inverse | Refused when |
//! |---|---|---|
//! | `update` set/unset | set each field back, or unset it | the field no longer holds what the receipt wrote (`conflict`, naming the field and who changed it) |
//! | `update` that set `kind` | — | always `not_supported` in the interim |
//! | `close` | `reopen` | the item's open/closed state moved since |
//! | `reopen` | `close` with the resolution before | the item's open/closed state moved since |
//! | `tag` / `untag` | `untag` / `tag` of the tags it really changed | that tag was changed again since |
//! | `link` | `unlink` of the very `LK-n` it made | (a link already gone is skipped and named under `skipped`; the rest is undone) |
//! | `unlink` | a new link with the same type, ends, note, anchor and meta (a new `LK-n`) | re-adding it breaks a link rule (the same link live again is skipped and named under `skipped`) |
//! | `move` | `move` back to the parent before | the item's parent changed since |
//! | `create` | `void` of each item it made (its links unlinked first) | the item changed since |
//! | `comment` | none: kept, and listed in the preview under `kept` | — |
//! | anything else | — | `not_supported`, naming the op |
//!
//! Limits: [`UNDO_WINDOW_MS`] from the write; only the write's own agent or
//! the owner may undo it. CLU judges the inverse ops like any write, so an
//! agent's undo of a field the owner set needs a `reason` (KR-001).
//!
//! An undo never brings a rule, an instruction or a procedure back to
//! confirmed or live, nor his words of the yes back onto it, unless every
//! field his confirm covers is what it was when he confirmed it (FT-2026,
//! [`unconfirmed_return`]).
//!
//! Every inverse op pins the item's current version, so a write that lands
//! between the plan and the apply refuses the undo as a `conflict`: never a
//! partial undo. Spawned series copies are not voided yet: nothing spawns
//! them until the recurrence plugin is wired in (WP-7b).
//!
//! WP-12 replaces the inverse builder with the engine's `Domain::inverse`
//! (see `mws::domain`) behind the same tests.

use crate::principal::Principal;
use clu::Role;
use flynnos_items::ids::display;
use flynnos_items::model::{Event, FieldMap, ItemState, JournalRec, View};
use flynnos_items::plan::{Conflict, Effect, Planned, Refused};
use flynnos_items::schema::Problem;
use flynnos_links::LinkRecord;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// How long after a write it may be undone: 15 minutes.
pub const UNDO_WINDOW_MS: i64 = 15 * 60 * 1000;

/// The fields the owner's confirm of a rule covers: a change to one by
/// anyone else takes the rule back to `proposed`.
pub const RULE_CONFIRMED: &[&str] = &[
    "code",
    "text",
    "strength",
    "scope",
    "decisions",
    "goes_live",
    "applies_to",
];
/// The same for an instruction.
pub const INSTRUCTION_CONFIRMED: &[&str] = &["file", "code", "md", "goes_live"];
/// The same for a procedure.
pub const PROCEDURE_CONFIRMED: &[&str] = &["name", "version", "files", "digest", "focus_on"];

/// The fields the owner's confirm covers, `None` for a kind he does not
/// confirm.
pub fn confirmed_fields(kind: &str) -> Option<&'static [&'static str]> {
    match kind {
        "rule" => Some(RULE_CONFIRMED),
        "instruction" => Some(INSTRUCTION_CONFIRMED),
        "procedure" => Some(PROCEDURE_CONFIRMED),
        _ => None,
    }
}

fn confirmed_state(f: &FieldMap) -> bool {
    matches!(
        f.get("state").and_then(Value::as_str),
        Some("confirmed" | "live")
    )
}

/// The ledger position of the owner's last yes on `it`: the newest write,
/// undos aside, that set `confirmed_hash` or took it to confirmed or live.
/// 0 when it was made that way.
fn confirmed_at(view: &View, it: &ItemState) -> u64 {
    it.history
        .iter()
        .rev()
        .find(|h| {
            let Event::Patched { set, before, .. } = &h.ev else {
                return false;
            };
            let undo = view
                .journal
                .get(&h.meta.rc)
                .is_some_and(|j| j.blob.get("undoes").is_some());
            !undo
                && (set.contains_key("confirmed_hash")
                    || (confirmed_state(set) && !confirmed_state(before)))
        })
        .map_or(0, |h| h.seq)
}

/// The first write after `seq` that changed `field`, as `(value before it,
/// the write)`.
fn first_change<'a>(it: &'a ItemState, seq: u64, field: &str) -> Option<(Option<&'a Value>, u64)> {
    it.history
        .iter()
        .filter(|h| h.seq > seq)
        .find_map(|h| match &h.ev {
            Event::Patched { set, unset, before }
                if set.contains_key(field) || unset.iter().any(|u| u == field) =>
            {
                Some((before.get(field), h.meta.rc))
            }
            _ => None,
        })
}

/// Why a batch that holds an undo may not be written: it would make a record
/// confirmed or live again, change one that stays so, or put his note or
/// label back, while a field his confirm covers is not what he confirmed.
/// Judged on what the whole batch writes, so no second op gets round it.
pub(crate) fn unconfirmed_return(view: &View, effects: &[Effect]) -> Vec<Problem> {
    let mut after: BTreeMap<u64, (FieldMap, bool)> = BTreeMap::new();
    for e in effects {
        let id = match e {
            Effect::Patch { id, .. }
            | Effect::KindChange { id, .. }
            | Effect::Void { id }
            | Effect::Unvoid { id } => *id,
            _ => continue,
        };
        let Some(it) = view.items.get(&id) else {
            continue;
        };
        let a = after
            .entry(id)
            .or_insert_with(|| (it.fields.clone(), it.voided));
        match e {
            Effect::Patch { set, unset, .. } | Effect::KindChange { set, unset, .. } => {
                a.0.extend(set.iter().map(|(k, v)| (k.clone(), v.clone())));
                for k in unset {
                    a.0.remove(k);
                }
            }
            Effect::Void { .. } => a.1 = true,
            _ => a.1 = false,
        }
    }
    let mut out = Vec::new();
    for (id, (fields, voided)) in &after {
        let it = &view.items[id];
        let Some(covered) = confirmed_fields(&it.kind) else {
            continue;
        };
        let live = !voided && confirmed_state(fields);
        let was_live = !it.voided && confirmed_state(&it.fields);
        let returns = live && !was_live;
        let edits = live && covered.iter().any(|f| fields.get(*f) != it.fields.get(*f));
        let owned = matches!(
            fields.get("label").and_then(Value::as_str),
            Some("owner" | "owner_confirmed")
        );
        let words = (fields.contains_key("confirm_note")
            && !it.fields.contains_key("confirm_note"))
            || (owned && fields.get("label") != it.fields.get("label"));
        if !(returns || edits || words) {
            continue;
        }
        let yes = confirmed_at(view, it);
        let mut changed = Vec::new();
        let mut later = BTreeSet::new();
        for f in covered {
            let first = first_change(it, yes, f);
            let confirmed = match first {
                Some((v, _)) => v,
                None => it.fields.get(*f),
            };
            if fields.get(*f) != confirmed {
                changed.push(*f);
                later.extend(first.map(|(_, rc)| format!("rc-{rc}")));
            }
        }
        if changed.is_empty() {
            continue;
        }
        let name = display(*id);
        let since = if later.is_empty() {
            String::new()
        } else {
            let list: Vec<String> = later.into_iter().collect();
            format!(" (changed in {})", list.join(", "))
        };
        out.push(
            Problem::new(
                "/ops",
                "conflict",
                format!(
                    "{name}: {} not what was confirmed{since}; undo would put the owner's yes on words he did not confirm, so nothing was undone",
                    match changed.as_slice() {
                        [one] => format!("{one} is"),
                        many => format!("{} are", many.join(", ")),
                    }
                ),
            )
            .fix(format!(
                "confirm {name} as it is now, or undo the later edit first and then this one"
            )),
        );
    }
    out
}

/// The fused writers' engine records: their writes are not undoable.
const NOT_UNDOABLE_WRITES: &[&str] = &["claim", "release", "renew", "hold"];

/// One `undo` op expanded into core ops.
#[derive(Clone, Debug)]
pub(crate) struct Expansion {
    /// The receipt's journal number.
    pub rc: u64,
    /// The inverse ops, ready for the planner.
    pub ops: Vec<Value>,
    /// The preview row for the undo itself (receipt, inverse ops, kept
    /// comments).
    pub preview: Value,
    /// When the window closes (the receipt's time plus [`UNDO_WINDOW_MS`]);
    /// apply checks it again.
    pub deadline: i64,
    /// What the undo puts back, as `(item, history pointer)`: the value
    /// there is the one set before the receipt, so its setter is that
    /// value's setter, not the undo's writer (KR-001 reads this from the
    /// undo's engine record, `restored`).
    pub restored: Vec<(u64, String)>,
    /// The links the undo makes again, as `(from, type, to)`: each new
    /// `LK-n` stands for the link the receipt removed, so it was made by
    /// whoever made that one (KR-001 reads this from `restored` too).
    pub relinked: Vec<(String, String, String)>,
}

/// A receipt id `rc-N`.
pub(crate) fn parse_receipt(v: Option<&Value>) -> Option<u64> {
    v?.as_str()?
        .strip_prefix("rc-")?
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
}

fn refused(p: Problem) -> Refused {
    let code = p.code;
    Refused {
        problems: vec![p],
        lead: Some(code),
        ..Default::default()
    }
}

/// Who changed what on item `id` after the receipt: the newest entry after
/// `after_seq` whose changes touch `ptr` (a history pointer such as
/// `/fields/status`), as `(agent, receipt)`.
fn changed_by(view: &View, id: u64, after_seq: u64, ptr: &str) -> Option<(String, u64)> {
    let it = view.items.get(&id)?;
    it.history
        .iter()
        .rev()
        .take_while(|h| h.seq > after_seq)
        .find(|h| h.ev.changed().iter().any(|c| c == ptr))
        .map(|h| (h.meta.agent.clone(), h.meta.rc))
}

/// An item's open/closed state: `None` open, `Some(resolution)` closed.
type ClosedState = Option<Option<String>>;

/// The net change one receipt made to one item.
#[derive(Default)]
struct Net {
    /// field -> (value before the receipt, value it left)
    fields: BTreeMap<String, (Option<Value>, Option<Value>)>,
    /// open/closed: (before, after); `None` = open, `Some(res)` = closed
    closed: Option<(ClosedState, ClosedState)>,
    tags_added: BTreeSet<String>,
    tags_removed: BTreeSet<String>,
    /// parent: (before the receipt, after it)
    moved: Option<(Option<u64>, Option<u64>)>,
    /// the receipt created the item
    created: bool,
    /// the receipt voided the item (FT-1003: undo takes it back)
    voided: bool,
}

/// The conflicts an undo found, collected so every one is reported at once.
struct Moved<'a> {
    schema: &'a dyn flynnos_items::Schema,
    path: String,
    problems: Vec<Problem>,
    conflicts: Vec<Conflict>,
}

impl Moved<'_> {
    fn sensitive(&self, kind: &str, field: &str) -> bool {
        self.schema
            .kind(kind)
            .and_then(|k| k.field(field))
            .is_some_and(|f| flynnos_items::schema::is_sensitive(&f.ty))
    }

    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        view: &View,
        id: u64,
        j: &JournalRec,
        ptr: &str,
        last_seq: u64,
        message: String,
    ) {
        let it = &view.items[&id];
        let by = changed_by(view, id, last_seq, ptr);
        let overlap = match ptr.strip_prefix("/fields/") {
            Some(f) => vec![json!({
                "field": f,
                "value": if self.sensitive(&it.kind, f) {
                    json!(flynnos_items::schema::MASK)
                } else {
                    it.fields.get(f).cloned().unwrap_or(Value::Null)
                },
                "by": by.as_ref().map(|b| b.0.clone()).unwrap_or_default(),
            })],
            None => vec![],
        };
        let message = match &by {
            Some((agent, rc)) => format!("{message} ({agent} changed it after, in rc-{rc})"),
            None => message,
        };
        self.problems.push(
            Problem::new(
                &self.path,
                "conflict",
                format!("{message}; undo would revert it, so nothing was undone"),
            )
            .fix(format!("read {} again and change it by hand", display(id))),
        );
        self.conflicts.push(Conflict {
            id,
            path: self.path.clone(),
            expected: j.touched.get(&id).copied().unwrap_or(it.version),
            current: it.version,
            changed_by: match by {
                Some((agent, rc)) => json!({"agent": agent, "receipt": format!("rc-{rc}")}),
                None => Value::Null,
            },
            changed: vec![ptr.to_owned()],
            wanted: vec![ptr.to_owned()],
            overlap,
        });
    }
}

fn closed_text(c: &ClosedState) -> String {
    match c {
        None => "open".into(),
        Some(None) => "closed".into(),
        Some(Some(r)) => format!("closed ({r})"),
    }
}

/// The checks that decide whether `who` may undo receipt `rc` now: it exists,
/// `who` is its writer or the owner, it is inside the window, and it is a
/// kind of write undo covers. Shared by the planner and by readers that only
/// need to say "yes" or "no, and why" (the Portal's change list), so the
/// answer is never a second copy of the rules. `at` is the problem path.
fn may_undo<'a>(
    view: &'a View,
    now: i64,
    who: &Principal,
    rc: u64,
    at: &str,
) -> Result<&'a flynnos_items::model::JournalRec, Refused> {
    let Some(j) = view.journal.get(&rc) else {
        return Err(refused(Problem::new(
            at,
            "not_found",
            format!("rc-{rc} is not a write in this store"),
        )));
    };
    // Only the owner, or the write's own writer: the same agent name *and*
    // the same role TRON stamped on the write. Agent names are
    // self-asserted, so a name alone never reaches a write TRON stamped as
    // the owner's.
    let wrote_as = j.blob.str("role");
    let wrote_as = wrote_as.as_deref();
    // (the fused writers, comment and claim, stamp no role; nothing they
    // write is undoable, and the checks below say so)
    let own = who.agent() == j.meta.agent && wrote_as.is_none_or(|r| r == who.role().as_str());
    if who.role() != Role::Owner && !own {
        return Err(refused(
            Problem::new(
                at,
                "not_permitted",
                format!(
                    "rc-{rc} was written by {} ({}); only its writer or the owner may undo it",
                    j.meta.agent,
                    wrote_as.unwrap_or("unknown role")
                ),
            )
            .fix("ask its writer or the owner to undo it, or plan the change by hand"),
        ));
    }
    let age = now - j.meta.t;
    if age > UNDO_WINDOW_MS {
        return Err(refused(
            Problem::new(
                at,
                "illegal_state",
                format!(
                    "rc-{rc} is {} minutes old; undo works for {} minutes after a write",
                    age / 60_000,
                    UNDO_WINDOW_MS / 60_000
                ),
            )
            .fix("plan the change back by hand"),
        ));
    }
    let wrote = j.blob.str("op").unwrap_or_default();
    let wrote: &str = &wrote;
    if NOT_UNDOABLE_WRITES.contains(&wrote) || j.blob.has("settings") {
        let what = if j.blob.has("settings") {
            "a settings write"
        } else {
            wrote
        };
        return Err(refused(Problem::new(
            at,
            "not_supported",
            format!(
                "rc-{rc} is {what}; undo covers create, update, move, close, reopen, void, tag, untag, link and unlink"
            ),
        )));
    }

    Ok(j)
}

/// Why `who` cannot undo receipt `rc` at `now`, or `None` when the checks
/// pass (the planner still judges the inverse ops: a field that moved is a
/// `conflict`). The answer is `(code, plain message)`.
pub fn undo_refusal(view: &View, now: i64, who: &Principal, rc: u64) -> Option<(String, String)> {
    if let Err(r) = may_undo(view, now, who, rc, "/receipt") {
        return r
            .problems
            .into_iter()
            .next()
            .map(|p| (p.code.to_string(), p.message));
    }
    undone_by(view, rc).map(|(by, agent)| {
        (
            "illegal_state".to_owned(),
            format!("rc-{rc} was already undone by rc-{by} ({agent}); nothing to do"),
        )
    })
}

/// The later write that undid receipt `rc` and still stands (no write after
/// it undid that undo), as `(receipt, its agent)` (FT-612).
fn undone_by(view: &View, rc: u64) -> Option<(u64, String)> {
    let undoes = |j: &JournalRec, n: u64| {
        j.blob
            .get("undoes")
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(&format!("rc-{n}"))))
    };
    let (u, j) = view
        .journal
        .range(rc + 1..)
        .rev()
        .find(|(_, j)| undoes(j, rc))?;
    // an undo of that undo put the change back: it may be undone again
    let redone = view.journal.range(u + 1..).any(|(_, j)| undoes(j, *u));
    (!redone).then(|| (*u, j.meta.agent.clone()))
}

/// Build the inverse ops of `op` (`{"op":"undo","receipt":"rc-N"}`, its
/// `reason` already taken off) at `path`, over `view` at `now`, for `who`.
pub(crate) fn expand(
    schema: &dyn flynnos_items::Schema,
    view: &View,
    now: i64,
    who: &Principal,
    op: &Value,
    path: &str,
) -> Result<Expansion, Refused> {
    let Some(o) = op.as_object() else {
        return Err(refused(Problem::new(
            path,
            "invalid_argument",
            "an undo is {\"op\":\"undo\",\"receipt\":\"rc-N\"}",
        )));
    };
    if let Some(k) = o.keys().find(|k| !["op", "receipt"].contains(&k.as_str())) {
        return Err(refused(
            Problem::new(
                format!("{path}/{k}"),
                "invalid_argument",
                format!("undo takes only receipt (and reason), not {k}"),
            )
            .fix("{\"op\":\"undo\",\"receipt\":\"rc-12\"}"),
        ));
    }
    let at = format!("{path}/receipt");
    let Some(rc) = parse_receipt(o.get("receipt")) else {
        return Err(refused(
            Problem::new(
                &at,
                "invalid_argument",
                "receipt must be a receipt id like rc-12",
            )
            .fix("the receipt id is in the write's result (ledger.receipt) and in history"),
        ));
    };
    let j = may_undo(view, now, who, rc, &at)?;
    if let Some((by, agent)) = undone_by(view, rc) {
        return Err(refused(
            Problem::new(
                &at,
                "illegal_state",
                format!("rc-{rc} was already undone by rc-{by} ({agent}); nothing to do"),
            )
            .fix(format!(
                "to bring the change back, undo rc-{by}: {{\"op\":\"undo\",\"receipt\":\"rc-{by}\"}}"
            )),
        ));
    }
    let age = now - j.meta.t;

    let first = j.first_seq;
    let end = j.first_seq + u64::from(j.count);
    let last_seq = end.saturating_sub(1);
    let in_batch = |seq: u64| seq >= first && seq < end;

    // The receipt's records, item by item, in ledger order.
    let mut accounted = 0usize;
    let mut unsupported: BTreeSet<&'static str> = BTreeSet::new();
    let mut nets: BTreeMap<u64, Net> = BTreeMap::new();
    for id in j.touched.keys() {
        let Some(it) = view.items.get(id) else {
            continue;
        };
        for h in it.history.iter().filter(|h| in_batch(h.seq)) {
            let net = nets.entry(*id).or_default();
            match &h.ev {
                // counted from the link records below
                Event::LinkAdded { .. } | Event::LinkRemoved { .. } => continue,
                Event::Patched { set, unset, before } => {
                    note_fields(net, set, unset, before);
                }
                Event::Closed { resolution } => {
                    let c = net.closed.get_or_insert((None, None));
                    c.1 = Some(resolution.clone());
                }
                Event::Reopened { was } => {
                    let c = net.closed.get_or_insert((Some(was.clone()), None));
                    c.1 = None;
                }
                Event::Tagged { add, remove } => {
                    for t in add {
                        if !net.tags_removed.remove(t) {
                            net.tags_added.insert(t.clone());
                        }
                    }
                    for t in remove {
                        if !net.tags_added.remove(t) {
                            net.tags_removed.insert(t.clone());
                        }
                    }
                }
                Event::KindChanged { .. } => {
                    unsupported.insert("update that set kind");
                }
                Event::Created { .. } => {
                    net.created = true;
                }
                Event::Moved { from, to } => {
                    let m = net.moved.get_or_insert((*from, *to));
                    m.1 = *to;
                }
                Event::Voided {} => {
                    net.voided = true;
                }
                Event::Unvoided {} => {
                    unsupported.insert("an unvoid");
                }
                _ => {
                    unsupported.insert("a claim");
                }
            }
            accounted += 1;
        }
    }
    let added: Vec<&LinkRecord> = view.links.records().filter(|r| in_batch(r.seq)).collect();
    let removed: Vec<&LinkRecord> = view
        .links
        .records()
        .filter(|r| r.removed.as_ref().is_some_and(|x| in_batch(x.seq)))
        .collect();
    accounted += added.len() + removed.len();
    let mut kept: Vec<Value> = Vec::new();
    for (item, cs) in &view.comments {
        for c in cs.iter().filter(|c| in_batch(c.seq)) {
            kept.push(json!({"comment": format!("cm-{}", c.no), "on": display(*item)}));
            accounted += 1;
        }
    }
    // the journal record and the seal
    if accounted + 2 != j.count as usize && unsupported.is_empty() {
        unsupported.insert("records undo does not know");
    }
    if !unsupported.is_empty() {
        let list: Vec<&str> = unsupported.into_iter().collect();
        return Err(refused(
            Problem::new(
                &at,
                "not_supported",
                format!(
                    "rc-{rc} has {}, which undo cannot reverse; undo covers create, update, move, close, reopen, void, tag, untag, link and unlink, and nothing was undone",
                    list.join(", ")
                ),
            )
            .fix("plan the change back by hand"),
        ));
    }

    // Check every revert against the live state, and build the ops.
    let mut moved = Moved {
        schema,
        path: at.clone(),
        problems: Vec::new(),
        conflicts: Vec::new(),
    };
    let (mut reopen, mut update, mut tags, mut links, mut close) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut moves, mut voids) = (Vec::new(), Vec::new());
    let mut unvoids: Vec<Value> = Vec::new();
    let mut restored: Vec<(u64, String)> = Vec::new();
    let mut relinked: Vec<(String, String, String)> = Vec::new();
    for (id, net) in &nets {
        let Some(it) = view.items.get(id) else {
            continue;
        };
        let ver = format!("v:{}", it.version);
        let name = display(*id);
        // FT-1003: the receipt voided it; undo brings it back (links the void
        // removed are put back by the link branch below). A void that came
        // with other changes to the item is not one undo can take back whole.
        if net.voided {
            let only_void = !net.created
                && net.fields.is_empty()
                && net.closed.is_none()
                && net.tags_added.is_empty()
                && net.tags_removed.is_empty()
                && net.moved.is_none();
            if !only_void {
                moved.add(
                    view,
                    *id,
                    j,
                    "/voided",
                    last_seq,
                    format!("{name} was voided with other changes in rc-{rc}; undo takes back a void on its own"),
                );
            } else if !it.voided {
                moved.add(
                    view,
                    *id,
                    j,
                    "/voided",
                    last_seq,
                    format!("{name} is not voided now"),
                );
            } else {
                restored.push((*id, "/voided".to_owned()));
                unvoids.push(json!({"op": "unvoid", "id": name, "expected_version": ver}));
            }
            continue;
        }
        if it.voided {
            moved.add(
                view,
                *id,
                j,
                "/voided",
                last_seq,
                format!("{name} was voided"),
            );
            continue;
        }
        // an item the receipt made is voided whole, if nobody changed it
        // since (its other changes in the receipt go with it)
        if net.created {
            // FT-769: a child made under it since, or a comment on it since,
            // would sit under (or on) a hidden item
            let child = view
                .items
                .values()
                .find(|c| {
                    c.parent == Some(*id)
                        && !c.voided
                        && !nets.get(&c.id).is_some_and(|n| n.created)
                })
                .map(|c| c.id);
            let said = view
                .comments
                .get(id)
                .and_then(|cs| cs.iter().find(|c| c.seq > last_seq))
                .map(|c| (c.no, c.meta.agent.clone()));
            if child.is_some() || said.is_some() {
                let (what, by) = match (child, &said) {
                    (Some(c), _) => (
                        format!("{} sits under it now", display(c)),
                        view.items[&c].created.agent.clone(),
                    ),
                    (None, Some((no, agent))) => {
                        (format!("cm-{no} was added on it"), agent.clone())
                    }
                    (None, None) => unreachable!(),
                };
                moved.problems.push(
                    Problem::new(
                        &moved.path,
                        "conflict",
                        format!(
                            "{name} changed after rc-{rc} made it: {what} (by {by}); undo would void it, so nothing was undone"
                        ),
                    )
                    .fix(format!("read {name} again and void or move what depends on it by hand")),
                );
                moved.conflicts.push(Conflict {
                    id: *id,
                    path: moved.path.clone(),
                    expected: j.touched.get(id).copied().unwrap_or(it.version),
                    current: it.version,
                    changed_by: json!({"agent": by}),
                    changed: vec![if child.is_some() {
                        "/children".into()
                    } else {
                        "/comments".into()
                    }],
                    wanted: vec!["/voided".into()],
                    overlap: vec![],
                });
                continue;
            }
            // FT-1004: only a change of the item counts; a claim, an
            // attachment or a journal line after it leaves the item as made
            match it.history.iter().rev().find(|h| {
                h.seq > last_seq
                    && !matches!(h.ev, Event::LinkAdded { .. } | Event::LinkRemoved { .. })
                    && !h.ev.changed().is_empty()
            }) {
                Some(h) => {
                    let ptr = h.ev.changed().first().cloned().unwrap_or_default();
                    moved.add(
                        view,
                        *id,
                        j,
                        &ptr,
                        last_seq,
                        format!("{name} changed after rc-{rc} made it"),
                    );
                }
                None => {
                    // a link made on it since (an attachment, a note about
                    // it) is not a change of the item. One the caller made
                    // itself is taken away first, by its own unlink op; one
                    // someone else made is never detached by this undo: it is
                    // named, with ready ops for the caller to send. A link
                    // made from some item's text is nobody's decision about
                    // this one: it stays, hidden with it (FT-2023)
                    let later: Vec<&LinkRecord> = view
                        .links
                        .records()
                        .filter(|r| {
                            r.live()
                                && !r.from_text()
                                && r.seq > last_seq
                                && !in_batch(r.seq)
                                && (r.from.to_string() == name || r.to.to_string() == name)
                        })
                        .collect();
                    let (mine, theirs): (Vec<&LinkRecord>, Vec<&LinkRecord>) = later
                        .into_iter()
                        .partition(|r| r.by == who.agent() && r.session == who.session());
                    if theirs.is_empty() {
                        for r in mine {
                            links.push(json!({"op": "unlink", "link": format!("LK-{}", r.no)}));
                        }
                    } else {
                        let mut ready: Vec<Value> = mine
                            .iter()
                            .chain(theirs.iter())
                            .map(|r| json!({"op": "unlink", "link": format!("LK-{}", r.no)}))
                            .collect();
                        ready.push(json!({"op": "undo", "receipt": format!("rc-{rc}")}));
                        let named: Vec<String> = theirs
                            .iter()
                            .map(|r| {
                                format!("LK-{} ({} {} {}, by {})", r.no, r.from, r.ty, r.to, r.by)
                            })
                            .collect();
                        moved.problems.push(
                            Problem::new(
                                &moved.path,
                                "conflict",
                                format!(
                                    "{name} has a link made after rc-{rc} by someone else: {}; undo detaches only links you made, so nothing was undone",
                                    named.join("; ")
                                ),
                            )
                            .fix("unlink them yourself (the owner of each link may be needed), then undo again")
                            .extra(json!({"ready": ready})),
                        );
                        moved.conflicts.push(Conflict {
                            id: *id,
                            path: moved.path.clone(),
                            expected: j.touched.get(id).copied().unwrap_or(it.version),
                            current: it.version,
                            changed_by: json!({"agent": theirs[0].by}),
                            changed: vec!["/links".into()],
                            wanted: vec!["/voided".into()],
                            overlap: vec![],
                        });
                        continue;
                    }
                    voids.push(json!({"op": "void", "id": name, "expected_version": ver}));
                }
            }
            continue;
        }
        // parent
        if let Some((before, after)) = net.moved
            && before != after
        {
            if it.parent != after {
                moved.add(
                    view,
                    *id,
                    j,
                    "/parent",
                    last_seq,
                    format!(
                        "{name} is under {} now, not {} as rc-{rc} left it",
                        it.parent.map_or("no parent".into(), display),
                        after.map_or("no parent".into(), display)
                    ),
                );
            } else {
                restored.push((*id, "/parent".to_owned()));
                moves.push(json!({"op": "move", "id": name, "expected_version": ver,
                    "parent": before.map(display)}));
            }
        }
        // open / closed
        if let Some((before, after)) = &net.closed
            && before != after
        {
            let now_c = it.closed.as_ref().map(|c| c.resolution.clone());
            if &now_c != after {
                moved.add(
                    view,
                    *id,
                    j,
                    "/closed",
                    last_seq,
                    format!(
                        "{name} is {} now, not {} as rc-{rc} left it",
                        closed_text(&now_c),
                        closed_text(after)
                    ),
                );
            } else {
                restored.push((*id, "/closed".to_owned()));
                match before {
                    None => {
                        reopen.push(json!({"op": "reopen", "id": name, "expected_version": ver}))
                    }
                    Some(res) => {
                        let mut c = json!({"op": "close", "id": name, "expected_version": ver});
                        if let Some(r) = res {
                            c["resolution"] = json!(r);
                        }
                        close.push(c);
                    }
                }
            }
        }
        // fields
        let mut set = Map::new();
        let mut unset = Vec::new();
        for (k, (before, after)) in &net.fields {
            if before == after {
                continue;
            }
            if it.fields.get(k) != after.as_ref() {
                let now_v = if moved.sensitive(&it.kind, k) {
                    json!(flynnos_items::schema::MASK)
                } else {
                    it.fields.get(k).cloned().unwrap_or(Value::Null)
                };
                moved.add(
                    view,
                    *id,
                    j,
                    &format!("/fields/{k}"),
                    last_seq,
                    format!("{name}: {k} is {now_v} now, not what rc-{rc} wrote"),
                );
                continue;
            }
            restored.push((*id, format!("/fields/{k}")));
            match before {
                Some(v) => {
                    set.insert(k.clone(), v.clone());
                }
                None => unset.push(json!(k)),
            }
        }
        if !set.is_empty() || !unset.is_empty() {
            let mut u = json!({"op": "update", "id": name, "expected_version": ver});
            if !set.is_empty() {
                u["set"] = Value::Object(set);
            }
            if !unset.is_empty() {
                u["unset"] = Value::Array(unset);
            }
            update.push(u);
        }
        // tags: only the ones this receipt changed, and only if nobody
        // changed them again since
        let later_tags: BTreeSet<String> = it
            .history
            .iter()
            .filter(|h| h.seq > last_seq)
            .filter_map(|h| match &h.ev {
                Event::Tagged { add, remove } => Some(add.iter().chain(remove).cloned()),
                _ => None,
            })
            .flatten()
            .collect();
        let has = |t: &str| {
            it.fields
                .get("tags")
                .and_then(Value::as_array)
                .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(t)))
        };
        let mut untag = Vec::new();
        let mut retag = Vec::new();
        for t in &net.tags_added {
            if later_tags.contains(t) || !has(t) {
                moved.add(
                    view,
                    *id,
                    j,
                    "/fields/tags",
                    last_seq,
                    format!("{name}: tag {t} was changed again since rc-{rc}"),
                );
            } else {
                untag.push(json!(t));
            }
        }
        for t in &net.tags_removed {
            if later_tags.contains(t) || has(t) {
                moved.add(
                    view,
                    *id,
                    j,
                    "/fields/tags",
                    last_seq,
                    format!("{name}: tag {t} was changed again since rc-{rc}"),
                );
            } else {
                retag.push(json!(t));
            }
        }
        if !untag.is_empty() || !retag.is_empty() {
            // the tags field as it was before the receipt is back: its
            // setter is that value's setter (KR-001 judges tags whole)
            restored.push((*id, "/fields/tags".to_owned()));
        }
        if !untag.is_empty() {
            tags.push(json!({"op": "untag", "id": name, "expected_version": ver, "tags": untag}));
        }
        if !retag.is_empty() {
            tags.push(json!({"op": "tag", "id": name, "expected_version": ver, "tags": retag}));
        }
    }
    // links, newest first: a link this write made is removed by its own
    // record; a link it removed comes back as a new record
    let mut events: Vec<(u64, bool, &LinkRecord)> = added
        .iter()
        .map(|r| (r.seq, true, *r))
        .chain(
            removed
                .iter()
                .map(|r| (r.removed.as_ref().map_or(0, |x| x.seq), false, *r)),
        )
        .collect();
    events.sort_by_key(|e| std::cmp::Reverse(e.0));
    let mut skipped: Vec<Value> = Vec::new();
    for (_, made, r) in events {
        let lk = format!("LK-{}", r.no);
        if made {
            if r.removed.as_ref().is_some_and(|x| in_batch(x.seq)) {
                // made and removed by the same write: nothing to undo
                continue;
            }
            match &r.removed {
                None => links.push(json!({"op": "unlink", "link": lk})),
                Some(x) => {
                    // FT-1004: a link someone already removed is nothing to
                    // put back; it is named, and the rest is undone
                    skipped.push(json!({
                        "link": lk,
                        "why": format!(
                            "{} {} {} was already removed by {}; nothing to undo for it",
                            r.from, r.ty, r.to, x.by
                        ),
                    }));
                }
            }
        } else {
            if let Some(again) = view.links.find(&r.from, &r.ty, &r.to) {
                // FT-1004: the same link is live again (made by someone
                // else): nothing to put back for it; it is named, and the
                // rest is undone
                skipped.push(json!({
                    "link": lk,
                    "why": format!(
                        "the {} link {} -> {} that rc-{rc} removed ({lk}) is live again as LK-{} (by {}); nothing to put back for it",
                        r.ty, r.from, r.to, again.no, again.by
                    ),
                }));
                continue;
            }
            relinked.push((r.from.to_string(), r.ty.clone(), r.to.to_string()));
            let mut l = json!({"op": "link", "from": r.from.to_string(), "type": r.ty, "to": r.to.to_string()});
            if let Some(n) = &r.note {
                l["note"] = json!(n);
            }
            if let Some(a) = &r.anchor {
                l["anchor"] = a.clone();
            }
            if let Some(m) = &r.meta {
                l["meta"] = m.clone();
            }
            links.push(l);
        }
    }
    if !moved.problems.is_empty() {
        // FT-1004: what can still be put back, as ready ops: the inverse ops
        // of every part that did not conflict, each pinned to the item's
        // current version
        let mut put_back = unvoids;
        for part in [&reopen, &update, &moves, &tags, &links, &close] {
            put_back.extend(part.iter().cloned());
        }
        let mut problems = moved.problems;
        if !put_back.is_empty() {
            problems[0] = problems[0].clone().extra(json!({"put_back": put_back}));
        }
        return Err(Refused {
            problems,
            conflicts: moved.conflicts,
            lead: Some("conflict"),
        });
    }
    // reopen first (fields of a closed item cannot change), close and void
    // last (a created item's links go before it does)
    // a voided item comes back first: what the void took off it goes on
    // after (a link to a hidden item is refused)
    let mut ops = unvoids;
    ops.extend(reopen);
    ops.extend(update);
    ops.extend(moves);
    ops.extend(tags);
    ops.extend(links);
    ops.extend(close);
    // newest first: a child made with its parent goes before the parent
    voids.reverse();
    ops.extend(voids);
    if ops.is_empty() {
        let p = if kept.is_empty() {
            let why = skipped
                .first()
                .and_then(|x| x["why"].as_str())
                .map(|w| format!(": {w}"))
                .unwrap_or_default();
            Problem::new(
                &at,
                "illegal_state",
                format!("rc-{rc} changed nothing that can be undone{why}"),
            )
        } else {
            Problem::new(
                &at,
                "not_supported",
                format!("rc-{rc} only added comments, and comments cannot be undone"),
            )
            .fix("add a comment that corrects it")
        };
        return Err(refused(p));
    }
    let preview = json!({
        "op": "undo",
        "at": path,
        "receipt": format!("rc-{rc}"),
        "by": j.meta.agent,
        "inverse": ops,
        "kept": kept,
        "skipped": skipped,
        "expires_in_s": (UNDO_WINDOW_MS - age).max(0) / 1000,
    });
    Ok(Expansion {
        rc,
        ops,
        preview,
        deadline: j.meta.t + UNDO_WINDOW_MS,
        restored,
        relinked,
    })
}

fn note_fields(net: &mut Net, set: &FieldMap, unset: &[String], before: &FieldMap) {
    for (k, v) in set {
        let e = net
            .fields
            .entry(k.clone())
            .or_insert_with(|| (before.get(k).cloned(), None));
        e.1 = Some(v.clone());
    }
    for k in unset {
        let e = net
            .fields
            .entry(k.clone())
            .or_insert_with(|| (before.get(k).cloned(), None));
        e.1 = None;
    }
}

/// Where each op of the flattened batch sat in the request: `/ops/3` for an
/// op sent as is, `/ops/3/undo/1` for the second inverse op of the undo at
/// `/ops/3`.
pub(crate) fn remap(path: &str, map: &[String]) -> String {
    let Some(rest) = path.strip_prefix("/ops/") else {
        return path.to_owned();
    };
    let (num, tail) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    match num.parse::<usize>().ok().and_then(|n| map.get(n)) {
        Some(p) => format!("{p}{tail}"),
        None => path.to_owned(),
    }
}

/// Point every path of a refused flattened batch back into the request.
pub(crate) fn remap_refused(mut r: Refused, map: &[String]) -> Refused {
    for p in &mut r.problems {
        p.path = remap(&p.path, map);
    }
    for c in &mut r.conflicts {
        c.path = remap(&c.path, map);
    }
    r
}

/// Point every path of a planned flattened batch back into the request, and
/// add each undo's own preview row.
pub(crate) fn remap_planned(p: &mut Planned, map: &[String], undos: &[Expansion]) {
    for o in &mut p.ops {
        o.src = remap(&o.src, map);
    }
    for row in &mut p.preview {
        if let Some(at) = row.get("at").and_then(Value::as_str) {
            let a = remap(at, map);
            row["at"] = json!(a);
        }
    }
    for w in &mut p.warnings {
        w.path = remap(&w.path, map);
    }
    p.preview.extend(undos.iter().map(|u| u.preview.clone()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_map_back_into_the_request() {
        let map = vec![
            "/ops/0".to_owned(),
            "/ops/1/undo/0".into(),
            "/ops/1/undo/1".into(),
        ];
        assert_eq!(
            remap("/ops/2/expected_version", &map),
            "/ops/1/undo/1/expected_version"
        );
        assert_eq!(remap("/ops/0", &map), "/ops/0");
        assert_eq!(remap("/ops/9", &map), "/ops/9");
        assert_eq!(remap("/claim", &map), "/claim");
    }

    #[test]
    fn receipts_parse() {
        assert_eq!(parse_receipt(Some(&json!("rc-12"))), Some(12));
        assert_eq!(parse_receipt(Some(&json!("rc-0"))), None);
        assert_eq!(parse_receipt(Some(&json!("12"))), None);
        assert_eq!(parse_receipt(None), None);
    }
}

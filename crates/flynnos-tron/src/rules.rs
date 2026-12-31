//! How TRON runs CLU, the rules layer (kernel spec §3.3).
//!
//! - **At plan** ([`crate::Tron::plan`]): the batch is resolved over the live
//!   state and judged; a new violation of an `Enforce` rule refuses the plan
//!   with every violation listed, each at the last step that touched its
//!   item; `Shadow` rules add warnings.
//! - **Under the writer lock** ([`crate::Tron::apply`]): the same rules run
//!   again on the state the commit is about to change, and the verdicts go
//!   through [`crate::core::decide`]. A concurrent writer that made the batch
//!   break a rule since the plan (a merge-safe change, which passes the
//!   version check) gets the rule's code, never `conflict`.
//! - Every write's engine record names the writer's role, so a later batch
//!   can tell a field the owner set (`KR-001`, F-015 #5). K-3 replaces this
//!   with per-field provenance labels.

use crate::core::{self, Decision};
use crate::principal::Principal;
use clu::{Batch, Gate, Judgement, RuleSet, Step};
use flynnos_items::model::{Meta, View};
use flynnos_items::plan::{Op, Planned};
use flynnos_items::rec::WriteRec;
use flynnos_items::schema::Schema;
use flynnos_items::store::Failure;
use serde_json::json;
use std::collections::BTreeMap;

/// The top-level op index of a step pointer (`/ops/3` and `/ops/3/values/1`
/// are both op 3).
fn top_op(src: &str) -> Option<usize> {
    src.strip_prefix("/ops/")?.split('/').next()?.parse().ok()
}

/// One CLU step per write record of `planned`: the op's pointer, where it
/// keeps fields, and the reason its request op gave.
/// A person signed in on the Portal: role `human` on channel `web`.
pub(crate) fn is_portal_person(who: &Principal) -> bool {
    use crate::principal::{Channel, Role};
    who.role() == Role::Human && who.channel() == Channel::Web
}

/// A write that newly adds `tag` from anyone but a signed-in Portal person or
/// the owner. Some tags are Flynn's own marks (the read-me request, the
/// hand-off note), so an agent must not be able to plant one. This reads the
/// planned effects, so it holds after `for_each`, `where` and `undo` have
/// expanded, and for every way a tag can arrive: a create or capture, an
/// update or kind change that sets `tags`, a `tag` op. Only a NEWLY added tag
/// is flagged: an item that already carries it (as `view` has it before the
/// write) may be rewritten, tagged again or changed in kind by anyone, and
/// anyone may take the tag off. `purpose` finishes the message ("it is ...").
/// Both write paths (the interim one and the MWS domain) call it.
pub(crate) fn portal_only_tag_problems(
    who: &Principal,
    planned: &Planned,
    view: &View,
    tag: &str,
    purpose: &str,
) -> Vec<flynnos_items::schema::Problem> {
    use crate::principal::Role;
    use flynnos_items::plan::Effect;
    use flynnos_items::schema::{FieldMap, Problem};
    if is_portal_person(who) || who.role() == Role::Owner {
        return Vec::new();
    }
    let sets = |m: &FieldMap| {
        m.get("tags")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|a| a.iter().any(|t| t.as_str() == Some(tag)))
    };
    let held = |id: u64| {
        view.items
            .get(&id)
            .and_then(|it| it.fields.get("tags"))
            .and_then(serde_json::Value::as_array)
            .is_some_and(|a| a.iter().any(|t| t.as_str() == Some(tag)))
    };
    let mut out = Vec::new();
    for (i, e) in planned.effects.iter().enumerate() {
        let (bad, fix) = match e {
            Effect::Create { fields, .. } => (sets(fields), "use another tag"),
            Effect::Patch { id, set, .. } | Effect::KindChange { id, set, .. } => (
                sets(set) && !held(*id),
                "use tag/untag for tag changes; this tag is added only from the Portal",
            ),
            Effect::Tag { id, add, .. } => (
                add.iter().any(|t| t == tag) && !held(*id),
                "use another tag; you may untag it once the work is done",
            ),
            _ => (false, ""),
        };
        if bad {
            let at = planned
                .effect_op
                .get(i)
                .and_then(|n| planned.ops.get(*n))
                .map_or_else(String::new, |o| o.src.clone());
            out.push(
                Problem::new(
                    at,
                    "not_permitted",
                    format!(
                        "the tag {tag} is added only from the Portal ({purpose}); this caller is {} on {}",
                        who.role().as_str(),
                        who.channel().as_str()
                    ),
                )
                .fix(fix),
            );
        }
    }
    out
}

/// A write that creates, changes, moves, closes, tags, links or voids an item
/// of `kind` from anyone but a signed-in Portal person or the owner. Marks
/// (FT-715) are Flynn's own highlights and notes: an agent may read them, and
/// the ledger shows them as his, so an agent must never write one. Like
/// [`portal_only_tag_problems`] this reads the planned effects, so it holds
/// after `for_each`, `where` and `undo` have expanded. `purpose` finishes the
/// message ("a mark is ...").
pub(crate) fn portal_only_kind_problems(
    who: &Principal,
    planned: &Planned,
    view: &View,
    kind: &str,
    purpose: &str,
) -> Vec<flynnos_items::schema::Problem> {
    use crate::principal::Role;
    use flynnos_items::plan::Effect;
    use flynnos_items::schema::Problem;
    if is_portal_person(who) || who.role() == Role::Owner {
        return Vec::new();
    }
    let is = |id: u64| view.items.get(&id).is_some_and(|it| it.kind == kind);
    let mut out = Vec::new();
    for (i, e) in planned.effects.iter().enumerate() {
        let bad = match e {
            Effect::Create {
                kind: k,
                parent,
                links,
                ..
            } => {
                let to_mark = |t: &flynnos_items::plan::Tgt| matches!(t, flynnos_items::plan::Tgt::Item(id) if is(*id));
                k == kind
                    || parent.as_ref().is_some_and(to_mark)
                    || links.iter().any(|(_, t)| to_mark(t))
            }
            Effect::KindChange { id, to, .. } => to == kind || is(*id),
            Effect::Move { id, to } => {
                is(*id) || matches!(to, Some(flynnos_items::plan::Tgt::Item(t)) if is(*t))
            }
            Effect::Patch { id, .. }
            | Effect::Close { id, .. }
            | Effect::Reopen { id }
            | Effect::Tag { id, .. }
            | Effect::Void { id }
            | Effect::Unvoid { id }
            | Effect::Unlink { id, .. } => is(*id),
            Effect::Link { from, to, .. } => [from, to]
                .iter()
                .any(|t| matches!(t, flynnos_items::plan::Tgt::Item(id) if is(*id))),
            Effect::CloseNew { .. } => false,
        };
        if bad {
            let at = planned
                .effect_op
                .get(i)
                .and_then(|n| planned.ops.get(*n))
                .map_or_else(String::new, |o| o.src.clone());
            out.push(
                Problem::new(
                    at,
                    "not_permitted",
                    format!(
                        "only Flynn writes a {kind} ({purpose}); this caller is {} on {}",
                        who.role().as_str(),
                        who.channel().as_str()
                    ),
                )
                .fix("leave it alone; agents may read marks (find with kinds [\"mark\"]) but not write them"),
            );
        }
    }
    out
}

/// Who may take a void back (FT-1003): the owner, a Portal person, or the
/// agent that voided the item itself, within the undo window. Any other
/// writer is refused, so a void by one chat is not undone by another.
/// Reads the planned effects, so it holds for an `undo` of a void, a
/// `where` and a `for_each` as well. `now` is in ms.
pub(crate) fn unvoid_problems(
    who: &Principal,
    planned: &Planned,
    view: &View,
    now: i64,
) -> Vec<flynnos_items::schema::Problem> {
    use crate::principal::Role;
    use flynnos_items::model::Event;
    use flynnos_items::plan::Effect;
    use flynnos_items::schema::Problem;
    if is_portal_person(who) || who.role() == Role::Owner {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (i, e) in planned.effects.iter().enumerate() {
        let Effect::Unvoid { id } = e else { continue };
        let own_fresh = view.items.get(id).is_some_and(|it| {
            it.history
                .iter()
                .rev()
                .find(|h| matches!(h.ev, Event::Voided {}))
                .is_some_and(|h| {
                    // the same agent name *and* the role TRON stamped on the
                    // void (names are self-asserted, so a name alone never
                    // reaches a void stamped as a person's or the owner's);
                    // a void with no stamped role is nobody's but the owner's
                    let wrote_as = view
                        .journal
                        .get(&h.meta.rc)
                        .and_then(|j| j.blob.get("role"))
                        .and_then(|r| r.as_str());
                    !who.agent().is_empty()
                        && h.meta.agent == who.agent()
                        && wrote_as == Some(who.role().as_str())
                        && now - h.meta.t <= crate::undo::UNDO_WINDOW_MS
                })
        });
        if own_fresh {
            continue;
        }
        let at = planned
            .effect_op
            .get(i)
            .and_then(|n| planned.ops.get(*n))
            .map_or_else(String::new, |o| o.src.clone());
        out.push(
            Problem::new(
                at,
                "not_permitted",
                format!(
                    "only the owner, or the agent that voided {} within {} minutes, brings a voided item back; this caller is {} on {}",
                    flynnos_items::ids::display(*id),
                    crate::undo::UNDO_WINDOW_MS / 60_000,
                    who.role().as_str(),
                    who.channel().as_str()
                ),
            )
            .fix("ask Flynn to bring it back; he can from the Portal or on ARCADE"),
        );
    }
    out
}

/// The same refusal for the writes that name an item by id outside a plan: a
/// claim, a comment, a batch of comments. `ids` are item numbers; `path` is
/// where they sit in the request (`/ids`, `/id`, `/ops`). A caller who is not
/// a Portal person or the owner is refused when any id is of `kind`, and
/// the whole batch is refused with it.
pub(crate) fn portal_only_item_problems(
    who: &Principal,
    view: &View,
    ids: &[u64],
    kind: &str,
    path: &str,
) -> Vec<flynnos_items::schema::Problem> {
    use crate::principal::Role;
    use flynnos_items::schema::Problem;
    if is_portal_person(who) || who.role() == Role::Owner {
        return Vec::new();
    }
    ids.iter()
        .enumerate()
        .filter(|(_, id)| view.items.get(id).is_some_and(|it| it.kind == kind))
        .map(|(i, _)| {
            Problem::new(
                format!("{path}/{i}"),
                "not_permitted",
                format!(
                    "only Flynn writes a {kind}: it cannot be claimed or commented on; this caller is {} on {}",
                    who.role().as_str(),
                    who.channel().as_str()
                ),
            )
            .fix("leave it alone; agents may read marks but not write them")
        })
        .collect()
}

/// The fields of a work order (a `handoff` with an `item`) that only its
/// steps write: `accept_handoff`, `return_work` and the issue itself. The
/// issuer and a plain `update` set every other field.
pub const CARD_STEP_OWNED: [&str; 9] = [
    "state",
    "accepted_by",
    "understood",
    "result",
    "returned",
    "parent",
    "claim",
    "cursor",
    "card_hash",
];

/// What a work order (a `handoff` record) keeps to, for every writer but the
/// owner and a Portal person, whatever op the write came from:
///
/// - a closed card does not change, except to be reopened (its `state` set
///   to `open`, alone);
/// - its `paths` and `devices` only ever narrow;
/// - once a work order came back, its other fields stand as they were, a
///   reopen included;
/// - a `create` of a work order says nothing a step writes;
/// - a plain handoff that a step's fields are on never takes an `item`;
/// - a line of `returned` says `confirmed` only when the owner wrote it;
/// - once a session holds it, only that session says how it came out;
/// - on a work order, [`CARD_STEP_OWNED`] and `item` are written by no
///   `update`, `for_each` or `undo`. The one exception is `state` set to
///   `closed`, which on an accepted card is for the session that holds it.
///
/// `plugin_ops` names the request ops that were plugin ops, by place: what
/// tells a step from a plain write.
///
/// Each effect is judged against the card as the batch's earlier effects
/// leave it, so no two ops together do what one may not.
///
/// Judged at plan and again under the writer lock, since a stale plan is
/// merged with a change that touched other fields.
pub(crate) fn handoff_problems(
    who: &Principal,
    planned: &Planned,
    view: &View,
    plugin_ops: &BTreeMap<usize, String>,
) -> Vec<flynnos_items::schema::Problem> {
    use crate::principal::Role;
    use flynnos_items::plan::Effect;
    use flynnos_items::schema::{FieldMap, Problem};
    use serde_json::Value;
    const KIND: &str = "handoff";
    if is_portal_person(who) || who.role() == Role::Owner {
        return Vec::new();
    }
    let caller = match who.session() {
        "" => who.agent(),
        s => s,
    };
    // as `parent` records it
    let session: String = who.session().chars().take(48).collect();
    // as `accepted_by` records it
    let caller: String = caller.chars().take(48).collect();
    // a confirmed line this write adds: one already there may be carried over
    let claims = |m: &FieldMap, was: Option<&Value>| {
        m.get("returned")
            .and_then(Value::as_array)
            .is_some_and(|a| {
                a.iter().any(|l| {
                    l.get("how").and_then(Value::as_str) == Some("confirmed")
                        && !was.and_then(Value::as_array).is_some_and(|w| w.contains(l))
                })
            })
    };
    // a work order as issued: nothing a step writes. `parent` is the server's
    // to fill, with the issuing session; `cursor` it fills too.
    let issued = |m: &FieldMap| -> Vec<&'static str> {
        if m.get("item").is_none_or(Value::is_null) {
            return Vec::new();
        }
        CARD_STEP_OWNED
            .into_iter()
            .filter(|f| {
                m.get(*f).is_some_and(|v| match *f {
                    "state" => v.as_str() != Some("open"),
                    "parent" => ![&session, &caller]
                        .iter()
                        .any(|s| v.as_str() == Some(s.as_str())),
                    "cursor" => false,
                    _ => !v.is_null(),
                })
            })
            .collect()
    };
    const STEPS_WRITE: &str = "leave it out: accept_handoff and return_work write it";
    // the kind and fields of each item as the effects judged so far leave it
    let mut running: BTreeMap<u64, (String, FieldMap)> = BTreeMap::new();
    let mut out = Vec::new();
    for (i, e) in planned.effects.iter().enumerate() {
        let mut bad: Vec<(String, &str)> = Vec::new();
        let not_issued = |f: &str| {
            (
                format!("{f} is not set by the issuer of a work order"),
                STEPS_WRITE,
            )
        };
        let op = planned.effect_op.get(i).and_then(|n| planned.ops.get(*n));
        let step = op
            .and_then(|o| top_op(&o.src))
            .and_then(|n| plugin_ops.get(&n))
            .is_some_and(|n| n == "accept_handoff" || n == "return_work");
        let id = match e {
            Effect::Create { kind, fields, .. } => {
                if kind == KIND && claims(fields, None) {
                    bad.push((
                        "only the owner confirms a line".into(),
                        "leave how out, or say said",
                    ));
                }
                if kind == KIND {
                    bad.extend(issued(fields).into_iter().map(not_issued));
                }
                None
            }
            Effect::Patch { id, .. }
            | Effect::KindChange { id, .. }
            | Effect::Tag { id, .. }
            | Effect::Move { id, .. }
            | Effect::Void { id }
            | Effect::Unvoid { id } => Some(*id),
            _ => None,
        };
        let now = id.and_then(|id| {
            let it = view.items.get(&id)?;
            let (kind, fields) = running
                .entry(id)
                .or_insert_with(|| (it.kind.clone(), it.fields.clone()));
            Some((id, kind, fields))
        });
        // another kind made into a handoff is a new card too
        if let (Effect::KindChange { to, set, unset, .. }, Some((_, kind, fields))) = (e, &now)
            && to == KIND
            && kind.as_str() != KIND
        {
            let mut new: FieldMap = (**fields).clone();
            new.extend(set.clone());
            new.retain(|f, _| !unset.contains(f));
            bad.extend(issued(&new).into_iter().map(not_issued));
        }
        if let Some((id, kind, fields)) = &now
            && kind.as_str() == KIND
        {
            let fields: &FieldMap = fields;
            let name = flynnos_items::ids::display(*id);
            let text = |f: &str| fields.get(f).and_then(Value::as_str);
            let none = (FieldMap::new(), Vec::new());
            let (set, unset) = match e {
                Effect::Patch { set, unset, .. } | Effect::KindChange { set, unset, .. } => {
                    (set, unset)
                }
                _ => (&none.0, &none.1),
            };
            let differs = |f: &str| {
                set.get(f).is_some_and(|v| fields.get(f) != Some(v))
                    || (unset.iter().any(|u| u == f) && fields.contains_key(f))
            };
            if text("state") == Some("closed") {
                let reopen = matches!(e, Effect::Patch { .. })
                    && unset.is_empty()
                    && set.len() == 1
                    && set.get("state").and_then(Value::as_str) == Some("open");
                let same = matches!(e, Effect::Patch { .. })
                    && set.keys().chain(unset.iter()).all(|f| !differs(f));
                if !reopen && !same {
                    bad.push((
                        format!("{name} is closed; a closed card does not change"),
                        "make a new card, or reopen this one: set state to open and nothing else",
                    ));
                }
            } else {
                for f in ["paths", "devices"] {
                    let Some(old) = fields.get(f).and_then(Value::as_array) else {
                        continue;
                    };
                    let old: Vec<&str> = old.iter().filter_map(Value::as_str).collect();
                    let inside = |n: &str| {
                        old.iter().any(|o| {
                            *o == n
                                || (f == "paths"
                                    && o.strip_suffix("**")
                                        .is_some_and(|d| d.ends_with('/') && n.starts_with(d)))
                        })
                    };
                    let wider = unset.iter().any(|u| u == f)
                        || set.get(f).is_some_and(|v| {
                            !v.as_array()
                                .is_some_and(|a| a.iter().all(|n| n.as_str().is_some_and(inside)))
                        });
                    if wider {
                        bad.push((
                            format!("the {f} of {name} only ever narrow"),
                            "make a new card for the wider work",
                        ));
                    }
                }
                if claims(set, fields.get("returned")) {
                    bad.push((
                        "only the owner confirms a line".into(),
                        "leave how out, or say said",
                    ));
                }
                let holder = text("accepted_by").unwrap_or("");
                let returns = differs("returned")
                    || differs("result")
                    || (differs("state")
                        && set.get("state").and_then(Value::as_str) == Some("returned"));
                if returns && !holder.is_empty() && holder != caller {
                    bad.push((
                        format!("{name} is held by {holder}; only that session or the owner returns it"),
                        "accept_handoff takes it over once that session holds no claim and runs no job",
                    ));
                }
                // what came back was written against these lines
                if fields.contains_key("item")
                    && !step
                    // a reopen keeps the lines it came back with
                    && (text("state") == Some("returned") || fields.contains_key("returned"))
                    && let Some(f) = set
                        .keys()
                        .chain(unset.iter())
                        .find(|f| differs(f) && !CARD_STEP_OWNED.contains(&f.as_str()))
                {
                    bad.push((
                        format!("{name} came back; its {f} stands as it was"),
                        "make a new card for what is left",
                    ));
                }
                // a plain handoff that carries a step's fields does not become
                // a work order: they would read as if the steps wrote them
                if !fields.contains_key("item") && !step && differs("item") {
                    let after = |f: &str| {
                        set.get(f)
                            .or_else(|| fields.get(f).filter(|_| !unset.iter().any(|u| u == f)))
                    };
                    if CARD_STEP_OWNED.into_iter().any(|f| {
                        after(f).is_some_and(|v| f != "state" || v.as_str() != Some("open"))
                    }) {
                        bad.push((
                            format!("{name} was taken or returned as a plain handoff; it does not become a work order"),
                            "make a new card: create a handoff with item",
                        ));
                    }
                }
                if fields.contains_key("item") && !step {
                    let to = set.get("state").and_then(Value::as_str);
                    let held = text("state") == Some("accepted") && holder != caller;
                    for f in CARD_STEP_OWNED.into_iter().chain(["item"]) {
                        if !differs(f) || (f == "state" && to == Some("closed") && !held) {
                            continue;
                        }
                        let fix = match f {
                            "state" if to == Some("closed") => {
                                "accept_handoff takes the card over first, then close it"
                            }
                            "state" if to == Some("returned") => "use return_work",
                            "state" | "accepted_by" | "understood" => "use accept_handoff",
                            "result" | "returned" => "use return_work",
                            _ => "it is set when the card is issued: make a new card",
                        };
                        bad.push((format!("{f} of {name} is not written by an update"), fix));
                    }
                }
            }
        }
        if let Some((_, kind, fields)) = now {
            match e {
                Effect::Patch { set, unset, .. } => {
                    fields.extend(set.clone());
                    fields.retain(|f, _| !unset.contains(f));
                }
                Effect::KindChange { to, set, unset, .. } => {
                    kind.clone_from(to);
                    fields.extend(set.clone());
                    fields.retain(|f, _| !unset.contains(f));
                }
                _ => {}
            }
        }
        if bad.is_empty() {
            continue;
        }
        let at = op.map_or_else(String::new, |o| o.src.clone());
        out.extend(bad.into_iter().map(|(m, fix)| {
            Problem::new(at.clone(), "not_permitted", format!("{m}; {fix}")).fix(fix)
        }));
    }
    out
}

pub(crate) fn steps_of(planned: &Planned, reasons: &BTreeMap<usize, String>) -> Vec<Step> {
    (0..planned.effects.len())
        .map(|i| {
            let op = planned.effect_op.get(i).and_then(|n| planned.ops.get(*n));
            let Some(op) = op else {
                return Step::default();
            };
            Step {
                at: op.src.clone(),
                fields: match op.op {
                    Op::Update { .. } => Some("set"),
                    Op::Create { .. } => Some("fields"),
                    _ => None,
                },
                reason: top_op(&op.src).and_then(|n| reasons.get(&n).cloned()),
            }
        })
        .collect()
}

/// The meta the batch's events would carry, for the after state.
fn meta(view: &View, who: &Principal, now: i64) -> Meta {
    Meta {
        rc: view.next_jn,
        t: now,
        agent: who.agent().to_owned(),
        session: who.session().to_owned(),
        wv: 1,
    }
}

/// Judge `recs` (a resolved batch) over `view`.
pub(crate) fn judge(
    rules: &RuleSet,
    schema: &dyn Schema,
    view: &View,
    recs: &[WriteRec],
    steps: &[Step],
    who: &Principal,
    now: i64,
) -> Result<Judgement, String> {
    let table = schema.link_table();
    let m = meta(view, who, now);
    let j = rules.judge(&Batch {
        before: view,
        recs,
        steps,
        role: who.role(),
        writer_is_flynn: is_portal_person(who),
        now,
        table: &table,
        meta: &m,
    })?;
    // a rule that panics is a bug in its pack: say so in the service log
    for p in &j.panics {
        eprintln!("{}", p.log_line());
    }
    Ok(j)
}

/// The commit-time check: judge under the lock and let
/// [`core::decide`] rule on the verdicts. `Err` appends nothing.
#[allow(clippy::too_many_arguments)]
pub(crate) fn under_lock(
    rules: &RuleSet,
    schema: &dyn Schema,
    view: &View,
    live: &Planned,
    recs: &[WriteRec],
    reasons: &BTreeMap<usize, String>,
    plugin_ops: &BTreeMap<usize, String>,
    who: &Principal,
    now: i64,
) -> Result<(), Failure> {
    let problems = handoff_problems(who, live, view, plugin_ops);
    if let Some(first) = problems.first() {
        return Err(Failure {
            code: "not_permitted",
            message: format!("{}; nothing was written", first.message),
            problems,
            ..Default::default()
        });
    }
    let steps = steps_of(live, reasons);
    let j = judge(rules, schema, view, recs, &steps, who, now).map_err(|m| Failure {
        code: "internal_error",
        message: format!("{m}; nothing was written"),
        ..Default::default()
    })?;
    let gate = Gate::for_batch(who.role(), false);
    let verdicts: Vec<core::Verdict> = j
        .verdicts()
        .into_iter()
        .map(|v| core::Verdict {
            before: v.before,
            after: v.after,
        })
        .collect();
    let b = core::Batch {
        key: core::KeyState::Fresh,
        fences: &[],
        reads: &[],
        cycle: false,
        verdicts: &verdicts,
        rights: gate == Gate::Rights,
    };
    match core::decide(&b) {
        Decision::Refuse(core::Refusal::Rule(_)) => Err(refusal(&j, gate)),
        _ => Ok(()),
    }
}

/// A rules refusal as a store failure: the first rule's code leads, every
/// violation is a problem, `details.rules` lists the rule ids.
pub(crate) fn refusal(j: &Judgement, gate: Gate) -> Failure {
    let problems = j.problems(gate);
    let ids: Vec<&str> = j.refusals(gate).iter().map(|f| f.rule).collect();
    let code = problems.first().map(|p| p.code).unwrap_or("illegal_state");
    let message = match problems.as_slice() {
        [one] => format!("{}; nothing was written", one.message),
        many => format!(
            "{} rule violations ({}); nothing was written",
            many.len(),
            ids.join(", ")
        ),
    };
    Failure {
        code,
        message,
        problems,
        details: json!({"rules": ids, "legal_next": ["plan"]}),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn top_op_reads_the_request_index() {
        assert_eq!(super::top_op("/ops/3"), Some(3));
        assert_eq!(super::top_op("/ops/1/values/2"), Some(1));
        assert_eq!(super::top_op(""), None);
    }

    use super::portal_only_tag_problems as check;
    use crate::principal::Principal;
    use flynnos_items::model::{ItemState, Meta, View};
    use flynnos_items::plan::{Effect, Planned};
    use flynnos_items::schema::FieldMap;
    use serde_json::json;

    const TAG: &str = flynnos_items::READ_ME_TAG;

    fn planned_with(effects: Vec<Effect>) -> Planned {
        Planned {
            ops: Vec::new(),
            reads: Default::default(),
            effects,
            preview: Vec::new(),
            warnings: Vec::new(),
            counts: Default::default(),
            digest: String::new(),
            handles: Default::default(),
            created_kinds: Vec::new(),
            would_assign: Vec::new(),
            effect_op: Vec::new(),
            replanned: Vec::new(),
            owner: false,
        }
    }

    fn tags(t: &[&str]) -> FieldMap {
        let mut m = FieldMap::new();
        m.insert("tags".into(), json!(t));
        m
    }

    /// Item 1 carries `tags`; item 2 has none.
    fn view_with(tags_of_1: &[&str]) -> View {
        let meta = Meta {
            rc: 1,
            t: 0,
            agent: "x".into(),
            session: "s".into(),
            wv: 0,
        };
        let item = |id: u64, fields: serde_json::Value| ItemState {
            id,
            kind: "task".into(),
            fields: fields.as_object().unwrap().clone(),
            parent: None,
            links: Vec::new(),
            closed: None,
            voided: false,
            version: 1,
            created: meta.clone(),
            updated: meta.clone(),
            history: Vec::new(),
        };
        let mut v = View::default();
        v.items
            .insert(1, item(1, json!({"title": "a", "tags": tags_of_1})));
        v.items.insert(2, item(2, json!({"title": "b"})));
        v
    }

    fn adding(id: u64) -> Planned {
        planned_with(vec![
            Effect::Create {
                idx: 0,
                kind: "task".into(),
                fields: tags(&[TAG]),
                parent: None,
                links: Vec::new(),
            },
            Effect::Patch {
                id,
                set: tags(&[TAG]),
                unset: Vec::new(),
            },
            Effect::KindChange {
                id,
                to: "task".into(),
                set: tags(&[TAG]),
                unset: Vec::new(),
            },
            Effect::Tag {
                id,
                add: vec![TAG.into()],
                remove: Vec::new(),
            },
        ])
    }

    #[test]
    fn a_portal_only_tag_is_a_portal_persons_alone() {
        let (v, p) = (view_with(&[]), adding(1));
        for who in [
            Principal::mcp("claude", "s"),
            Principal::human("flynn", "s"),
            Principal::cli("x", "s"),
            Principal::connector("conn:x", "s"),
            Principal::web("a", "s"),
        ] {
            let ps = check(&who, &p, &v, TAG, "a test");
            assert_eq!(ps.len(), 4, "{:?}", who.role());
            assert!(ps.iter().all(|x| x.code == "not_permitted"));
        }
        assert!(check(&Principal::web_human("flynn", "s"), &p, &v, TAG, "a test").is_empty());
        // any other tag is nobody's business here
        assert!(check(&Principal::mcp("a", "s"), &p, &v, "garage", "a test").is_empty());
    }

    #[test]
    fn only_a_newly_added_tag_is_flagged() {
        let agent = Principal::mcp("claude", "s");
        // the item already carries the tag: a kind change or a rewrite of
        // `tags` that keeps it, and a repeated tag op, all pass for an agent
        let held = view_with(&["home", TAG]);
        let keeps = planned_with(vec![
            Effect::KindChange {
                id: 1,
                to: "task".into(),
                set: tags(&["home", TAG]),
                unset: Vec::new(),
            },
            Effect::Patch {
                id: 1,
                set: tags(&[TAG, "garage"]),
                unset: Vec::new(),
            },
            Effect::Tag {
                id: 1,
                add: vec![TAG.into()],
                remove: Vec::new(),
            },
        ]);
        assert!(check(&agent, &keeps, &held, TAG, "a test").is_empty());
        // the same writes on an item that does not carry it are refused
        let bare = view_with(&["home"]);
        assert_eq!(check(&agent, &keeps, &bare, TAG, "a test").len(), 3);
        // and so is adding it to a second item in the same batch
        let two = planned_with(vec![Effect::Patch {
            id: 2,
            set: tags(&[TAG]),
            unset: Vec::new(),
        }]);
        assert_eq!(check(&agent, &two, &held, TAG, "a test").len(), 1);
    }

    #[test]
    fn an_agent_may_take_the_tag_off() {
        let p = planned_with(vec![
            Effect::Tag {
                id: 1,
                add: Vec::new(),
                remove: vec![TAG.into()],
            },
            Effect::Patch {
                id: 1,
                set: tags(&["home"]),
                unset: Vec::new(),
            },
        ]);
        let v = view_with(&["home", TAG]);
        assert!(check(&Principal::mcp("claude", "s"), &p, &v, TAG, "a test").is_empty());
    }

    /// The hand-off tag ([`flynnos_items::HANDOFF_TAG`]) is Flynn's alone on
    /// the Portal; both write paths call the shared check with it.
    #[test]
    fn the_handoff_tag_is_a_portal_persons_alone() {
        const HANDOFF: &str = flynnos_items::HANDOFF_TAG;
        let purpose = "it marks Flynn's own hand-off notes";
        let p = planned_with(vec![
            Effect::Create {
                idx: 0,
                kind: "idea".into(),
                fields: tags(&[HANDOFF]),
                parent: None,
                links: Vec::new(),
            },
            Effect::Patch {
                id: 1,
                set: tags(&[HANDOFF]),
                unset: Vec::new(),
            },
            Effect::Tag {
                id: 1,
                add: vec![HANDOFF.into()],
                remove: Vec::new(),
            },
        ]);
        let v = view_with(&[]);
        for who in [
            Principal::mcp("claude", "s"),
            Principal::human("flynn", "s"),
            Principal::cli("x", "s"),
            Principal::connector("conn:x", "s"),
            Principal::web("a", "s"),
        ] {
            let ps = check(&who, &p, &v, HANDOFF, purpose);
            assert_eq!(ps.len(), 3, "{:?}", who.role());
            assert!(ps.iter().all(|x| x.code == "not_permitted"));
            // an update's refusal points at tag/untag
            assert!(ps[1].fix.as_deref().unwrap().contains("tag/untag"));
        }
        assert!(
            check(
                &Principal::web_human("flynn", "s"),
                &p,
                &v,
                HANDOFF,
                purpose
            )
            .is_empty()
        );
        // any other tag is nobody's business here
        assert!(check(&Principal::mcp("a", "s"), &p, &v, "garage", purpose).is_empty());
        // anyone may take the tag off
        let off = planned_with(vec![Effect::Tag {
            id: 1,
            add: Vec::new(),
            remove: vec![HANDOFF.into()],
        }]);
        let held = view_with(&[HANDOFF]);
        assert!(check(&Principal::mcp("a", "s"), &off, &held, HANDOFF, purpose).is_empty());
    }

    /// RL-55: a void whose journal entry carries no role is nobody's but the
    /// owner's: even the agent of that name cannot take it back.
    #[test]
    fn a_void_with_no_role_in_the_journal_is_not_taken_back_by_name() {
        use super::unvoid_problems;
        use flynnos_items::model::{Event, HistEntry, JournalRec};
        let meta = Meta {
            rc: 5,
            t: 1_000,
            agent: "claude".into(),
            session: "s".into(),
            wv: 0,
        };
        let mut v = view_with(&[]);
        let it = v.items.get_mut(&1).unwrap();
        it.voided = true;
        it.history.push(HistEntry {
            version: 2,
            seq: 9,
            meta: meta.clone(),
            ev: Event::Voided {},
        });
        let journal = |blob: serde_json::Value| JournalRec {
            no: 5,
            meta: meta.clone(),
            blob,
            touched: Default::default(),
            first_seq: 9,
            count: 3,
        };
        let who = Principal::mcp("claude", "s");
        let p = planned_with(vec![Effect::Unvoid { id: 1 }]);
        // no journal entry, and an entry with no role: refused
        assert_eq!(unvoid_problems(&who, &p, &v, 2_000).len(), 1);
        v.journal.insert(5, journal(json!({"op": "void"})));
        assert_eq!(unvoid_problems(&who, &p, &v, 2_000).len(), 1);
        // a role that is not the caller's: refused
        v.journal.insert(5, journal(json!({"role": "owner"})));
        assert_eq!(unvoid_problems(&who, &p, &v, 2_000).len(), 1);
        // the caller's own role, inside the window: allowed
        v.journal.insert(5, journal(json!({"role": "agent"})));
        assert!(unvoid_problems(&who, &p, &v, 2_000).is_empty());
    }
}

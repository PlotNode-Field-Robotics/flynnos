//! [`Domain`] for items.
//!
//! Validation reuses the item planner (`flynnos_items::plan`) so there is one
//! set of rules: a step becomes the planner's operation, runs against the
//! ledger plus what the engine's [`Staged`] view says earlier steps left, and
//! the planner's problems come back with their step index and location.
//!
//! ## What the staged view holds
//!
//! For each item an earlier step created or changed, [`item_json`]:
//! `{"kind", "fields", "parent": id|handle|null, "links": [[type, id|handle]],
//! "closed": null | {"resolution": str|null}}`. A created item is staged under
//! its handle (`as`), a changed one under its id. The engine records this from
//! [`Check::WouldApply::after`].
//!
//! ## Guards the planner keeps
//!
//! Holds are the engine's job (the journal compares fences inside the commit),
//! so the planner's own claim gate is off for these steps.

use super::{actor_of, ms, version_of};
use flynnos_items::Schema;
use flynnos_items::model::ref_of_id;
use flynnos_items::model::{Closed, ItemState, Link, View};
use flynnos_items::plan::{
    NewItem, Overlay, SrcOp, Stepped, Tgt, fmt_id, fmt_id_kind, parse_id, parse_ops, plan_overlay,
};
use flynnos_items::rec::{WriteRec, next_link_id};
use flynnos_items::schema::{Problem as ItemProblem, Warning};
use flynnos_items::store::ItemReader;
use flynnos_links::{LINK_PREFIX, LinkExtra, LinkTable, Ref};
use mws_engine::domain::{
    BatchCheck, Check, Ctx, Domain, Prepared, Problem, Resolved, Staged, StagedState, Vocabulary,
};
use mws_engine::step::{Step, is_handle};
use mws_engine::version::Version;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The vocabulary's id; the part after the slash is bumped when a step kind
/// or argument changes.
pub const VOCABULARY_ID: &str = "flynnos-items/1";

const KINDS: [&str; 7] = [
    "item.close",
    "item.create",
    "item.link",
    "item.move",
    "item.reopen",
    "item.unlink",
    "item.update",
];

/// Items as an `mws-engine` domain.
pub struct ItemsMws<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    store: ItemReader<S>,
    /// CLU's rules, judged on the whole batch at plan time.
    rules: std::sync::Arc<clu::RuleSet>,
}

impl<S: disc::Store> ItemsMws<S>
where
    S::Error: std::fmt::Debug,
{
    /// The domain over `store`, judging batches with `rules`. It only reads:
    /// effects are written by the journal.
    pub fn new(store: ItemReader<S>, rules: std::sync::Arc<clu::RuleSet>) -> Self {
        Self { store, rules }
    }

    fn schema(&self) -> &dyn Schema {
        &**self.store.schema()
    }
}

// ------------------------------------------------------------- json states

/// An existing item's staged/`before` state. See the module docs.
pub fn item_json(schema: &dyn Schema, view: &View, it: &ItemState) -> Value {
    json!({
        "kind": it.kind,
        "fields": it.fields,
        "parent": it.parent.map(|p| fmt_id(schema, view, p)),
        "links": it.links.iter().map(|l| json!([l.ty, fmt_id(schema, view, l.to)])).collect::<Vec<_>>(),
        "closed": it.closed.as_ref().map(|c| json!({"resolution": c.resolution})),
    })
}

fn tgt_name(schema: &dyn Schema, view: &View, new: &[NewItem], t: Tgt) -> Value {
    match t {
        Tgt::Item(id) => json!(fmt_id(schema, view, id)),
        Tgt::New(i) => json!(new[i].handle),
    }
}

fn new_json(schema: &dyn Schema, view: &View, new: &[NewItem], n: &NewItem) -> Value {
    json!({
        "kind": n.kind,
        "fields": n.fields,
        "parent": n.parent.map(|t| tgt_name(schema, view, new, t)),
        "links": n.links.iter().map(|(ty, t)| json!([ty, tgt_name(schema, view, new, *t)])).collect::<Vec<_>>(),
        "closed": Value::Null,
    })
}

/// The ids and handles a staged state names.
fn refs_in(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(p) = v.get("parent").and_then(Value::as_str) {
        out.push(p.to_owned());
    }
    for l in v
        .get("links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(t) = l.get(1).and_then(Value::as_str) {
            out.push(t.to_owned());
        }
    }
    out
}

/// The ids and handles a step names.
fn step_refs(step: &Step) -> Vec<String> {
    let mut out: Vec<String> = step.target.iter().cloned().collect();
    for k in ["parent", "to"] {
        if let Some(s) = step.args.get(k).and_then(Value::as_str) {
            out.push(s.to_owned());
        }
    }
    for l in step
        .args
        .get("links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(s) = l.get("to").and_then(Value::as_str) {
            out.push(s.to_owned());
        }
    }
    out
}

/// An item as the steps before the current one in a batch left it.
struct Snap {
    kind: String,
    fields: Map<String, Value>,
    parent: Option<u64>,
    links: Vec<(String, u64)>,
    closed: Option<Option<String>>,
}

/// The state of `id` after `recs` are applied over the live `view`; `None`
/// if it neither exists nor is created by `recs`. `table` says which link
/// types are symmetric: such a link is stored once, on either end, so an
/// unlink drops it from both ends' snapshots.
fn snap_after(table: &LinkTable, view: &View, recs: &[WriteRec], id: u64) -> Option<Snap> {
    let mut sn = view.items.get(&id).filter(|i| !i.voided).map(|i| Snap {
        kind: i.kind.clone(),
        fields: i.fields.clone(),
        parent: i.parent,
        links: i.links.iter().map(|l| (l.ty.clone(), l.to)).collect(),
        closed: i.closed.as_ref().map(|c| c.resolution.clone()),
    });
    for r in recs {
        match (r, sn.as_mut()) {
            (
                WriteRec::Create {
                    id: cid,
                    kind,
                    fields,
                    parent,
                    links,
                },
                _,
            ) if *cid == id => {
                sn = Some(Snap {
                    kind: kind.clone(),
                    fields: fields.clone(),
                    parent: *parent,
                    links: links.clone(),
                    closed: None,
                });
            }
            (WriteRec::Patch { id: x, set, unset }, Some(s)) if *x == id => {
                for (k, v) in set {
                    s.fields.insert(k.clone(), v.clone());
                }
                for k in unset {
                    s.fields.remove(k);
                }
            }
            (WriteRec::Move { id: x, to }, Some(s)) if *x == id => s.parent = *to,
            (
                WriteRec::Link {
                    from,
                    ty,
                    to,
                    extra,
                    ..
                },
                Some(s),
            ) if *from == id => {
                if extra.to_ext.is_none() {
                    s.links.push((ty.clone(), *to));
                }
            }
            (WriteRec::Unlink { id: x, ty, to, .. }, Some(s)) if *x == id => {
                s.links.retain(|(t, o)| !(t == ty && o == to));
            }
            (WriteRec::Unlink { id: x, ty, to, .. }, Some(s))
                if *to == id && table.get(ty).is_some_and(|r| r.symmetric) =>
            {
                s.links.retain(|(t, o)| !(t == ty && o == x));
            }
            (WriteRec::Close { id: x, resolution }, Some(s)) if *x == id => {
                s.closed = Some(resolution.clone());
            }
            (WriteRec::Reopen { id: x }, Some(s)) if *x == id => s.closed = None,
            _ => {}
        }
    }
    sn
}

/// The key a link step's `before` carries when the link was already there,
/// so its receipt is a no-change receipt and [`Domain::inverse`] gives none.
const NO_CHANGE: &str = "no_change";

/// The key a link step's `before` carries with the `LK-n` the step chose for
/// the link it makes: its inverse removes that record and no other.
const LINK_MADE: &str = "link_made";
/// What a link step records beside `link_made`: who made the link (`by`,
/// `session`), so its undo can tell that link from a later one between the
/// same ends.
const LINK_BY: &str = "link_made_by";
/// The argument an undo's unlink carries (a caller can send it too):
/// `{floor, by, session}`. It can only refuse: the link the unlink finds must
/// be numbered at or above `floor` and made by that writer, or the step is a
/// conflict. The planner checks its shape; it takes no part in the plan.
const MADE: &str = "made";

/// `made` as `(floor, by, session)`; `None` if it is not that shape.
fn parse_made(m: &Value) -> Option<(u64, &str, &str)> {
    let floor = m
        .get("floor")?
        .as_str()?
        .strip_prefix("LK-")?
        .parse::<u64>()
        .ok()?;
    Some((floor, m.get("by")?.as_str()?, m.get("session")?.as_str()?))
}

/// The key an unlink step's `before` carries with the link it removes (its
/// `LK-n`, ends, type, note, anchor and meta), so its inverse puts it back
/// whole.
const LINK_REMOVED: &str = "link_removed";

/// A link that is live after the earlier steps of a batch.
#[derive(Clone, Debug)]
struct Found {
    /// The internal id of its `LK-n`.
    lk: u64,
    from: Ref,
    to: Ref,
    extra: LinkExtra,
}

/// Is the `ty` link `from` -> `to` live after `earlier` over `view`? The
/// store keeps each link once, the lower end first for a symmetric type, so
/// both orders are looked up; a link an earlier step removed is not live,
/// and one it added is.
fn find_link(
    table: &LinkTable,
    view: &View,
    earlier: &[WriteRec],
    from: &Ref,
    ty: &str,
    to: &Ref,
) -> Option<Found> {
    let symmetric = table.get(ty).is_some_and(|r| r.symmetric);
    let same = |f: &Ref, t: &Ref| (f == from && t == to) || (symmetric && f == to && t == from);
    let mut cur = view
        .links
        .live()
        .find(|r| r.ty == ty && same(&r.from, &r.to))
        .map(|r| Found {
            lk: flynnos_items::ids::make_id(LINK_PREFIX, r.no).unwrap_or_default(),
            from: r.from.clone(),
            to: r.to.clone(),
            extra: LinkExtra {
                to_ext: r.to.is_external().then(|| r.to.to_string()),
                note: r.note.clone(),
                anchor: r.anchor.clone(),
                meta: r.meta.clone(),
            },
        });
    for r in earlier {
        match r {
            WriteRec::Link {
                from: f,
                ty: t,
                to: x,
                extra,
                lk,
            } if t == ty && cur.is_none() => {
                let (Some(fr), Some(tr)) = (ref_of_id(*f), end_ref(*x, extra)) else {
                    continue;
                };
                if same(&fr, &tr) {
                    cur = lk.map(|lk| Found {
                        lk,
                        from: fr,
                        to: tr,
                        extra: extra.clone(),
                    });
                }
            }
            WriteRec::Unlink {
                id: f,
                ty: t,
                to: x,
                lk,
            } if t == ty => {
                let hit = cur.as_ref().is_some_and(|c| match lk {
                    Some(l) => *l == c.lk,
                    None => ref_of_id(*f)
                        .zip(ref_of_id(*x))
                        .is_some_and(|(fr, tr)| same(&fr, &tr)),
                });
                if hit {
                    cur = None;
                }
            }
            _ => {}
        }
    }
    cur
}

/// The far end of a link record as a ref.
fn end_ref(to: u64, extra: &LinkExtra) -> Option<Ref> {
    match &extra.to_ext {
        Some(t) => Ref::parse(t).ok(),
        None => ref_of_id(to),
    }
}

/// `FT-12` for an id that exists or that `recs` create.
fn name_after(schema: &dyn Schema, view: &View, recs: &[WriteRec], id: u64) -> String {
    for r in recs {
        if let WriteRec::Create { id: x, kind, .. } = r
            && *x == id
        {
            return fmt_id_kind(schema, kind, id);
        }
    }
    fmt_id(schema, view, id)
}

fn snap_json(name: &dyn Fn(u64) -> String, s: &Snap) -> Value {
    json!({
        "kind": s.kind,
        "fields": s.fields,
        "parent": s.parent.map(name),
        "links": s.links.iter().map(|(t, to)| json!([t, name(*to)])).collect::<Vec<_>>(),
        "closed": s.closed.as_ref().map(|r| json!({"resolution": r})),
    })
}

// ------------------------------------------------------------ step <-> op

fn problem(index: usize, at: &str, code: &str, message: impl Into<String>) -> Problem {
    Problem {
        step: Some(index),
        at: at.to_owned(),
        code: code.to_owned(),
        message: message.into(),
        fix: String::new(),
    }
}

fn verb(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "item.create" => "create",
        "item.update" => "update",
        "item.move" => "move",
        "item.link" => "link",
        "item.unlink" => "unlink",
        "item.close" => "close",
        "item.reopen" => "reopen",
        _ => return None,
    })
}

/// The planner's operation for a step, as the planner's own JSON.
fn step_to_op(index: usize, step: &Step) -> Result<Value, Problem> {
    let Some(v) = verb(&step.kind) else {
        return Err(problem(
            index,
            "/kind",
            "invalid_argument",
            format!(
                "unknown step kind {:?}; kinds: {}",
                step.kind,
                KINDS.join(", ")
            ),
        ));
    };
    if step.for_each.is_some() {
        return Err(problem(
            index,
            "/for_each",
            "not_supported",
            "for_each is reserved; send one step per item",
        ));
    }
    let mut o = Map::new();
    for (k, x) in &step.args {
        // `made` only ever refuses (see [`MADE`]): checked here, not sent on
        if k == MADE && v == "unlink" {
            if parse_made(x).is_none() {
                return Err(problem(
                    index,
                    "/args/made",
                    "invalid_argument",
                    "made must be {floor: \"LK-n\", by, session}",
                ));
            }
            continue;
        }
        // the reason for the change: CLU reads it (KR-001), the intent
        // records it; it is not an argument of the item op
        if k == "reason" {
            if !x.as_str().is_some_and(|r| !r.trim().is_empty()) {
                return Err(problem(
                    index,
                    "/args/reason",
                    "invalid_argument",
                    "reason must be a short text that is not blank",
                ));
            }
            continue;
        }
        if matches!(k.as_str(), "op" | "id" | "from" | "expected_version" | "as") {
            return Err(problem(
                index,
                &format!("/args/{k}"),
                "invalid_argument",
                format!("{k} is not an argument; use the step's own field"),
            ));
        }
        o.insert(k.clone(), x.clone());
    }
    o.insert("op".into(), json!(v));
    // An unlink by its record (`link: LK-n`) names only the link: links are
    // immutable, so there is no item or version to send.
    let by_link = v == "unlink" && step.args.contains_key("link");
    if let Some(t) = step.target.as_ref().filter(|_| !by_link) {
        let key = if v == "link" { "from" } else { "id" };
        if v == "create" {
            return Err(problem(
                index,
                "/target",
                "invalid_argument",
                "item.create has no target; bind the new item with as",
            ));
        }
        o.insert(key.into(), json!(t));
    }
    if let Some(ver) = step.if_version.as_ref().filter(|_| !by_link) {
        o.insert("expected_version".into(), json!(ver.0));
    }
    if let Some(b) = &step.bind {
        if v != "create" {
            return Err(problem(
                index,
                "/as",
                "invalid_argument",
                "only item.create binds a handle",
            ));
        }
        o.insert("as".into(), json!(b));
    }
    Ok(Value::Object(o))
}

/// A planner location (`/ops/3/set/x`) as (step, location in the step).
fn localize(path: &str, only: Option<usize>) -> (Option<usize>, String) {
    let Some(rest) = path.strip_prefix("/ops") else {
        return (only, path.to_owned());
    };
    let (step, tail) = match rest.strip_prefix('/') {
        Some(r) => {
            let (n, t) = r.split_once('/').map_or((r, ""), |(n, t)| (n, t));
            (n.parse::<usize>().ok(), t)
        }
        None => (None, ""),
    };
    let step = only.or(step);
    let (head, more) = tail.split_once('/').map_or((tail, ""), |(h, m)| (h, m));
    let at = match head {
        "" => String::new(),
        "id" | "from" => join("/target", more),
        "expected_version" => join("/if_version", more),
        "as" => "/as".to_owned(),
        "op" => "/kind".to_owned(),
        _ => join(&format!("/args/{head}"), more),
    };
    (step, at)
}

fn join(base: &str, more: &str) -> String {
    if more.is_empty() {
        base.to_owned()
    } else {
        format!("{base}/{more}")
    }
}

/// The reason each step gave (`args.reason`), by step index.
pub(crate) fn step_reasons(steps: &[Step]) -> std::collections::BTreeMap<usize, String> {
    steps
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            s.args
                .get("reason")
                .and_then(Value::as_str)
                .map(|r| (i, crate::interim::clean_reason(r)))
        })
        .collect()
}

fn problems_of(ps: Vec<ItemProblem>, only: Option<usize>) -> Vec<Problem> {
    ps.into_iter()
        .map(|p| {
            let (step, at) = localize(&p.path, only);
            // the engine's problem has no rule fields: the rule and its
            // GEM page go after the fix, not into the message
            let mut fix: String = match (p.fix, &p.rule, &p.gem) {
                (fix, Some(r), Some(g)) => {
                    format!("{} [rule {r}, GEM {g}]", fix.unwrap_or_default())
                }
                (fix, _, _) => fix.unwrap_or_default().into(),
            };
            // nor an extra map: its machine fields (a limit and what was
            // sent) follow the fix as `key: value` pairs (FT-403)
            if let Some(Value::Object(m)) = p.extra.as_deref()
                && !m.is_empty()
            {
                let pairs: Vec<String> = m
                    .iter()
                    .map(|(k, v)| match v {
                        Value::String(s) => format!("{k}: {s}"),
                        v => format!("{k}: {v}"),
                    })
                    .collect();
                if !fix.is_empty() {
                    fix.push(' ');
                }
                fix.push_str(&format!("({})", pairs.join(", ")));
            }
            Problem {
                step,
                at,
                code: p.code.to_owned(),
                message: p.message,
                fix,
            }
        })
        .collect()
}

fn warning_text(w: &Warning) -> String {
    format!("[{}] {}", w.code, w.message)
}

// ---------------------------------------------------------------- Domain

impl<S: disc::Store> ItemsMws<S>
where
    S::Error: std::fmt::Debug,
{
    /// Parses one step into the planner's operation.
    fn parse_step(&self, index: usize, step: &Step) -> Result<SrcOp, Vec<Problem>> {
        let op = step_to_op(index, step).map_err(|p| vec![p])?;
        let mut ops =
            parse_ops(self.schema(), &json!([op])).map_err(|ps| problems_of(ps, Some(index)))?;
        Ok(ops.remove(0))
    }

    /// What earlier steps left, for the items and handles `step` names.
    fn overlay(&self, view: &View, step: &Step, staged: &dyn Staged) -> Overlay {
        let schema = self.schema();
        let mut queue = step_refs(step);
        let mut handles: Vec<(String, Value)> = Vec::new();
        let mut items: BTreeMap<u64, Value> = BTreeMap::new();
        while let Some(r) = queue.pop() {
            if is_handle(&r) {
                if handles.iter().any(|(h, _)| *h == r) {
                    continue;
                }
                if let StagedState::Present(v) = staged.state(&r) {
                    queue.extend(refs_in(&v));
                    handles.push((r, v));
                }
            } else if let Ok(id) = parse_id(schema, &r) {
                if items.contains_key(&id) {
                    continue;
                }
                let name = if view.items.contains_key(&id) {
                    fmt_id(schema, view, id)
                } else {
                    r
                };
                if let StagedState::Present(v) = staged.state(&name) {
                    queue.extend(refs_in(&v));
                    items.insert(id, v);
                }
            }
        }
        let tgt = |s: &str| -> Option<Tgt> {
            if is_handle(s) {
                handles.iter().position(|(h, _)| h == s).map(Tgt::New)
            } else {
                parse_id(schema, s).ok().map(Tgt::Item)
            }
        };
        let new = handles
            .iter()
            .map(|(h, v)| NewItem {
                kind: v["kind"].as_str().unwrap_or_default().to_owned(),
                fields: v["fields"].as_object().cloned().unwrap_or_default(),
                parent: v["parent"].as_str().and_then(tgt),
                links: v["links"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|l| Some((l[0].as_str()?.to_owned(), tgt(l[1].as_str()?)?)))
                    .collect(),
                handle: Some(h.clone()),
            })
            .collect();
        let mut out = BTreeMap::new();
        for (id, v) in items {
            let Some(mut st) = view.items.get(&id).cloned() else {
                continue;
            };
            st.fields = v["fields"].as_object().cloned().unwrap_or_default();
            st.parent = v["parent"].as_str().and_then(|s| match tgt(s) {
                Some(Tgt::Item(p)) => Some(p),
                _ => None,
            });
            st.links = v["links"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| match tgt(l[1].as_str()?)? {
                    Tgt::Item(to) => Some(Link {
                        ty: l[0].as_str()?.to_owned(),
                        to,
                    }),
                    Tgt::New(_) => None,
                })
                .collect();
            st.closed = v["closed"].as_object().map(|c| Closed {
                resolution: c
                    .get("resolution")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                t: 0,
                agent: String::new(),
            });
            out.insert(id, st);
        }
        Overlay { new, items: out }
    }

    /// The staged state the checked step leaves its subject in.
    fn after(&self, view: &View, step: &Step, s: &Stepped) -> Option<Value> {
        let schema = self.schema();
        if step.kind == "item.create" {
            return s.new.last().map(|n| new_json(schema, view, &s.new, n));
        }
        let t = step.target.as_deref()?;
        if is_handle(t) {
            let i = *s.planned.handles.get(t)?;
            return Some(new_json(schema, view, &s.new, &s.new[i]));
        }
        let id = parse_id(schema, t).ok()?;
        s.cur.get(&id).map(|it| item_json(schema, view, it))
    }
}

impl<S: disc::Store> Domain for ItemsMws<S>
where
    S::Error: std::fmt::Debug,
{
    fn vocabulary(&self) -> Vocabulary {
        Vocabulary {
            id: format!("{VOCABULARY_ID}/{}", self.schema().name()),
            kinds: KINDS.iter().map(|k| (*k).to_owned()).collect(),
        }
    }

    fn current_version(&self, target: &str) -> Option<Version> {
        let id = parse_id(self.schema(), target).ok()?;
        self.store.read(|v, _| {
            v.items
                .get(&id)
                .filter(|i| !i.voided)
                .map(|i| version_of(i.version))
        })
    }

    fn validate(&self, ctx: &Ctx<'_>, index: usize, step: &Step, staged: &dyn Staged) -> Check {
        let op = match self.parse_step(index, step) {
            Ok(o) => o,
            Err(ps) => return Check::Refused(ps),
        };
        let actor = actor_of(ctx.principal);
        self.store.read(|view, _| {
            let overlay = self.overlay(view, step, staged);
            match plan_overlay(
                self.schema(),
                view,
                ms(ctx.now_ms),
                &actor,
                vec![op],
                overlay,
            ) {
                Err(r) => Check::Refused(problems_of(r.problems, Some(index))),
                Ok(s) if s.planned.effects.is_empty() => Check::NoOp,
                Ok(s) => Check::WouldApply {
                    reads: s
                        .planned
                        .reads
                        .iter()
                        .map(|(id, v)| (fmt_id(self.schema(), view, *id), version_of(*v)))
                        .collect(),
                    after: self.after(view, step, &s),
                    warnings: s.planned.warnings.iter().map(warning_text).collect(),
                },
            }
        })
    }

    fn validate_batch(&self, ctx: &Ctx<'_>, steps: &[Step], _staged: &dyn Staged) -> BatchCheck {
        let refused = |problems| BatchCheck {
            problems,
            warnings: Vec::new(),
        };
        let mut ops = Vec::new();
        for (i, st) in steps.iter().enumerate() {
            match step_to_op(i, st) {
                Ok(o) => ops.push(o),
                Err(p) => return refused(vec![p]),
            }
        }
        let parsed = match parse_ops(self.schema(), &Value::Array(ops)) {
            Ok(p) => p,
            Err(ps) => return refused(problems_of(ps, None)),
        };
        let actor = actor_of(ctx.principal);
        let who = super::caller_of(ctx.principal);
        let reasons = step_reasons(steps);
        self.store.read(|view, _| {
            match plan_overlay(
                self.schema(),
                view,
                ms(ctx.now_ms),
                &actor,
                parsed,
                Overlay::default(),
            ) {
                // CLU on the batch's net effect (kernel spec §2.5 step 3)
                Ok(s) => {
                    // the read-me and hand-off tags are a Portal person's
                    // alone (as in the interim path's judge_plan)
                    let mut tag = crate::rules::portal_only_tag_problems(
                        &who,
                        &s.planned,
                        view,
                        flynnos_items::READ_ME_TAG,
                        "it is Flynn's request to read a file",
                    );
                    tag.extend(crate::rules::portal_only_tag_problems(
                        &who,
                        &s.planned,
                        view,
                        flynnos_items::HANDOFF_TAG,
                        "it marks Flynn's own hand-off notes",
                    ));
                    tag.extend(crate::rules::portal_only_kind_problems(
                        &who,
                        &s.planned,
                        view,
                        flynnos_items::MARK_KIND,
                        "it is Flynn's own highlight or note on a page",
                    ));
                    tag.extend(crate::rules::unvoid_problems(
                        &who,
                        &s.planned,
                        view,
                        ms(ctx.now_ms),
                    ));
                    if !tag.is_empty() {
                        return refused(problems_of(tag, None));
                    }
                    let judged = flynnos_items::rec::resolve(self.schema(), view, &s.planned)
                        .and_then(|r| {
                            let st = crate::rules::steps_of(&s.planned, &reasons);
                            crate::rules::judge(
                                &self.rules,
                                self.schema(),
                                view,
                                &r.recs,
                                &st,
                                &who,
                                ms(ctx.now_ms),
                            )
                        });
                    match judged {
                        Err(m) => refused(vec![problem(0, "", "internal_error", m)]),
                        Ok(j) => {
                            let gate = clu::Gate::for_batch(who.role(), false);
                            BatchCheck {
                                problems: problems_of(j.problems(gate), None),
                                warnings: j.warnings(gate).iter().map(warning_text).collect(),
                            }
                        }
                    }
                }
                Err(r) => refused(problems_of(r.problems, None)),
            }
        })
    }

    fn only_tightens(&self, _step: &Step) -> bool {
        // Nothing in the item vocabulary is a safety stop. Closing or
        // unlinking changes what the holder is working on, so a hold blocks
        // it like any other write.
        false
    }

    fn apply(
        &mut self,
        _ctx: &Ctx<'_>,
        step: &Resolved,
    ) -> Result<mws_engine::domain::Applied, Problem> {
        Err(problem(
            step.index,
            "",
            "not_supported",
            "items run with the atomic journal only",
        ))
    }

    fn prepare(
        &self,
        ctx: &Ctx<'_>,
        step: &Resolved,
        earlier: &[Prepared],
        _staged: &dyn Staged,
    ) -> Result<Prepared, Problem> {
        let i = step.index;
        let s = &step.step;
        let schema = self.schema();
        if s.kind == "item.unlink" && s.args.get(MADE).is_some_and(|m| parse_made(m).is_none()) {
            return Err(problem(
                i,
                "/args/made",
                "invalid_argument",
                "made must be {floor: \"LK-n\", by, session}",
            ));
        }
        // The records of the earlier steps of this batch, as the engine hands
        // them back. Prepare does not trust the staged view for them: ids and
        // `before` values are folded from the records themselves over the
        // live state. Nothing is kept between calls.
        if earlier.len() != i {
            return Err(problem(
                i,
                "",
                "internal_error",
                format!(
                    "prepare of step {i} got {} earlier steps; nothing was written",
                    earlier.len()
                ),
            ));
        }
        let mut done: Vec<WriteRec> = Vec::new();
        for (k, p) in earlier.iter().enumerate() {
            for r in &p.records {
                done.push(serde_json::from_value(r.clone()).map_err(|e| {
                    problem(
                        i,
                        "",
                        "internal_error",
                        format!("step {k} prepared a record that is not an item record: {e}"),
                    )
                })?);
            }
        }
        let earlier = done;
        let table = schema.link_table();
        let out = self.store.read(|view, _| {
            let name_of = |id: u64| name_after(schema, view, &earlier, id);
            let id_arg = |at: &str, v: Option<&Value>| -> Result<Option<u64>, Problem> {
                match v {
                    None | Some(Value::Null) => Ok(None),
                    Some(Value::String(t)) => parse_id(schema, t)
                        .map(Some)
                        .map_err(|m| problem(i, at, "invalid_argument", m)),
                    Some(_) => Err(problem(i, at, "invalid_argument", "must be an item id")),
                }
            };
            // The item this step writes, as earlier steps of the batch left it.
            let target = || -> Result<(u64, Snap), Problem> {
                let t = s.target.as_deref().ok_or_else(|| {
                    problem(i, "/target", "invalid_argument", "this step needs a target")
                })?;
                let id = parse_id(schema, t)
                    .map_err(|m| problem(i, "/target", "invalid_argument", m))?;
                match snap_after(&table, view, &earlier, id) {
                    Some(sn) => Ok((id, sn)),
                    None => Err(problem(
                        i,
                        "/target",
                        "not_found",
                        format!("{t} does not exist"),
                    )),
                }
            };
            let obj = |k: &str| {
                s.args
                    .get(k)
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default()
            };
            // The type and far end of a link step: an item, or a ref outside
            // the store (`url:`, `gh:`, `blob:`), then `to` is 0.
            let ty_to = || -> Result<(String, u64, Ref), Problem> {
                let ty = s.args.get("type").and_then(Value::as_str).ok_or_else(|| {
                    problem(i, "/args/type", "invalid_argument", "type is required")
                })?;
                let t = s.args.get("to").and_then(Value::as_str).ok_or_else(|| {
                    problem(i, "/args/to", "invalid_argument", "to is required")
                })?;
                if let Ok(id) = parse_id(schema, t) {
                    let r = ref_of_id(id).ok_or_else(|| {
                        problem(i, "/args/to", "invalid_argument", "not an item id")
                    })?;
                    return Ok((ty.to_owned(), id, r));
                }
                match Ref::parse(t) {
                    Ok(r) if r.is_external() => Ok((ty.to_owned(), 0, r)),
                    _ => Err(problem(
                        i,
                        "/args/to",
                        "invalid_argument",
                        format!("{t:?} is neither an item id nor a url:, gh: or blob: ref"),
                    )),
                }
            };
            let end_name = |to: u64, r: &Ref| if to == 0 { r.to_string() } else { name_of(to) };
            let mut recs: Vec<WriteRec> = Vec::new();
            let (target_name, before, summary);
            match s.kind.as_str() {
                "item.create" => {
                    let kind = s.args.get("kind").and_then(Value::as_str).ok_or_else(|| {
                        problem(i, "/args/kind", "invalid_argument", "kind is required")
                    })?;
                    // The next free id past the creates earlier in this batch.
                    let prefix = schema
                        .kind(kind)
                        .map(|k| k.prefix.clone())
                        .ok_or_else(|| {
                            problem(i, "/args/kind", "invalid_argument", format!("unknown kind {kind:?}"))
                        })?;
                    let made = earlier
                        .iter()
                        .filter(|r| {
                            matches!(r, WriteRec::Create { id, .. }
                                if flynnos_items::ids::split_id(*id).is_some_and(|(p, _)| p == prefix))
                        })
                        .count() as u64;
                    let id = flynnos_items::ids::make_id(&prefix, view.next_number(&prefix) + made)
                        .ok_or_else(|| {
                            problem(i, "/args/kind", "internal_error", "this prefix has run out of numbers")
                        })?;
                    let mut links = Vec::new();
                    for (li, l) in s
                        .args
                        .get("links")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .enumerate()
                    {
                        let ty = l.get("type").and_then(Value::as_str).unwrap_or_default();
                        let at = format!("/args/links/{li}/to");
                        let to = id_arg(&at, l.get("to"))?
                            .ok_or_else(|| problem(i, &at, "invalid_argument", "to is required"))?;
                        links.push((ty.to_owned(), to));
                    }
                    recs.push(WriteRec::Create {
                        id,
                        kind: kind.to_owned(),
                        fields: obj("fields"),
                        parent: id_arg("/args/parent", s.args.get("parent"))?,
                        links,
                    });
                    target_name = fmt_id_kind(schema, kind, id);
                    before = None;
                    summary = format!("created {target_name} ({kind})");
                }
                "item.update" => {
                    let (id, cur) = target()?;
                    let set: Map<String, Value> = obj("set")
                        .into_iter()
                        .filter(|(k, v)| cur.fields.get(k) != Some(v))
                        .collect();
                    let unset: Vec<String> = s
                        .args
                        .get("unset")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .filter(|k| cur.fields.contains_key(*k))
                        .map(str::to_owned)
                        .collect();
                    target_name = name_of(id);
                    summary = format!(
                        "updated {target_name}: {} set, {} unset",
                        set.len(),
                        unset.len()
                    );
                    before = Some(snap_json(&name_of, &cur));
                    if !set.is_empty() || !unset.is_empty() {
                        recs.push(WriteRec::Patch { id, set, unset });
                    }
                }
                "item.move" => {
                    let (id, cur) = target()?;
                    let to = id_arg("/args/parent", s.args.get("parent"))?;
                    if cur.parent != to {
                        recs.push(WriteRec::Move { id, to });
                    }
                    target_name = name_of(id);
                    summary = format!("moved {target_name}");
                    before = Some(snap_json(&name_of, &cur));
                }
                "item.link" => {
                    let (id, cur) = target()?;
                    let (ty, to, to_ref) = ty_to()?;
                    let from_ref = ref_of_id(id).ok_or_else(|| {
                        problem(i, "/target", "invalid_argument", "not an item id")
                    })?;
                    target_name = name_of(id);
                    let to_name = end_name(to, &to_ref);
                    let mut b = snap_json(&name_of, &cur);
                    if find_link(&table, view, &earlier, &from_ref, &ty, &to_ref).is_some() {
                        // Already linked: the step changes nothing. Its
                        // receipt says so and carries no inverse (undoing a
                        // no-op would remove a link this step never made).
                        b[NO_CHANGE] = json!(true);
                        summary =
                            format!("no change: {target_name} already has a {ty} link to {to_name}");
                    } else {
                        // The number the record expects (the next one over
                        // what this batch has made so far). Under the lock
                        // only this very link being live sends the step back
                        // to prepare, where it shows as no change; any other
                        // link made since just takes an earlier number and
                        // the store numbers this one itself. So the number
                        // is a hint, never the record's identity: the undo
                        // of an item-to-item link finds it by its ends.
                        let lk = next_link_id(view, &table, &earlier).ok_or_else(|| {
                            problem(
                                i,
                                "",
                                "internal_error",
                                "the earlier steps of this batch cannot be replayed over the live links, or link numbers have run out, so this link cannot be planned; nothing was written",
                            )
                        })?;
                        let extra = LinkExtra {
                            to_ext: (to == 0).then(|| to_ref.to_string()),
                            note: s.args.get("note").and_then(Value::as_str).map(str::to_owned),
                            anchor: s.args.get("anchor").cloned(),
                            meta: s.args.get("meta").cloned(),
                        };
                        recs.push(WriteRec::Link {
                            from: id,
                            ty: ty.clone(),
                            to,
                            extra,
                            lk: Some(lk),
                        });
                        let lk_name = flynnos_items::ids::display(lk);
                        b[LINK_MADE] = json!(lk_name);
                        b[LINK_BY] = json!({"by": ctx.principal.agent, "session": ctx.principal.session});
                        summary = format!("linked {target_name} {ty} {to_name} ({lk_name})");
                    }
                    before = Some(b);
                }
                "item.unlink" => {
                    let (id, cur) = target()?;
                    let found = match s.args.get("link") {
                        // by record: `LK-n`
                        Some(v) => {
                            let lk = v
                                .as_str()
                                .and_then(|t| t.strip_prefix("LK-"))
                                .and_then(|n| n.parse::<u64>().ok())
                                .and_then(|n| flynnos_items::ids::make_id(LINK_PREFIX, n))
                                .ok_or_else(|| {
                                    problem(i, "/args/link", "invalid_argument", "link must be LK-n")
                                })?;
                            let named = flynnos_items::ids::display(lk);
                            let f = view
                                .links
                                .get(flynnos_items::ids::num_of(lk))
                                .map(|r| (r.from.clone(), r.ty.clone(), r.to.clone()))
                                .or_else(|| {
                                    earlier.iter().find_map(|r| match r {
                                        WriteRec::Link {
                                            from,
                                            ty,
                                            to,
                                            extra,
                                            lk: Some(l),
                                        } if *l == lk => Some((
                                            ref_of_id(*from)?,
                                            ty.clone(),
                                            end_ref(*to, extra)?,
                                        )),
                                        _ => None,
                                    })
                                })
                                .and_then(|(f, ty, t)| {
                                    find_link(&table, view, &earlier, &f, &ty, &t)
                                        .filter(|x| x.lk == lk)
                                        .map(|x| (ty, x))
                                });
                            match f {
                                Some((ty, x)) => {
                                    let me = ref_of_id(id);
                                    if me.as_ref() != Some(&x.from) && me.as_ref() != Some(&x.to) {
                                        return Err(problem(
                                            i,
                                            "/target",
                                            "invalid_argument",
                                            format!("{named} is not a link of {}", name_of(id)),
                                        ));
                                    }
                                    (ty, x)
                                }
                                None => {
                                    // as at plan: a link that was made and is
                                    // gone is a conflict; a number that never
                                    // was a link is not found
                                    let was = view
                                        .links
                                        .get(flynnos_items::ids::num_of(lk))
                                        .is_some()
                                        || earlier.iter().any(|r| {
                                            matches!(r, WriteRec::Link { lk: Some(l), .. } if *l == lk)
                                        });
                                    return Err(if was {
                                        problem(
                                            i,
                                            "/args/link",
                                            "conflict",
                                            format!("link {named} is already removed; nothing was written"),
                                        )
                                    } else {
                                        problem(
                                            i,
                                            "/args/link",
                                            "not_found",
                                            format!("link {named} does not exist; nothing was written"),
                                        )
                                    });
                                }
                            }
                        }
                        None => {
                            let (ty, to, to_ref) = ty_to()?;
                            let from_ref = ref_of_id(id).ok_or_else(|| {
                                problem(i, "/target", "invalid_argument", "not an item id")
                            })?;
                            match find_link(&table, view, &earlier, &from_ref, &ty, &to_ref) {
                                Some(x) => {
                                    // An undo names the link it made by its ends;
                                    // a later link between the same ends, by
                                    // another writer or numbered below what this
                                    // batch could have got, is not that link.
                                    if let Some(m) = s.args.get(MADE) {
                                        let (floor, by, se) = parse_made(m).ok_or_else(|| {
                                            problem(
                                                i,
                                                "/args/made",
                                                "invalid_argument",
                                                "made must be {floor: \"LK-n\", by, session}",
                                            )
                                        })?;
                                        let live = view
                                            .links
                                            .get(flynnos_items::ids::num_of(x.lk))
                                            .filter(|r| r.live());
                                        let mine = live.is_none_or(|r| {
                                            r.no >= floor && r.by == by && r.session == se
                                        });
                                        if !mine {
                                            return Err(problem(
                                                i,
                                                "/args/made",
                                                "conflict",
                                                format!(
                                                    "the {ty} link from {} to {} is not the one this write made (it was removed and made again since); nothing was written",
                                                    name_of(id),
                                                    end_name(to, &to_ref)
                                                ),
                                            ));
                                        }
                                    }
                                    (ty, x)
                                }
                                None => {
                                    // Someone removed it since the plan: the
                                    // caller's picture is stale, a conflict.
                                    return Err(problem(
                                        i,
                                        "/args/to",
                                        "conflict",
                                        format!(
                                            "{} has no {ty} link to {} any more (already removed); nothing was written",
                                            name_of(id),
                                            end_name(to, &to_ref)
                                        ),
                                    ));
                                }
                            }
                        }
                    };
                    let (ty, x) = found;
                    let from_id = flynnos_items::model::id_of_ref(&x.from).unwrap_or(id);
                    let to_id = flynnos_items::model::id_of_ref(&x.to).unwrap_or(0);
                    recs.push(WriteRec::Unlink {
                        id: from_id,
                        ty: ty.clone(),
                        to: to_id,
                        lk: Some(x.lk),
                    });
                    target_name = name_of(id);
                    let lk_name = flynnos_items::ids::display(x.lk);
                    summary = format!(
                        "unlinked {target_name} {ty} {} ({lk_name})",
                        end_name(to_id, &x.to)
                    );
                    let mut gone = json!({
                        "link": lk_name,
                        "from": end_name(from_id, &x.from),
                        "type": ty,
                        "to": end_name(to_id, &x.to),
                    });
                    if let Some(n) = &x.extra.note {
                        gone["note"] = json!(n);
                    }
                    if let Some(a) = &x.extra.anchor {
                        gone["anchor"] = a.clone();
                    }
                    if let Some(m) = &x.extra.meta {
                        gone["meta"] = m.clone();
                    }
                    let mut b = snap_json(&name_of, &cur);
                    b[LINK_REMOVED] = gone;
                    before = Some(b);
                }
                "item.close" => {
                    let (id, cur) = target()?;
                    let resolution = s
                        .args
                        .get("resolution")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    recs.push(WriteRec::Close { id, resolution });
                    target_name = name_of(id);
                    summary = format!("closed {target_name}");
                    before = Some(snap_json(&name_of, &cur));
                }
                "item.reopen" => {
                    let (id, cur) = target()?;
                    recs.push(WriteRec::Reopen { id });
                    target_name = name_of(id);
                    summary = format!("reopened {target_name}");
                    before = Some(snap_json(&name_of, &cur));
                }
                other => {
                    return Err(problem(
                        i,
                        "/kind",
                        "invalid_argument",
                        format!("unknown step kind {other:?}; kinds: {}", KINDS.join(", ")),
                    ));
                }
            }
            // The target as this step leaves it, for the staged view.
            let mut all = earlier.clone();
            all.extend(recs.iter().cloned());
            let tid = flynnos_items::plan::parse_id(schema, &target_name).ok();
            let after = tid.and_then(|id| {
                let name_all = |x: u64| name_after(schema, view, &all, x);
                snap_after(&table, view, &all, id).map(|sn| snap_json(&name_all, &sn))
            });
            Ok((target_name, before, after, summary, recs))
        });
        let (target_name, before, after, summary, recs) = out?;
        let records = recs
            .iter()
            .map(|r| serde_json::to_value(r).expect("records serialize"))
            .collect();
        Ok(Prepared {
            target: Some(target_name),
            before,
            after,
            version: None,
            records,
            summary,
        })
    }

    fn inverse(
        &self,
        step: &Step,
        before: Option<&Value>,
        after_version: Option<&Version>,
    ) -> Option<Step> {
        let target = step.target.clone().filter(|t| !is_handle(t))?;
        let mk = |kind: &str, args: Map<String, Value>| Step {
            kind: kind.to_owned(),
            target: Some(target.clone()),
            args,
            // the reverse applies only over what this step left behind
            if_version: after_version.cloned(),
            bind: None,
            fences: BTreeMap::new(),
            for_each: None,
        };
        let a = |k: &str| step.args.get(k);
        let real = |v: Option<&Value>| {
            v.and_then(Value::as_str)
                .filter(|s| !is_handle(s))
                .map(str::to_owned)
        };
        match step.kind.as_str() {
            "item.update" => {
                let have = before?.get("fields")?.as_object()?;
                let mut set = Map::new();
                let mut unset = Vec::new();
                let touched = a("set")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flat_map(Map::keys)
                    .cloned()
                    .chain(
                        a("unset")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(|k| k.as_str().map(str::to_owned)),
                    );
                for k in touched {
                    match have.get(&k) {
                        Some(v) => {
                            set.insert(k, v.clone());
                        }
                        None => unset.push(json!(k)),
                    }
                }
                let mut args = Map::new();
                if !set.is_empty() {
                    args.insert("set".into(), Value::Object(set));
                }
                if !unset.is_empty() {
                    args.insert("unset".into(), Value::Array(unset));
                }
                (!args.is_empty()).then(|| mk("item.update", args))
            }
            "item.move" => {
                let parent = before?.get("parent")?.clone();
                let mut args = Map::new();
                args.insert("parent".into(), parent);
                Some(mk("item.move", args))
            }
            // Only the record this step made is removed; a link that was
            // already there (no change) has no inverse. The number in
            // `before` is what the step expected, not what the store gave
            // it, so a link between two items is undone by its ends (at
            // most one such link is live) and never by that number. A link
            // to an end outside the store has no ends to name, so it is
            // undone by its number, which the journal keeps exact for it.
            "item.link" => {
                let b = before?;
                if b.get(NO_CHANGE) == Some(&json!(true)) {
                    return None;
                }
                let lk = b.get(LINK_MADE)?.as_str()?;
                let mut args = Map::new();
                let far = a("to").and_then(Value::as_str).filter(|s| !is_handle(s));
                if far.is_some_and(|f| flynnos_items::plan::parse_id(self.schema(), f).is_ok()) {
                    // between two items: by its ends, and only if the live
                    // link is still the one this write made
                    let by = b.get(LINK_BY)?;
                    args.insert("type".into(), a("type")?.clone());
                    args.insert("to".into(), json!(far?));
                    args.insert(
                        MADE.into(),
                        json!({"floor": lk, "by": by.get("by")?, "session": by.get("session")?}),
                    );
                } else if far
                    .is_some_and(|f| ["url:", "gh:", "blob:"].iter().any(|p| f.starts_with(p)))
                {
                    // an outside end has no ends to name: by its number,
                    // which the journal keeps exact for such a link
                    args.insert("link".into(), json!(lk));
                } else {
                    return None;
                }
                Some(Step {
                    // a link bumps no item's version, so its undo reads none
                    if_version: None,
                    ..mk("item.unlink", args)
                })
            }
            // The link comes back whole: type, ends, note, anchor and meta,
            // from its source end.
            "item.unlink" => {
                let gone = before?.get(LINK_REMOVED)?;
                let mut args = Map::new();
                args.insert("type".into(), gone.get("type")?.clone());
                args.insert("to".into(), json!(real(gone.get("to"))?));
                for k in ["note", "anchor", "meta"] {
                    if let Some(v) = gone.get(k).filter(|v| !v.is_null()) {
                        args.insert(k.into(), v.clone());
                    }
                }
                let from = real(gone.get("from"))?;
                let mut st = mk("item.link", args);
                if from != target {
                    // the step named the far end of a symmetric link, or the
                    // link by its record from the other end
                    st.target = Some(from);
                    st.if_version = None;
                }
                Some(st)
            }
            "item.close" => Some(mk("item.reopen", Map::new())),
            "item.reopen" => {
                let c = before?.get("closed")?;
                let mut args = Map::new();
                if let Some(r) = c.get("resolution").filter(|r| r.is_string()) {
                    args.insert("resolution".into(), r.clone());
                }
                Some(mk("item.close", args))
            }
            // A created item cannot be removed by a step: the vocabulary has
            // no removal kind, even now that the engine hands `inverse` the
            // id the create minted (as `target`).
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FT-403: a size refusal's limit and what was sent reach the engine's
    /// problem, which has no extra map, in its fix text.
    #[test]
    fn problems_of_keeps_the_extra_fields_in_the_fix() {
        let p = ItemProblem::new("/ops/0/targets", "too_many", "too many targets")
            .fix("split the batch")
            .extra(json!({"limit": 200, "got": 250}));
        let out = problems_of(vec![p], Some(0));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].code, "too_many");
        assert_eq!(out[0].message, "too many targets");
        assert!(
            out[0].fix.starts_with("split the batch ("),
            "{}",
            out[0].fix
        );
        assert!(out[0].fix.contains("limit: 200"), "{}", out[0].fix);
        assert!(out[0].fix.contains("got: 250"), "{}", out[0].fix);
        // no extra: the fix is unchanged
        let plain = ItemProblem::new("/ops/0", "invalid_argument", "bad").fix("send x");
        assert_eq!(problems_of(vec![plain], Some(0))[0].fix, "send x");
    }
}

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

use crate::{actor_of, ms, version_of};
use flynnos_items::model::{Closed, ItemState, Link, View};
use flynnos_items::plan::{
    NewItem, Overlay, SrcOp, Stepped, Tgt, fmt_id, fmt_id_kind, parse_id, parse_ops, plan_overlay,
};
use flynnos_items::rec::WriteRec;
use flynnos_items::schema::{Problem as ItemProblem, Warning};
use flynnos_items::{ItemStore, Schema};
use mws_engine::domain::{
    Check, Ctx, Domain, Prepared, Problem, Resolved, Staged, StagedState, Vocabulary,
};
use mws_engine::step::{Step, is_handle};
use mws_engine::version::Version;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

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
    store: Arc<ItemStore<S>>,
}

impl<S: disc::Store> ItemsMws<S>
where
    S::Error: std::fmt::Debug,
{
    /// The domain over `store`.
    pub fn new(store: Arc<ItemStore<S>>) -> Self {
        Self { store }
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

// ------------------------------------------------------------ step <-> op

fn problem(index: usize, at: &str, code: &str, fix: impl Into<String>) -> Problem {
    Problem {
        step: Some(index),
        at: at.to_owned(),
        code: code.to_owned(),
        fix: fix.into(),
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
    if let Some(t) = &step.target {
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
    if let Some(ver) = &step.if_version {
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

fn problems_of(ps: Vec<ItemProblem>, only: Option<usize>) -> Vec<Problem> {
    ps.into_iter()
        .map(|p| {
            let (step, at) = localize(&p.path, only);
            Problem {
                step,
                at,
                code: p.code.to_owned(),
                fix: match p.fix {
                    Some(f) => format!("{}. {f}", p.message),
                    None => p.message,
                },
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

    fn validate_batch(&self, ctx: &Ctx<'_>, steps: &[Step], _staged: &dyn Staged) -> Vec<Problem> {
        let mut ops = Vec::new();
        for (i, st) in steps.iter().enumerate() {
            match step_to_op(i, st) {
                Ok(o) => ops.push(o),
                Err(p) => return vec![p],
            }
        }
        let parsed = match parse_ops(self.schema(), &Value::Array(ops)) {
            Ok(p) => p,
            Err(ps) => return problems_of(ps, None),
        };
        let actor = actor_of(ctx.principal);
        self.store.read(|view, _| {
            match plan_overlay(
                self.schema(),
                view,
                ms(ctx.now_ms),
                &actor,
                parsed,
                Overlay::default(),
            ) {
                Ok(_) => Vec::new(),
                Err(r) => problems_of(r.problems, None),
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
        _ctx: &Ctx<'_>,
        step: &Resolved,
        staged: &dyn Staged,
    ) -> Result<Prepared, Problem> {
        let i = step.index;
        let s = &step.step;
        let schema = self.schema();
        self.store.read(|view, _| {
            let id_arg = |at: &str, v: Option<&Value>| -> Result<Option<u64>, Problem> {
                match v {
                    None | Some(Value::Null) => Ok(None),
                    Some(Value::String(t)) => parse_id(schema, t)
                        .map(Some)
                        .map_err(|m| problem(i, at, "invalid_argument", m)),
                    Some(_) => Err(problem(i, at, "invalid_argument", "must be an item id")),
                }
            };
            // A link may start at an item an earlier step of this batch made
            // (its id is not in the ledger yet); every other step needs one.
            let target = || -> Result<(u64, String), Problem> {
                let t = s.target.as_deref().ok_or_else(|| {
                    problem(i, "/target", "invalid_argument", "this step needs a target")
                })?;
                let id = parse_id(schema, t)
                    .map_err(|m| problem(i, "/target", "invalid_argument", m))?;
                if !view.items.contains_key(&id) {
                    if s.kind == "item.link" {
                        return Ok((id, t.to_owned()));
                    }
                    return Err(problem(
                        i,
                        "/target",
                        "not_found",
                        format!("{t} does not exist"),
                    ));
                }
                Ok((id, fmt_id(schema, view, id)))
            };
            let current = |name: &str, id: u64| match (staged.state(name), view.items.get(&id)) {
                (StagedState::Present(v), _) => v,
                (_, Some(it)) => item_json(schema, view, it),
                _ => json!({"fields": {}, "parent": null, "links": [], "closed": null}),
            };
            let rec_kv = |k: &str| {
                s.args
                    .get(k)
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default()
            };
            let ty_to = || -> Result<(String, u64), Problem> {
                let ty = s.args.get("type").and_then(Value::as_str).ok_or_else(|| {
                    problem(i, "/args/type", "invalid_argument", "type is required")
                })?;
                let to = id_arg("/args/to", s.args.get("to"))?
                    .ok_or_else(|| problem(i, "/args/to", "invalid_argument", "to is required"))?;
                Ok((ty.to_owned(), to))
            };
            let mut recs: Vec<WriteRec> = Vec::new();
            let (target_name, before, summary);
            match s.kind.as_str() {
                "item.create" => {
                    let kind = s.args.get("kind").and_then(Value::as_str).ok_or_else(|| {
                        problem(i, "/args/kind", "invalid_argument", "kind is required")
                    })?;
                    // The next free id, past what earlier steps of this batch
                    // already took (the staged view knows their targets).
                    let mut id = view.next_item;
                    while schema.kinds().iter().any(|k| {
                        staged.state(&format!("{}-{id}", k.prefix)) != StagedState::Untouched
                    }) {
                        id += 1;
                    }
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
                        let to = id_arg(&format!("/args/links/{li}/to"), l.get("to"))?.ok_or_else(
                            || {
                                problem(
                                    i,
                                    &format!("/args/links/{li}/to"),
                                    "invalid_argument",
                                    "to is required",
                                )
                            },
                        )?;
                        links.push((ty.to_owned(), to));
                    }
                    recs.push(WriteRec::Create {
                        id,
                        kind: kind.to_owned(),
                        fields: rec_kv("fields"),
                        parent: id_arg("/args/parent", s.args.get("parent"))?,
                        links,
                    });
                    target_name = fmt_id_kind(schema, kind, id);
                    before = None;
                    summary = format!("created {target_name} ({kind})");
                }
                "item.update" => {
                    let (id, name) = target()?;
                    let cur = current(&name, id);
                    let have = cur["fields"].as_object().cloned().unwrap_or_default();
                    let set: Map<String, Value> = rec_kv("set")
                        .into_iter()
                        .filter(|(k, v)| have.get(k) != Some(v))
                        .collect();
                    let unset: Vec<String> = s
                        .args
                        .get("unset")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .filter(|k| have.contains_key(*k))
                        .map(str::to_owned)
                        .collect();
                    summary = format!("updated {name}: {} set, {} unset", set.len(), unset.len());
                    if !set.is_empty() || !unset.is_empty() {
                        recs.push(WriteRec::Patch { id, set, unset });
                    }
                    before = Some(cur);
                    target_name = name;
                }
                "item.move" => {
                    let (id, name) = target()?;
                    let cur = current(&name, id);
                    let to = id_arg("/args/parent", s.args.get("parent"))?;
                    let now_parent = cur["parent"]
                        .as_str()
                        .and_then(|p| parse_id(schema, p).ok());
                    if now_parent != to {
                        recs.push(WriteRec::Move { id, to });
                    }
                    summary = format!("moved {name}");
                    before = Some(cur);
                    target_name = name;
                }
                "item.link" => {
                    let (id, name) = target()?;
                    let cur = current(&name, id);
                    let (ty, to) = ty_to()?;
                    let to_name = fmt_id(schema, view, to);
                    let has = cur["links"].as_array().is_some_and(|ls| {
                        ls.iter()
                            .any(|l| l[0] == json!(ty) && l[1] == json!(to_name))
                    });
                    if !has {
                        recs.push(WriteRec::Link {
                            from: id,
                            ty: ty.clone(),
                            to,
                        });
                    }
                    summary = format!("linked {name} {ty} {to_name}");
                    before = Some(cur);
                    target_name = name;
                }
                "item.unlink" => {
                    let (id, name) = target()?;
                    let cur = current(&name, id);
                    let (ty, to) = ty_to()?;
                    recs.push(WriteRec::Unlink {
                        id,
                        ty: ty.clone(),
                        to,
                    });
                    summary = format!("unlinked {name} {ty} {}", fmt_id(schema, view, to));
                    before = Some(cur);
                    target_name = name;
                }
                "item.close" => {
                    let (id, name) = target()?;
                    let cur = current(&name, id);
                    let resolution = s
                        .args
                        .get("resolution")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    recs.push(WriteRec::Close { id, resolution });
                    summary = format!("closed {name}");
                    before = Some(cur);
                    target_name = name;
                }
                "item.reopen" => {
                    let (id, name) = target()?;
                    let cur = current(&name, id);
                    recs.push(WriteRec::Reopen { id });
                    summary = format!("reopened {name}");
                    before = Some(cur);
                    target_name = name;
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
            Ok(Prepared {
                target: Some(target_name),
                before,
                version: None,
                records: recs
                    .iter()
                    .map(|r| serde_json::to_value(r).expect("records serialize"))
                    .collect(),
                summary,
            })
        })
    }

    fn inverse(&self, step: &Step, before: Option<&Value>) -> Option<Step> {
        let target = step.target.clone().filter(|t| !is_handle(t))?;
        let mk = |kind: &str, args: Map<String, Value>| Step {
            kind: kind.to_owned(),
            target: Some(target.clone()),
            args,
            if_version: None,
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
            "item.link" | "item.unlink" => {
                let to = real(a("to"))?;
                let mut args = Map::new();
                args.insert("type".into(), a("type")?.clone());
                args.insert("to".into(), json!(to));
                let kind = if step.kind == "item.link" {
                    "item.unlink"
                } else {
                    "item.link"
                };
                Some(mk(kind, args))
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
            // A created item cannot be removed by a step.
            _ => None,
        }
    }
}

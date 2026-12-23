//! Resolved write records: the effect of one step with every id real.
//!
//! The planner works with batch-local handles ([`crate::plan::Effect`]). A
//! [`WriteRec`] is the same effect after the ids are known, in a form that
//! serializes, so the shared write-safety engine can carry it as an opaque
//! effect record and the store can turn it into ledger events inside the
//! lock ([`events_for`]), where the `before` values are computed from the
//! live state.

use crate::model::{Event, FieldMap, View, ref_of_id};
use flynnos_links::{LinkBody, LinkExtra, LinkTable, Ref};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// One resolved effect.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "w", rename_all = "snake_case")]
pub enum WriteRec {
    /// A new item. Numbers are assigned per prefix in creation order from
    /// the store's next free number; the record carries the id the caller
    /// was told.
    Create {
        id: u64,
        kind: String,
        fields: FieldMap,
        parent: Option<u64>,
        links: Vec<(String, u64)>,
    },
    Patch {
        id: u64,
        set: FieldMap,
        unset: Vec<String>,
    },
    Move {
        id: u64,
        to: Option<u64>,
    },
    /// A link. `to` is the far item; when the far end is not an item
    /// (`url:`, `gh:`, `blob:`) `extra.to_ext` names it and `to` is not used.
    Link {
        from: u64,
        ty: String,
        to: u64,
        #[serde(default, skip_serializing_if = "LinkExtra::is_empty")]
        extra: LinkExtra,
        /// The `LK-n` (internal id) the writer expects the record to get.
        /// Under the lock the link must not be live yet, or nothing is
        /// written ([`link_ids_moved`]); that is the only refusal, so
        /// unrelated links made since never conflict. The store numbers the
        /// record itself (the next free number, which may be later than
        /// this), and a later record of the same batch that names this
        /// number means this record, not whatever holds the number now. A
        /// link whose far end is outside the store (`to_ext`) is the
        /// exception: its undo can name only a number, so it must still be
        /// the next one. `None`: the store numbers it and a link that is
        /// already live is skipped.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lk: Option<u64>,
    },
    /// Remove a link: the record `lk` (the internal id of `LK-n`) when it is
    /// named, else the live link `id --ty--> to`.
    Unlink {
        id: u64,
        ty: String,
        to: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lk: Option<u64>,
    },
    Close {
        id: u64,
        resolution: Option<String>,
    },
    Reopen {
        id: u64,
    },
    /// A kind change in place; `set` and `unset` are the whole field result.
    KindChange {
        id: u64,
        to: String,
        set: FieldMap,
        unset: Vec<String>,
    },
    Tag {
        id: u64,
        add: Vec<String>,
        remove: Vec<String>,
    },
    Void {
        id: u64,
    },
    /// A void taken back (FT-1003).
    Unvoid {
        id: u64,
    },
}

impl WriteRec {
    /// The item stream this record writes.
    pub fn stream(&self) -> u64 {
        match self {
            WriteRec::Create { id, .. }
            | WriteRec::Patch { id, .. }
            | WriteRec::Move { id, .. }
            | WriteRec::Unlink { id, .. }
            | WriteRec::Close { id, .. }
            | WriteRec::KindChange { id, .. }
            | WriteRec::Tag { id, .. }
            | WriteRec::Void { id }
            | WriteRec::Unvoid { id }
            | WriteRec::Reopen { id } => *id,
            WriteRec::Link { from, .. } => *from,
        }
    }
}

/// A planned batch with every id real: its write records, the items it
/// creates (in creation order, with their kinds) and its handles.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    /// One record per effect, in the same order (so `planned.effect_op[i]`
    /// is the op of `recs[i]`).
    pub recs: Vec<WriteRec>,
    pub created: Vec<(u64, String)>,
    pub handles: BTreeMap<String, u64>,
}

/// Resolve `planned` over `view`: hand out the ids of created items (per
/// prefix, one more than the highest ever held) and turn every effect into a
/// [`WriteRec`]. The commit does this under the writer lock; the kernel also
/// does it at plan time to judge the batch's rules before anything is
/// written.
pub fn resolve(
    schema: &dyn crate::schema::Schema,
    view: &View,
    planned: &crate::plan::Planned,
) -> Result<Resolved, String> {
    use crate::plan::{Effect, Tgt};
    let mut new_ids: Vec<u64> = Vec::new();
    let mut next: BTreeMap<String, u64> = BTreeMap::new();
    for e in &planned.effects {
        if let Effect::Create { kind, .. } = e {
            let prefix = schema
                .kind(kind)
                .map(|k| k.prefix.clone())
                .ok_or_else(|| format!("kind {kind} vanished"))?;
            let n = next
                .entry(prefix.clone())
                .or_insert_with(|| view.next_number(&prefix));
            let id = crate::ids::make_id(&prefix, *n).ok_or_else(|| {
                format!("prefix {prefix} has run out of numbers; nothing was written")
            })?;
            *n += 1;
            new_ids.push(id);
        }
    }
    let new_id = |n: usize| {
        new_ids
            .get(n)
            .copied()
            .ok_or_else(|| format!("the plan names created item {n}, which it does not create"))
    };
    let id_of = |t: Tgt| match t {
        Tgt::Item(i) => Ok(i),
        Tgt::New(n) => new_id(n),
    };
    let mut created = Vec::new();
    let mut recs: Vec<WriteRec> = Vec::with_capacity(planned.effects.len());
    // FT-959: a field of a created item may name another item of the same
    // batch by its handle ("asset": "$a"); it is stored as that item's id
    let handle_ids: BTreeMap<&str, u64> = planned
        .handles
        .iter()
        .filter_map(|(h, i)| new_ids.get(*i).map(|id| (h.as_str(), *id)))
        .collect();
    for e in &planned.effects {
        recs.push(match e {
            Effect::Create {
                idx,
                kind,
                fields: f,
                parent,
                links,
            } => {
                let id = new_id(*idx)?;
                created.push((id, kind.clone()));
                let mut f = f.clone();
                for v in f.values_mut() {
                    if let Value::String(s) = v
                        && s.starts_with('$')
                        && let Some(n) = handle_ids.get(s.as_str())
                    {
                        *s = crate::ids::display(*n);
                    }
                }
                WriteRec::Create {
                    id,
                    kind: kind.clone(),
                    fields: f,
                    parent: parent.map(id_of).transpose()?,
                    links: links
                        .iter()
                        .map(|(t, to)| id_of(*to).map(|to| (t.clone(), to)))
                        .collect::<Result<_, _>>()?,
                }
            }
            Effect::Patch { id, set, unset } => WriteRec::Patch {
                id: *id,
                set: set.clone(),
                unset: unset.clone(),
            },
            Effect::Move { id, to } => WriteRec::Move {
                id: *id,
                to: to.map(id_of).transpose()?,
            },
            Effect::Link {
                from,
                ty,
                to,
                extra,
            } => WriteRec::Link {
                lk: None,
                from: id_of(*from)?,
                ty: ty.clone(),
                to: id_of(*to)?,
                extra: extra.clone(),
            },
            Effect::Unlink { id, ty, to, lk } => WriteRec::Unlink {
                id: *id,
                ty: ty.clone(),
                to: *to,
                lk: *lk,
            },
            Effect::Close { id, resolution } => WriteRec::Close {
                id: *id,
                resolution: resolution.clone(),
            },
            Effect::CloseNew { idx, resolution } => WriteRec::Close {
                id: new_id(*idx)?,
                resolution: resolution.clone(),
            },
            Effect::Reopen { id } => WriteRec::Reopen { id: *id },
            Effect::KindChange { id, to, set, unset } => WriteRec::KindChange {
                id: *id,
                to: to.clone(),
                set: set.clone(),
                unset: unset.clone(),
            },
            Effect::Tag { id, add, remove } => WriteRec::Tag {
                id: *id,
                add: add.clone(),
                remove: remove.clone(),
            },
            Effect::Void { id } => WriteRec::Void { id: *id },
            Effect::Unvoid { id } => WriteRec::Unvoid { id: *id },
        });
    }
    let handles = planned
        .handles
        .iter()
        .map(|(h, i)| new_id(*i).map(|id| (h.clone(), id)))
        .collect::<Result<_, _>>()?;
    Ok(Resolved {
        recs,
        created,
        handles,
    })
}

/// The read model as it would stand after `recs`: a copy of `view` with the
/// batch's events folded in by the same projection the store uses, so the
/// rules layer judges exactly the state the commit would leave. `meta` is
/// stamped on the folded events (the write number, time and actor the batch
/// would get). Writes nothing.
pub fn after_view(
    view: &View,
    table: &LinkTable,
    recs: &[WriteRec],
    meta: &crate::model::Meta,
) -> Result<View, String> {
    use trail::Projection;
    let evs = events_for(view, table, recs)?;
    let mut after = view.clone();
    for (seq, (stream, ev)) in (view.last_seq + 1..).zip(evs) {
        let kind = ev.kind_no();
        let payload = crate::model::Payload {
            m: meta.clone(),
            ev,
        }
        .encode();
        let entry = trail::Entry {
            seq,
            kind,
            sv: crate::model::kinds::current_sv(kind),
            stream,
            payload,
        };
        crate::model::ItemsProjection::apply(&mut after, &entry);
    }
    if after.bad.len() != view.bad.len() {
        return Err("the batch does not fold into the read model".into());
    }
    Ok(after)
}

/// What a batch changes in the read model, without copying it: the items it
/// creates or changes (as they would stand after it; their `history` is left
/// empty), and the `children` and `inbound` entries it changes (whole, as
/// they would stand). Everything else reads as in the view. The rules layer
/// judges the after state through this, so its cost grows with the batch,
/// not with the ledger.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Delta {
    pub items: BTreeMap<u64, crate::model::ItemState>,
    pub children: BTreeMap<u64, std::collections::BTreeSet<u64>>,
    pub inbound: BTreeMap<u64, std::collections::BTreeSet<(String, u64)>>,
}

/// The [`Delta`] of `recs` over `view`: the batch's events (from
/// [`events_for`]) folded as the projection folds them, into copies of only
/// the entries they touch. `meta` is stamped on what the events stamp.
pub fn after_delta(
    view: &View,
    table: &LinkTable,
    recs: &[WriteRec],
    meta: &crate::model::Meta,
) -> Result<Delta, String> {
    use crate::model::{Closed, ItemState, Link, id_of_ref};
    let evs = events_for(view, table, recs)?;
    let mut d = Delta::default();
    fn item<'d>(d: &'d mut Delta, view: &View, id: u64) -> Result<&'d mut ItemState, String> {
        match d.items.entry(id) {
            std::collections::btree_map::Entry::Occupied(o) => Ok(o.into_mut()),
            std::collections::btree_map::Entry::Vacant(slot) => {
                let it = view
                    .items
                    .get(&id)
                    .ok_or_else(|| format!("item {id} does not exist"))?;
                Ok(slot.insert(ItemState {
                    id: it.id,
                    kind: it.kind.clone(),
                    fields: it.fields.clone(),
                    parent: it.parent,
                    links: it.links.clone(),
                    closed: it.closed.clone(),
                    voided: it.voided,
                    version: it.version,
                    created: it.created.clone(),
                    updated: it.updated.clone(),
                    history: Vec::new(),
                }))
            }
        }
    }
    fn children<'d>(
        d: &'d mut Delta,
        view: &View,
        id: u64,
    ) -> &'d mut std::collections::BTreeSet<u64> {
        d.children
            .entry(id)
            .or_insert_with(|| view.children.get(&id).cloned().unwrap_or_default())
    }
    fn inbound<'d>(
        d: &'d mut Delta,
        view: &View,
        id: u64,
    ) -> &'d mut std::collections::BTreeSet<(String, u64)> {
        d.inbound
            .entry(id)
            .or_insert_with(|| view.inbound.get(&id).cloned().unwrap_or_default())
    }
    let ends = |l: &LinkBody| -> Result<(u64, Option<u64>), String> {
        let from = l
            .from
            .as_deref()
            .map(Ref::parse)
            .ok_or("a link record names its source")?
            .map_err(|e| e.to_string())?;
        let to = Ref::parse(&l.to).map_err(|e| e.to_string())?;
        let fid = id_of_ref(&from).ok_or("a link starts at an item")?;
        Ok((fid, id_of_ref(&to)))
    };
    // the last event of each item in this batch (FT-1063: a status patch and
    // the close it goes with are one version)
    let mut last: BTreeMap<u64, Event> = BTreeMap::new();
    for (stream, ev) in evs {
        let rides = meta.wv >= 1
            && last
                .get(&stream)
                .is_some_and(|p| crate::model::rides_with(p, &ev));
        // a link record is listed in its source's history, as the fold does
        last.insert(crate::model::link_source(&ev).unwrap_or(stream), ev.clone());
        match ev {
            Event::Created {
                kind,
                fields,
                parent,
                ..
            } => {
                if let Some(p) = parent {
                    children(&mut d, view, p).insert(stream);
                }
                d.items.insert(
                    stream,
                    ItemState {
                        id: stream,
                        kind,
                        fields,
                        parent,
                        links: Vec::new(),
                        closed: None,
                        voided: false,
                        version: 1,
                        created: meta.clone(),
                        updated: meta.clone(),
                        history: Vec::new(),
                    },
                );
            }
            Event::LinkAdded { link } => {
                let (fid, tid) = ends(&link)?;
                if let Some(tid) = tid {
                    inbound(&mut d, view, tid).insert((link.ty.clone(), fid));
                    item(&mut d, view, fid)?.links.push(Link {
                        ty: link.ty.clone(),
                        to: tid,
                    });
                }
            }
            Event::LinkRemoved { link } => {
                let (fid, tid) = ends(&link)?;
                if let Some(tid) = tid {
                    inbound(&mut d, view, tid).remove(&(link.ty.clone(), fid));
                    item(&mut d, view, fid)?
                        .links
                        .retain(|l| !(l.ty == link.ty && l.to == tid));
                }
            }
            Event::Patched { set, unset, .. } => {
                let it = item(&mut d, view, stream)?;
                if !rides {
                    it.version += 1;
                }
                for (k, x) in set {
                    it.fields.insert(k, x);
                }
                for k in unset {
                    it.fields.remove(&k);
                }
            }
            Event::KindChanged { to, set, unset, .. } => {
                let it = item(&mut d, view, stream)?;
                it.version += 1;
                it.kind = to;
                for (k, x) in set {
                    it.fields.insert(k, x);
                }
                for k in unset {
                    it.fields.remove(&k);
                }
            }
            Event::Tagged { add, remove } => {
                let it = item(&mut d, view, stream)?;
                it.version += 1;
                crate::model::apply_tags(&mut it.fields, &add, &remove);
            }
            Event::Moved { from, to } => {
                let it = item(&mut d, view, stream)?;
                it.version += 1;
                it.parent = to;
                if let Some(f) = from {
                    children(&mut d, view, f).remove(&stream);
                }
                if let Some(t) = to {
                    children(&mut d, view, t).insert(stream);
                }
            }
            Event::Closed { resolution } => {
                let it = item(&mut d, view, stream)?;
                if !rides {
                    it.version += 1;
                }
                it.closed = Some(Closed {
                    resolution,
                    t: meta.t,
                    agent: meta.agent.clone(),
                });
            }
            Event::Reopened { .. } => {
                let it = item(&mut d, view, stream)?;
                it.version += 1;
                it.closed = None;
            }
            Event::Voided {} => {
                let it = item(&mut d, view, stream)?;
                it.version += 1;
                it.voided = true;
            }
            Event::Unvoided {} => {
                let it = item(&mut d, view, stream)?;
                it.version += 1;
                it.voided = false;
            }
            _ => {}
        }
    }
    Ok(d)
}

/// The ledger events for `recs`, in order, with `before` values taken from
/// `view` and from the records before them. Errors when a record names an
/// item that neither exists nor is created earlier in `recs`.
pub fn events_for(
    view: &View,
    table: &LinkTable,
    recs: &[WriteRec],
) -> Result<Vec<(u64, Event)>, String> {
    let mut evs: Vec<(u64, Event)> = Vec::new();
    let mut lk = LkBatch::new(view);
    let mut fields: BTreeMap<u64, FieldMap> = BTreeMap::new();
    let mut parents: BTreeMap<u64, Option<u64>> = BTreeMap::new();
    let mut closed: BTreeMap<u64, Option<String>> = BTreeMap::new();
    let mut kinds_now: BTreeMap<u64, String> = BTreeMap::new();
    let mut created: BTreeMap<u64, ()> = BTreeMap::new();
    let known = |id: u64, created: &BTreeMap<u64, ()>| {
        view.items.contains_key(&id) || created.contains_key(&id)
    };
    for r in recs {
        if !known(r.stream(), &created) && !matches!(r, WriteRec::Create { .. }) {
            return Err(format!("item {} does not exist", r.stream()));
        }
        match r {
            WriteRec::Create {
                id,
                kind,
                fields: f,
                parent,
                links,
            } => {
                created.insert(*id, ());
                fields.insert(*id, f.clone());
                parents.insert(*id, *parent);
                kinds_now.insert(*id, kind.clone());
                let prefix = crate::ids::split_id(*id)
                    .map(|(p, _)| p)
                    .ok_or_else(|| format!("{id} is not an item id"))?;
                evs.push((
                    *id,
                    Event::Created {
                        kind: kind.clone(),
                        prefix,
                        fields: f.clone(),
                        parent: *parent,
                        // links are their own records now, written just after
                        links: vec![],
                    },
                ));
                for (ty, to) in links {
                    let to_ref = ref_of_id(*to).ok_or_else(|| format!("{to} is not an item id"))?;
                    lk.add(
                        &mut evs,
                        table,
                        ref_of_id(*id),
                        ty,
                        to_ref,
                        &LinkExtra::default(),
                    )?;
                }
            }
            WriteRec::Patch { id, set, unset } => {
                let cur = fields.entry(*id).or_insert_with(|| {
                    view.items
                        .get(id)
                        .map(|i| i.fields.clone())
                        .unwrap_or_default()
                });
                let mut before = FieldMap::new();
                for k in set.keys().chain(unset.iter()) {
                    if let Some(v) = cur.get(k) {
                        before.insert(k.clone(), v.clone());
                    }
                }
                for (k, v) in set {
                    cur.insert(k.clone(), v.clone());
                }
                for k in unset {
                    cur.remove(k);
                }
                evs.push((
                    *id,
                    Event::Patched {
                        set: set.clone(),
                        unset: unset.clone(),
                        before,
                    },
                ));
            }
            WriteRec::KindChange { id, to, set, unset } => {
                let from = kinds_now
                    .entry(*id)
                    .or_insert_with(|| {
                        view.items
                            .get(id)
                            .map(|i| i.kind.clone())
                            .unwrap_or_default()
                    })
                    .clone();
                let cur = fields.entry(*id).or_insert_with(|| {
                    view.items
                        .get(id)
                        .map(|i| i.fields.clone())
                        .unwrap_or_default()
                });
                let mut before = FieldMap::new();
                for k in set.keys().chain(unset.iter()) {
                    if let Some(v) = cur.get(k) {
                        before.insert(k.clone(), v.clone());
                    }
                }
                for (k, v) in set {
                    cur.insert(k.clone(), v.clone());
                }
                for k in unset {
                    cur.remove(k);
                }
                kinds_now.insert(*id, to.clone());
                evs.push((
                    *id,
                    Event::KindChanged {
                        from,
                        to: to.clone(),
                        set: set.clone(),
                        unset: unset.clone(),
                        before,
                    },
                ));
            }
            WriteRec::Tag { id, add, remove } => {
                evs.push((
                    *id,
                    Event::Tagged {
                        add: add.clone(),
                        remove: remove.clone(),
                    },
                ));
            }
            WriteRec::Void { id } => evs.push((*id, Event::Voided {})),
            WriteRec::Unvoid { id } => evs.push((*id, Event::Unvoided {})),
            WriteRec::Move { id, to } => {
                let from = *parents
                    .entry(*id)
                    .or_insert_with(|| view.items.get(id).and_then(|i| i.parent));
                parents.insert(*id, *to);
                evs.push((*id, Event::Moved { from, to: *to }));
            }
            WriteRec::Link {
                from,
                ty,
                to,
                extra,
                lk: pin,
            } => {
                let to_ref = link_to_ref(*to, extra)?;
                if let Some(p) = pin {
                    let symmetric = table.get(ty).is_some_and(|r| r.symmetric);
                    let f = ref_of_id(*from).ok_or("a link starts at an item")?;
                    if lk.exists(&f, ty, &to_ref, symmetric)
                        || (extra.to_ext.is_some() && crate::ids::num_of(*p) != lk.next)
                    {
                        return Err(format!(
                            "{} was chosen for this link but it is no longer new; nothing was written",
                            crate::ids::display(*p)
                        ));
                    }
                }
                let first = lk.next;
                lk.add(&mut evs, table, ref_of_id(*from), ty, to_ref, extra)?;
                if let Some(p) = pin {
                    lk.pins.insert(*p, (lk.next > first).then_some(first));
                }
            }
            WriteRec::Unlink { id, ty, to, lk: n } => {
                lk.remove(&mut evs, view, ref_of_id(*id), ty, *to, *n)?;
            }
            WriteRec::Close { id, resolution } => {
                closed.insert(*id, resolution.clone());
                evs.push((
                    *id,
                    Event::Closed {
                        resolution: resolution.clone(),
                    },
                ));
            }
            WriteRec::Reopen { id } => {
                let was = closed.get(id).cloned().unwrap_or_else(|| {
                    view.items
                        .get(id)
                        .and_then(|i| i.closed.as_ref())
                        .and_then(|c| c.resolution.clone())
                });
                closed.remove(id);
                evs.push((*id, Event::Reopened { was }));
            }
        }
    }
    Ok(evs)
}

/// Numbers and finds the link records of one batch of write records: the
/// next `LK-n` to hand out, the links this batch has added (so a later record
/// can remove or repeat one), and the ones it has removed.
struct LkBatch<'a> {
    view: &'a View,
    next: u64,
    added: Vec<(u64, LinkBody)>,
    removed: BTreeMap<u64, ()>,
    /// The numbers the batch's link records expected, and what each got
    /// (`None`: nothing, it was already linked).
    pins: BTreeMap<u64, Option<u64>>,
}

impl<'a> LkBatch<'a> {
    fn new(view: &'a View) -> Self {
        LkBatch {
            view,
            next: view.next_number(flynnos_links::LINK_PREFIX),
            added: Vec::new(),
            removed: BTreeMap::new(),
            pins: BTreeMap::new(),
        }
    }

    fn stream(no: u64) -> Result<u64, String> {
        crate::ids::make_id(flynnos_links::LINK_PREFIX, no)
            .ok_or_else(|| "link numbers have run out; nothing was written".to_owned())
    }

    /// Is `from --ty--> to` live (before the batch, or added by it)?
    fn exists(&self, from: &Ref, ty: &str, to: &Ref, symmetric: bool) -> bool {
        let one = |from: &Ref, to: &Ref| {
            let (f, t) = (from.to_string(), to.to_string());
            if let Some(r) = self.view.links.find(from, ty, to)
                && !self.removed.contains_key(&r.no)
            {
                return true;
            }
            self.added.iter().any(|(no, b)| {
                !self.removed.contains_key(no)
                    && b.ty == ty
                    && b.from.as_deref() == Some(f.as_str())
                    && b.to == t
            })
        };
        // a symmetric link may sit in either order (older records were not
        // put in order)
        one(from, to) || (symmetric && one(to, from))
    }

    fn add(
        &mut self,
        evs: &mut Vec<(u64, Event)>,
        table: &LinkTable,
        from: Option<Ref>,
        ty: &str,
        to: Ref,
        extra: &LinkExtra,
    ) -> Result<(), String> {
        let from = from.ok_or("a link starts at an item")?;
        let symmetric = table.get(ty).is_some_and(|r| r.symmetric);
        let (from, to) = match table.get(ty) {
            Some(r) => r.canonical_ends(from, to),
            None => (from, to),
        };
        if self.exists(&from, ty, &to, symmetric) {
            // already linked: writing it again would only duplicate it
            return Ok(());
        }
        let no = self.next;
        self.next += 1;
        let body = LinkBody {
            ty: ty.to_owned(),
            to: to.to_string(),
            from: Some(from.to_string()),
            note: extra.note.clone(),
            anchor: extra.anchor.clone(),
            meta: extra.meta.clone(),
        };
        evs.push((Self::stream(no)?, Event::LinkAdded { link: body.clone() }));
        self.added.push((no, body));
        Ok(())
    }

    fn remove(
        &mut self,
        evs: &mut Vec<(u64, Event)>,
        view: &View,
        from: Option<Ref>,
        ty: &str,
        to: u64,
        named: Option<u64>,
    ) -> Result<(), String> {
        let Some((no, body)) = self.find_live(view, from, ty, to, named)? else {
            return Err(format!("there is no {ty} link to remove"));
        };
        self.removed.insert(no, ());
        evs.push((Self::stream(no)?, Event::LinkRemoved { link: body }));
        Ok(())
    }

    /// The live link an unlink names: by its record, or by its ends (either
    /// order for a symmetric type), before the batch or added by it, and not
    /// already removed by an earlier record of the batch (so a second unlink
    /// of the same link finds nothing).
    fn find_live(
        &self,
        view: &View,
        from: Option<Ref>,
        ty: &str,
        to: u64,
        named: Option<u64>,
    ) -> Result<Option<(u64, LinkBody)>, String> {
        // a number an earlier record of this batch expected means that
        // record, wherever it landed
        let named = match named {
            Some(l) => match self.pins.get(&l) {
                Some(Some(no)) => Some(Self::stream(*no)?),
                Some(None) => return Ok(None),
                None => Some(l),
            },
            None => None,
        };
        let gone = |no: &u64| self.removed.contains_key(no);
        let added = |no: u64| {
            self.added
                .iter()
                .find(|(n, _)| *n == no && !gone(n))
                .map(|(n, b)| (*n, b.clone()))
        };
        let found: Option<(u64, LinkBody)> = if let Some(lk) = named {
            let no = crate::ids::num_of(lk);
            view.links
                .get(no)
                .filter(|r| r.live() && !gone(&r.no))
                .map(|r| {
                    (
                        no,
                        LinkBody {
                            ty: r.ty.clone(),
                            to: r.to.to_string(),
                            from: Some(r.from.to_string()),
                            note: r.note.clone(),
                            anchor: r.anchor.clone(),
                            meta: r.meta.clone(),
                        },
                    )
                })
                .or_else(|| added(no))
        } else {
            let from = from.ok_or("a link starts at an item")?;
            let to_ref = ref_of_id(to).ok_or_else(|| format!("{to} is not an item id"))?;
            // the symmetric order may differ from the order the caller gave
            let flipped = (to_ref.clone(), from.clone());
            view.links
                .find(&from, ty, &to_ref)
                .filter(|r| !gone(&r.no))
                .or_else(|| {
                    view.links
                        .find(&flipped.0, ty, &flipped.1)
                        .filter(|r| !gone(&r.no))
                })
                .map(|r| {
                    (
                        r.no,
                        LinkBody {
                            ty: r.ty.clone(),
                            to: r.to.to_string(),
                            from: Some(r.from.to_string()),
                            note: r.note.clone(),
                            anchor: r.anchor.clone(),
                            meta: r.meta.clone(),
                        },
                    )
                })
                .or_else(|| {
                    let (f, t) = (from.to_string(), to_ref.to_string());
                    let ft = (t.clone(), f.clone());
                    self.added
                        .iter()
                        .find(|(n, b)| {
                            !self.removed.contains_key(n)
                                && b.ty == ty
                                && ((b.from.as_deref() == Some(f.as_str()) && b.to == t)
                                    || (b.from.as_deref() == Some(ft.0.as_str()) && b.to == ft.1))
                        })
                        .map(|(n, b)| (*n, b.clone()))
                })
        };
        Ok(found)
    }
}

/// The far end of a link record: an item, or `extra.to_ext` outside the
/// store.
fn link_to_ref(to: u64, extra: &LinkExtra) -> Result<Ref, String> {
    match &extra.to_ext {
        Some(t) => Ref::parse(t).map_err(|e| e.to_string()),
        None => ref_of_id(to).ok_or_else(|| format!("{to} is not an item id")),
    }
}

/// What replaying a batch's link records over the live view finds, without
/// writing: the first unlink of a link that is not live, and the first link
/// record that is no longer new (see [`link_ids_moved`]).
#[derive(Default)]
struct LinkReplay {
    missing_unlink: Option<usize>,
    moved: Option<u64>,
    /// what each expected number got (`None`: the link was already there)
    pins: BTreeMap<u64, Option<u64>>,
    /// the link numbers the batch removes again
    removed: Vec<u64>,
}

fn replay_links(view: &View, table: &LinkTable, recs: &[WriteRec]) -> LinkReplay {
    let mut lk = LkBatch::new(view);
    let mut scratch: Vec<(u64, Event)> = Vec::new();
    let mut out = LinkReplay::default();
    for (i, r) in recs.iter().enumerate() {
        match r {
            WriteRec::Create { id, links, .. } => {
                for (ty, to) in links {
                    if let Some(to_ref) = ref_of_id(*to) {
                        let _ = lk.add(
                            &mut scratch,
                            table,
                            ref_of_id(*id),
                            ty,
                            to_ref,
                            &LinkExtra::default(),
                        );
                    }
                }
            }
            WriteRec::Link {
                from,
                ty,
                to,
                extra,
                lk: pin,
            } => {
                let Ok(to_ref) = link_to_ref(*to, extra) else {
                    continue;
                };
                if let (Some(p), Some(f), None) = (pin, ref_of_id(*from), out.moved) {
                    let symmetric = table.get(ty).is_some_and(|r| r.symmetric);
                    if lk.exists(&f, ty, &to_ref, symmetric)
                        || (extra.to_ext.is_some() && crate::ids::num_of(*p) != lk.next)
                    {
                        out.moved = Some(*p);
                    }
                }
                let first = lk.next;
                let _ = lk.add(&mut scratch, table, ref_of_id(*from), ty, to_ref, extra);
                if let Some(p) = pin {
                    lk.pins.insert(*p, (lk.next > first).then_some(first));
                }
            }
            WriteRec::Unlink { id, ty, to, lk: n } => {
                match lk.find_live(view, ref_of_id(*id), ty, *to, *n) {
                    Ok(Some(_)) => {
                        let _ = lk.remove(&mut scratch, view, ref_of_id(*id), ty, *to, *n);
                    }
                    Ok(None) if out.missing_unlink.is_none() => out.missing_unlink = Some(i),
                    // a malformed record: `events_for` reports it
                    _ => {}
                }
            }
            _ => {}
        }
    }
    out.pins = lk.pins;
    out.removed = lk.removed.keys().copied().collect();
    out
}

/// The index of the first record of `recs` that removes a link that is not
/// live: gone from `view`, never added by the batch, or already removed by
/// an earlier record of it. Run under the writer lock, so an unlink planned
/// against a link another writer has removed since is refused as a
/// conflict, not written as nothing.
pub fn first_missing_unlink(view: &View, table: &LinkTable, recs: &[WriteRec]) -> Option<usize> {
    replay_links(view, table, recs).missing_unlink
}

/// The first link record whose link is live now: another writer has made it
/// since the plan, so this record would be a duplicate. Returns the `LK-n`
/// (internal id) the record expected. Run under the writer lock; like a
/// taken create id, nothing is written and the caller prepares again, when
/// the link that is already there shows as no change. A link another writer
/// made that is a different link never refuses (the store numbers the record
/// itself); only a link whose far end is outside the store, whose undo can
/// name only a number, is still refused when that number has moved.
pub fn link_ids_moved(view: &View, table: &LinkTable, recs: &[WriteRec]) -> Option<u64> {
    replay_links(view, table, recs).moved
}

/// The link numbers the store will give a batch's link records, over `view`
/// under the writer lock: for each `LK-n` (internal id) a record expected,
/// the `LK-n` it gets and the version that record's stream ends the batch at
/// (2 if the batch also removes it). A record whose link is already there
/// gets none. These are the numbers the journal reports as final, never the
/// expected ones.
pub fn link_numbers(
    view: &View,
    table: &LinkTable,
    recs: &[WriteRec],
) -> BTreeMap<u64, (u64, u32)> {
    let r = replay_links(view, table, recs);
    r.pins
        .into_iter()
        .filter_map(|(p, n)| {
            let n = n?;
            let id = crate::ids::make_id(flynnos_links::LINK_PREFIX, n)?;
            Some((p, (id, 1 + u32::from(r.removed.contains(&n)))))
        })
        .collect()
}

/// The `LK-n` (internal id) the next link added after `earlier` would get
/// over `view`. `None` if `earlier` does not apply.
pub fn next_link_id(view: &View, table: &LinkTable, earlier: &[WriteRec]) -> Option<u64> {
    let made = events_for(view, table, earlier)
        .ok()?
        .iter()
        .filter(|(_, e)| matches!(e, Event::LinkAdded { .. }))
        .count() as u64;
    crate::ids::make_id(
        flynnos_links::LINK_PREFIX,
        view.next_number(flynnos_links::LINK_PREFIX) + made,
    )
}

/// A link that would put an item over its type's limit (`max_out` or
/// `max_in`), found by the batch check under the lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitError {
    /// The item of the record that adds the link over the limit.
    pub item: u64,
    /// `illegal_state`, as `flynnos-links` reports it.
    pub code: &'static str,
    pub message: String,
}

/// What the batch checks find for a batch of records over the live state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveCheck {
    /// The first loop, parent or acyclic link type.
    pub cycle: Option<CycleError>,
    /// Each link that newly puts an item over its type's limit (before and
    /// after: an item already over the limit is not reported).
    pub limits: Vec<LimitError>,
}

/// A write that would close a loop the planner forbids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CycleError {
    /// The item whose parent or link would close the loop.
    pub item: u64,
    /// What would loop: `parent` or the acyclic link type.
    pub edge: String,
}

/// Re-check, against the live `view`, that applying `recs` in order leaves
/// no parent loop and no loop in an acyclic link type.
///
/// The planner's cycle checks walk edges of items they never record as
/// reads, so a version compare alone cannot see a concurrent writer closing
/// a loop between plan and commit, unless the commit checks again over the
/// records it is about to write (see [`check_live`]). The link half is the pure
/// check of `flynnos-links` (`check_cycles`) over the live link view and the
/// batch's link changes; the rules layer (K-2) takes it over from here.
pub fn check_acyclic(
    schema: &dyn crate::schema::Schema,
    view: &View,
    recs: &[WriteRec],
) -> Result<(), CycleError> {
    match check_live(schema, view, recs).cycle {
        Some(c) => Err(c),
        None => Ok(()),
    }
}

/// The whole batch check of `recs` against the live `view`: parent loops,
/// then `flynnos_links::check::check_batch` (loops in acyclic link types and
/// the before/after cardinality of each type). Its caller is the `mws`
/// journal's commit, under the writer lock; the item store's own commit does
/// not call it (it plans again under the lock instead).
pub fn check_live(schema: &dyn crate::schema::Schema, view: &View, recs: &[WriteRec]) -> LiveCheck {
    use flynnos_links::Change;
    let mut parents: BTreeMap<u64, Option<u64>> = BTreeMap::new();
    let parent_of = |parents: &BTreeMap<u64, Option<u64>>, id: u64| match parents.get(&id) {
        Some(p) => *p,
        None => view.items.get(&id).and_then(|i| i.parent),
    };
    let ancestor_loop = |parents: &BTreeMap<u64, Option<u64>>, start: u64, target: u64| {
        let mut cur = Some(start);
        let mut guard = 0usize;
        while let Some(c) = cur {
            if c == target {
                return true;
            }
            guard += 1;
            if guard > 100_000 {
                return true;
            }
            cur = parent_of(parents, c);
        }
        false
    };
    let table = schema.link_table();
    // Nodes are refs, so a link whose far end is outside the store (`url:`,
    // `gh:`, `blob:`) counts toward its source's limit, and each edge is in
    // the order the store keeps it (the lower end first for a symmetric
    // type), so a batch's change and the live link it names match.
    let canon = |ty: &str, f: Ref, t: Ref| match table.get(ty) {
        Some(r) => r.canonical_ends(f, t),
        None => (f, t),
    };
    // the link changes of the batch, in order, each tagged with its record
    let mut batch: Vec<Change<Ref>> = Vec::new();
    // ends of the links this batch adds under a chosen `LK-n`, for an unlink
    // of one of them by its record
    let mut pinned: BTreeMap<u64, (Ref, Ref)> = BTreeMap::new();
    let push = |batch: &mut Vec<Change<Ref>>, at: &str, add: bool, ty: &str, f: Ref, t: Ref| {
        let (from, to) = canon(ty, f, t);
        let (at, ty) = (at.to_owned(), ty.to_owned());
        batch.push(if add {
            Change::Add { at, from, ty, to }
        } else {
            Change::Remove { at, from, ty, to }
        });
    };
    for (i, r) in recs.iter().enumerate() {
        let at = i.to_string();
        match r {
            WriteRec::Create {
                id, parent, links, ..
            } => {
                if let Some(p) = parent
                    && ancestor_loop(&parents, *p, *id)
                {
                    return LiveCheck {
                        cycle: Some(CycleError {
                            item: *id,
                            edge: "parent".into(),
                        }),
                        limits: Vec::new(),
                    };
                }
                parents.insert(*id, *parent);
                for (ty, to) in links {
                    if let (Some(f), Some(t)) = (ref_of_id(*id), ref_of_id(*to)) {
                        push(&mut batch, &at, true, ty, f, t);
                    }
                }
            }
            WriteRec::Move { id, to } => {
                if let Some(p) = to
                    && ancestor_loop(&parents, *p, *id)
                {
                    return LiveCheck {
                        cycle: Some(CycleError {
                            item: *id,
                            edge: "parent".into(),
                        }),
                        limits: Vec::new(),
                    };
                }
                parents.insert(*id, *to);
            }
            WriteRec::Link {
                from,
                ty,
                to,
                extra,
                lk,
            } => {
                if let (Some(f), Ok(t)) = (ref_of_id(*from), link_to_ref(*to, extra)) {
                    if let Some(l) = lk {
                        pinned.insert(*l, (f.clone(), t.clone()));
                    }
                    push(&mut batch, &at, true, ty, f, t);
                }
            }
            WriteRec::Unlink { id, ty, to, lk } => {
                let ends = match lk {
                    // a number an earlier record of the batch expected means
                    // that record, whatever holds the number now
                    Some(l) => pinned.get(l).cloned().or_else(|| {
                        view.links
                            .get(crate::ids::num_of(*l))
                            .map(|r| (r.from.clone(), r.to.clone()))
                    }),
                    None => ref_of_id(*id).zip(ref_of_id(*to)),
                };
                if let Some((f, t)) = ends {
                    push(&mut batch, &at, false, ty, f, t);
                }
            }
            WriteRec::Patch { .. }
            | WriteRec::Close { .. }
            | WriteRec::Reopen { .. }
            | WriteRec::KindChange { .. }
            | WriteRec::Tag { .. }
            | WriteRec::Void { .. }
            | WriteRec::Unvoid { .. } => {}
        }
    }
    let live_out = |ty: &str, n: &Ref| -> Vec<Ref> {
        view.links
            .out_of(n)
            .into_iter()
            .filter(|r| r.live() && r.ty == ty)
            .map(|r| r.to.clone())
            .collect()
    };
    let live_in = |ty: &str, n: &Ref| -> Vec<Ref> {
        view.links
            .backlinks(n)
            .into_iter()
            .filter(|r| r.live() && r.ty == ty)
            .map(|r| r.from.clone())
            .collect()
    };
    let name = |n: &Ref| n.to_string();
    let item_at = |at: &str| {
        at.parse::<usize>()
            .ok()
            .and_then(|i| recs.get(i))
            .map(WriteRec::stream)
            .unwrap_or_default()
    };
    let mut out = LiveCheck::default();
    for p in flynnos_links::check::check_batch(&table, &live_out, &live_in, &batch, &name) {
        if p.code == "cycle" {
            if out.cycle.is_none() {
                let edge = batch
                    .iter()
                    .find_map(|c| match c {
                        Change::Add { at, ty, .. } if *at == p.at => Some(ty.clone()),
                        _ => None,
                    })
                    .unwrap_or_default();
                out.cycle = Some(CycleError {
                    item: item_at(&p.at),
                    edge,
                });
            }
        } else {
            out.limits.push(LimitError {
                item: item_at(&p.at),
                code: p.code,
                message: p.message,
            });
        }
    }
    out
}

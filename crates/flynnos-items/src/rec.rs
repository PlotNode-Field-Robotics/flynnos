//! Resolved write records: the effect of one step with every id real.
//!
//! The planner works with batch-local handles ([`crate::plan::Effect`]). A
//! [`WriteRec`] is the same effect after the ids are known, in a form that
//! serializes, so the shared write-safety engine can carry it as an opaque
//! effect record and the store can turn it into ledger events inside the
//! lock ([`events_for`]), where the `before` values are computed from the
//! live state.

use crate::model::{Event, FieldMap, View, id_of_ref, ref_of_id};
use flynnos_links::{LinkBody, LinkExtra, LinkTable, Ref};
use serde::{Deserialize, Serialize};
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
            | WriteRec::Reopen { id } => *id,
            WriteRec::Link { from, .. } => *from,
        }
    }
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
            } => {
                let to_ref = match &extra.to_ext {
                    Some(t) => Ref::parse(t).map_err(|e| e.to_string())?,
                    None => ref_of_id(*to).ok_or_else(|| format!("{to} is not an item id"))?,
                };
                lk.add(&mut evs, table, ref_of_id(*from), ty, to_ref, extra)?;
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
}

impl<'a> LkBatch<'a> {
    fn new(view: &'a View) -> Self {
        LkBatch {
            view,
            next: view.next_number(flynnos_links::LINK_PREFIX),
            added: Vec::new(),
            removed: BTreeMap::new(),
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
        if self.removed.insert(no, ()).is_some() {
            return Ok(());
        }
        evs.push((Self::stream(no)?, Event::LinkRemoved { link: body }));
        Ok(())
    }

    /// The live link an unlink names: by its record, or by its ends (either
    /// order for a symmetric type), before the batch or added by it.
    fn find_live(
        &self,
        view: &View,
        from: Option<Ref>,
        ty: &str,
        to: u64,
        named: Option<u64>,
    ) -> Result<Option<(u64, LinkBody)>, String> {
        let found: Option<(u64, LinkBody)> = if let Some(lk) = named {
            let no = crate::ids::num_of(lk);
            view.links.get(no).filter(|r| r.live()).map(|r| {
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
        } else {
            let from = from.ok_or("a link starts at an item")?;
            let to_ref = ref_of_id(to).ok_or_else(|| format!("{to} is not an item id"))?;
            // the symmetric order may differ from the order the caller gave
            let flipped = (to_ref.clone(), from.clone());
            view.links
                .find(&from, ty, &to_ref)
                .or_else(|| view.links.find(&flipped.0, ty, &flipped.1))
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

/// The index of the first record of `recs` that removes a link that is not
/// live: gone from `view` and not added earlier in the batch. Run under the
/// writer lock, so an unlink planned against a link another writer has
/// removed since is refused as a conflict, not written as nothing.
pub fn first_missing_unlink(view: &View, table: &LinkTable, recs: &[WriteRec]) -> Option<usize> {
    let mut lk = LkBatch::new(view);
    let mut scratch: Vec<(u64, Event)> = Vec::new();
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
            } => {
                let to_ref = match &extra.to_ext {
                    Some(t) => Ref::parse(t).ok(),
                    None => ref_of_id(*to),
                };
                if let Some(to_ref) = to_ref {
                    let _ = lk.add(&mut scratch, table, ref_of_id(*from), ty, to_ref, extra);
                }
            }
            WriteRec::Unlink { id, ty, to, lk: n } => {
                match lk.find_live(view, ref_of_id(*id), ty, *to, *n) {
                    Ok(Some(_)) => {
                        let _ = lk.remove(&mut scratch, view, ref_of_id(*id), ty, *to, *n);
                    }
                    Ok(None) => return Some(i),
                    // a malformed record: `events_for` reports it
                    Err(_) => {}
                }
            }
            _ => {}
        }
    }
    None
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
/// a loop between plan and commit. The commit runs this under the store lock
/// instead, over the records it is about to write. The link half is the pure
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
/// the before/after cardinality of each type). The commit runs this under
/// the writer lock, so a concurrent writer that closed a loop or filled a
/// limit since the plan is seen.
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
    // the link changes of the batch, in order, each tagged with its record
    let mut batch: Vec<Change<u64>> = Vec::new();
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
                    batch.push(Change::Add {
                        at: at.clone(),
                        from: *id,
                        ty: ty.clone(),
                        to: *to,
                    });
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
            } => {
                // a link to something that is not an item has no edge to loop
                if extra.to_ext.is_none() {
                    batch.push(Change::Add {
                        at,
                        from: *from,
                        ty: ty.clone(),
                        to: *to,
                    });
                }
            }
            WriteRec::Unlink { id, ty, to, lk } => {
                let (from, to) = match lk.and_then(|l| view.links.get(crate::ids::num_of(l))) {
                    Some(r) => match (id_of_ref(&r.from), id_of_ref(&r.to)) {
                        (Some(f), Some(t)) => (f, t),
                        _ => continue,
                    },
                    None => (*id, *to),
                };
                batch.push(Change::Remove {
                    at,
                    from,
                    ty: ty.clone(),
                    to,
                });
            }
            WriteRec::Patch { .. }
            | WriteRec::Close { .. }
            | WriteRec::Reopen { .. }
            | WriteRec::KindChange { .. }
            | WriteRec::Tag { .. }
            | WriteRec::Void { .. } => {}
        }
    }
    let live_out = |ty: &str, n: &u64| -> Vec<u64> {
        view.items
            .get(n)
            .map(|i| {
                i.links
                    .iter()
                    .filter(|l| l.ty == ty)
                    .map(|l| l.to)
                    .collect()
            })
            .unwrap_or_default()
    };
    let live_in = |ty: &str, n: &u64| -> Vec<u64> {
        view.inbound
            .get(n)
            .map(|s| s.iter().filter(|(t, _)| t == ty).map(|(_, f)| *f).collect())
            .unwrap_or_default()
    };
    let name = |n: &u64| crate::ids::display(*n);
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

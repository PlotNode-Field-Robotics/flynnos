//! Resolved write records: the effect of one step with every id real.
//!
//! The planner works with batch-local handles ([`crate::plan::Effect`]). A
//! [`WriteRec`] is the same effect after the ids are known, in a form that
//! serializes, so the shared write-safety engine can carry it as an opaque
//! effect record and the store can turn it into ledger events inside the
//! lock ([`events_for`]), where the `before` values are computed from the
//! live state.

use crate::model::{Event, FieldMap, Link, View};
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
    Link {
        from: u64,
        ty: String,
        to: u64,
    },
    Unlink {
        id: u64,
        ty: String,
        to: u64,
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
pub fn events_for(view: &View, recs: &[WriteRec]) -> Result<Vec<(u64, Event)>, String> {
    let mut evs: Vec<(u64, Event)> = Vec::new();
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
                        links: links
                            .iter()
                            .map(|(t, to)| Link {
                                ty: t.clone(),
                                to: *to,
                            })
                            .collect(),
                    },
                ));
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
            WriteRec::Link { from, ty, to } => {
                evs.push((
                    *from,
                    Event::LinkAdded {
                        link: Link {
                            ty: ty.clone(),
                            to: *to,
                        },
                    },
                ));
            }
            WriteRec::Unlink { id, ty, to } => {
                evs.push((
                    *id,
                    Event::LinkRemoved {
                        link: Link {
                            ty: ty.clone(),
                            to: *to,
                        },
                    },
                ));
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
/// instead, over the records it is about to write.
pub fn check_acyclic(
    schema: &dyn crate::schema::Schema,
    view: &View,
    recs: &[WriteRec],
) -> Result<(), CycleError> {
    use std::collections::BTreeSet;
    let mut parents: BTreeMap<u64, Option<u64>> = BTreeMap::new();
    let mut added: BTreeSet<(String, u64, u64)> = BTreeSet::new();
    let mut removed: BTreeSet<(String, u64, u64)> = BTreeSet::new();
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
    let edges = |added: &BTreeSet<(String, u64, u64)>,
                 removed: &BTreeSet<(String, u64, u64)>,
                 ty: &str,
                 n: u64| {
        let mut out: Vec<u64> = view
            .items
            .get(&n)
            .map(|i| {
                i.links
                    .iter()
                    .filter(|l| l.ty == ty && !removed.contains(&(ty.to_owned(), n, l.to)))
                    .map(|l| l.to)
                    .collect()
            })
            .unwrap_or_default();
        out.extend(
            added
                .iter()
                .filter(|(t, f, _)| t == ty && *f == n)
                .map(|(_, _, to)| *to),
        );
        out
    };
    let reaches = |added: &BTreeSet<(String, u64, u64)>,
                   removed: &BTreeSet<(String, u64, u64)>,
                   ty: &str,
                   from: u64,
                   target: u64| {
        let mut seen = BTreeSet::new();
        let mut stack = vec![from];
        while let Some(n) = stack.pop() {
            if n == target {
                return true;
            }
            if seen.insert(n) {
                stack.extend(edges(added, removed, ty, n));
            }
        }
        false
    };
    let acyclic = |ty: &str| schema.link_type(ty).is_some_and(|l| l.acyclic);
    for r in recs {
        match r {
            WriteRec::Create {
                id, parent, links, ..
            } => {
                if let Some(p) = parent
                    && ancestor_loop(&parents, *p, *id)
                {
                    return Err(CycleError {
                        item: *id,
                        edge: "parent".into(),
                    });
                }
                parents.insert(*id, *parent);
                for (ty, to) in links {
                    if acyclic(ty) && reaches(&added, &removed, ty, *to, *id) {
                        return Err(CycleError {
                            item: *id,
                            edge: ty.clone(),
                        });
                    }
                    added.insert((ty.clone(), *id, *to));
                }
            }
            WriteRec::Move { id, to } => {
                if let Some(p) = to
                    && ancestor_loop(&parents, *p, *id)
                {
                    return Err(CycleError {
                        item: *id,
                        edge: "parent".into(),
                    });
                }
                parents.insert(*id, *to);
            }
            WriteRec::Link { from, ty, to } => {
                if acyclic(ty) && (from == to || reaches(&added, &removed, ty, *to, *from)) {
                    return Err(CycleError {
                        item: *from,
                        edge: ty.clone(),
                    });
                }
                removed.remove(&(ty.clone(), *from, *to));
                added.insert((ty.clone(), *from, *to));
            }
            WriteRec::Unlink { id, ty, to } => {
                added.remove(&(ty.clone(), *id, *to));
                removed.insert((ty.clone(), *id, *to));
            }
            WriteRec::Patch { .. }
            | WriteRec::Close { .. }
            | WriteRec::Reopen { .. }
            | WriteRec::KindChange { .. }
            | WriteRec::Tag { .. }
            | WriteRec::Void { .. } => {}
        }
    }
    Ok(())
}

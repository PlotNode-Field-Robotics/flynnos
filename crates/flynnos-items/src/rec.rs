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
    /// A new item. Ids are assigned in creation order from the store's next
    /// free id; the record carries the id the caller was told.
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
                evs.push((
                    *id,
                    Event::Created {
                        kind: kind.clone(),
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

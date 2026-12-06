//! "Since you last looked" (spec 11.4) and the clash banner (spec 11.6).
//!
//! The seen marker lives in the service (a per-user setting, never in the
//! ticket). Flynn's own writes never count as unseen. A clash is someone
//! else writing a ticket Flynn is editing: a banner says who changed what
//! and why; on save the service re-plans a change that touches other fields,
//! and only a real overlap on a field Flynn is setting opens the three-way
//! choice. Nothing is overwritten silently.

use super::backend::{Op, Overlap};
use super::state::{Committed, FieldEdit, Last, Modal, OV_PREVIEW, State};
use crate::lens::LensOutcome;

pub(super) const OV_CLASH: &str = "tickets.clash";

fn msg(s: impl Into<String>) -> LensOutcome {
    LensOutcome::Message(s.into())
}

fn seq(v: Vec<LensOutcome>) -> LensOutcome {
    LensOutcome::Sequence(v)
}

/// What changed under an open editor, shown as its banner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ClashNote {
    pub by: String,
    pub at: String,
    pub version: u32,
    pub fields: Vec<String>,
    pub reason: Option<String>,
    /// The change touches a field this edit sets.
    pub same_field: bool,
}

/// The side-by-side choice (yours / theirs / original).
pub(super) struct ClashState {
    pub edit: Box<FieldEdit>,
    pub ops: Vec<Op>,
    pub overlap: Vec<Overlap>,
    pub head: u32,
    pub error: Option<String>,
}

impl ClashState {
    /// What Flynn was setting a field to (`—` when unsetting it).
    pub(super) fn mine(&self, field: &str) -> String {
        self.ops
            .iter()
            .find_map(|o| match o {
                Op::Update { set, unset, .. } => set
                    .iter()
                    .find(|(n, _)| n == field)
                    .map(|(_, v)| v.show())
                    .or_else(|| unset.iter().any(|n| n == field).then(|| "—".to_string())),
                _ => None,
            })
            .unwrap_or_else(|| "—".into())
    }
}

impl State {
    // ---- seen markers --------------------------------------------------------

    /// Marks the current ticket seen (`.`, and when it is opened).
    pub(super) fn mark_seen_current(&mut self) -> LensOutcome {
        let Some(id) = self.current_id().map(String::from) else {
            return msg("no ticket");
        };
        let v = self.rows.iter().find(|r| r.id == id).map_or(0, |r| r.v);
        let key = self.new_key();
        match self.backend.mark_seen(Some(&[(id.clone(), v)]), &key) {
            Ok(_) => {
                self.reload(Some(&id));
                msg(format!("{id} marked seen"))
            }
            Err(e) => {
                self.last = Last::Failed(e.to_string());
                msg(e.to_string())
            }
        }
    }

    /// Opening a ticket moves its marker; it says nothing.
    pub(super) fn see_current(&mut self) {
        let Some(id) = self.current_id().map(String::from) else {
            return;
        };
        let Some(v) = self
            .rows
            .iter()
            .find(|r| r.id == id && r.unseen > 0)
            .map(|r| r.v)
        else {
            return;
        };
        let key = self.new_key();
        if self
            .backend
            .mark_seen(Some(&[(id.clone(), v)]), &key)
            .is_ok()
        {
            self.reload(Some(&id));
        }
    }

    /// "Mark all seen": every ticket in the list (one batch).
    pub(super) fn mark_seen_listed(&mut self) -> LensOutcome {
        let news = self.rows.iter().filter(|r| r.unseen > 0).count();
        if news == 0 {
            return msg("nothing new since you looked");
        }
        // Only what is unseen, each at the version that was loaded: a change
        // made after the load stays unseen.
        let items: Vec<(String, u32)> = self
            .rows
            .iter()
            .filter(|r| r.unseen > 0)
            .map(|r| (r.id.clone(), r.v))
            .collect();
        let key = self.new_key();
        match self.backend.mark_seen(Some(&items), &key) {
            Ok(_) => {
                self.reload(None);
                let m = format!(
                    "{news} ticket{} marked seen",
                    if news == 1 { "" } else { "s" }
                );
                self.last = Last::Done(m.clone());
                msg(m)
            }
            Err(e) => {
                self.last = Last::Failed(e.to_string());
                msg(e.to_string())
            }
        }
    }

    // ---- clash -----------------------------------------------------------------

    /// While an editor is open, the poll looks at the ticket: when someone
    /// else wrote it the editor gets a banner and the detail refreshes in
    /// place (the editor keeps what Flynn typed).
    pub(super) fn probe_clash(&mut self) {
        let Modal::Edit(e) = &self.modal else {
            return;
        };
        if e.bulk.is_some() {
            return;
        }
        let (id, version) = (e.id.clone(), e.version);
        let mut wanted: Vec<String> = e.pending.iter().map(|(n, _)| n.clone()).collect();
        wanted.push(e.def.name.to_string());
        let Ok(t) = self.backend.get(&id) else {
            return;
        };
        if t.row.v == version {
            return;
        }
        let later: Vec<_> = t.changes.iter().filter(|c| c.version > version).collect();
        let mut fields: Vec<String> = Vec::new();
        let mut by: Vec<String> = Vec::new();
        for c in &later {
            for f in &c.fields {
                if !fields.contains(&f.field) {
                    fields.push(f.field.clone());
                }
            }
            if !by.contains(&c.agent) {
                by.push(c.agent.clone());
            }
        }
        let note = ClashNote {
            by: if by.is_empty() {
                "someone".into()
            } else {
                by.join(" and ")
            },
            at: later.last().and_then(|c| c.at.clone()).unwrap_or_default(),
            version: t.row.v,
            same_field: fields.iter().any(|f| wanted.contains(f)),
            reason: later.iter().rev().find_map(|c| c.reasons.first().cloned()),
            fields,
        };
        if let Modal::Edit(e) = &mut self.modal {
            e.clash = Some(note);
        }
        self.ticket = Some(t);
    }

    /// A save refused for a real overlap: opens the three-way choice.
    pub(super) fn open_clash(&mut self, ops: Vec<Op>) -> Option<LensOutcome> {
        let overlap = self.last_err.as_ref().map(|e| e.overlap.clone())?;
        if overlap.is_empty() || !matches!(&self.modal, Modal::Edit(e) if e.bulk.is_none()) {
            return None;
        }
        let Modal::Edit(edit) = std::mem::replace(&mut self.modal, Modal::None) else {
            return None;
        };
        let head = self.backend.get(&edit.id).map_or(edit.version, |t| t.row.v);
        self.modal = Modal::Clash(Box::new(ClashState {
            edit,
            ops,
            overlap,
            head,
            error: None,
        }));
        Some(seq(vec![
            LensOutcome::CloseOverlay,
            LensOutcome::OpenOverlay(OV_CLASH.into()),
        ]))
    }

    /// `1`: send Flynn's value on top of the head.
    pub(super) fn clash_keep_mine(&mut self) -> LensOutcome {
        let Modal::Clash(c) = std::mem::replace(&mut self.modal, Modal::None) else {
            return LensOutcome::None;
        };
        let mut c = *c;
        let head = c.head;
        let ops: Vec<Op> = c
            .ops
            .iter()
            .cloned()
            .map(|o| match o {
                Op::Update {
                    id,
                    set,
                    unset,
                    reason,
                    ..
                } => Op::Update {
                    id,
                    version: head,
                    set,
                    unset,
                    reason,
                },
                other => other,
            })
            .collect();
        match self.commit_with(ops, "edit", false) {
            Committed::Applied => seq(vec![LensOutcome::CloseOverlay, msg(self.status_text())]),
            Committed::Preview(plan) => {
                self.modal = Modal::Preview {
                    plan,
                    title: "edit".into(),
                };
                seq(vec![
                    LensOutcome::CloseOverlay,
                    LensOutcome::OpenOverlay(OV_PREVIEW.into()),
                ])
            }
            Committed::Failed(m) => {
                c.error = Some(m);
                self.modal = Modal::Clash(Box::new(c));
                LensOutcome::None
            }
        }
    }

    /// `2`: drop Flynn's value, keep the other writer's.
    pub(super) fn clash_take_theirs(&mut self) -> LensOutcome {
        let Modal::Clash(c) = std::mem::replace(&mut self.modal, Modal::None) else {
            return LensOutcome::None;
        };
        let by = c
            .overlap
            .first()
            .map_or("the other writer", |o| o.by.as_str());
        let m = format!("kept {by}'s change · nothing of yours was saved");
        self.last = Last::Done(m.clone());
        let id = c.edit.id.clone();
        self.reload(Some(&id));
        seq(vec![LensOutcome::CloseOverlay, msg(m)])
    }

    /// `e`: back to the editor, now on the head.
    pub(super) fn clash_edit_again(&mut self) -> LensOutcome {
        let Modal::Clash(c) = std::mem::replace(&mut self.modal, Modal::None) else {
            return LensOutcome::None;
        };
        let mut edit = c.edit;
        edit.version = c.head;
        edit.clash = None;
        edit.error = None;
        self.modal = Modal::Edit(edit);
        seq(vec![
            LensOutcome::CloseOverlay,
            LensOutcome::OpenOverlay(super::state::OV_EDIT.into()),
        ])
    }
}

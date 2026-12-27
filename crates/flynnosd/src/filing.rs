//! Which project a checkpoint or an open loop belongs to when it names none
//! (FT-1677). One rule, used when the daemon writes a checkpoint and when
//! Loops reads old ones; no record is ever rewritten.
//!
//! An item's project: the project it is or sits under (step, stage, project);
//! else the project whose steps track it or one of its parents; else the
//! project named after its category's area (area `garden`, or that area's
//! label, and an open project called "Garden", case apart; a name two projects
//! share points nowhere).
//!
//! A checkpoint takes the project of the items it names; naming none that
//! says anything, of the items its session wrote. More than half of those
//! with a project or a category must agree, else it stays with no project.

use crate::portal_find::{HIDDEN_KINDS, Labels, plain_str};
use crate::portal_loops::{parse_ref, project_of};
use flynnos_items::model::{ItemState, View};
use flynnos_items::schema::Schema;
use flynnos_mcp::overview;
use flynnos_records::kinds::{CHECKPOINT, HANDOFF, OPEN_LOOP, STATUS_UPDATE};
use flynnos_tickets::kinds::{UNSORTED, parent_code};
use serde_json::Value;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

/// The checkpoint lists whose lines start with an item's id.
const LISTS: [&str; 5] = ["done", "decided", "next", "blocked", "loops"];

/// What each session wrote: (ledger position, item).
type Sessions = BTreeMap<String, Vec<(u64, u64)>>;

pub(crate) struct Filing<'a> {
    v: &'a View,
    schema: &'a dyn Schema,
    tracked: BTreeMap<u64, u64>,
    /// lower-case project name -> project, `None` when two share it
    named: BTreeMap<String, Option<u64>>,
    labels: Labels,
    sessions: OnceCell<Sessions>,
}

impl<'a> Filing<'a> {
    pub(crate) fn new(v: &'a View, schema: &'a dyn Schema) -> Filing<'a> {
        let mut named: BTreeMap<String, Option<u64>> = BTreeMap::new();
        for p in overview::open_projects(v).filter(|p| !p.voided) {
            let name = schema.kind(&p.kind).and_then(|s| plain_str(s, p, "name"));
            if let Some(name) = name {
                named
                    .entry(name.trim().to_lowercase())
                    .and_modify(|e| *e = None)
                    .or_insert(Some(p.id));
            }
        }
        Filing {
            v,
            schema,
            tracked: overview::project_of(v),
            named,
            labels: Labels::of(v, schema),
            sessions: OnceCell::new(),
        }
    }

    /// `None`: the item says nothing about a project. `Some(None)`: it has a
    /// category, and no project goes by that area's name.
    fn vote(&self, id: u64) -> Option<Option<u64>> {
        let it = self
            .v
            .items
            .get(&id)
            .filter(|it| !it.voided && !HIDDEN_KINDS.contains(&it.kind.as_str()))?;
        if let Some(p) = project_of(self.v, id).or_else(|| self.tracked.get(&id).copied()) {
            return Some(Some(p));
        }
        // not sorted yet is not "about something else"
        let code =
            plain_str(self.schema.kind(&it.kind)?, it, "category").filter(|c| *c != UNSORTED)?;
        let area = parent_code(code).unwrap_or(code);
        let by = |name: &str| self.named.get(&name.to_lowercase()).copied().flatten();
        Some(by(area).or_else(|| self.labels.get(area).and_then(by)))
    }

    /// The project of one item, if the rule can tell.
    pub(crate) fn item(&self, id: u64) -> Option<u64> {
        self.vote(id).flatten()
    }

    /// `None` when none of `ids` says anything; else the project more than
    /// half of those that do agree on.
    fn agreed(&self, ids: &BTreeSet<u64>) -> Option<Option<u64>> {
        let mut voters = 0usize;
        let mut count: BTreeMap<u64, usize> = BTreeMap::new();
        for vote in ids.iter().filter_map(|id| self.vote(*id)) {
            voters += 1;
            if let Some(p) = vote {
                *count.entry(p).or_default() += 1;
            }
        }
        (voters > 0).then(|| {
            count
                .into_iter()
                .find(|(_, n)| n * 2 > voters)
                .map(|(p, _)| p)
        })
    }

    fn sessions(&self) -> &Sessions {
        self.sessions.get_or_init(|| {
            let mut out = Sessions::new();
            let work = |k: &str| ![CHECKPOINT, HANDOFF, STATUS_UPDATE, "reading"].contains(&k);
            for (n, it) in self.v.items.iter().filter(|(_, it)| work(&it.kind)) {
                for h in &it.history {
                    out.entry(h.meta.session.clone())
                        .or_default()
                        .push((h.seq, *n));
                }
                for c in self.v.comments.get(n).into_iter().flatten() {
                    out.entry(c.meta.session.clone())
                        .or_default()
                        .push((c.seq, *n));
                }
            }
            out
        })
    }

    /// The project of a checkpoint that names `lines` and covers what
    /// `session` wrote from position `from` to `to`.
    pub(crate) fn file<'l>(
        &self,
        lines: impl Iterator<Item = &'l str>,
        session: &str,
        from: u64,
        to: u64,
    ) -> Option<u64> {
        let named: BTreeSet<u64> = lines
            .filter_map(|l| parse_ref(l.split_whitespace().next()?))
            // a loop speaks through the item it is about
            .filter_map(|id| match self.v.items.get(&id) {
                Some(it) if it.kind == OPEN_LOOP => it
                    .fields
                    .get("item")
                    .and_then(Value::as_str)
                    .and_then(parse_ref),
                _ => Some(id),
            })
            .collect();
        if let Some(found) = self.agreed(&named) {
            return found;
        }
        let wrote: BTreeSet<u64> = self
            .sessions()
            .get(session)
            .into_iter()
            .flatten()
            .filter(|(seq, _)| (from..=to).contains(seq))
            .map(|(_, id)| *id)
            .collect();
        self.agreed(&wrote).flatten()
    }

    /// [`Filing::file`] for a stored checkpoint.
    pub(crate) fn checkpoint(&self, it: &ItemState) -> Option<u64> {
        let text = |f: &str| it.fields.get(f).and_then(Value::as_str);
        let num = |f: &str| it.fields.get(f).and_then(Value::as_u64);
        let lines = LISTS
            .iter()
            .filter_map(|f| it.fields.get(*f)?.as_array())
            .flatten()
            .filter_map(Value::as_str);
        let session = text("session").unwrap_or(&it.created.session);
        // one written by hand covers the session up to when it was written
        let to = num("to_m").unwrap_or_else(|| it.history.first().map_or(0, |h| h.seq));
        self.file(lines, session, num("from_m").unwrap_or(0), to)
    }
}

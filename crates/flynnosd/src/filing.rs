//! Which project a checkpoint or an open loop belongs to when it names none
//! (FT-1677). One rule, used when the daemon writes a checkpoint and when
//! Loops reads old ones; no record is ever rewritten.
//!
//! An item's project: the project it is or sits under (step, stage, project);
//! else the project whose steps track it or one of its parents; else the
//! project named after its category's area (area `garden`, or that area's
//! label, and a project called "Garden", case apart). An open loop goes by
//! the item it is about. New writes match open projects only; reading old
//! records also matches a closed one, when no open project has the name. A
//! name two such projects share points nowhere.
//!
//! A checkpoint takes the project of more than half of ALL the items it names
//! and its session wrote, those with no known project counted too; else it
//! stays with no project.

use crate::portal_find::{HIDDEN_KINDS, Labels, plain_str};
use crate::portal_loops::{parse_ref, project_of};
use flynnos_items::model::{ItemState, View};
use flynnos_items::schema::Schema;
use flynnos_mcp::overview;
use flynnos_records::kinds::{CHECKPOINT, HANDOFF, OPEN_LOOP, STATUS_UPDATE};
use flynnos_tickets::kinds::parent_code;
use serde_json::Value;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

/// The checkpoint lists whose lines start with an item's id.
const LISTS: [&str; 5] = ["done", "decided", "next", "blocked", "loops"];

/// What each session wrote: (ledger position, item).
type Sessions = BTreeMap<String, Vec<(u64, u64)>>;

/// Project names in lower case; `None` for one that two share.
fn names<'v>(
    schema: &dyn Schema,
    projects: impl Iterator<Item = &'v ItemState>,
) -> BTreeMap<String, Option<u64>> {
    let mut out: BTreeMap<String, Option<u64>> = BTreeMap::new();
    for p in projects.filter(|p| !p.voided) {
        if let Some(name) = schema.kind(&p.kind).and_then(|s| plain_str(s, p, "name")) {
            out.entry(name.trim().to_lowercase())
                .and_modify(|e| *e = None)
                .or_insert(Some(p.id));
        }
    }
    out
}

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
    /// For a record being written now: only an open project takes it by name.
    pub(crate) fn writing(v: &'a View, schema: &'a dyn Schema) -> Filing<'a> {
        Filing {
            v,
            schema,
            tracked: overview::project_of(v),
            named: names(schema, overview::open_projects(v)),
            labels: Labels::of(v, schema),
            sessions: OnceCell::new(),
        }
    }

    /// For showing old records: closing a project does not unfile them.
    pub(crate) fn reading(v: &'a View, schema: &'a dyn Schema) -> Filing<'a> {
        let mut filing = Self::writing(v, schema);
        let closed = v
            .items
            .values()
            .filter(|p| p.kind == "project" && p.closed.is_some());
        for (name, p) in names(schema, closed) {
            filing.named.entry(name).or_insert(p);
        }
        filing
    }

    /// The item, when it is live and may be shown.
    fn live(&self, id: u64) -> Option<&ItemState> {
        self.v
            .items
            .get(&id)
            .filter(|it| !it.voided && !HIDDEN_KINDS.contains(&it.kind.as_str()))
    }

    /// The project of one item, if the rule can tell.
    pub(crate) fn item(&self, id: u64) -> Option<u64> {
        let mut it = self.live(id)?;
        // a loop speaks through the item it is about
        if it.kind == OPEN_LOOP
            && let Some(about) = it.fields.get("item").and_then(Value::as_str)
        {
            it = self.live(parse_ref(about)?)?;
        }
        if let Some(p) = project_of(self.v, it.id).or_else(|| self.tracked.get(&it.id).copied()) {
            return Some(p);
        }
        let code = plain_str(self.schema.kind(&it.kind)?, it, "category")?;
        let area = parent_code(code).unwrap_or(code);
        let by = |name: &str| self.named.get(&name.to_lowercase()).copied().flatten();
        by(area).or_else(|| self.labels.get(area).and_then(by))
    }

    /// The project more than half of `ids` belong to; one with no known
    /// project counts against.
    fn agreed(&self, ids: &BTreeSet<u64>) -> Option<u64> {
        let mut total = 0usize;
        let mut count: BTreeMap<u64, usize> = BTreeMap::new();
        for id in ids.iter().filter(|id| self.live(**id).is_some()) {
            total += 1;
            if let Some(p) = self.item(*id) {
                *count.entry(p).or_default() += 1;
            }
        }
        count
            .into_iter()
            .find(|(_, n)| n * 2 > total)
            .map(|(p, _)| p)
    }

    fn sessions(&self) -> &Sessions {
        self.sessions.get_or_init(|| {
            let mut out = Sessions::new();
            // a summary of the work is not work itself
            let work = |k: &str| ![CHECKPOINT, HANDOFF, STATUS_UPDATE].contains(&k);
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
        let mut all: BTreeSet<u64> = lines
            .filter_map(|l| parse_ref(l.split_whitespace().next()?))
            .collect();
        all.extend(
            self.sessions()
                .get(session)
                .into_iter()
                .flatten()
                .filter(|(seq, _)| (from..=to).contains(seq))
                .map(|(_, id)| *id),
        );
        self.agreed(&all)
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

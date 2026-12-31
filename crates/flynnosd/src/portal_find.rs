//! What the Portal's find and capture routes need from the store (stage 4).
//!
//! * [`StoreIndex`]: the compact item index behind `GET /api/v1/index`, read
//!   from the item store's read model. It is an allowlist: a row is built
//!   from the id, the kind, one title field, `status`, `tags`, the last
//!   change time and the version, the category, priority and parent, the
//!   category's display labels (from the category records), the ticket lane
//!   and a `needs_you` flag (FT-654), the `due`, `start` and `planned` dates
//!   (FT-674), the ids of its open blockers (FT-691), and from nothing else.
//!   A field the kind marks sensitive is never the title, the status or a tag,
//!   and a kind the schema does not know gets no field at all.
//! * [`refusal_reply`]: how a refused plan reaches the page. A stale
//!   `expected_version` is 409 `conflict` with the current state (what the
//!   offline queue shows as "conflict"), not a general 422.
//!
//! The position the index speaks in is the ledger position plus one (0 for an
//! empty ledger), so "changed after position P" is exact even for the record
//! at ledger seq 0.

use flynnos_items::model::{ItemState, View};
use flynnos_items::plan::Refused;
use flynnos_items::schema::{KindSpec, is_sensitive};
use flynnos_items::store::ItemReader;
use flynnos_mcp::recall::mask_hidden_ids as mask;
use flynnos_mcp::waiting::on_flynn_any_day;
use flynnos_portal_api::{CommandReply, IndexPage, IndexQuery, IndexRow, ItemIndex, StatusCode};
use flynnos_tickets::computed::lane_of;
use flynnos_tickets::kinds::is_ticket;
use flynnos_tickets::kinds::{CATEGORY_KIND, parent_code};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;

/// The title fields, in the order tried (the MCP tools use the same three).
pub(crate) const TITLE_FIELDS: [&str; 3] = ["title", "subject", "name"];
const MAX_TITLE_CHARS: usize = 200;
const MAX_TAGS: usize = 16;
const MAX_TAG_CHARS: usize = 40;
/// The longest category and priority an index row carries.
const MAX_CATEGORY_CHARS: usize = 81;
const MAX_PRIORITY_CHARS: usize = 16;
/// The longest date (`due`, `start`, `planned`) an index row carries: a day
/// (`2026-12-08`) or a day and time as stored.
const MAX_DATE_CHARS: usize = 40;
/// The most blockers an index row names; the rest are only counted.
const MAX_BLOCKERS: usize = 16;
/// The longest category label an index row carries.
const MAX_LABEL_CHARS: usize = 80;
/// Kinds that never go into the browser index. People records are the
/// strictest privacy class (RL-53), and the index is cached in the browser, so
/// the default is out until Flynn decides otherwise (FT-456). Marks (FT-715)
/// are his highlights and notes on GEM pages: they are read through
/// `GET /api/v1/marks` and are no part of any list, search or count. Not a
/// setting: a change is a code change with a decision behind it.
pub const HIDDEN_KINDS: [&str; 2] = ["person", "mark"];

/// The item index over the store's read model.
pub struct StoreIndex<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
    /// Random per start: a restore needs a restart, so every restore (and
    /// every deploy) makes the browsers' markers void and they list again.
    boot: String,
}

impl<S: disc::Store> StoreIndex<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>) -> Self {
        let mut b = [0u8; 4];
        flynnos_items::store::Rng::fill(&flynnos_items::store::OsRng, &mut b);
        Self::with_boot(reader, b)
    }

    /// With a chosen boot id (tests).
    pub fn with_boot(reader: ItemReader<S>, boot: [u8; 4]) -> Self {
        StoreIndex {
            reader,
            boot: boot.iter().map(|b| format!("{b:02x}")).collect(),
        }
    }
}

/// A short fingerprint of everything in the model that decides what a row
/// holds: per kind, whether each field the index reads is absent, plain or
/// sensitive, and the hidden kinds. A schema change that marks a field
/// sensitive (or anything else the rows depend on) changes it.
pub fn model_fingerprint(schema: &dyn flynnos_items::Schema) -> String {
    let mut t = format!(
        "index/7|{}|hidden:{}",
        schema.name(),
        HIDDEN_KINDS.join(",")
    );
    // rows cached before hidden ids were masked are listed again
    t.push_str("|masked|no-ignored");
    for k in schema.kinds() {
        t.push_str(&format!("|{}", k.name));
        for f in TITLE_FIELDS.iter().chain(&[
            "status",
            "tags",
            "category",
            "priority",
            "waiting_on",
            "code",
            "label",
            "due",
            "start",
            "planned",
            "confirm",
        ]) {
            let c = match k.field(f) {
                None => '-',
                Some(f) if is_sensitive(&f.ty) => 's',
                Some(_) => 'p',
            };
            t.push_str(&format!(",{f}:{c}"));
        }
    }
    flynnos_items::canon::sha256_hex(t.as_bytes())[..8].to_string()
}

/// A text field of `it` that the kind does not mark sensitive.
pub(crate) fn plain_str<'a>(spec: &KindSpec, it: &'a ItemState, name: &str) -> Option<&'a str> {
    if spec.field(name).is_some_and(|f| is_sensitive(&f.ty)) {
        return None;
    }
    it.fields.get(name)?.as_str()
}

pub(crate) fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// The ledger position an item last changed at, plus one.
fn changed_at(it: &ItemState) -> u64 {
    it.history.last().map_or(0, |h| h.seq + 1)
}

/// The longest writer's name a row carries.
const MAX_CREATOR_CHARS: usize = 64;

/// Who made the item, as the item page names it: the writer of its first write.
fn creator(it: &ItemState) -> &str {
    it.history
        .first()
        .map_or(&it.created, |h| &h.meta)
        .agent
        .as_str()
}

/// The row for an item that is gone: its id and nothing else.
fn gone_row(n: u64) -> IndexRow {
    IndexRow {
        n,
        id: flynnos_items::ids::display(n),
        gone: true,
        kind: None,
        title: None,
        status: None,
        tags: Vec::new(),
        updated: None,
        v: None,
        category: None,
        priority: None,
        parent: None,
        category_label: None,
        area_label: None,
        lane: None,
        needs_you: false,
        due: None,
        start: None,
        planned: None,
        blocked_by: Vec::new(),
        other_blockers: 0,
        unconfirmed: false,
        created_by: None,
    }
}

/// An asset set aside as ignored is left out of the copy, as it is out of the
/// search (FT-2011).
fn ignored(spec: Option<&KindSpec>, it: &ItemState) -> bool {
    it.kind == flynnos_assets::kinds::ASSET
        && spec.is_some_and(|s| plain_str(s, it, "confirm") == Some("ignored"))
}

/// One index row for an item, by the allowlist. `spec` is the item's kind in
/// the schema; without it only the id and the kind are given.
pub fn row_of(spec: Option<&KindSpec>, n: u64, it: &ItemState) -> IndexRow {
    // an ignored one is `gone` too, so a copy that has it drops it
    if it.voided || ignored(spec, it) {
        return gone_row(n);
    }
    let id = flynnos_items::ids::display(n);
    let mut row = IndexRow {
        n,
        id,
        gone: false,
        kind: Some(it.kind.clone()),
        title: None,
        status: None,
        tags: Vec::new(),
        updated: Some(it.updated.t),
        v: Some(flynnos_items::engine::version_token(it.version)),
        category: None,
        priority: None,
        parent: it.parent.map(flynnos_items::ids::display),
        category_label: None,
        area_label: None,
        lane: None,
        needs_you: false,
        due: None,
        start: None,
        planned: None,
        blocked_by: Vec::new(),
        other_blockers: 0,
        unconfirmed: false,
        created_by: Some(clip(creator(it), MAX_CREATOR_CHARS)),
    };
    let Some(spec) = spec else { return row };
    row.category = plain_str(spec, it, "category").map(|s| clip(s, MAX_CATEGORY_CHARS));
    row.priority = plain_str(spec, it, "priority").map(|s| clip(s, MAX_PRIORITY_CHARS));
    row.title = TITLE_FIELDS
        .iter()
        .find_map(|f| plain_str(spec, it, f))
        .map(|t| clip(&mask(t), MAX_TITLE_CHARS));
    row.status = plain_str(spec, it, "status").map(|s| clip(s, MAX_TAG_CHARS));
    let date = |f: &str| plain_str(spec, it, f).map(|s| clip(s, MAX_DATE_CHARS));
    // absent means unconfirmed, as @places reads it
    row.unconfirmed = it.kind == flynnos_assets::kinds::ASSET
        && spec.field("confirm").is_some_and(|f| !is_sensitive(&f.ty))
        && plain_str(spec, it, "confirm") != Some("confirmed");
    row.due = date("due");
    row.start = date("start");
    row.planned = date("planned");
    if !spec.field("tags").is_some_and(|f| is_sensitive(&f.ty))
        && let Some(Value::Array(tags)) = it.fields.get("tags")
    {
        row.tags = tags
            .iter()
            .filter_map(Value::as_str)
            // a tag that is a hidden record's id is not sent at all
            .filter(|t| mask(t) == *t)
            .take(MAX_TAGS)
            .map(|t| clip(t, MAX_TAG_CHARS))
            .collect();
    }
    row
}

#[cfg(test)]
thread_local! {
    /// How often this thread built [`Labels`] (a walk of every item).
    pub(crate) static LABELS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The display labels of the category records, by code. Built once per read
/// from the read model; a code or label the category kind marks sensitive is
/// left out, and an archived record never shadows a live one. A hidden
/// (archived) category keeps its label here, so a ticket still in it reads
/// right; [`Labels::live`] is what a picker may offer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Labels {
    all: BTreeMap<String, String>,
    /// The codes whose own record is not archived.
    unarchived: BTreeSet<String>,
}

impl Labels {
    pub fn of(v: &View, schema: &dyn flynnos_items::Schema) -> Self {
        #[cfg(test)]
        LABELS_BUILT.with(|n| n.set(n.get() + 1));
        let mut l = Labels::default();
        let Some(spec) = schema.kind(CATEGORY_KIND) else {
            return l;
        };
        if HIDDEN_KINDS.contains(&CATEGORY_KIND) {
            return l;
        }
        for it in v
            .items
            .values()
            .filter(|i| i.kind == CATEGORY_KIND && !i.voided)
        {
            let (Some(code), Some(label)) =
                (plain_str(spec, it, "code"), plain_str(spec, it, "label"))
            else {
                continue;
            };
            let archived = it.fields.get("archived").and_then(Value::as_bool) == Some(true);
            if archived && l.all.contains_key(code) {
                continue;
            }
            if !archived {
                l.unarchived.insert(code.to_owned());
            }
            l.all.insert(code.to_owned(), clip(label, MAX_LABEL_CHARS));
        }
        l
    }

    /// Not hidden: its record is not archived, and neither is its area's.
    pub fn is_live(&self, code: &str) -> bool {
        self.unarchived.contains(code)
            && parent_code(code).is_none_or(|a| self.unarchived.contains(a))
    }

    /// Every code that is not hidden, with its label.
    pub fn live(&self) -> BTreeMap<&str, &str> {
        self.all
            .iter()
            .filter(|(c, _)| self.is_live(c))
            .map(|(c, l)| (c.as_str(), l.as_str()))
            .collect()
    }

    /// The label of `code`, hidden or not, if a category record has one.
    pub fn get(&self, code: &str) -> Option<&str> {
        self.all.get(code).map(String::as_str)
    }
}

/// [`row_of`] inside a read model: a parent of a hidden kind is not named
/// either (its id alone would say such a record exists). The read model also
/// gives the category labels, the lane and `needs_you` (FT-654), each only
/// from fields the kind does not mark sensitive, and what blocks it (FT-691).
pub fn row_in(
    v: &View,
    spec: Option<&KindSpec>,
    labels: &Labels,
    n: u64,
    it: &ItemState,
) -> IndexRow {
    let mut row = row_of(spec, n, it);
    if it
        .parent
        .and_then(|p| v.items.get(&p))
        .is_none_or(|p| HIDDEN_KINDS.contains(&p.kind.as_str()))
    {
        row.parent = None;
    }
    let Some(spec) = spec.filter(|_| !row.gone) else {
        return row;
    };
    if let Some(code) = plain_str(spec, it, "category") {
        row.category_label = labels.get(code).map(str::to_owned);
        row.area_label = parent_code(code)
            .and_then(|a| labels.get(a))
            .map(str::to_owned);
    }
    let plain = |f: &str| spec.field(f).is_none_or(|f| !is_sensitive(&f.ty));
    if plain("status") && plain("waiting_on") {
        row.lane = lane_of(v, it).map(str::to_owned);
        // only an open ticket in the needs_flynn lane: a closed one that still
        // says waiting_on = owner does not need him
        row.needs_you = row.lane.as_deref() == Some("needs_flynn")
            && plain_str(spec, it, "waiting_on")
                .is_some_and(flynnos_tickets::computed::names_owner);
    }
    let (named, other) = blockers_of(v, spec, n, it);
    row.blocked_by = named.into_iter().map(flynnos_items::ids::display).collect();
    row.other_blockers = other;
    row
}

/// The open blockers of ticket `n`: those that may be named (at most
/// [`MAX_BLOCKERS`]) and how many more there are. One of a hidden kind is only
/// counted, as on the Work screen. Empty for a finished ticket, whatever still
/// links to it, and, like the lane, for a kind that keeps its status secret.
pub(crate) fn blockers_of(v: &View, spec: &KindSpec, n: u64, it: &ItemState) -> (Vec<u64>, usize) {
    let secret = spec.field("status").is_some_and(|f| is_sensitive(&f.ty));
    if secret || lane_of(v, it).is_none_or(|l| l == "done") {
        return (Vec::new(), 0);
    }
    let all = v.open_blockers(n);
    let named: Vec<u64> = all
        .iter()
        .copied()
        .filter(|b| {
            v.items
                .get(b)
                .is_some_and(|b| !HIDDEN_KINDS.contains(&b.kind.as_str()))
        })
        .take(MAX_BLOCKERS)
        .collect();
    let other = all.len() - named.len();
    (named, other)
}

/// Say a ticket needs him when the one list does: a typed wait or an unasked
/// question changes no lane.
pub(crate) fn mark_waiting(row: &mut IndexRow, on: &BTreeSet<u64>, n: u64, it: &ItemState) {
    row.needs_you |= !row.gone && is_ticket(&it.kind) && on.contains(&n);
}

/// What a delta after `since` must also bring though the item itself did not
/// change: tickets whose lane may have moved because a `blocks` link into
/// them was added or removed, or a blocker of theirs changed; tickets claimed,
/// released or commented on, which can start or end a wait on him; and the codes
/// of category records that changed (their tickets' labels may have).
/// Only the record's current code is known, so tickets still filed under a
/// renamed code are not re-sent until the next full sync (rare; accepted).
fn touched_since(v: &View, since: u64) -> (BTreeSet<u64>, BTreeSet<String>) {
    let mut ids = BTreeSet::new();
    for rec in v.links.records().filter(|r| r.ty == "blocks") {
        let moved = rec.seq + 1 > since || rec.removed.as_ref().is_some_and(|r| r.seq + 1 > since);
        if moved && let Some(to) = flynnos_items::model::id_of_ref(&rec.to) {
            ids.insert(to);
        }
    }
    for c in v.claims.values() {
        if c.seq + 1 > since || c.ended.as_ref().is_some_and(|e| e.seq + 1 > since) {
            ids.extend(c.items.keys());
        }
    }
    for (id, talk) in &v.comments {
        if talk.iter().any(|c| c.seq + 1 > since) {
            ids.insert(*id);
        }
    }
    let mut codes = BTreeSet::new();
    for it in v.items.values().filter(|i| changed_at(i) > since) {
        ids.extend(it.links.iter().filter(|l| l.ty == "blocks").map(|l| l.to));
        if it.kind == CATEGORY_KIND
            && let Some(code) = it.fields.get("code").and_then(Value::as_str)
        {
            codes.insert(code.to_owned());
        }
    }
    (ids, codes)
}

/// Is `it` in a category (or the area of one) named in `codes`?
fn in_codes(it: &ItemState, codes: &BTreeSet<String>) -> bool {
    it.fields
        .get("category")
        .and_then(Value::as_str)
        .is_some_and(|c| codes.contains(c) || parent_code(c).is_some_and(|a| codes.contains(a)))
}

impl<S: disc::Store + Send + Sync + 'static> ItemIndex for StoreIndex<S>
where
    S::Error: std::fmt::Debug,
{
    fn head(&self) -> u64 {
        self.reader
            .read(|v, _| if v.any_entry { v.last_seq + 1 } else { 0 })
    }

    fn epoch(&self) -> String {
        format!(
            "{}{}",
            self.boot,
            model_fingerprint(&**self.reader.schema())
        )
    }

    fn page(&self, q: &IndexQuery) -> IndexPage {
        let schema = self.reader.schema().clone();
        self.reader.read(|v, now| {
            let head = if v.any_entry { v.last_seq + 1 } else { 0 };
            let reset = q.since.is_some_and(|s| s > head);
            let since = if reset { None } else { q.since };
            let from = q.after.map_or(Bound::Unbounded, Bound::Excluded);
            let labels = Labels::of(v, &*schema);
            let (touched, relabeled) = since.map(|s| touched_since(v, s)).unwrap_or_default();
            // put off or not: the web reads the row's `start` against today
            let on: BTreeSet<u64> = on_flynn_any_day(v, &*schema, now).into_iter().collect();
            let mut rows = Vec::new();
            let mut more = false;
            for (n, it) in v.items.range((from, Bound::Unbounded)) {
                // never listed, and no row of any kind for them, not even a
                // `gone` one (that would still name the record)
                if HIDDEN_KINDS.contains(&it.kind.as_str()) {
                    continue;
                }
                let wanted = match since {
                    Some(s) => {
                        changed_at(it) > s
                            || (!it.voided && (touched.contains(n) || in_codes(it, &relabeled)))
                    }
                    None => !it.voided && !ignored(schema.kind(&it.kind), it),
                };
                if !wanted {
                    continue;
                }
                if rows.len() == q.limit {
                    more = true;
                    break;
                }
                let mut row = row_in(v, schema.kind(&it.kind), &labels, *n, it);
                mark_waiting(&mut row, &on, *n, it);
                rows.push(row);
            }
            IndexPage {
                head,
                rows,
                more,
                reset,
            }
        })
    }
}

/// The page's answer to a refused plan. A conflict (a stale
/// `expected_version`) is 409 and carries what the page needs to recover:
/// each conflicting item with the version sent, the version now, who changed
/// it and which fields. Anything else keeps `status`.
pub fn refusal_reply(status: StatusCode, r: &Refused) -> CommandReply {
    let problems: Vec<Value> = r.problems.iter().map(|p| p.to_json()).collect();
    if r.lead == Some("conflict") {
        let conflicts: Vec<Value> = r
            .conflicts
            .iter()
            .map(|c| {
                json!({
                    "id": flynnos_items::ids::display(c.id),
                    "path": c.path,
                    "expected": flynnos_items::engine::version_token(c.expected),
                    "current": flynnos_items::engine::version_token(c.current),
                    "changed_by": c.changed_by,
                    "changed": c.changed,
                    "wanted": c.wanted,
                    "overlap": c.overlap,
                })
            })
            .collect();
        return CommandReply {
            status: StatusCode::CONFLICT,
            body: json!({
                "error": "conflict",
                "message": "it changed since you read it; nothing was written",
                "problems": problems,
                "conflicts": conflicts,
            }),
        };
    }
    CommandReply {
        status,
        body: json!({
            "error": r.lead.or_else(|| r.problems.first().map(|p| p.code)).unwrap_or("invalid_argument"),
            "message": format!("{} problem(s); nothing was written", r.problems.len()),
            "problems": problems,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_items::model::{Event, HistEntry, Meta};
    use flynnos_items::plan::Conflict;
    use flynnos_items::schema::{FieldSpec, FieldType, Problem};
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_items::{Schema, TestSchema};
    use flynnos_tron::{Plugins, Principal, Tron, TronConfig};
    use std::sync::Arc;

    fn meta(t: i64) -> Meta {
        Meta {
            rc: 1,
            t,
            agent: "flynn".into(),
            session: "s".into(),
            wv: 0,
        }
    }

    fn item(kind: &str, fields: Value, voided: bool) -> ItemState {
        ItemState {
            id: 0,
            kind: kind.into(),
            fields: fields.as_object().unwrap().clone(),
            parent: None,
            links: Vec::new(),
            closed: None,
            voided,
            version: 3,
            created: meta(10),
            updated: meta(20),
            history: Vec::new(),
        }
    }

    fn spec() -> KindSpec {
        KindSpec {
            name: "note".into(),
            prefix: "FT".into(),
            parent_kinds: vec![],
            fields: vec![
                FieldSpec::new("title", FieldType::Text { max: 200 }, true, "title"),
                FieldSpec::new(
                    "secret",
                    FieldType::Sensitive(Box::new(FieldType::Text { max: 200 })),
                    false,
                    "a secret",
                ),
                FieldSpec::new(
                    "name",
                    FieldType::Sensitive(Box::new(FieldType::Text { max: 200 })),
                    false,
                    "a sensitive name",
                ),
                FieldSpec::new("body", FieldType::Text { max: 4000 }, false, "text"),
            ],
        }
    }

    #[test]
    fn a_row_is_built_from_the_allowlist_only() {
        let it = item(
            "note",
            json!({"title": "generator oil", "secret": "hunter2-synthetic",
                   "body": "long text", "tags": ["home"]}),
            false,
        );
        let row = row_of(Some(&spec()), 5, &it);
        let v = serde_json::to_value(&row).unwrap();
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        for k in &keys {
            assert!(
                [
                    "id",
                    "kind",
                    "title",
                    "status",
                    "tags",
                    "updated",
                    "v",
                    "category",
                    "priority",
                    "parent",
                    "category_label",
                    "area_label",
                    "lane",
                    "needs_you",
                    "due",
                    "start",
                    "planned",
                    "blocked_by",
                    "other_blockers",
                    "created_by"
                ]
                .contains(k),
                "{k}"
            );
        }
        let text = v.to_string();
        assert!(!text.contains("hunter2") && !text.contains("long text"));
        assert_eq!(v["title"], "generator oil");
        assert_eq!(v["v"], "v:3");
        assert_eq!(v["updated"], 20);
    }

    #[test]
    fn a_row_carries_category_priority_and_the_parent_for_grouping() {
        let mut s = spec();
        s.fields.push(FieldSpec::new(
            "category",
            FieldType::Text { max: 40 },
            false,
            "category",
        ));
        s.fields.push(FieldSpec::new(
            "priority",
            FieldType::Text { max: 40 },
            false,
            "priority",
        ));
        let epic = flynnos_items::ids::make_id("FT", 540).unwrap();
        let mut it = item(
            "note",
            json!({"title": "synthetic ticket", "category": "flynnos", "priority": "high"}),
            false,
        );
        it.parent = Some(epic);
        let mut v = flynnos_items::model::View::default();
        v.items
            .insert(epic, item("note", json!({"title": "an epic"}), false));
        let row = row_in(&v, Some(&s), &Labels::default(), 5, &it);
        let j = serde_json::to_value(&row).unwrap();
        assert_eq!(j["category"], "flynnos");
        assert_eq!(j["priority"], "high");
        assert_eq!(j["parent"], "FT-540");
        // a sensitive category is left out, like any other field
        let mut s2 = s.clone();
        let last = s2.fields.len() - 2;
        s2.fields[last].ty = FieldType::Sensitive(Box::new(FieldType::Text { max: 40 }));
        assert_eq!(
            row_in(&v, Some(&s2), &Labels::default(), 5, &it).category,
            None
        );
        // a parent of a hidden kind (or one not in the model) is not named
        v.items.get_mut(&epic).unwrap().kind = HIDDEN_KINDS[0].into();
        assert_eq!(
            row_in(&v, Some(&s), &Labels::default(), 5, &it).parent,
            None
        );
        v.items.clear();
        assert_eq!(
            row_in(&v, Some(&s), &Labels::default(), 5, &it).parent,
            None
        );
        // no parent, no key at all
        it.parent = None;
        let j = serde_json::to_value(row_of(Some(&s), 5, &it)).unwrap();
        assert!(j.get("parent").is_none());
    }

    #[test]
    fn a_sensitive_field_is_never_the_title_or_a_tag() {
        // the title field is sensitive in this kind: no title at all, and the
        // next candidate that is also sensitive does not stand in for it
        let mut s = spec();
        s.fields[0].ty = FieldType::Sensitive(Box::new(FieldType::Text { max: 200 }));
        let it = item(
            "note",
            json!({"title": "private-synthetic", "name": "also-private", "tags": ["t"]}),
            false,
        );
        let row = row_of(Some(&s), 5, &it);
        assert_eq!(row.title, None);
        assert!(!serde_json::to_string(&row).unwrap().contains("private"));
        // sensitive tags are left out
        let mut s2 = spec();
        s2.fields.push(FieldSpec::new(
            "tags",
            FieldType::Sensitive(Box::new(FieldType::Text { max: 40 })),
            false,
            "tags",
        ));
        let row = row_of(Some(&s2), 5, &it);
        assert!(row.tags.is_empty());
    }

    #[test]
    fn a_kind_the_schema_does_not_know_gets_no_fields() {
        let it = item("mystery", json!({"title": "x", "tags": ["a"]}), false);
        let row = row_of(None, 5, &it);
        assert_eq!(row.title, None);
        assert!(row.tags.is_empty());
        assert_eq!(row.kind.as_deref(), Some("mystery"));
    }

    #[test]
    fn a_voided_item_is_a_bare_gone_row() {
        let it = item("note", json!({"title": "x"}), true);
        let row = row_of(Some(&spec()), 5, &it);
        assert!(row.gone);
        assert!(row.title.is_none() && row.kind.is_none() && row.v.is_none());
    }

    #[test]
    fn long_text_is_cut() {
        let it = item("note", json!({"title": "x".repeat(500)}), false);
        let row = row_of(Some(&spec()), 5, &it);
        assert_eq!(row.title.unwrap().chars().count(), MAX_TITLE_CHARS);
    }

    /// The real ticket kinds and the category record.
    fn tickets() -> Fp {
        Fp(flynnos_tickets::kinds::kind_specs())
    }

    fn put(v: &mut View, prefix: &str, num: u64, kind: &str, fields: Value) -> u64 {
        let id = flynnos_items::ids::make_id(prefix, num).unwrap();
        let mut it = item(kind, fields, false);
        it.id = id;
        v.items.insert(id, it);
        id
    }

    fn cats(v: &mut View) {
        put(
            v,
            "CAT",
            1,
            "category",
            json!({"code": "flynnos", "label": "FlynnOS"}),
        );
        put(
            v,
            "CAT",
            2,
            "category",
            json!({"code": "flynnos.ha", "label": "Home Assistant"}),
        );
        // an archived record with the same code never shadows the live one
        put(
            v,
            "CAT",
            3,
            "category",
            json!({"code": "flynnos", "label": "Old synthetic", "archived": true}),
        );
    }

    #[test]
    fn a_ticket_row_carries_labels_lane_and_needs_you() {
        let schema = tickets();
        let task = schema.kind("task").unwrap();
        let mut v = View::default();
        cats(&mut v);
        let labels = Labels::of(&v, &schema);
        assert_eq!(labels.get("flynnos"), Some("FlynnOS"));
        let a = put(
            &mut v,
            "FT",
            1,
            "task",
            json!({"subject": "a", "status": "waiting", "waiting_on": "owner",
                   "category": "flynnos.ha"}),
        );
        let b = put(
            &mut v,
            "FT",
            2,
            "task",
            json!({"subject": "b", "status": "waiting",
                   "waiting_on": "a synthetic part", "category": "flynnos"}),
        );
        let c = put(
            &mut v,
            "FT",
            3,
            "task",
            json!({"subject": "c", "status": "todo", "category": "nowhere"}),
        );
        let row = |id: u64| row_in(&v, Some(task), &labels, id, &v.items[&id]);
        let ra = row(a);
        assert_eq!(ra.category_label.as_deref(), Some("Home Assistant"));
        assert_eq!(ra.area_label.as_deref(), Some("FlynnOS"));
        assert_eq!(ra.lane.as_deref(), Some("needs_flynn"));
        assert!(ra.needs_you);
        let rb = row(b);
        assert_eq!(rb.category_label.as_deref(), Some("FlynnOS"));
        assert_eq!(rb.area_label, None, "a top-level category has no area");
        assert_eq!(rb.lane.as_deref(), Some("blocked_waiting"));
        assert!(!rb.needs_you);
        let jb = serde_json::to_string(&rb).unwrap();
        assert!(
            !jb.contains("synthetic part"),
            "free-text waiting_on is never sent"
        );
        assert!(!jb.contains("needs_you"), "false is left out");
        let rc = row(c);
        assert_eq!(rc.category_label, None, "no record, no label");
        assert_eq!(rc.lane.as_deref(), Some("todo"));
        let jc = serde_json::to_value(row(a)).unwrap();
        assert_eq!(jc["needs_you"], true);
        assert_eq!(jc["lane"], "needs_flynn");
        assert_eq!(jc["category_label"], "Home Assistant");
        assert_eq!(jc["area_label"], "FlynnOS");
        // a closed ticket that still says waiting_on = owner is done, not needs-you
        let d = put(
            &mut v,
            "FT",
            4,
            "task",
            json!({"subject": "d", "status": "waiting", "waiting_on": "owner"}),
        );
        v.items.get_mut(&d).unwrap().closed = Some(flynnos_items::model::Closed {
            resolution: Some("done".into()),
            t: 25,
            agent: "flynn".into(),
        });
        let rd = row_in(&v, Some(task), &labels, d, &v.items[&d]);
        assert_eq!(rd.lane.as_deref(), Some("done"));
        assert!(!rd.needs_you);
        // a non-ticket kind gets no lane (the lane follows the item's kind)
        let e = put(
            &mut v,
            "FT",
            5,
            "note",
            json!({"title": "e", "waiting_on": "owner"}),
        );
        let re = row_in(&v, Some(&spec()), &labels, e, &v.items[&e]);
        assert_eq!(re.lane, None);
        assert!(!re.needs_you);
    }

    #[test]
    fn sensitive_fields_give_no_label_lane_or_flag() {
        let mut v = View::default();
        cats(&mut v);
        let a = put(
            &mut v,
            "FT",
            1,
            "task",
            json!({"subject": "a", "status": "waiting", "waiting_on": "owner",
                   "category": "flynnos.ha"}),
        );
        let sens = |f: &mut FieldSpec| f.ty = FieldType::Sensitive(Box::new(f.ty.clone()));
        // a sensitive waiting_on: no lane and no flag
        let mut specs = flynnos_tickets::kinds::kind_specs();
        let task = specs.iter_mut().find(|k| k.name == "task").unwrap();
        sens(
            task.fields
                .iter_mut()
                .find(|f| f.name == "waiting_on")
                .unwrap(),
        );
        let s1 = Fp(specs);
        let labels = Labels::of(&v, &s1);
        let r = row_in(&v, s1.kind("task"), &labels, a, &v.items[&a]);
        assert_eq!(r.lane, None);
        assert!(!r.needs_you);
        // a sensitive category label: no labels at all
        let mut specs = flynnos_tickets::kinds::kind_specs();
        let cat = specs.iter_mut().find(|k| k.name == "category").unwrap();
        sens(cat.fields.iter_mut().find(|f| f.name == "label").unwrap());
        let s2 = Fp(specs);
        let labels = Labels::of(&v, &s2);
        assert_eq!(labels, Labels::default());
        let r = row_in(&v, s2.kind("task"), &labels, a, &v.items[&a]);
        assert_eq!(r.category_label, None);
        assert_eq!(r.area_label, None);
        // and either change moves the model fingerprint
        let plain = model_fingerprint(&tickets());
        assert_ne!(plain, model_fingerprint(&s1));
        assert_ne!(plain, model_fingerprint(&s2));
    }

    #[test]
    fn a_ticket_row_carries_its_dates_when_set() {
        let schema = tickets();
        let task = schema.kind("task").unwrap();
        let mut v = View::default();
        let labels = Labels::default();
        let a = put(
            &mut v,
            "FT",
            1,
            "task",
            json!({"subject": "a", "status": "todo", "due": "2026-12-08",
                   "start": "2026-12-01", "planned": "2026-12-05"}),
        );
        let b = put(
            &mut v,
            "FT",
            2,
            "task",
            json!({"subject": "b", "status": "todo"}),
        );
        let ra = row_in(&v, Some(task), &labels, a, &v.items[&a]);
        assert_eq!(ra.due.as_deref(), Some("2026-12-08"));
        assert_eq!(ra.start.as_deref(), Some("2026-12-01"));
        assert_eq!(ra.planned.as_deref(), Some("2026-12-05"));
        let ja = serde_json::to_value(&ra).unwrap();
        assert_eq!(ja["due"], "2026-12-08");
        assert_eq!(ja["start"], "2026-12-01");
        assert_eq!(ja["planned"], "2026-12-05");
        // no dates: none sent, not even as null
        let rb = row_in(&v, Some(task), &labels, b, &v.items[&b]);
        assert_eq!((rb.due, rb.start, rb.planned), (None, None, None));
        let jb = serde_json::to_value(row_in(&v, Some(task), &labels, b, &v.items[&b])).unwrap();
        for k in ["due", "start", "planned"] {
            assert!(jb.get(k).is_none(), "{k}");
        }
        // a kind the schema does not know: no dates
        let rc = row_in(&v, None, &labels, a, &v.items[&a]);
        assert_eq!(rc.due, None);
    }

    #[test]
    fn a_sensitive_date_is_never_sent() {
        let mut v = View::default();
        let a = put(
            &mut v,
            "FT",
            1,
            "task",
            json!({"subject": "a", "status": "todo", "due": "2026-12-08",
                   "start": "2026-12-01", "planned": "2026-12-05"}),
        );
        let mut specs = flynnos_tickets::kinds::kind_specs();
        let task = specs.iter_mut().find(|k| k.name == "task").unwrap();
        for f in task
            .fields
            .iter_mut()
            .filter(|f| f.name == "due" || f.name == "planned")
        {
            f.ty = FieldType::Sensitive(Box::new(f.ty.clone()));
        }
        let s = Fp(specs);
        let r = row_in(&v, s.kind("task"), &Labels::default(), a, &v.items[&a]);
        assert_eq!(r.due, None);
        assert_eq!(r.planned, None);
        assert_eq!(r.start.as_deref(), Some("2026-12-01"));
        let j = serde_json::to_string(&r).unwrap();
        assert!(!j.contains("2026-12-08") && !j.contains("2026-12-05"));
        // and the change moves the model fingerprint
        assert_ne!(model_fingerprint(&tickets()), model_fingerprint(&s));
    }

    #[test]
    fn a_changed_category_record_brings_its_tickets_in_a_delta() {
        let mut v = View::default();
        cats(&mut v);
        let a = put(
            &mut v,
            "FT",
            1,
            "task",
            json!({"subject": "a", "category": "flynnos.ha"}),
        );
        let cat1 = flynnos_items::ids::make_id("CAT", 1).unwrap();
        v.items.get_mut(&cat1).unwrap().history.push(HistEntry {
            version: 2,
            seq: 9,
            meta: meta(30),
            ev: Event::Voided {},
        });
        let (ids, codes) = touched_since(&v, 5);
        assert!(ids.is_empty());
        assert!(codes.contains("flynnos"));
        assert!(
            in_codes(&v.items[&a], &codes),
            "a ticket of a sub of the area"
        );
        let (_, codes) = touched_since(&v, 10);
        assert!(codes.is_empty(), "nothing after the change");
    }

    fn tickets_tron() -> Tron<MemStore> {
        let mut b = Plugins::builder();
        b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
            .unwrap();
        Tron::boot(
            MemStore::new(),
            b.build(),
            TronConfig::default(),
            Arc::new(ManualClock::new(1_800_000_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap()
    }

    fn run(t: &Tron<MemStore>, key: &str, ops: Value) {
        let who = Principal::mcp("claude", "s1");
        let p = t
            .plan(&who, &ops, None)
            .unwrap_or_else(|r| panic!("{:?}", r.problems));
        t.apply(&who, p.n, key).unwrap();
    }

    #[test]
    fn a_delta_brings_a_ticket_whose_lane_moved_by_its_blocker() {
        let t = tickets_tron();
        let idx = StoreIndex::with_boot(t.reader(), [1, 2, 3, 4]);
        run(
            &t,
            "key-lane-0001",
            json!([
                {"op":"create","kind":"task","fields":{"subject":"blocker","status":"todo"}},
                {"op":"create","kind":"task","fields":{"subject":"blocked","status":"todo"}},
            ]),
        );
        let q = |since| IndexQuery {
            since,
            after: None,
            limit: 50,
        };
        let full = idx.page(&q(None));
        let id = |s: &str| {
            full.rows
                .iter()
                .find(|r| r.title.as_deref() == Some(s))
                .unwrap()
                .clone()
        };
        let (blocker, blocked) = (id("blocker"), id("blocked"));
        assert_eq!(blocked.lane.as_deref(), Some("todo"));
        let lane_in = |page: &IndexPage| {
            page.rows
                .iter()
                .find(|r| r.id == blocked.id)
                .and_then(|r| r.lane.clone())
        };
        // a link into it: the blocked ticket comes in the delta
        let h0 = idx.head();
        run(
            &t,
            "key-lane-0002",
            json!([{"op":"link","from":blocker.id,"expected_version":blocker.v,
                    "type":"blocks","to":blocked.id}]),
        );
        assert_eq!(
            lane_in(&idx.page(&q(Some(h0)))).as_deref(),
            Some("blocked_waiting")
        );
        // the blocker closes: it comes again, back in todo
        let h1 = idx.head();
        let bv = idx
            .page(&q(None))
            .rows
            .into_iter()
            .find(|r| r.id == blocker.id)
            .unwrap()
            .v;
        run(
            &t,
            "key-lane-0003",
            json!([{"op":"close","id":blocker.id,"expected_version":bv}]),
        );
        assert_eq!(lane_in(&idx.page(&q(Some(h1)))).as_deref(), Some("todo"));
        // nothing after the head: no row
        assert!(idx.page(&q(Some(idx.head()))).rows.is_empty());
    }

    /// Every way a ticket becomes blocked or free (FT-691): the delta after
    /// each step brings it again with the blockers it has then.
    #[test]
    fn a_delta_brings_a_ticket_each_time_its_blockers_change() {
        let t = tickets_tron();
        let idx = StoreIndex::with_boot(t.reader(), [1, 2, 3, 4]);
        let q = |since| IndexQuery {
            since,
            after: None,
            limit: 50,
        };
        run(
            &t,
            "key-blk-0001",
            json!([
                {"op":"create","kind":"task","fields":{"subject":"one","status":"todo"}},
                {"op":"create","kind":"bug","fields":{"subject":"two"}},
                {"op":"create","kind":"epic","fields":{"subject":"blocked","status":"todo"}},
            ]),
        );
        let find = |s: &str| {
            let rows = idx.page(&q(None)).rows;
            rows.into_iter()
                .find(|r| r.title.as_deref() == Some(s))
                .unwrap()
        };
        let (one, two, me) = (find("one").id, find("two").id, find("blocked").id);
        assert_eq!(find("blocked").blocked_by, Vec::<String>::new());
        let step = std::cell::Cell::new(1);
        // run one op and give the blockers the delta after it says `me` has
        let after = |op: Value| {
            let head = idx.head();
            step.set(step.get() + 1);
            run(&t, &format!("key-blk-{:04}", step.get()), json!([op]));
            let d = idx.page(&q(Some(head)));
            let r = d.rows.into_iter().find(|r| r.id == me);
            let r = r.unwrap_or_else(|| panic!("step {}: not in the delta", step.get()));
            assert_eq!(r, find("blocked"), "the delta row is the full row");
            let waits = r.lane.as_deref() == Some("blocked_waiting");
            assert_eq!(waits, !r.blocked_by.is_empty());
            assert_eq!(r.status.as_deref(), Some("todo"), "its own status stays");
            assert_eq!(r.other_blockers, 0);
            r.blocked_by
        };
        let none: [&str; 0] = [];
        let link = |from: &str| json!({"op":"link","from":from,"type":"blocks","to":me});
        // linked, by one and by two
        assert_eq!(after(link(&one)), [one.as_str()]);
        assert_eq!(after(link(&two)), [one.as_str(), &two]);
        // unlinked
        let v = |s: &str| find(s).v;
        let unlink =
            json!({"op":"unlink","id":two,"expected_version":v("two"),"type":"blocks","to":me});
        assert_eq!(after(unlink), [one.as_str()]);
        // closed and reopened
        let close = json!({"op":"close","id":one,"expected_version":v("one")});
        assert_eq!(after(close), none);
        let reopen = json!({"op":"reopen","id":one,"expected_version":v("one")});
        assert_eq!(after(reopen), [one.as_str()]);
        // voided
        let void = json!({"op":"void","id":one,"expected_version":v("one")});
        assert_eq!(after(void), none);
    }

    #[test]
    fn a_row_names_open_blockers_and_only_counts_hidden_ones() {
        let schema = tickets();
        let task = schema.kind("task").unwrap();
        let labels = Labels::default();
        let mut v = View::default();
        let todo = || json!({"subject": "x", "status": "todo"});
        let me = put(&mut v, "FT", 1, "task", todo());
        let open = put(&mut v, "FT", 2, "task", todo());
        let closed = put(&mut v, "FT", 3, "task", todo());
        let person = put(&mut v, "PE", 4, "person", json!({"title": "synthetic"}));
        v.items.get_mut(&closed).unwrap().closed = Some(flynnos_items::model::Closed {
            resolution: None,
            t: 25,
            agent: "flynn".into(),
        });
        let plain = row_in(&v, Some(task), &labels, me, &v.items[&me]);
        let j = serde_json::to_value(&plain).unwrap();
        assert!(j.get("blocked_by").is_none() && j.get("other_blockers").is_none());
        for from in [open, closed, person] {
            v.inbound
                .entry(me)
                .or_default()
                .insert(("blocks".to_owned(), from));
        }
        let r = row_in(&v, Some(task), &labels, me, &v.items[&me]);
        let j = serde_json::to_value(&r).unwrap();
        assert_eq!(j["blocked_by"], json!(["FT-2"]));
        assert_eq!(j["other_blockers"], 1);
        assert!(!j.to_string().contains("PE-"), "{j}");
        // a kind that keeps its status secret says nothing of it
        let mut secret = task.clone();
        let st = secret.fields.iter_mut().find(|f| f.name == "status");
        let st = st.unwrap();
        st.ty = FieldType::Sensitive(Box::new(st.ty.clone()));
        let r = row_in(&v, Some(&secret), &labels, me, &v.items[&me]);
        assert!(r.blocked_by.is_empty() && r.other_blockers == 0);
        // a long list is cut and the rest counted
        for k in 0..MAX_BLOCKERS as u64 {
            let b = put(&mut v, "FT", 100 + k, "task", todo());
            v.inbound
                .entry(me)
                .or_default()
                .insert(("blocks".to_owned(), b));
        }
        let r = row_in(&v, Some(task), &labels, me, &v.items[&me]);
        assert_eq!((r.blocked_by.len(), r.other_blockers), (MAX_BLOCKERS, 2));
        // a finished ticket is not blocked
        v.items.get_mut(&me).unwrap().closed = v.items[&closed].closed.clone();
        let r = row_in(&v, Some(task), &labels, me, &v.items[&me]);
        assert!(r.blocked_by.is_empty() && r.other_blockers == 0);
    }

    #[test]
    fn a_delta_brings_a_ticket_whose_due_date_changed() {
        let t = tickets_tron();
        let idx = StoreIndex::with_boot(t.reader(), [1, 2, 3, 4]);
        run(
            &t,
            "key-date-0001",
            json!([{"op":"create","kind":"task",
                    "fields":{"subject":"dated","status":"todo","due":"2026-12-08"}}]),
        );
        let q = |since| IndexQuery {
            since,
            after: None,
            limit: 50,
        };
        let row = idx.page(&q(None)).rows.remove(0);
        assert_eq!(row.due.as_deref(), Some("2026-12-08"));
        let h0 = idx.head();
        run(
            &t,
            "key-date-0002",
            json!([{"op":"update","id":row.id,"expected_version":row.v,
                    "set":{"due":"2026-12-20"}}]),
        );
        let d = idx.page(&q(Some(h0)));
        assert_eq!(d.rows.len(), 1);
        assert_eq!(d.rows[0].due.as_deref(), Some("2026-12-20"));
    }

    fn tron() -> Tron<MemStore> {
        Tron::boot(
            MemStore::new(),
            Plugins::schema_only(Arc::new(TestSchema::default().with_capture())),
            TronConfig::default(),
            Arc::new(ManualClock::new(10_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap()
    }

    fn capture(t: &Tron<MemStore>, subject: &str, key: &str) {
        let me = Principal::human("flynn", "portal:test");
        t.apply_inline(&me, &json!([{"op": "capture", "title": subject}]), key)
            .unwrap();
    }

    #[test]
    fn the_index_reads_the_store_pages_and_gives_deltas() {
        let t = tron();
        let idx = StoreIndex::new(t.reader());
        assert_eq!(idx.head(), 0);
        for (i, s) in ["one", "two", "three"].iter().enumerate() {
            capture(&t, s, &format!("key-index-{i:04}"));
        }
        let q = |since, after, limit| IndexQuery {
            since,
            after,
            limit,
        };
        // a full listing, two at a time
        let p1 = idx.page(&q(None, None, 2));
        assert_eq!(p1.rows.len(), 2);
        assert!(p1.more && !p1.reset);
        let after = p1.rows.last().unwrap().n;
        let p2 = idx.page(&q(None, Some(after), 2));
        assert_eq!(p2.rows.len(), 1);
        assert!(!p2.more);
        let titles: Vec<_> = p1
            .rows
            .iter()
            .chain(&p2.rows)
            .map(|r| r.title.clone().unwrap())
            .collect();
        assert_eq!(titles, ["one", "two", "three"]);
        // nothing changed after the head; one more capture shows alone
        let head = p1.head;
        assert_eq!(head, idx.head());
        assert!(idx.page(&q(Some(head), None, 10)).rows.is_empty());
        capture(&t, "four", "key-index-0009");
        let d = idx.page(&q(Some(head), None, 10));
        assert_eq!(d.rows.len(), 1);
        assert_eq!(d.rows[0].title.as_deref(), Some("four"));
        // a marker from the future resets to everything
        let r = idx.page(&q(Some(head + 1000), None, 10));
        assert!(r.reset);
        assert_eq!(r.rows.len(), 4);
    }

    /// TestSchema plus a `person` kind that a capture may name.
    struct WithPerson {
        inner: TestSchema,
        kinds: Vec<KindSpec>,
    }

    impl WithPerson {
        fn new() -> Self {
            let inner = TestSchema::default().with_capture();
            let mut kinds = inner.kinds().to_vec();
            kinds.push(KindSpec {
                name: "person".into(),
                prefix: "PE".into(),
                parent_kinds: vec![],
                fields: vec![
                    FieldSpec::new("title", FieldType::Text { max: 200 }, true, "name"),
                    FieldSpec::new(
                        "tags",
                        FieldType::TextList {
                            max_items: 20,
                            max_len: 40,
                        },
                        false,
                        "tags",
                    ),
                ],
            });
            kinds.push(KindSpec {
                name: "reading".into(),
                prefix: "RD".into(),
                parent_kinds: vec![],
                fields: vec![FieldSpec::new(
                    "title",
                    FieldType::Text { max: 200 },
                    true,
                    "name",
                )],
            });
            WithPerson { inner, kinds }
        }
    }

    impl Schema for WithPerson {
        fn name(&self) -> &str {
            self.inner.name()
        }
        fn kinds(&self) -> &[KindSpec] {
            &self.kinds
        }
        fn link_types(&self) -> &[flynnos_items::schema::LinkType] {
            self.inner.link_types()
        }
        fn summary_fields(&self) -> &[&str] {
            self.inner.summary_fields()
        }
        fn capture_kind(&self) -> Option<&str> {
            self.inner.capture_kind()
        }
        fn capture_kinds(&self) -> Vec<&str> {
            vec!["task", "person", "reading"]
        }
    }

    fn person_tron() -> Tron<MemStore> {
        Tron::boot(
            MemStore::new(),
            Plugins::schema_only(Arc::new(WithPerson::new())),
            TronConfig::default(),
            Arc::new(ManualClock::new(10_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap()
    }

    #[test]
    fn person_records_stay_out_of_the_index_by_default() {
        let t = person_tron();
        let me = Principal::human("flynn", "portal:test");
        t.apply_inline(
            &me,
            &json!([
                {"op": "capture", "title": "a task"},
                {"op": "capture", "kind": "person", "title": "synthetic person", "tags": ["family"]},
                {"op": "capture", "kind": "reading", "title": "synthetic reading"}
            ]),
            "key-person-0001",
        )
        .unwrap();
        let idx = StoreIndex::with_boot(t.reader(), [1, 2, 3, 4]);
        let q = IndexQuery {
            since: None,
            after: None,
            limit: 10,
        };
        let page = idx.page(&q);
        assert_eq!(page.rows.len(), 2);
        assert_eq!(page.rows[0].title.as_deref(), Some("a task"));
        let text = serde_json::to_string(&page.rows).unwrap();
        assert!(!text.contains("synthetic person") && !text.contains("family"));
        assert!(!text.contains("PE-"));
        // nor in a delta from before it was written
        let delta = idx.page(&IndexQuery {
            since: Some(0),
            ..q
        });
        assert!(delta.rows.iter().all(|r| !r.id.starts_with("PE-")));
        assert!(
            delta
                .rows
                .iter()
                .any(|r| r.title.as_deref() == Some("a task"))
        );
    }

    /// PR 1090 dropped readings from the index and the Views list to save
    /// space, and a reading could no longer be listed or found by its id.
    #[test]
    fn regression_1090_readings_stay_listed_and_found_by_id() {
        let t = person_tron();
        let me = Principal::human("flynn", "portal:test");
        t.apply_inline(
            &me,
            &json!([{"op": "capture", "kind": "reading", "title": "synthetic reading"}]),
            "key-reading-0001",
        )
        .unwrap();
        let idx = StoreIndex::with_boot(t.reader(), [1, 2, 3, 4]);
        for since in [None, Some(0)] {
            let page = idx.page(&IndexQuery {
                since,
                after: None,
                limit: 10,
            });
            // the browser searches rows by id, so the row must carry it
            assert!(
                page.rows
                    .iter()
                    .any(|r| r.id.starts_with("RD-") && r.kind.as_deref() == Some("reading")),
                "{since:?}: {:?}",
                page.rows
            );
        }
        // and the Views screen still offers their list
        let plugins = flynnos_mcp::default_plugins(&flynnos_platform::HomeZone::default())
            .expect("the plugins load");
        let registry = crate::portal_registry::StoreRegistry::new(&**plugins.schema())
            .expect("registry data is valid");
        let doc = flynnos_portal_api::RegistrySource::view(&registry);
        assert!(
            doc["kinds"]
                .as_array()
                .is_some_and(|k| k.iter().any(|k| k["name"] == "reading")),
            "{doc}"
        );
    }

    #[test]
    fn an_unconfirmed_asset_says_so() {
        let fp = Fp(flynnos_assets::kinds::kind_specs());
        let mut v = View::default();
        put(&mut v, "AS", 1, "asset", json!({"name": "synthetic pump"}));
        put(
            &mut v,
            "AS",
            2,
            "asset",
            json!({"name": "synthetic drill", "confirm": "confirmed"}),
        );
        let row = |num: u64| {
            let id = flynnos_items::ids::make_id("AS", num).unwrap();
            row_of(fp.kind("asset"), id, &v.items[&id])
        };
        assert!(row(1).unconfirmed, "absent means unconfirmed");
        assert!(!row(2).unconfirmed);
    }

    struct Fp(Vec<KindSpec>);
    impl Schema for Fp {
        fn name(&self) -> &str {
            "fp/1"
        }
        fn kinds(&self) -> &[KindSpec] {
            &self.0
        }
        fn link_types(&self) -> &[flynnos_items::schema::LinkType] {
            &[]
        }
        fn summary_fields(&self) -> &[&str] {
            &[]
        }
    }

    #[test]
    fn the_epoch_changes_with_the_boot_and_with_what_a_row_holds() {
        let t = tron();
        let a = StoreIndex::with_boot(t.reader(), [1, 2, 3, 4]).epoch();
        let a2 = StoreIndex::with_boot(t.reader(), [1, 2, 3, 4]).epoch();
        let b = StoreIndex::with_boot(t.reader(), [9, 9, 9, 9]).epoch();
        assert_eq!(a, a2);
        assert_ne!(a, b, "a restart is a new epoch");
        assert!(a.len() <= 32 && a.bytes().all(|c| c.is_ascii_alphanumeric()));
        // a field that becomes sensitive changes the model fingerprint
        let plain = Fp(vec![spec()]);
        let mut s2 = spec();
        s2.fields[0].ty = FieldType::Sensitive(Box::new(FieldType::Text { max: 200 }));
        let marked = Fp(vec![s2]);
        assert_ne!(model_fingerprint(&plain), model_fingerprint(&marked));
        // a field the index does not read does not
        let mut s3 = spec();
        s3.fields[3].ty = FieldType::Sensitive(Box::new(FieldType::Text { max: 4000 }));
        assert_eq!(model_fingerprint(&plain), model_fingerprint(&Fp(vec![s3])));
    }

    #[test]
    fn a_stale_version_is_a_409_conflict_with_the_current_state() {
        let r = Refused {
            problems: vec![Problem::new(
                "/ops/0/expected_version",
                "conflict",
                "it changed",
            )],
            conflicts: vec![Conflict {
                id: 1,
                path: "/ops/0".into(),
                expected: 2,
                current: 4,
                changed_by: json!("claude"),
                changed: vec!["/status".into()],
                wanted: vec!["/status".into()],
                overlap: vec![],
            }],
            lead: Some("conflict"),
        };
        let c = refusal_reply(StatusCode::UNPROCESSABLE_ENTITY, &r);
        assert_eq!(c.status, StatusCode::CONFLICT);
        assert_eq!(c.body["error"], "conflict");
        assert_eq!(c.body["conflicts"][0]["expected"], "v:2");
        assert_eq!(c.body["conflicts"][0]["current"], "v:4");
        // another refusal keeps the status it was given
        let other = Refused::one(Problem::new("/ops/0/x", "invalid_argument", "bad"));
        let c = refusal_reply(StatusCode::UNPROCESSABLE_ENTITY, &other);
        assert_eq!(c.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(c.body["error"], "invalid_argument");
    }
}

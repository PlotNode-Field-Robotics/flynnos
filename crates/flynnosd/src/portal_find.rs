//! What the Portal's find and capture routes need from the store (stage 4).
//!
//! * [`StoreIndex`]: the compact item index behind `GET /api/v1/index`, read
//!   from the item store's read model. It is an allowlist: a row is built
//!   from the id, the kind, one title field, `status`, `tags`, the last
//!   change time and the version, and from nothing else. A field the kind
//!   marks sensitive is never the title, the status or a tag, and a kind the
//!   schema does not know gets no field at all.
//! * [`refusal_reply`]: how a refused plan reaches the page. A stale
//!   `expected_version` is 409 `conflict` with the current state (what the
//!   offline queue shows as "conflict"), not a general 422.
//!
//! The position the index speaks in is the ledger position plus one (0 for an
//! empty ledger), so "changed after position P" is exact even for the record
//! at ledger seq 0.

use flynnos_items::model::ItemState;
use flynnos_items::plan::Refused;
use flynnos_items::schema::{KindSpec, is_sensitive};
use flynnos_items::store::ItemReader;
use flynnos_portal_api::{CommandReply, IndexPage, IndexQuery, IndexRow, ItemIndex, StatusCode};
use serde_json::{Value, json};
use std::ops::Bound;

/// The title fields, in the order tried (the MCP tools use the same three).
pub(crate) const TITLE_FIELDS: [&str; 3] = ["title", "subject", "name"];
const MAX_TITLE_CHARS: usize = 200;
const MAX_TAGS: usize = 16;
const MAX_TAG_CHARS: usize = 40;
/// The longest category and priority an index row carries.
const MAX_CATEGORY_CHARS: usize = 81;
const MAX_PRIORITY_CHARS: usize = 16;
/// Kinds that never go into the browser index. People records are the
/// strictest privacy class (RL-53), and the index is cached in the browser, so
/// the default is out until Flynn decides otherwise (FT-456). Not a setting:
/// a change is a code change with a decision behind it.
pub const HIDDEN_KINDS: [&str; 1] = ["person"];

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
        "index/2|{}|hidden:{}",
        schema.name(),
        HIDDEN_KINDS.join(",")
    );
    for k in schema.kinds() {
        t.push_str(&format!("|{}", k.name));
        for f in TITLE_FIELDS
            .iter()
            .chain(&["status", "tags", "category", "priority"])
        {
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
    }
}

/// One index row for an item, by the allowlist. `spec` is the item's kind in
/// the schema; without it only the id and the kind are given.
pub fn row_of(spec: Option<&KindSpec>, n: u64, it: &ItemState) -> IndexRow {
    if it.voided {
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
    };
    let Some(spec) = spec else { return row };
    row.category = plain_str(spec, it, "category").map(|s| clip(s, MAX_CATEGORY_CHARS));
    row.priority = plain_str(spec, it, "priority").map(|s| clip(s, MAX_PRIORITY_CHARS));
    row.title = TITLE_FIELDS
        .iter()
        .find_map(|f| plain_str(spec, it, f))
        .map(|t| clip(t, MAX_TITLE_CHARS));
    row.status = plain_str(spec, it, "status").map(|s| clip(s, MAX_TAG_CHARS));
    if !spec.field("tags").is_some_and(|f| is_sensitive(&f.ty))
        && let Some(Value::Array(tags)) = it.fields.get("tags")
    {
        row.tags = tags
            .iter()
            .filter_map(Value::as_str)
            .take(MAX_TAGS)
            .map(|t| clip(t, MAX_TAG_CHARS))
            .collect();
    }
    row
}

/// [`row_of`] inside a read model: a parent of a hidden kind is not named
/// either (its id alone would say such a record exists).
pub fn row_in(
    v: &flynnos_items::model::View,
    spec: Option<&KindSpec>,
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
    row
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
        self.reader.read(|v, _| {
            let head = if v.any_entry { v.last_seq + 1 } else { 0 };
            let reset = q.since.is_some_and(|s| s > head);
            let since = if reset { None } else { q.since };
            let from = q.after.map_or(Bound::Unbounded, Bound::Excluded);
            let mut rows = Vec::new();
            let mut more = false;
            for (n, it) in v.items.range((from, Bound::Unbounded)) {
                // never listed, and no row of any kind for them, not even a
                // `gone` one (that would still name the record)
                if HIDDEN_KINDS.contains(&it.kind.as_str()) {
                    continue;
                }
                let wanted = match since {
                    Some(s) => changed_at(it) > s,
                    None => !it.voided,
                };
                if !wanted {
                    continue;
                }
                if rows.len() == q.limit {
                    more = true;
                    break;
                }
                rows.push(row_in(v, schema.kind(&it.kind), *n, it));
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
    use flynnos_items::model::Meta;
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
                    "id", "kind", "title", "status", "tags", "updated", "v", "category",
                    "priority", "parent"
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
        let row = row_in(&v, Some(&s), 5, &it);
        let j = serde_json::to_value(&row).unwrap();
        assert_eq!(j["category"], "flynnos");
        assert_eq!(j["priority"], "high");
        assert_eq!(j["parent"], "FT-540");
        // a sensitive category is left out, like any other field
        let mut s2 = s.clone();
        let last = s2.fields.len() - 2;
        s2.fields[last].ty = FieldType::Sensitive(Box::new(FieldType::Text { max: 40 }));
        assert_eq!(row_in(&v, Some(&s2), 5, &it).category, None);
        // a parent of a hidden kind (or one not in the model) is not named
        v.items.get_mut(&epic).unwrap().kind = HIDDEN_KINDS[0].into();
        assert_eq!(row_in(&v, Some(&s), 5, &it).parent, None);
        v.items.clear();
        assert_eq!(row_in(&v, Some(&s), 5, &it).parent, None);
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
            vec!["task", "person"]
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
                {"op": "capture", "kind": "person", "title": "synthetic person", "tags": ["family"]}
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
        assert_eq!(page.rows.len(), 1);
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

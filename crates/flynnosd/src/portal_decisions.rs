//! What the Portal's decision register needs from the store (stage 6).
//!
//! [`StoreDecisions`] answers `GET /api/v1/decisions` and
//! `GET /api/v1/decisions/{id}` from the item store's read model. Read only.
//!
//! The register keeps four promises:
//!
//! * RL-18: the owner's exact words are sent as stored, in their own `words`
//!   object with the label of who said them (`owner`, `owner_confirmed` or
//!   `relayed`), and the agent's `reading` is a separate field. The two are
//!   never merged and the words are never trimmed or cut.
//! * RL-19: nothing is turned into a decision. `status` is sent as stored
//!   (a `proposed` or `discussing` record is still a suggestion or a
//!   discussion), and a record with no status is `proposed`, not `decided`.
//! * RL-20: a superseded decision is listed, with `superseded: true` and the
//!   decisions that replaced it; the one that replaced it lists what it
//!   supersedes. Nothing is hidden.
//! * RL-53 and the index rules: a field the kind marks sensitive is never
//!   sent, and a person record is never named (not as a decision, not as the
//!   far end of a link): [`HIDDEN_KINDS`].
//!
//! A legacy decision (`D-n`, append-only) has no words, reading or status of
//! its own: it is `recorded`, and its text is sent as `recorded_text`.

use crate::portal_find::{HIDDEN_KINDS, TITLE_FIELDS, clip, plain_str};
use flynnos_items::ids::display;
use flynnos_items::model::{ItemState, View, id_of_ref};
use flynnos_items::schema::{KindSpec, Schema, is_sensitive};
use flynnos_items::store::ItemReader;
use flynnos_portal_api::{DecisionQuery, DecisionSource};
use serde_json::{Map, Value, json};

const DECISION: &str = "decision";
const LEGACY: &str = "legacy_decision";
/// The most rows in the list (a longer list says `truncated`).
const MAX_ROWS: usize = 500;
const MAX_TITLE: usize = 200;
const MAX_LIST_ITEMS: usize = 20;
const MAX_RELATED: usize = 50;
const SUPERSEDES: &str = "supersedes";
/// The labels that mean the owner stands behind the words.
const OWNER_LABELS: [&str; 2] = ["owner", "owner_confirmed"];

/// The decision register over the store's read model.
pub struct StoreDecisions<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
}

impl<S: disc::Store> StoreDecisions<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>) -> Self {
        StoreDecisions { reader }
    }
}

impl<S: disc::Store + Send + Sync + 'static> DecisionSource for StoreDecisions<S>
where
    S::Error: std::fmt::Debug,
{
    fn list(&self, q: &DecisionQuery) -> Value {
        let schema = self.reader.schema().clone();
        self.reader.read(|v, _| list_from(v, &*schema, q))
    }

    fn detail(&self, id: &str) -> Option<Value> {
        let schema = self.reader.schema().clone();
        self.reader.read(|v, _| detail_from(v, &*schema, id))
    }
}

fn is_decision(it: &ItemState) -> bool {
    !it.voided && (it.kind == DECISION || it.kind == LEGACY)
}

/// A text field the kind has and does not mark sensitive, as stored (an empty
/// string is no text; whitespace is kept).
fn raw_text<'a>(spec: Option<&KindSpec>, it: &'a ItemState, name: &str) -> Option<&'a str> {
    let spec = spec?;
    spec.field(name)?;
    plain_str(spec, it, name).filter(|t| !t.is_empty())
}

/// [`raw_text`] that also drops text with nothing but whitespace in it.
fn text<'a>(spec: Option<&KindSpec>, it: &'a ItemState, name: &str) -> Option<&'a str> {
    raw_text(spec, it, name).filter(|t| !t.trim().is_empty())
}

/// A list of texts the kind does not mark sensitive.
fn texts(spec: Option<&KindSpec>, it: &ItemState, name: &str) -> Vec<String> {
    let Some(spec) = spec else { return Vec::new() };
    if spec.field(name).is_none_or(|f| is_sensitive(&f.ty)) {
        return Vec::new();
    }
    match it.fields.get(name) {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .take(MAX_LIST_ITEMS)
            .map(|s| clip(s, 400))
            .collect(),
        _ => Vec::new(),
    }
}

/// The notes added to a record after it was written, oldest first.
fn addenda(spec: Option<&KindSpec>, it: &ItemState) -> Vec<Value> {
    let Some(spec) = spec else { return Vec::new() };
    if spec.field("addenda").is_none_or(|f| is_sensitive(&f.ty)) {
        return Vec::new();
    }
    let Some(Value::Array(a)) = it.fields.get("addenda") else {
        return Vec::new();
    };
    a.iter()
        .filter_map(Value::as_object)
        .take(MAX_LIST_ITEMS)
        .map(|o| {
            let s = |k: &str| o.get(k).and_then(Value::as_str);
            json!({"at": s("at"), "title": s("title"), "body": s("body")})
        })
        .collect()
}

fn title_of(spec: Option<&KindSpec>, it: &ItemState) -> Option<String> {
    let spec = spec?;
    TITLE_FIELDS
        .iter()
        .find_map(|f| plain_str(spec, it, f))
        .map(|t| clip(t, MAX_TITLE))
}

/// The stored status of a decision; a legacy one is `recorded`, and a
/// decision with none is `proposed` (never `decided`).
fn status_of(spec: Option<&KindSpec>, it: &ItemState) -> String {
    if it.kind == LEGACY {
        return "recorded".into();
    }
    text(spec, it, "status").map_or_else(|| "proposed".into(), |s| clip(s, 40))
}

/// When it was decided: `decided_at` as stored, else the heading time.
fn date_of(spec: Option<&KindSpec>, it: &ItemState) -> Option<String> {
    text(spec, it, "decided_at")
        .or_else(|| text(spec, it, "when_text"))
        .map(|s| clip(s, 60))
}

/// `{id, title, kind}` of an item that may be named: it exists, is not voided
/// and is not of a hidden kind (a person). Anything else is not named at all.
fn named(v: &View, schema: &dyn Schema, id: u64) -> Option<Value> {
    let it = v.items.get(&id)?;
    if it.voided || HIDDEN_KINDS.contains(&it.kind.as_str()) {
        return None;
    }
    let spec = schema.kind(&it.kind);
    Some(json!({
        "id": display(id),
        "kind": it.kind,
        "title": title_of(spec, it),
    }))
}

/// The decisions on the other end of live `supersedes` links: those `n`
/// replaced (`replaced`) or those that replaced `n`.
fn supersede_ends(v: &View, schema: &dyn Schema, n: u64, replaced: bool) -> Vec<Value> {
    let links = if replaced {
        v.links_out(n)
    } else {
        v.backlinks(n)
    };
    links
        .into_iter()
        .filter(|l| l.live() && l.ty == SUPERSEDES)
        .filter_map(|l| id_of_ref(if replaced { &l.to } else { &l.from }))
        .filter(|id| v.items.get(id).is_some_and(is_decision))
        .filter_map(|id| named(v, schema, id))
        .collect()
}

/// Every word of `q` (any case) is somewhere in the decision's own text.
fn matches(spec: Option<&KindSpec>, it: &ItemState, id: &str, q: &str) -> bool {
    let mut hay = id.to_lowercase();
    for f in [
        "title", "question", "outcome", "words", "reading", "body", "md", "heading",
    ] {
        if let Some(t) = text(spec, it, f) {
            hay.push('\n');
            hay.push_str(&t.to_lowercase());
        }
    }
    for t in texts(spec, it, "options") {
        hay.push('\n');
        hay.push_str(&t.to_lowercase());
    }
    q.to_lowercase().split_whitespace().all(|w| hay.contains(w))
}

/// The list: newest decided first, undated last, then by number.
pub fn list_from(v: &View, schema: &dyn Schema, q: &DecisionQuery) -> Value {
    let mut rows: Vec<(String, u64, Value)> = Vec::new();
    for (n, it) in &v.items {
        if !is_decision(it) {
            continue;
        }
        let spec = schema.kind(&it.kind);
        let id = display(*n);
        let superseded_by = supersede_ends(v, schema, *n, false);
        let superseded = !superseded_by.is_empty();
        let status = status_of(spec, it);
        if let Some(want) = &q.status
            && !(want == "superseded" && superseded || *want == status)
        {
            continue;
        }
        if let Some(words) = &q.q
            && !matches(spec, it, &id, words)
        {
            continue;
        }
        let date = date_of(spec, it);
        let sort = date
            .as_deref()
            .map(|d| d.chars().take(10).collect::<String>())
            .unwrap_or_default();
        rows.push((
            sort,
            *n,
            json!({
                "id": id,
                "kind": if it.kind == LEGACY { "legacy" } else { "decision" },
                "title": title_of(spec, it),
                "status": status,
                "date": date,
                "superseded": superseded,
                "superseded_by": superseded_by,
                "supersedes": supersede_ends(v, schema, *n, true),
            }),
        ));
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let total = rows.len();
    let rows: Vec<Value> = rows.into_iter().take(MAX_ROWS).map(|r| r.2).collect();
    json!({"total": total, "truncated": total > rows.len(), "rows": rows})
}

/// The other links of a decision, out and in, to things that may be named.
fn related(v: &View, schema: &dyn Schema, n: u64) -> Vec<Value> {
    let mut out = Vec::new();
    let out_links = v.links_out(n).into_iter().map(|l| ("out", l));
    let mut links: Vec<_> = out_links
        .chain(v.backlinks(n).into_iter().map(|l| ("in", l)))
        .collect();
    // links made by hand first: text mentions never push them past the cap
    links.sort_by_key(|(_, l)| l.from_text());
    for (dir, l) in links {
        if !l.live() || l.ty == SUPERSEDES {
            continue;
        }
        let end = if dir == "out" { &l.to } else { &l.from };
        let mut o = Map::new();
        o.insert("ty".into(), json!(l.ty));
        o.insert("dir".into(), json!(dir));
        if l.from_text() {
            o.insert("from_text".into(), json!(true));
        }
        match id_of_ref(end) {
            Some(id) => {
                let Some(Value::Object(m)) = named(v, schema, id) else {
                    continue;
                };
                o.extend(m);
            }
            // a GitHub reference is outside data and shown as given; any
            // other outside end (a URL, a blob) is left out
            None => match end.to_string() {
                s if s.starts_with("gh:") => {
                    o.insert("ref".into(), json!(clip(&s, 200)));
                }
                _ => continue,
            },
        }
        out.push(Value::Object(o));
        if out.len() == MAX_RELATED {
            return out;
        }
    }
    out
}

/// One decision. `None` for an id that is not a live decision.
pub fn detail_from(v: &View, schema: &dyn Schema, id: &str) -> Option<Value> {
    let (prefix, num) = id.split_once('-')?;
    let n = flynnos_items::ids::make_id(prefix, num.parse().ok()?)?;
    let it = v.items.get(&n).filter(|it| is_decision(it))?;
    let spec = schema.kind(&it.kind);
    let legacy = it.kind == LEGACY;
    let superseded_by = supersede_ends(v, schema, n, false);
    let words = (!legacy)
        .then(|| raw_text(spec, it, "words"))
        .flatten()
        .map(|w| {
            let label = text(spec, it, "words_label").map(|l| clip(l, 40));
            // no label is not a yes: unlabelled words count as unconfirmed
            let confirmed = label.as_deref().is_some_and(|l| OWNER_LABELS.contains(&l));
            json!({"text": w, "label": label, "confirmed": confirmed})
        });
    Some(json!({
        "id": display(n),
        "kind": if legacy { "legacy" } else { "decision" },
        "title": title_of(spec, it),
        "status": status_of(spec, it),
        "date": date_of(spec, it),
        "superseded": !superseded_by.is_empty(),
        "superseded_by": superseded_by,
        "supersedes": supersede_ends(v, schema, n, true),
        "question": text(spec, it, "question"),
        "words": words,
        "reading": (!legacy).then(|| text(spec, it, "reading")).flatten(),
        "options": texts(spec, it, "options"),
        "outcome": text(spec, it, "outcome"),
        "body": (!legacy).then(|| text(spec, it, "body")).flatten(),
        "recorded_text": legacy.then(|| text(spec, it, "md")).flatten(),
        "heading": legacy.then(|| text(spec, it, "heading")).flatten(),
        "who": legacy.then(|| text(spec, it, "who")).flatten(),
        "amends": texts(spec, it, "amends"),
        "addenda": addenda(spec, it),
        "source": text(spec, it, "source"),
        "recorded_by": it.created.agent,
        "recorded_at": it.created.t,
        "links": related(v, schema, n),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_items::ids::make_id;
    use flynnos_items::model::{FieldMap, Meta};
    use flynnos_items::schema::{FieldSpec, FieldType, LinkType};
    use flynnos_links::{LinkRecord, Ref};

    fn text_field(name: &str) -> FieldSpec {
        FieldSpec::new(name, FieldType::Text { max: 10_000 }, false, name)
    }

    fn sensitive(name: &str) -> FieldSpec {
        FieldSpec::new(
            name,
            FieldType::Sensitive(Box::new(FieldType::Text { max: 10_000 })),
            false,
            name,
        )
    }

    struct S(Vec<KindSpec>);
    impl Schema for S {
        fn name(&self) -> &str {
            "dec/1"
        }
        fn kinds(&self) -> &[KindSpec] {
            &self.0
        }
        fn link_types(&self) -> &[LinkType] {
            &[]
        }
        fn summary_fields(&self) -> &[&str] {
            &[]
        }
    }

    /// Decision kind with `reading` marked sensitive when `private_reading`.
    fn schema(private_reading: bool) -> S {
        let mut dec = vec![FieldSpec::new(
            "title",
            FieldType::Text { max: 200 },
            true,
            "title",
        )];
        for f in [
            "status",
            "decided_at",
            "question",
            "words",
            "words_label",
            "outcome",
            "body",
            "source",
        ] {
            dec.push(text_field(f));
        }
        dec.push(if private_reading {
            sensitive("reading")
        } else {
            text_field("reading")
        });
        dec.push(FieldSpec::new(
            "options",
            FieldType::TextList {
                max_items: 8,
                max_len: 200,
            },
            false,
            "options",
        ));
        S(vec![
            KindSpec {
                name: DECISION.into(),
                prefix: "F".into(),
                parent_kinds: vec![],
                fields: dec,
            },
            KindSpec {
                name: LEGACY.into(),
                prefix: "D".into(),
                parent_kinds: vec![],
                fields: vec![
                    FieldSpec::new("title", FieldType::Text { max: 200 }, true, "title"),
                    text_field("decided_at"),
                    text_field("md"),
                    text_field("who"),
                ],
            },
            KindSpec {
                name: "person".into(),
                prefix: "PE".into(),
                parent_kinds: vec![],
                fields: vec![FieldSpec::new(
                    "title",
                    FieldType::Text { max: 200 },
                    true,
                    "name",
                )],
            },
            KindSpec {
                name: "task".into(),
                prefix: "FT".into(),
                parent_kinds: vec![],
                fields: vec![FieldSpec::new(
                    "title",
                    FieldType::Text { max: 200 },
                    true,
                    "title",
                )],
            },
        ])
    }

    fn meta() -> Meta {
        Meta {
            rc: 1,
            t: 1_000,
            agent: "claude".into(),
            session: "s".into(),
            wv: 0,
        }
    }

    fn put(v: &mut View, prefix: &str, num: u64, kind: &str, fields: Value, voided: bool) -> u64 {
        let id = make_id(prefix, num).unwrap();
        let fields: FieldMap = fields.as_object().unwrap().clone();
        v.items.insert(
            id,
            ItemState {
                id,
                kind: kind.into(),
                fields,
                parent: None,
                links: vec![],
                closed: None,
                voided,
                version: 1,
                created: meta(),
                updated: meta(),
                history: vec![],
            },
        );
        id
    }

    fn link(v: &mut View, no: u64, from: &str, ty: &str, to: &str) {
        let r = |s: &str| {
            let (p, n) = s.split_once('-').unwrap();
            Ref::item(p, n.parse().unwrap())
        };
        v.links.add(LinkRecord {
            no,
            from: r(from),
            ty: ty.into(),
            to: r(to),
            note: None,
            anchor: None,
            meta: None,
            by: "claude".into(),
            session: "s".into(),
            at: 1,
            seq: no,
            removed: None,
            unverified: false,
        });
    }

    /// F-1 (old, decided) superseded by F-2; F-3 a suggestion; D-1 legacy;
    /// PE-1 a person; FT-1 a task; F-4 voided.
    fn fixture() -> View {
        let mut v = View::default();
        put(
            &mut v,
            "F",
            1,
            DECISION,
            json!({"title": "Synthetic old choice", "status": "decided",
                   "decided_at": "2026-01-05", "words": "  exact  words, kept as typed  ",
                   "words_label": "owner", "reading": "Claude reads this as old",
                   "options": ["alpha", "beta"]}),
            false,
        );
        put(
            &mut v,
            "F",
            2,
            DECISION,
            json!({"title": "Synthetic new choice", "status": "decided",
                   "decided_at": "2026-03-09", "words": "said in chat, relayed",
                   "words_label": "relayed", "reading": "A reading, apart"}),
            false,
        );
        put(
            &mut v,
            "F",
            3,
            DECISION,
            json!({"title": "Synthetic suggestion", "reading": "maybe"}),
            false,
        );
        put(
            &mut v,
            "D",
            1,
            LEGACY,
            json!({"title": "Synthetic legacy call", "decided_at": "2025-11-02",
                   "md": "The legacy text, verbatim.", "who": "owner"}),
            false,
        );
        put(
            &mut v,
            "F",
            4,
            DECISION,
            json!({"title": "Synthetic voided"}),
            true,
        );
        put(
            &mut v,
            "PE",
            1,
            "person",
            json!({"title": "Synthetic Person Name"}),
            false,
        );
        put(
            &mut v,
            "FT",
            1,
            "task",
            json!({"title": "Synthetic follow-up task"}),
            false,
        );
        link(&mut v, 1, "F-002", SUPERSEDES, "F-001");
        link(&mut v, 2, "F-002", "sparked", "FT-1");
        link(&mut v, 3, "PE-1", "about", "F-002");
        link(&mut v, 4, "F-002", "about", "PE-1");
        v
    }

    fn all() -> DecisionQuery {
        DecisionQuery::default()
    }

    fn ids(list: &Value) -> Vec<String> {
        list["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn the_list_has_decisions_only_newest_first_and_never_a_person_or_a_void() {
        let v = fixture();
        let l = list_from(&v, &schema(false), &all());
        assert_eq!(ids(&l), ["F-002", "F-001", "D-001", "F-003"]);
        assert_eq!(l["total"], 4);
        assert_eq!(l["truncated"], false);
        let text = l.to_string();
        assert!(!text.contains("Synthetic Person Name") && !text.contains("PE-"));
        assert!(!text.contains("Synthetic voided") && !text.contains("FT-1"));
    }

    #[test]
    fn a_superseded_decision_is_marked_and_linked_both_ways_not_hidden() {
        let v = fixture();
        let l = list_from(&v, &schema(false), &all());
        let rows = l["rows"].as_array().unwrap();
        let old = rows.iter().find(|r| r["id"] == "F-001").unwrap();
        assert_eq!(old["superseded"], true);
        assert_eq!(old["superseded_by"][0]["id"], "F-002");
        assert_eq!(old["superseded_by"][0]["title"], "Synthetic new choice");
        let new = rows.iter().find(|r| r["id"] == "F-002").unwrap();
        assert_eq!(new["superseded"], false);
        assert_eq!(new["supersedes"][0]["id"], "F-001");
        // the filter finds it, and the other statuses do not leave it out
        let sup = list_from(
            &v,
            &schema(false),
            &DecisionQuery {
                status: Some("superseded".into()),
                ..all()
            },
        );
        assert_eq!(ids(&sup), ["F-001"]);
        // a removed link is no supersession
        let mut v2 = fixture();
        let rec = v2.links.get(1).cloned().unwrap();
        v2.links.remove(
            rec.no,
            flynnos_links::Removal {
                by: "claude".into(),
                at: 2,
                seq: 9,
            },
        );
        let l = list_from(&v2, &schema(false), &all());
        assert!(
            l["rows"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["superseded"] == false)
        );
    }

    #[test]
    fn a_record_with_no_status_is_a_suggestion_never_decided() {
        let v = fixture();
        let l = list_from(&v, &schema(false), &all());
        let s = l["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == "F-003")
            .unwrap();
        assert_eq!(s["status"], "proposed");
        let dec = list_from(
            &v,
            &schema(false),
            &DecisionQuery {
                status: Some("decided".into()),
                ..all()
            },
        );
        assert!(!ids(&dec).contains(&"F-003".to_string()));
        let legacy = list_from(
            &v,
            &schema(false),
            &DecisionQuery {
                status: Some("recorded".into()),
                ..all()
            },
        );
        assert_eq!(ids(&legacy), ["D-001"]);
    }

    #[test]
    fn search_looks_in_the_words_and_every_word_must_match() {
        let v = fixture();
        let q = |t: &str| DecisionQuery {
            q: Some(t.into()),
            ..all()
        };
        assert_eq!(
            ids(&list_from(&v, &schema(false), &q("EXACT typed"))),
            ["F-001"]
        );
        assert_eq!(
            ids(&list_from(&v, &schema(false), &q("legacy verbatim"))),
            ["D-001"]
        );
        assert_eq!(ids(&list_from(&v, &schema(false), &q("f-003"))), ["F-003"]);
        assert!(ids(&list_from(&v, &schema(false), &q("exact nothing"))).is_empty());
        // a person's name is not searchable through a decision
        assert!(ids(&list_from(&v, &schema(false), &q("Person"))).is_empty());
    }

    #[test]
    fn the_detail_keeps_his_words_apart_from_the_reading_and_labels_them() {
        let v = fixture();
        let d = detail_from(&v, &schema(false), "F-001").unwrap();
        // exact: not trimmed, not collapsed
        assert_eq!(d["words"]["text"], "  exact  words, kept as typed  ");
        assert_eq!(d["words"]["label"], "owner");
        assert_eq!(d["words"]["confirmed"], true);
        assert_eq!(d["reading"], "Claude reads this as old");
        assert_eq!(d["options"], json!(["alpha", "beta"]));
        assert_eq!(d["superseded"], true);
        assert_eq!(d["superseded_by"][0]["id"], "F-002");
        // relayed words are not confirmed
        let d = detail_from(&v, &schema(false), "F-002").unwrap();
        assert_eq!(d["words"]["label"], "relayed");
        assert_eq!(d["words"]["confirmed"], false);
        assert_eq!(d["supersedes"][0]["id"], "F-001");
        // no words: no words object, and the reading is still its own field
        let d = detail_from(&v, &schema(false), "F-003").unwrap();
        assert!(d["words"].is_null());
        assert_eq!(d["reading"], "maybe");
        assert_eq!(d["status"], "proposed");
    }

    #[test]
    fn words_with_no_label_are_not_taken_as_confirmed() {
        let mut v = View::default();
        put(
            &mut v,
            "F",
            9,
            DECISION,
            json!({"title": "Synthetic", "words": "unlabelled words"}),
            false,
        );
        let d = detail_from(&v, &schema(false), "F-9").unwrap();
        assert!(d["words"]["label"].is_null());
        assert_eq!(d["words"]["confirmed"], false);
    }

    #[test]
    fn whitespace_only_words_are_kept_as_stored_and_undeclared_fields_are_not_read() {
        let mut v = View::default();
        put(
            &mut v,
            "F",
            8,
            DECISION,
            json!({"title": "Synthetic", "words": "  \n ", "words_label": "owner",
                   "not_in_schema": "hidden"}),
            false,
        );
        let d = detail_from(&v, &schema(false), "F-8").unwrap();
        assert_eq!(d["words"]["text"], "  \n ");
        let it = v.items.get(&make_id("F", 8).unwrap()).unwrap();
        let s = schema(false);
        assert!(text(s.kind(DECISION), it, "not_in_schema").is_none());
    }

    #[test]
    fn a_legacy_decision_shows_its_recorded_text_and_no_words() {
        let v = fixture();
        let d = detail_from(&v, &schema(false), "D-1").unwrap();
        assert_eq!(d["id"], "D-001");
        assert_eq!(d["kind"], "legacy");
        assert_eq!(d["status"], "recorded");
        assert_eq!(d["recorded_text"], "The legacy text, verbatim.");
        assert!(d["words"].is_null() && d["reading"].is_null());
    }

    #[test]
    fn a_sensitive_field_is_dropped_everywhere() {
        let v = fixture();
        let d = detail_from(&v, &schema(true), "F-002").unwrap();
        assert!(d["reading"].is_null());
        assert!(!d.to_string().contains("A reading, apart"));
        let l = list_from(&v, &schema(true), &all());
        assert!(!l.to_string().contains("reading"));
        // and it cannot be searched for
        let q = DecisionQuery {
            q: Some("apart".into()),
            ..all()
        };
        assert!(ids(&list_from(&v, &schema(true), &q)).is_empty());
        // a sensitive title is no title
        let mut s = schema(false);
        s.0[0].fields[0].ty = FieldType::Sensitive(Box::new(FieldType::Text { max: 200 }));
        let l = list_from(&v, &s, &all());
        assert!(!l.to_string().contains("Synthetic old choice"));
    }

    #[test]
    fn person_records_are_never_named_in_a_decisions_links() {
        let v = fixture();
        let d = detail_from(&v, &schema(false), "F-002").unwrap();
        let links = d["links"].as_array().unwrap();
        // the task is named; the person (out and in) is not
        assert_eq!(links.len(), 1);
        assert_eq!(links[0]["id"], "FT-1");
        assert_eq!(links[0]["ty"], "sparked");
        assert_eq!(links[0]["dir"], "out");
        let text = d.to_string();
        assert!(!text.contains("PE-1") && !text.contains("Synthetic Person Name"));
        // and a person id is not a decision
        assert!(detail_from(&v, &schema(false), "PE-1").is_none());
        assert!(detail_from(&v, &schema(false), "FT-1").is_none());
    }

    #[test]
    fn a_voided_or_missing_decision_has_no_detail() {
        let v = fixture();
        assert!(detail_from(&v, &schema(false), "F-004").is_none());
        assert!(detail_from(&v, &schema(false), "F-99").is_none());
        assert!(detail_from(&v, &schema(false), "nonsense").is_none());
        assert!(detail_from(&v, &schema(false), "F-0").is_none());
    }
}

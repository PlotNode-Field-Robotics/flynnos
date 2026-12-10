//! What the Portal's item page needs from the store (stage 5).
//!
//! [`StoreItem`] answers `GET /api/v1/items/{id}` from the item store's read
//! model: one item, as the page shows it. Like the find index it is an
//! allowlist, never a dump:
//!
//! * **Fields.** Only fields the kind's schema names, in the schema's order,
//!   and never one whose type is (or holds anything) marked sensitive. A kind
//!   the schema does not know gets no fields. The names of withheld fields are
//!   not sent either, and neither are the names of sensitive fields in the
//!   history.
//! * **People records** (`person`, [`HIDDEN_KINDS`]) follow the strictest
//!   privacy class (RL-53): the page refuses them exactly as it refuses an id
//!   that does not exist (404), and they are left out of the parent, children
//!   and links of every other item. That is the same line the Find index
//!   draws (it lists none), so what the page can show is never more than what
//!   Find could.
//! * **Provenance** (F-065.2): who wrote each change and from what kind of
//!   source, as a plain label: `flynn` (the owner or a person signed in),
//!   `agent` (any agent, whatever its name) or `outside` (a connector or other
//!   outside source). It is read from the role the kernel recorded with the
//!   write, the same rule the MCP `brief` uses, never from anything the
//!   writer said about itself.
//! * **History**: the newest changes first, each with who, when, the label,
//!   what kind of change, which (plain) fields, and the reasons the writer
//!   gave. Claims and link records are bookkeeping and are left out.
//! * **Links and children**: ids, kinds and titles of the other end, for live
//!   links only, and only for ends that exist, are not voided and are not
//!   hidden kinds. An end outside the store (a URL, a GitHub issue) is sent as
//!   its text, marked `external`.
//!
//! * **Attachments**: the live `attachment` links out of the item whose blob
//!   is recorded, as `{link, hash, filename, caption, size, mime, inline}`;
//!   `inline` says whether the download route would show the file in the
//!   browser (an image, a PDF, plain text) or only save it. The file itself is
//!   served by `GET /api/v1/blob/<hash>` ([`visible_blob`] is its rule: a blob
//!   is served only while at least one item the page may show has it).
//!   Attachments are links, never field values, so no sensitive field can
//!   carry one.
//!
//! No comments are sent yet (a later step with the editor).

use crate::portal_find::{HIDDEN_KINDS, TITLE_FIELDS, clip, plain_str};
use flynnos_items::ids::display;
use flynnos_items::model::{ATTACHMENT, Event, ItemState, Meta, View, id_of_ref};
use flynnos_items::plan::parse_id;
use flynnos_items::schema::{FieldType, KindSpec, Schema};
use flynnos_items::store::{ItemReader, reasons_of};
use flynnos_portal_api::{ItemAnswer, ItemSource, markup_name, served_type};
use serde_json::{Value, json};

const MAX_TITLE: usize = 200;
const MAX_TEXT: usize = 20_000;
const MAX_HISTORY: usize = 50;
const MAX_REASONS: usize = 3;
const MAX_REASON: usize = 300;
const MAX_RELATED: usize = 100;
const MAX_EXTERNAL: usize = 300;
const MAX_ATTACHMENTS: usize = 100;
const MAX_FILENAME: usize = 255;
const MAX_CAPTION: usize = 500;

/// The item source over the store's read model.
pub struct StoreItem<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
}

impl<S: disc::Store> StoreItem<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>) -> Self {
        StoreItem { reader }
    }
}

impl<S: disc::Store + Send + Sync + 'static> ItemSource for StoreItem<S>
where
    S::Error: std::fmt::Debug,
{
    fn item(&self, id: &str) -> ItemAnswer {
        let schema = self.reader.schema().clone();
        let Ok(n) = parse_id(&*schema, id) else {
            return ItemAnswer::NotFound;
        };
        self.reader
            .read(|v, _| render(&*schema, v, n))
            .map_or(ItemAnswer::NotFound, ItemAnswer::Found)
    }
}

/// Does this type, or anything inside it, carry the sensitive mark?
fn holds_sensitive(ty: &FieldType) -> bool {
    match ty {
        FieldType::Sensitive(_) => true,
        FieldType::Object { fields } => fields.iter().any(|f| holds_sensitive(&f.ty)),
        FieldType::List { item, .. } => holds_sensitive(item),
        FieldType::OneOf(options) => options.iter().any(holds_sensitive),
        _ => false,
    }
}

/// A short word for how the page should draw a field of this type.
fn type_word(ty: &FieldType) -> &'static str {
    match ty {
        FieldType::Markdown { .. } => "markdown",
        FieldType::Checklist { .. } => "checklist",
        FieldType::Bool => "bool",
        FieldType::Int { .. } | FieldType::Number { .. } => "number",
        FieldType::Enum(_) => "enum",
        FieldType::TextList { .. } | FieldType::SlugList { .. } | FieldType::List { .. } => "list",
        FieldType::When => "date",
        FieldType::Money => "money",
        FieldType::Ref { .. } => "ref",
        FieldType::Object { .. } => "object",
        _ => "text",
    }
}

/// A field of `spec` the page may show: known to the schema, and not
/// sensitive anywhere inside.
fn showable<'a>(spec: &'a KindSpec, name: &str) -> Option<&'a flynnos_items::schema::FieldSpec> {
    spec.field(name).filter(|f| !holds_sensitive(&f.ty))
}

fn clip_value(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(clip(s, MAX_TEXT)),
        other => other.clone(),
    }
}

fn title_of(spec: Option<&KindSpec>, it: &ItemState) -> Option<String> {
    let spec = spec?;
    TITLE_FIELDS
        .iter()
        .find_map(|f| plain_str(spec, it, f))
        .map(|t| clip(t, MAX_TITLE))
}

/// The provenance label of a write: from the role the kernel recorded for it.
fn prov_of(v: &View, m: &Meta) -> &'static str {
    let role = v
        .journal
        .get(&m.rc)
        .and_then(|j| j.blob.get("role"))
        .and_then(Value::as_str);
    match role {
        Some("owner" | "human") => "flynn",
        Some("connector" | "outside") => "outside",
        _ => "agent",
    }
}

/// May the Portal show this item at all? Not voided, not a hidden kind
/// (people records). The one rule the item page, its peers and the file
/// download all use.
fn shown(it: &ItemState) -> bool {
    !it.voided && !HIDDEN_KINDS.contains(&it.kind.as_str())
}

/// The hash in a link end that names a blob (`blob:sha256:<hex>`).
fn blob_hash(end: &impl std::fmt::Display) -> Option<String> {
    end.to_string()
        .strip_prefix("blob:sha256:")
        .map(str::to_owned)
}

/// A name or caption from an attachment's link metadata, cut to length.
fn meta_text(meta: Option<&Value>, key: &str, max: usize) -> Option<String> {
    meta?.get(key)?.as_str().map(|t| clip(t, max))
}

/// A stored blob the download route may serve, with what it needs to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisibleBlob {
    /// The stored media type (sniffed from the bytes at upload).
    pub mime: String,
    /// The recorded size; the file on disk must match it.
    pub size: u64,
    /// The name of the first live attachment on a shown item.
    pub filename: String,
    /// May the browser show it? False when any name it is attached under on a
    /// shown item is markup. The item page's `inline` flag and the route's
    /// headers both come from this, so they cannot disagree.
    pub show: bool,
}

/// The rule for `GET /api/v1/blob/<hash>`: the blob is recorded, at least one
/// live `attachment` link to it comes from an item the page may show
/// ([`shown`]: not voided, not a hidden kind), and **no** live attachment link
/// to it comes from a hidden kind (a people record, voided or not, RL-53).
/// That last part fails closed: someone attaching a person's file hash to a
/// visible item must not make the file reachable. Anything else is `None`,
/// the same as a hash nobody ever stored.
pub fn visible_blob(v: &View, hash: &str) -> Option<VisibleBlob> {
    let blob = v.blobs.get(hash)?;
    let mut first: Option<String> = None;
    let mut show = true;
    for r in v.blob_attachments(hash) {
        if !r.live() || r.ty != ATTACHMENT {
            continue;
        }
        let Some(it) = id_of_ref(&r.from).and_then(|id| v.items.get(&id)) else {
            continue;
        };
        if HIDDEN_KINDS.contains(&it.kind.as_str()) {
            return None;
        }
        if !shown(it) {
            continue;
        }
        let name = meta_text(r.meta.as_ref(), "filename", MAX_FILENAME)
            .unwrap_or_else(|| "file".to_string());
        show &= !markup_name(&name);
        first.get_or_insert(name);
    }
    Some(VisibleBlob {
        mime: blob.mime.clone(),
        size: blob.size,
        filename: first?,
        show,
    })
}

/// The attachments of a shown item, as the page lists them: only those
/// [`visible_blob`] would serve.
fn attachments_of(v: &View, n: u64) -> Vec<Value> {
    v.attachments_of(n)
        .into_iter()
        .filter(|r| r.live())
        .filter_map(|r| {
            let hash = blob_hash(&r.to)?;
            let vis = visible_blob(v, &hash)?;
            let filename = meta_text(r.meta.as_ref(), "filename", MAX_FILENAME)
                .unwrap_or_else(|| "file".to_string());
            Some(json!({
                "link": r.display(),
                "hash": hash,
                "filename": filename,
                "caption": meta_text(r.meta.as_ref(), "caption", MAX_CAPTION),
                "size": vis.size,
                "mime": vis.mime,
                "inline": served_type(&vis.mime).1 && vis.show,
            }))
        })
        .take(MAX_ATTACHMENTS)
        .collect()
}

/// `{id, kind, title}` of another item, or `None` when the page must not name
/// it (missing, voided, or a hidden kind).
fn peer(schema: &dyn Schema, v: &View, id: u64) -> Option<Value> {
    let it = v.items.get(&id)?;
    if !shown(it) {
        return None;
    }
    Some(json!({
        "id": display(id),
        "kind": it.kind,
        "title": title_of(schema.kind(&it.kind), it),
    }))
}

fn plain_names<'a>(
    spec: Option<&KindSpec>,
    names: impl Iterator<Item = &'a String>,
) -> Vec<String> {
    let Some(spec) = spec else { return Vec::new() };
    names
        .filter(|n| showable(spec, n).is_some())
        .cloned()
        .collect()
}

fn history_of(
    schema: &dyn Schema,
    v: &View,
    it: &ItemState,
    spec: Option<&KindSpec>,
) -> Vec<Value> {
    let _ = schema;
    let mut out = Vec::new();
    for h in it.history.iter().rev() {
        // A reason is free text and may quote what it was about, so it is
        // sent only when everything the change touched is plain.
        let mut reasons_ok = true;
        let (what, fields): (&str, Vec<String>) = match &h.ev {
            Event::Created { .. } => ("created", Vec::new()),
            Event::Patched { set, unset, .. } => {
                let touched: Vec<&String> = set.keys().chain(unset.iter()).collect();
                let plain = plain_names(spec, touched.iter().copied());
                reasons_ok = plain.len() == touched.len();
                ("changed", plain)
            }
            Event::Moved { .. } => ("moved", Vec::new()),
            Event::Tagged { .. } => {
                let plain = plain_names(spec, ["tags".to_string()].iter());
                reasons_ok = !plain.is_empty();
                ("tagged", plain)
            }
            Event::Closed { .. } => ("closed", Vec::new()),
            Event::Reopened { .. } => ("reopened", Vec::new()),
            Event::KindChanged { .. } => {
                reasons_ok = false;
                ("kind_changed", Vec::new())
            }
            // claims, comments, link records and the rest are bookkeeping
            _ => continue,
        };
        // A write from before FT-347 has no `reasons_at`: its reasons cannot be
        // tied to this item (they may be about another item or a person), so
        // none are sent.
        let why: Vec<String> = v
            .journal
            .get(&h.meta.rc)
            .filter(|j| reasons_ok && j.blob.get("reasons_at").is_some_and(Value::is_object))
            .map(|j| reasons_of(&j.blob, it.id))
            .unwrap_or_default()
            .iter()
            .take(MAX_REASONS)
            .map(|r| clip(r, MAX_REASON))
            .collect();
        out.push(json!({
            "seq": h.seq,
            "t": h.meta.t,
            "by": h.meta.agent,
            "prov": prov_of(v, &h.meta),
            "what": what,
            "fields": fields,
            "why": why,
        }));
        if out.len() == MAX_HISTORY {
            break;
        }
    }
    out
}

fn links_of(schema: &dyn Schema, v: &View, n: u64) -> Vec<Value> {
    let mut out = Vec::new();
    let ends = v
        .links_out(n)
        .into_iter()
        .map(|r| ("out", r, &r.to))
        .chain(v.backlinks(n).into_iter().map(|r| ("in", r, &r.from)));
    for (dir, rec, far) in ends {
        if out.len() == MAX_RELATED {
            break;
        }
        // files are listed as attachments, not as outside links
        if rec.ty == ATTACHMENT && blob_hash(far).is_some() {
            continue;
        }
        match id_of_ref(far) {
            Some(id) => {
                if let Some(Value::Object(mut o)) = peer(schema, v, id) {
                    o.insert("ty".into(), json!(rec.ty));
                    o.insert("dir".into(), json!(dir));
                    out.push(Value::Object(o));
                }
            }
            None => out.push(json!({
                "ty": rec.ty,
                "dir": dir,
                "ref": clip(&far.to_string(), MAX_EXTERNAL),
                "external": true,
            })),
        }
    }
    out
}

/// The page's JSON for item `n`, or `None` when the page must say not found.
pub fn render(schema: &dyn Schema, v: &View, n: u64) -> Option<Value> {
    let it = v.items.get(&n)?;
    if !shown(it) {
        return None;
    }
    let spec = schema.kind(&it.kind);
    let fields: Vec<Value> = spec
        .map(|s| {
            s.fields
                .iter()
                .filter(|f| !holds_sensitive(&f.ty))
                .filter_map(|f| {
                    let val = it.fields.get(&f.name)?;
                    Some(json!({
                        "name": f.name,
                        "type": type_word(&f.ty),
                        "value": clip_value(val),
                    }))
                })
                .collect()
        })
        .unwrap_or_default();
    let created_by = it.history.first().map(|h| &h.meta).unwrap_or(&it.created);
    // no history: nobody can be named as the source, the lowest label (RL-78)
    let creator_prov = it
        .history
        .first()
        .map_or("outside", |h| prov_of(v, &h.meta));
    let children: Vec<Value> = v
        .children
        .get(&n)
        .into_iter()
        .flatten()
        .filter_map(|c| peer(schema, v, *c))
        .take(MAX_RELATED)
        .collect();
    Some(json!({
        "id": display(n),
        "kind": it.kind,
        "v": flynnos_items::engine::version_token(it.version),
        "title": title_of(spec, it),
        "created": it.created.t,
        "updated": it.updated.t,
        "closed": it.closed.as_ref().map(|c| json!({
            "t": c.t,
            "by": c.agent,
        })),
        "provenance": {
            "by": created_by.agent,
            "prov": creator_prov,
        },
        "fields": fields,
        "parent": it.parent.and_then(|p| peer(schema, v, p)),
        "children": children,
        "links": links_of(schema, v, n),
        "attachments": attachments_of(v, n),
        "history": history_of(schema, v, it, spec),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_items::model::JournalRec;
    use flynnos_items::schema::{FieldSpec, LinkType};
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_items::{Schema, TestSchema};
    use flynnos_links::{LinkRecord, Ref};
    use flynnos_tron::{Plugins, Principal, Tron, TronConfig};
    use std::collections::BTreeMap;
    use std::sync::Arc;

    struct Sch(Vec<KindSpec>);

    impl Schema for Sch {
        fn name(&self) -> &str {
            "item-test/1"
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

    fn text(name: &str) -> FieldSpec {
        FieldSpec::new(name, FieldType::Text { max: 4000 }, false, "text")
    }

    fn sensitive(name: &str) -> FieldSpec {
        FieldSpec::new(
            name,
            FieldType::Sensitive(Box::new(FieldType::Text { max: 4000 })),
            false,
            "sensitive",
        )
    }

    fn schema() -> Sch {
        Sch(vec![
            KindSpec {
                name: "note".into(),
                prefix: "FT".into(),
                parent_kinds: vec![],
                fields: vec![
                    FieldSpec::new("title", FieldType::Text { max: 200 }, true, "title"),
                    text("body"),
                    sensitive("secret"),
                    FieldSpec::new(
                        "nested",
                        FieldType::Object {
                            fields: vec![text("a"), sensitive("b")],
                        },
                        false,
                        "holds a sensitive part",
                    ),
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
            },
            KindSpec {
                name: "person".into(),
                prefix: "PE".into(),
                parent_kinds: vec![],
                fields: vec![text("title")],
            },
        ])
    }

    fn meta(rc: u64, t: i64, agent: &str) -> Meta {
        Meta {
            rc,
            t,
            agent: agent.into(),
            session: "s".into(),
        }
    }

    fn item(n: u64, kind: &str, fields: Value) -> ItemState {
        ItemState {
            id: n,
            kind: kind.into(),
            fields: fields.as_object().unwrap().clone(),
            parent: None,
            links: Vec::new(),
            closed: None,
            voided: false,
            version: 2,
            created: meta(1, 100, "desk-a"),
            updated: meta(2, 200, "flynn"),
            history: Vec::new(),
        }
    }

    fn journal(no: u64, role: &str, reasons: Value) -> JournalRec {
        // reasons are tied to the item they were given for (`reasons_at`)
        let at = if reasons.as_object().is_some_and(|o| !o.is_empty()) {
            json!({"FT-1": [0]})
        } else {
            json!({})
        };
        JournalRec {
            no,
            meta: meta(no, 0, "x"),
            blob: json!({"role": role, "reasons": reasons, "reasons_at": at}),
            touched: BTreeMap::new(),
            first_seq: 0,
            count: 1,
        }
    }

    const NOTE: u64 = 1;

    /// A view with a note (agent wrote it, Flynn changed a field), a child, a
    /// link to a synthetic person, an external link and a voided neighbour.
    fn view() -> View {
        let mut v = View::default();
        let mut note = item(
            NOTE,
            "note",
            json!({
                "title": "Synthetic generator note",
                "body": "plain text",
                "secret": "synthetic-secret-value-9931",
                "nested": {"a": "visible-part", "b": "synthetic-nested-secret-5521"},
                "tags": ["home"],
                "unlisted": "synthetic-unlisted-7710"
            }),
        );
        note.history = vec![
            flynnos_items::model::HistEntry {
                version: 1,
                seq: 5,
                meta: meta(1, 100, "desk-a"),
                ev: Event::Created {
                    kind: "note".into(),
                    prefix: "FT".into(),
                    fields: serde_json::Map::new(),
                    parent: None,
                    links: vec![],
                },
            },
            flynnos_items::model::HistEntry {
                version: 2,
                seq: 9,
                meta: meta(2, 200, "flynn"),
                ev: Event::Patched {
                    set: json!({"body": "x", "secret": "synthetic-secret-value-9931"})
                        .as_object()
                        .unwrap()
                        .clone(),
                    unset: vec!["nested".into()],
                    before: serde_json::Map::new(),
                },
            },
        ];
        v.items.insert(NOTE, note);
        v.journal
            .insert(1, journal(1, "agent", json!({"0": "found while reading"})));
        v.journal.insert(2, journal(2, "human", json!({})));

        let child_id = flynnos_items::ids::make_id("FT", 2).unwrap();
        let mut child = item(child_id, "note", json!({"title": "Synthetic child"}));
        child.parent = Some(NOTE);
        v.items.insert(child_id, child);
        v.children.entry(NOTE).or_default().insert(child_id);

        let person_id = flynnos_items::ids::make_id("PE", 7).unwrap();
        v.items.insert(
            person_id,
            item(
                person_id,
                "person",
                json!({"title": "Synthetic Person Name"}),
            ),
        );
        let gone_id = flynnos_items::ids::make_id("FT", 3).unwrap();
        let mut gone = item(gone_id, "note", json!({"title": "Synthetic voided"}));
        gone.voided = true;
        v.items.insert(gone_id, gone);

        let item_ref = |p: &str, n: u64| Ref::Item {
            prefix: p.into(),
            num: n,
        };
        let rec = |no: u64, to: Ref| LinkRecord {
            no,
            from: item_ref("FT", 1),
            ty: "relates".into(),
            to,
            note: None,
            anchor: None,
            meta: None,
            by: "desk-a".into(),
            session: "s".into(),
            at: 0,
            seq: no,
            removed: None,
            unverified: false,
        };
        v.links.add(rec(1, item_ref("PE", 7)));
        v.links.add(rec(2, item_ref("FT", 3)));
        v.links.add(rec(3, item_ref("FT", 2)));
        v.links
            .add(rec(4, Ref::Url("https://example.test/x".into())));
        v
    }

    #[test]
    fn a_sensitive_field_is_never_sent_whole_or_in_part() {
        let s = schema();
        let out = render(&s, &view(), NOTE).unwrap();
        let text = out.to_string();
        for leak in [
            "synthetic-secret-value-9931",
            "synthetic-nested-secret-5521",
            "synthetic-unlisted-7710",
            "secret",
            "nested",
        ] {
            assert!(!text.contains(leak), "{leak} in {text}");
        }
        let names: Vec<&str> = out["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["title", "body", "tags"]);
        // the history names the plain field that changed, and only that
        let changed = &out["history"][0];
        assert_eq!(changed["what"], "changed");
        assert_eq!(changed["fields"], json!(["body"]));
    }

    #[test]
    fn provenance_comes_from_the_recorded_role() {
        let s = schema();
        let out = render(&s, &view(), NOTE).unwrap();
        assert_eq!(out["provenance"]["prov"], "agent");
        assert_eq!(out["provenance"]["by"], "desk-a");
        assert_eq!(out["history"][0]["prov"], "flynn");
        assert_eq!(out["history"][1]["prov"], "agent");
        assert_eq!(out["history"][1]["why"], json!(["found while reading"]));
        // a write whose role was not recorded reads as an agent's
        let mut v = view();
        v.journal.clear();
        let out = render(&s, &v, NOTE).unwrap();
        assert_eq!(out["history"][0]["prov"], "agent");
        v.journal.insert(2, journal(2, "connector", json!({})));
        assert_eq!(
            render(&s, &v, NOTE).unwrap()["history"][0]["prov"],
            "outside"
        );
    }

    #[test]
    fn a_person_record_is_refused_and_left_out_of_every_other_item() {
        let s = schema();
        let v = view();
        let person_id = flynnos_items::ids::make_id("PE", 7).unwrap();
        assert!(render(&s, &v, person_id).is_none());
        let text = render(&s, &v, NOTE).unwrap().to_string();
        assert!(!text.contains("Synthetic Person Name"), "{text}");
        assert!(!text.contains("PE-"), "{text}");
    }

    #[test]
    fn links_and_children_name_only_live_visible_ends() {
        let s = schema();
        let out = render(&s, &view(), NOTE).unwrap();
        let text = out.to_string();
        assert!(
            !text.contains("Synthetic voided") && !text.contains("FT-3"),
            "{text}"
        );
        let children = out["children"].as_array().unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0]["id"], "FT-2");
        assert_eq!(children[0]["title"], "Synthetic child");
        let links = out["links"].as_array().unwrap();
        // the child link and the external one remain
        assert_eq!(links.len(), 2, "{links:?}");
        assert!(links.iter().any(|l| l["id"] == "FT-2" && l["dir"] == "out"));
        assert!(
            links
                .iter()
                .any(|l| l["external"] == true && l["ref"].as_str().unwrap().starts_with("url:"))
        );
        // and the child sees its parent
        let child_id = flynnos_items::ids::make_id("FT", 2).unwrap();
        let c = render(&s, &view(), child_id).unwrap();
        assert_eq!(c["parent"]["id"], "FT-1");
        assert!(
            c["links"]
                .as_array()
                .unwrap()
                .iter()
                .any(|l| l["dir"] == "in")
        );
    }

    fn push_change(v: &mut View, seq: u64, rc: u64, ev: Event) {
        v.items
            .get_mut(&NOTE)
            .unwrap()
            .history
            .push(flynnos_items::model::HistEntry {
                version: 3,
                seq,
                meta: meta(rc, 300, "desk-a"),
                ev,
            });
    }

    fn all_why(out: &Value) -> Vec<String> {
        out["history"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|h| h["why"].as_array().unwrap().iter())
            .map(|w| w.as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn reasons_of_an_old_multi_item_write_are_not_sent() {
        let s = schema();
        let mut v = view();
        // a write from before `reasons_at`: one batch, reasons about a person
        // record and about this item, with no way to tell which is which
        v.journal.insert(
            3,
            JournalRec {
                no: 3,
                meta: meta(3, 0, "x"),
                blob: json!({"role": "agent", "reasons": {
                    "0": "synthetic-old-person-reason-8812",
                    "1": "synthetic-old-own-reason-8813"}}),
                touched: BTreeMap::new(),
                first_seq: 0,
                count: 1,
            },
        );
        push_change(
            &mut v,
            12,
            3,
            Event::Patched {
                set: json!({"body": "y"}).as_object().unwrap().clone(),
                unset: vec![],
                before: serde_json::Map::new(),
            },
        );
        let out = render(&s, &v, NOTE).unwrap();
        let text = out.to_string();
        assert!(!text.contains("synthetic-old-person-reason-8812"), "{text}");
        assert!(!text.contains("synthetic-old-own-reason-8813"), "{text}");
        assert_eq!(out["history"][0]["seq"], 12);
        assert_eq!(out["history"][0]["why"], json!([]));
    }

    #[test]
    fn a_reason_for_a_change_to_a_sensitive_or_unknown_field_is_not_sent() {
        let s = schema();
        let mut v = view();
        v.journal.insert(
            4,
            JournalRec {
                no: 4,
                meta: meta(4, 0, "x"),
                blob: json!({"role": "agent",
                    "reasons": {"0": "rotated to synthetic-reason-secret-4417"},
                    "reasons_at": {"FT-1": [0]}}),
                touched: BTreeMap::new(),
                first_seq: 0,
                count: 1,
            },
        );
        for (seq, set) in [
            (13, json!({"secret": "x"})),
            (14, json!({"body": "x", "secret": "x"})),
            (15, json!({"not_in_schema": "x"})),
        ] {
            push_change(
                &mut v,
                seq,
                4,
                Event::Patched {
                    set: set.as_object().unwrap().clone(),
                    unset: vec![],
                    before: serde_json::Map::new(),
                },
            );
        }
        let out = render(&s, &v, NOTE).unwrap();
        let text = out.to_string();
        assert!(!text.contains("synthetic-reason-secret-4417"), "{text}");
        assert!(
            all_why(&out)
                .iter()
                .all(|w| w != "rotated to synthetic-reason-secret-4417")
        );
        // the same reason on a change of plain fields only is sent
        push_change(
            &mut v,
            16,
            4,
            Event::Patched {
                set: json!({"body": "z"}).as_object().unwrap().clone(),
                unset: vec![],
                before: serde_json::Map::new(),
            },
        );
        let out = render(&s, &v, NOTE).unwrap();
        assert_eq!(
            out["history"][0]["why"],
            json!(["rotated to synthetic-reason-secret-4417"])
        );
    }

    #[test]
    fn an_item_with_no_history_is_labelled_outside() {
        let s = schema();
        let mut v = view();
        v.items.get_mut(&NOTE).unwrap().history.clear();
        let out = render(&s, &v, NOTE).unwrap();
        assert_eq!(out["provenance"]["prov"], "outside");
        assert_eq!(out["history"], json!([]));
    }

    #[test]
    fn a_voided_or_missing_item_is_not_found() {
        let s = schema();
        let v = view();
        let gone = flynnos_items::ids::make_id("FT", 3).unwrap();
        assert!(render(&s, &v, gone).is_none());
        assert!(render(&s, &v, flynnos_items::ids::make_id("FT", 99).unwrap()).is_none());
    }

    const H_OK: &str = "aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11";
    const H_PERSON: &str = "bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22";
    const H_VOID: &str = "cc33cc33cc33cc33cc33cc33cc33cc33cc33cc33cc33cc33cc33cc33cc33cc33";
    const H_LOOSE: &str = "dd44dd44dd44dd44dd44dd44dd44dd44dd44dd44dd44dd44dd44dd44dd44dd44";
    const H_BOTH: &str = "ee55ee55ee55ee55ee55ee55ee55ee55ee55ee55ee55ee55ee55ee55ee55ee55";

    /// `view()` plus five recorded blobs: one on the note, one only on the
    /// person record, one only on the voided item, one on nothing, and one
    /// on both the person and the note.
    fn view_with_blobs() -> View {
        let mut v = view();
        let blob = |no: u64, hash: &str, mime: &str| flynnos_items::model::BlobState {
            no,
            hash: hash.into(),
            size: 12,
            mime: mime.into(),
            seq: no,
            meta: meta(no, 50, "desk-a"),
        };
        for (i, (h, mime)) in [
            (H_OK, "image/png"),
            (H_PERSON, "application/pdf"),
            (H_VOID, "text/plain"),
            (H_LOOSE, "text/plain"),
            (H_BOTH, "application/pdf"),
        ]
        .into_iter()
        .enumerate()
        {
            v.blobs.insert(h.into(), blob(i as u64 + 1, h, mime));
        }
        let attach = |no: u64, from: Ref, hash: &str, name: &str| LinkRecord {
            no,
            from,
            ty: "attachment".into(),
            to: Ref::parse(&format!("blob:sha256:{hash}")).unwrap(),
            note: None,
            anchor: None,
            meta: Some(json!({"filename": name, "caption": "synthetic caption"})),
            by: "desk-a".into(),
            session: "s".into(),
            at: 0,
            seq: 100 + no,
            removed: None,
            unverified: false,
        };
        let item_ref = |p: &str, n: u64| Ref::Item {
            prefix: p.into(),
            num: n,
        };
        v.links
            .add(attach(10, item_ref("FT", 1), H_OK, "wiring diagram.png"));
        v.links.add(attach(
            11,
            item_ref("PE", 7),
            H_PERSON,
            "private-person-file.pdf",
        ));
        v.links
            .add(attach(12, item_ref("FT", 3), H_VOID, "voided-note.txt"));
        v.links
            .add(attach(13, item_ref("PE", 7), H_BOTH, "person-copy.pdf"));
        v.links
            .add(attach(14, item_ref("FT", 1), H_BOTH, "shared.pdf"));
        v
    }

    #[test]
    fn a_blob_is_served_only_while_a_shown_item_has_it() {
        let v = view_with_blobs();
        // on a shown item: served, with the attachment's own name
        let ok = visible_blob(&v, H_OK).unwrap();
        assert_eq!(ok.mime, "image/png");
        assert_eq!(ok.filename, "wiring diagram.png");
        // only on a person record, only on a voided item, on nothing, never stored:
        // all the same None
        for h in [H_PERSON, H_VOID, H_LOOSE, &"00".repeat(32)] {
            assert_eq!(visible_blob(&v, h), None, "{h}");
        }
        // on a person record AND on a shown item: not served (fails closed, RL-53),
        // so attaching a person's file to a visible ticket leaks nothing
        assert_eq!(visible_blob(&v, H_BOTH), None);
    }

    #[test]
    fn a_voided_person_record_still_blocks_the_blob() {
        let mut v = view_with_blobs();
        let person = flynnos_items::ids::make_id("PE", 7).unwrap();
        v.items.get_mut(&person).unwrap().voided = true;
        assert_eq!(visible_blob(&v, H_BOTH), None);
        assert_eq!(visible_blob(&v, H_PERSON), None);
    }

    #[test]
    fn markup_names_turn_the_browser_view_off_for_the_page_and_the_route_alike() {
        let mut v = view_with_blobs();
        // the same text blob also attached under an .svg name on the note
        v.links.add(LinkRecord {
            no: 20,
            from: Ref::Item {
                prefix: "FT".into(),
                num: 1,
            },
            ty: "attachment".into(),
            to: Ref::parse(&format!("blob:sha256:{H_LOOSE}")).unwrap(),
            note: None,
            anchor: None,
            meta: Some(json!({"filename": "logo.svg"})),
            by: "desk-a".into(),
            session: "s".into(),
            at: 0,
            seq: 120,
            removed: None,
            unverified: false,
        });
        let vis = visible_blob(&v, H_LOOSE).unwrap();
        assert!(!vis.show);
        let out = render(&schema(), &v, NOTE).unwrap();
        let row = out["attachments"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["hash"] == H_LOOSE)
            .unwrap();
        assert_eq!(row["inline"], false);
        // a png under a plain name is still shown
        assert!(visible_blob(&v, H_OK).unwrap().show);
    }

    #[test]
    fn the_page_lists_attachments_of_a_shown_item_and_never_names_hidden_ones() {
        let s = schema();
        let v = view_with_blobs();
        let out = render(&s, &v, NOTE).unwrap();
        let rows = out["attachments"].as_array().unwrap();
        let names: Vec<&str> = rows
            .iter()
            .map(|r| r["filename"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["wiring diagram.png"]);
        assert_eq!(rows[0]["hash"], H_OK);
        assert_eq!(rows[0]["link"], "LK-10");
        assert_eq!(rows[0]["mime"], "image/png");
        assert_eq!(rows[0]["inline"], true);
        assert_eq!(rows[0]["caption"], "synthetic caption");
        assert_eq!(rows[0]["size"], 12);
        // the files are attachments, not outside links
        for l in out["links"].as_array().unwrap() {
            assert!(!l["ref"].as_str().unwrap_or("").starts_with("blob:"), "{l}");
        }
        let text = out.to_string();
        for leak in [
            "private-person-file",
            "voided-note",
            "person-copy",
            H_PERSON,
            H_VOID,
        ] {
            assert!(!text.contains(leak), "{leak} in {text}");
        }
        // an item with no attachments sends an empty list
        let child = flynnos_items::ids::make_id("FT", 2).unwrap();
        assert_eq!(render(&s, &v, child).unwrap()["attachments"], json!([]));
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

    #[test]
    fn the_source_reads_a_real_store_with_the_role_of_each_writer() {
        let t = tron();
        let agent = Principal::mcp("desk-a", "desk-a-s1");
        let person = Principal::human("flynn", "portal:test");
        t.apply_inline(
            &agent,
            &json!([{"op": "capture", "title": "agent thought"}]),
            "key-item-0001",
        )
        .unwrap();
        t.apply_inline(
            &person,
            &json!([{"op": "capture", "title": "flynn thought"}]),
            "key-item-0002",
        )
        .unwrap();
        let src = StoreItem::new(t.reader());
        let ids: Vec<String> = t
            .reader()
            .read(|v, _| v.items.keys().map(|n| display(*n)).collect());
        assert_eq!(ids.len(), 2, "{ids:?}");
        let ItemAnswer::Found(a) = src.item(&ids[0]) else {
            panic!("{} missing", ids[0])
        };
        assert_eq!(a["title"], "agent thought");
        assert_eq!(a["provenance"]["prov"], "agent");
        assert_eq!(a["provenance"]["by"], "desk-a");
        let ItemAnswer::Found(f) = src.item(&ids[1]) else {
            panic!("{} missing", ids[1])
        };
        assert_eq!(f["provenance"]["prov"], "flynn");
        assert_eq!(f["history"][0]["what"], "created");
        // unknown number, unknown prefix, garbage: all the same answer
        for id in ["FT-99", "ZZ-1", "nonsense"] {
            assert_eq!(src.item(id), ItemAnswer::NotFound, "{id}");
        }
    }
}

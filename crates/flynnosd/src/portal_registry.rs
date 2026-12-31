//! The registry the Portal draws its Views screen from (stage 5).
//!
//! [`StoreRegistry`] joins two things into one JSON document, served at
//! `GET /api/v1/registry`:
//!
//! * the item schema (what kinds exist, their id prefix, their fields), which
//!   the daemon already holds; and
//! * `data/registry.json`, the presentation data: labels, an accent token,
//!   the columns a row of the browser's item index has, and the views
//!   (layout, columns, sort, filters) offered per kind.
//!
//! A kind the schema has and the data does not name still gets a generic list
//! and table, so a new kind needs no data edit to show up. A new view or a
//! new look is an edit to the data file only (RL-30); nothing in the web app
//! names a kind.
//!
//! # What never leaves
//!
//! * A field whose type is marked sensitive, or contains a sensitive part, is
//!   left out: its name does not appear at all.
//! * The kinds in [`HIDDEN_KINDS`] (people records, RL-53) are left out, as
//!   they are from the index. A row of a view is a row of the index, so a view
//!   can never show more than the index holds.
//! * Field help text and defaults are not sent; only the name, a coarse type,
//!   whether it is required and, for a closed list, its values.
//!
//! The data is checked when the registry is built ([`StoreRegistry::from_data`]):
//! every named kind exists, every view names real columns, a sort or filter is
//! on a column that allows it, every layout is one the page draws. A test
//! builds it from the real plugin set, so a bad edit fails CI instead of
//! reaching a phone.

use crate::portal_find::{HIDDEN_KINDS, UNLISTED_KINDS};
use flynnos_items::Schema;
use flynnos_items::schema::{FieldType, KindSpec};
use flynnos_portal_api::RegistrySource;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// The presentation data shipped in the binary.
pub const DATA: &str = include_str!("../data/registry.json");

/// The layouts the page can draw. The data may list fewer, never more. (The
/// board is the page's own layout for a kind with a status list, not a view
/// the registry names, so it is not here.)
pub const LAYOUTS: [&str; 5] = ["list", "table", "calendar", "gallery", "timeline"];
/// The accent names the page maps onto its design tokens.
pub const ACCENTS: [&str; 5] = ["live", "needs", "up", "down", "plain"];

/// The registry document, built once.
pub struct StoreRegistry {
    doc: Value,
}

impl StoreRegistry {
    /// From the shipped data.
    pub fn new(schema: &dyn Schema) -> Result<Self, String> {
        Self::from_data(schema, DATA)
    }

    /// From chosen data (tests). Refuses data that names something that is
    /// not there.
    pub fn from_data(schema: &dyn Schema, data: &str) -> Result<Self, String> {
        let data: Value =
            serde_json::from_str(data).map_err(|e| format!("registry data is not JSON: {e}"))?;
        build(schema, &data).map(|doc| StoreRegistry { doc })
    }

    /// For the running service: like [`StoreRegistry::new`], but a kind the
    /// data names and the schema lacks (a plugin left off, a kind renamed) is
    /// skipped and reported instead of refusing the whole registry. Every
    /// other fault still refuses. CI uses the strict [`StoreRegistry::new`],
    /// so such a name is still caught before it ships.
    pub fn lenient(schema: &dyn Schema) -> Result<(Self, Vec<String>), String> {
        Self::lenient_from(schema, DATA)
    }

    /// [`StoreRegistry::lenient`] over chosen data (tests).
    pub fn lenient_from(schema: &dyn Schema, data: &str) -> Result<(Self, Vec<String>), String> {
        let mut data: Value =
            serde_json::from_str(data).map_err(|e| format!("registry data is not JSON: {e}"))?;
        let known: BTreeSet<&str> = schema
            .kinds()
            .iter()
            .filter(|k| !HIDDEN_KINDS.contains(&k.name.as_str()))
            .map(|k| k.name.as_str())
            .collect();
        let mut skipped = Vec::new();
        if let Some(kinds) = data.get_mut("kinds").and_then(Value::as_object_mut) {
            let drop: Vec<String> = kinds
                .keys()
                .filter(|k| !known.contains(k.as_str()))
                .cloned()
                .collect();
            for k in drop {
                kinds.remove(&k);
                skipped.push(k);
            }
        }
        build(schema, &data).map(|doc| (StoreRegistry { doc }, skipped))
    }
}

impl RegistrySource for StoreRegistry {
    fn view(&self) -> Value {
        self.doc.clone()
    }
}

fn obj<'a>(v: &'a Value, what: &str) -> Result<&'a Map<String, Value>, String> {
    v.as_object()
        .ok_or_else(|| format!("registry data: {what} must be an object"))
}

fn arr<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>, String> {
    v.as_array()
        .ok_or_else(|| format!("registry data: {what} must be a list"))
}

fn text<'a>(v: &'a Value, key: &str, what: &str) -> Result<&'a str, String> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("registry data: {what} needs a text \"{key}\""))
}

/// A field type as the page sees it: a short name for how to draw it.
fn web_type(ty: &FieldType) -> &'static str {
    match ty {
        FieldType::Text { .. } | FieldType::Slug => "text",
        FieldType::Markdown { .. } => "markdown",
        FieldType::Int { .. } | FieldType::Number { .. } => "number",
        FieldType::Bool => "bool",
        FieldType::Enum(_) => "select",
        FieldType::TextList { .. } | FieldType::SlugList { .. } => "tags",
        FieldType::When => "date",
        FieldType::Money => "money",
        FieldType::Checklist { .. } => "checklist",
        FieldType::Ref { .. } => "link",
        FieldType::Object { .. } => "object",
        FieldType::List { .. } => "list",
        FieldType::OneOf(_) | FieldType::Sensitive(_) => "other",
    }
}

/// Sensitive anywhere inside the type (a list of sensitive values, an object
/// with a sensitive part), not only at the top.
fn touches_sensitive(ty: &FieldType) -> bool {
    match ty {
        FieldType::Sensitive(_) => true,
        FieldType::List { item, .. } => touches_sensitive(item),
        FieldType::OneOf(ts) => ts.iter().any(touches_sensitive),
        FieldType::Object { fields } => fields.iter().any(|f| touches_sensitive(&f.ty)),
        _ => false,
    }
}

fn fields_of(spec: &KindSpec) -> Vec<Value> {
    spec.fields
        .iter()
        .filter(|f| !touches_sensitive(&f.ty))
        .map(|f| {
            let mut o = json!({
                "name": f.name,
                "type": web_type(&f.ty),
                "required": f.required,
            });
            if let FieldType::Enum(values) = &f.ty {
                o["options"] = json!(values);
            }
            o
        })
        .collect()
}

/// `closet_door` becomes `Closet door`.
fn humanise(name: &str) -> String {
    let s = name.replace('_', " ");
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => s,
    }
}

struct Cols {
    names: BTreeSet<String>,
    sort: BTreeSet<String>,
    filter: BTreeSet<String>,
}

fn columns(data: &Value) -> Result<(Vec<Value>, Cols), String> {
    let list = arr(data.get("columns").unwrap_or(&Value::Null), "\"columns\"")?;
    let mut cols = Cols {
        names: BTreeSet::new(),
        sort: BTreeSet::new(),
        filter: BTreeSet::new(),
    };
    let mut out = Vec::new();
    for c in list {
        let name = text(c, "name", "a column")?;
        text(c, "label", &format!("column {name}"))?;
        text(c, "type", &format!("column {name}"))?;
        if !cols.names.insert(name.to_owned()) {
            return Err(format!("registry data: column {name} is listed twice"));
        }
        if c.get("sort").and_then(Value::as_bool).unwrap_or(false) {
            cols.sort.insert(name.to_owned());
        }
        if c.get("filter").and_then(Value::as_bool).unwrap_or(false) {
            cols.filter.insert(name.to_owned());
        }
        out.push(json!({
            "name": name,
            "label": c["label"],
            "type": c["type"],
            "sort": cols.sort.contains(name),
            "filter": cols.filter.contains(name),
        }));
    }
    if out.is_empty() {
        return Err("registry data: there must be at least one column".into());
    }
    Ok((out, cols))
}

fn check_view(
    v: &Value,
    cols: &Cols,
    layouts: &BTreeSet<String>,
    whose: &str,
) -> Result<Value, String> {
    let id = text(v, "id", &format!("a view of {whose}"))?;
    let what = format!("view {id} of {whose}");
    let label = text(v, "label", &what)?;
    let layout = text(v, "layout", &what)?;
    if !layouts.contains(layout) {
        return Err(format!(
            "registry data: {what} uses layout {layout}, which is not one the page draws"
        ));
    }
    let shown = arr(
        v.get("columns").unwrap_or(&Value::Null),
        &format!("{what}: columns"),
    )?;
    if shown.is_empty() {
        return Err(format!("registry data: {what} shows no columns"));
    }
    for c in shown {
        let c = c.as_str().unwrap_or("");
        if !cols.names.contains(c) {
            return Err(format!(
                "registry data: {what} names the column {c:?}, which does not exist"
            ));
        }
    }
    let sort = v.get("sort").cloned().unwrap_or(Value::Null);
    if !sort.is_null() {
        let col = text(&sort, "column", &format!("{what}: sort"))?;
        if !cols.sort.contains(col) {
            return Err(format!(
                "registry data: {what} sorts on {col:?}, which cannot be sorted"
            ));
        }
        if !matches!(
            sort.get("dir").and_then(Value::as_str),
            Some("asc" | "desc")
        ) {
            return Err(format!(
                "registry data: {what}: sort dir must be asc or desc"
            ));
        }
    }
    let none = json!([]);
    let filters = arr(
        v.get("filters").unwrap_or(&none),
        &format!("{what}: filters"),
    )?;
    for f in filters {
        let f = f.as_str().unwrap_or("");
        if !cols.filter.contains(f) {
            return Err(format!(
                "registry data: {what} filters on {f:?}, which cannot be filtered"
            ));
        }
    }
    Ok(json!({
        "id": id,
        "label": label,
        "layout": layout,
        "columns": shown,
        "sort": sort,
        "filters": filters,
    }))
}

fn views(
    list: &[Value],
    cols: &Cols,
    layouts: &BTreeSet<String>,
    whose: &str,
) -> Result<Vec<Value>, String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for v in list {
        let v = check_view(v, cols, layouts, whose)?;
        let id = v["id"].as_str().unwrap_or("").to_owned();
        if !seen.insert(id.clone()) {
            return Err(format!("registry data: {whose} has two views called {id}"));
        }
        out.push(v);
    }
    if out.is_empty() {
        return Err(format!("registry data: {whose} has no views"));
    }
    Ok(out)
}

fn build(schema: &dyn Schema, data: &Value) -> Result<Value, String> {
    let top = obj(data, "the document")?;
    if top.get("format") != Some(&json!(1)) {
        return Err("registry data: format must be 1".into());
    }
    let item_path = text(data, "item_path", "the document")?;
    if !item_path.starts_with('/') || !item_path.contains("{id}") {
        return Err("registry data: item_path must be a path with {id} in it".into());
    }
    let layouts: Vec<String> = arr(data.get("layouts").unwrap_or(&Value::Null), "\"layouts\"")?
        .iter()
        .map(|l| l.as_str().unwrap_or("").to_owned())
        .collect();
    for l in &layouts {
        if !LAYOUTS.contains(&l.as_str()) {
            return Err(format!(
                "registry data: layout {l:?} is not one the page draws"
            ));
        }
    }
    let layout_set: BTreeSet<String> = layouts.iter().cloned().collect();
    let (col_docs, cols) = columns(data)?;
    let defaults = views(
        arr(
            data.get("default_views").unwrap_or(&Value::Null),
            "\"default_views\"",
        )?,
        &cols,
        &layout_set,
        "the default views",
    )?;

    let known: BTreeSet<&str> = schema
        .kinds()
        .iter()
        .filter(|k| !HIDDEN_KINDS.contains(&k.name.as_str()))
        .map(|k| k.name.as_str())
        .collect();
    let presentation = obj(data.get("kinds").unwrap_or(&Value::Null), "\"kinds\"")?;
    for name in presentation.keys() {
        if !known.contains(name.as_str()) {
            return Err(format!(
                "registry data: kind {name} is not a kind the schema has (or is hidden)"
            ));
        }
    }

    let mut kinds = Vec::new();
    for spec in schema.kinds() {
        // an unlisted kind has no rows in the index, so no list of it either
        if HIDDEN_KINDS.contains(&spec.name.as_str())
            || UNLISTED_KINDS.contains(&spec.name.as_str())
        {
            continue;
        }
        let p = presentation.get(&spec.name).cloned().unwrap_or(json!({}));
        let p = obj(&p, &format!("kind {}", spec.name))?;
        let whose = format!("kind {}", spec.name);
        let label = p
            .get("label")
            .and_then(Value::as_str)
            .map_or_else(|| humanise(&spec.name), str::to_owned);
        let singular = p
            .get("singular")
            .and_then(Value::as_str)
            .map_or_else(|| spec.name.replace('_', " "), str::to_owned);
        let accent = p.get("accent").and_then(Value::as_str).unwrap_or("plain");
        if !ACCENTS.contains(&accent) {
            return Err(format!(
                "registry data: {whose} has accent {accent:?}, which is not a token"
            ));
        }
        let own = match p.get("views") {
            Some(v) => views(
                arr(v, &format!("{whose}: views"))?,
                &cols,
                &layout_set,
                &whose,
            )?,
            None => defaults.clone(),
        };
        let default_view = match p.get("default_view").and_then(Value::as_str) {
            Some(d) => d.to_owned(),
            None => own[0]["id"].as_str().unwrap_or("").to_owned(),
        };
        if !own.iter().any(|v| v["id"] == default_view.as_str()) {
            return Err(format!(
                "registry data: {whose} default_view {default_view:?} is not one of its views"
            ));
        }
        kinds.push(json!({
            "name": spec.name,
            "prefix": spec.prefix,
            "label": label,
            "singular": singular,
            "accent": accent,
            "default_view": default_view,
            "views": own,
            "fields": fields_of(spec),
        }));
    }

    let mut doc = json!({
        "item_path": item_path,
        "layouts": layouts,
        "columns": col_docs,
        "kinds": kinds,
    });
    // the version: anything in the document changing changes it
    let v = flynnos_items::canon::sha256_hex(doc.to_string().as_bytes());
    doc["version"] = json!(format!("{}/{}", schema.name(), &v[..12]));
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_items::schema::{FieldSpec, LinkType};

    fn real() -> std::sync::Arc<dyn Schema> {
        let plugins = flynnos_mcp::default_plugins(&flynnos_platform::HomeZone::default())
            .expect("the plugins load");
        plugins.schema().clone()
    }

    #[test]
    fn the_shipped_data_is_true_to_the_real_schema() {
        let schema = real();
        let r = StoreRegistry::new(&*schema).expect("registry data is valid");
        let doc = r.view();
        let kinds = doc["kinds"].as_array().unwrap();
        // every shown kind has views and a default view that exists
        for k in kinds {
            assert!(!k["views"].as_array().unwrap().is_empty(), "{k}");
        }
        // the tickets are there with their closed status list
        let task = kinds.iter().find(|k| k["name"] == "task").unwrap();
        assert_eq!(task["prefix"], "FT");
        assert_eq!(task["label"], "Tasks");
        assert!(
            task["fields"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["name"] == "status" && f["options"].is_array())
        );
        // people records are never described
        assert!(!kinds.iter().any(|k| k["name"] == "person"));
        // a kind the data does not name still gets the generic views
        let any_generic = kinds
            .iter()
            .any(|k| k["views"].as_array().unwrap().len() == 3 && k["accent"] == "plain");
        assert!(any_generic);
        assert!(doc["version"].as_str().unwrap().len() > 8);
    }

    #[test]
    fn a_kind_the_schema_lacks_is_skipped_by_the_service_and_refused_by_ci() {
        let schema = real();
        let bad = DATA.replacen("\"idea\": {", "\"no_such_kind\": {", 1);
        // CI's strict build refuses it
        assert!(StoreRegistry::from_data(&*schema, &bad).is_err());
        // the service skips it, says so, and keeps every other kind
        let (r, skipped) = StoreRegistry::lenient_from(&*schema, &bad).unwrap();
        assert_eq!(skipped, vec!["no_such_kind".to_string()]);
        let doc = r.view();
        let names: Vec<&str> = doc["kinds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"task") && !names.contains(&"no_such_kind"));
        // other faults still refuse, and shipped data skips nothing
        let worse = DATA.replacen("\"layout\": \"list\"", "\"layout\": \"board\"", 1);
        assert!(StoreRegistry::lenient_from(&*schema, &worse).is_err());
        assert!(StoreRegistry::lenient(&*schema).unwrap().1.is_empty());
    }

    #[test]
    fn the_version_is_stable_and_follows_the_data() {
        let schema = real();
        let a = StoreRegistry::new(&*schema).unwrap().view();
        let b = StoreRegistry::new(&*schema).unwrap().view();
        assert_eq!(a["version"], b["version"]);
        let changed = DATA.replace("\"Tasks\"", "\"Jobs\"");
        let c = StoreRegistry::from_data(&*schema, &changed).unwrap().view();
        assert_ne!(a["version"], c["version"]);
        assert_eq!(
            c["kinds"]
                .as_array()
                .unwrap()
                .iter()
                .find(|k| k["name"] == "task")
                .unwrap()["label"],
            "Jobs"
        );
    }

    #[test]
    fn bad_data_is_refused_with_a_reason() {
        let schema = real();
        let refuse = |from: &str, to: &str, want: &str| {
            let bad = DATA.replacen(from, to, 1);
            assert_ne!(bad, DATA, "the edit {from:?} found nothing");
            let e = StoreRegistry::from_data(&*schema, &bad)
                .err()
                .unwrap_or_default();
            assert!(e.contains(want), "{from:?} -> {to:?}: {e:?}");
        };
        // a kind that does not exist
        refuse("\"idea\": {", "\"no_such_kind\": {", "no_such_kind");
        // a column that does not exist
        refuse(
            "[\"id\", \"title\", \"status\", \"tags\", \"updated\"]",
            "[\"id\", \"nope\"]",
            "nope",
        );
        // a sort on a column that cannot be sorted
        refuse(
            "\"column\": \"updated\"",
            "\"column\": \"tags\"",
            "cannot be sorted",
        );
        // a filter on a column that cannot be filtered
        refuse(
            "\"filters\": [\"status\", \"tags\"]",
            "\"filters\": [\"title\"]",
            "cannot be filtered",
        );
        // a layout the page does not draw
        refuse(
            "\"layout\": \"list\"",
            "\"layout\": \"board\"",
            "not one the page draws",
        );
        // an accent that is not a token
        refuse(
            "\"accent\": \"down\"",
            "\"accent\": \"pink\"",
            "not a token",
        );
        // a default view that does not exist
        refuse(
            "\"default_view\": \"table\"",
            "\"default_view\": \"wall\"",
            "not one of its views",
        );
        // a person kind cannot be given a look either
        refuse("\"idea\": {", "\"person\": {", "person");
    }

    /// The shipped data with `layout` given to a view of the task kind.
    fn with_task_view(layout: &str) -> String {
        let mut data: Value = serde_json::from_str(DATA).unwrap();
        let view = |id: &str| {
            json!({
                "id": id, "label": id, "layout": layout,
                "columns": ["title", "status", "updated"],
                "sort": {"column": "updated", "dir": "desc"},
                "filters": ["status"]
            })
        };
        data["kinds"]["task"]["views"] = json!([view("one")]);
        data["kinds"]["task"]["default_view"] = json!("one");
        data.to_string()
    }

    #[test]
    fn the_calendar_gallery_and_timeline_layouts_are_accepted() {
        let schema = real();
        for layout in ["calendar", "gallery", "timeline", "list", "table"] {
            let r = StoreRegistry::from_data(&*schema, &with_task_view(layout))
                .unwrap_or_else(|e| panic!("{layout} refused: {e}"));
            let doc = r.view();
            let task = doc["kinds"]
                .as_array()
                .unwrap()
                .iter()
                .find(|k| k["name"] == "task")
                .unwrap();
            assert_eq!(task["views"][0]["layout"], layout);
        }
        // the shipped data says it draws all of them, and gives every kind a timeline
        let doc = StoreRegistry::new(&*schema).unwrap().view();
        let listed: Vec<&str> = doc["layouts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l.as_str().unwrap())
            .collect();
        assert_eq!(listed, LAYOUTS);
        for k in doc["kinds"].as_array().unwrap() {
            assert!(
                k["views"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v["id"] == "timeline" && v["layout"] == "timeline"),
                "no timeline for {}",
                k["name"]
            );
        }
    }

    #[test]
    fn a_layout_the_page_cannot_draw_is_still_refused() {
        let schema = real();
        // in a view (the board is the page's own, a map is not built at all)
        for layout in ["map", "board", "Calendar", ""] {
            let e = StoreRegistry::from_data(&*schema, &with_task_view(layout))
                .err()
                .unwrap_or_else(|| panic!("layout {layout:?} was accepted"));
            assert!(
                e.contains("not one the page draws") || e.contains("layout"),
                "{layout:?}: {e}"
            );
        }
        // and in the list of layouts the data says it draws
        let bad = DATA.replacen("\"timeline\"]", "\"timeline\", \"map\"]", 1);
        assert_ne!(bad, DATA);
        let e = StoreRegistry::from_data(&*schema, &bad).err().unwrap();
        assert!(
            e.contains("\"map\"") && e.contains("not one the page draws"),
            "{e}"
        );
    }

    /// A tiny schema with a sensitive field, a person kind and a plain kind.
    struct Probe(Vec<KindSpec>);

    impl Schema for Probe {
        fn name(&self) -> &str {
            "probe/1"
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

    fn probe() -> Probe {
        let text = |max| FieldType::Text { max };
        Probe(vec![
            KindSpec {
                name: "task".into(),
                prefix: "FT".into(),
                parent_kinds: vec![],
                fields: vec![
                    FieldSpec::new("title", text(200), true, "title help text"),
                    FieldSpec::new(
                        "pin_code",
                        FieldType::Sensitive(Box::new(text(20))),
                        false,
                        "secret help",
                    ),
                    FieldSpec::new(
                        "codes",
                        FieldType::List {
                            item: Box::new(FieldType::Sensitive(Box::new(text(20)))),
                            max_items: 5,
                        },
                        false,
                        "a list of secrets",
                    ),
                    FieldSpec::new(
                        "wrapped",
                        FieldType::Object {
                            fields: vec![FieldSpec::new(
                                "inner",
                                FieldType::Sensitive(Box::new(text(20))),
                                false,
                                "inner",
                            )],
                        },
                        false,
                        "an object with a secret inside",
                    ),
                    FieldSpec::new(
                        "status",
                        FieldType::Enum(vec!["open".into(), "done".into()]),
                        false,
                        "status",
                    ),
                ],
            },
            KindSpec {
                name: "person".into(),
                prefix: "PE".into(),
                parent_kinds: vec![],
                fields: vec![FieldSpec::new(
                    "name",
                    text(100),
                    true,
                    "a synthetic name field",
                )],
            },
        ])
    }

    #[test]
    fn sensitive_fields_and_hidden_kinds_never_reach_the_document() {
        let data = r#"{"format":1,"item_path":"/i/{id}","layouts":["list","table"],
            "columns":[{"name":"title","label":"Title","type":"text","sort":true,"filter":false}],
            "default_views":[{"id":"list","label":"List","layout":"list","columns":["title"],"filters":[]}],
            "kinds":{}}"#;
        let r = StoreRegistry::from_data(&probe(), data).unwrap();
        let text = r.view().to_string();
        for leaked in [
            "pin_code",
            "codes",
            "wrapped",
            "inner",
            "secret",
            "person",
            "PE",
            "help text",
        ] {
            assert!(!text.contains(leaked), "{leaked} leaked: {text}");
        }
        assert!(text.contains("\"title\"") && text.contains("\"status\""));
        // the data cannot bring a person kind back
        let bad = data.replace("\"kinds\":{}", "\"kinds\":{\"person\":{}}");
        assert!(StoreRegistry::from_data(&probe(), &bad).is_err());
    }
}

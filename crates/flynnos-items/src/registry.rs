//! The plugin registry.
//!
//! A plugin is a [`Schema`]: it names kinds (each with an id prefix), link
//! types and checks. [`Registry::add`] puts plugins side by side; the
//! registry is itself a [`Schema`], so the store, the planner and the MCP
//! layer see one model. Every plugin item lives in the one store and one
//! ledger, so a single plan can touch tickets, assets and links all or
//! nothing.
//!
//! Rules checked at `add`: kind names are unique, a prefix is one to three
//! capital letters, and a prefix belongs to one plugin (kinds of one plugin
//! may share a prefix and then share a counter, as ticket kinds share `FT`).

use crate::ids::valid_prefix;
use crate::model::{ItemState, View};
use crate::schema::{FieldMap, FieldType, KindSpec, LinkType, Problem, Schema, Warning};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Default)]
pub struct Registry {
    plugins: Vec<Arc<dyn Schema>>,
    kinds: Vec<KindSpec>,
    /// kind name -> index of the plugin that owns it
    owner: BTreeMap<String, usize>,
    /// prefix -> index of the plugin that owns it
    prefix_owner: BTreeMap<String, usize>,
    links: Vec<LinkType>,
    /// old prefix -> current prefix
    legacy: BTreeMap<String, String>,
    name: String,
}

impl Registry {
    pub fn new() -> Self {
        Registry {
            name: "registry/1".into(),
            ..Default::default()
        }
    }

    /// Register a plugin. Refuses (and changes nothing) on a duplicate kind
    /// name, an unusable prefix, a prefix another plugin owns, or a link
    /// type of the same name that means something else.
    pub fn add(&mut self, plugin: Arc<dyn Schema>) -> Result<(), String> {
        let idx = self.plugins.len();
        let mut seen_kinds = Vec::new();
        for k in plugin.kinds() {
            if !valid_prefix(&k.prefix) {
                return Err(format!(
                    "kind {} has prefix {:?}; a prefix is one to three capital letters",
                    k.name, k.prefix
                ));
            }
            if self.owner.contains_key(&k.name) || seen_kinds.contains(&&k.name) {
                return Err(format!("kind {} is already registered", k.name));
            }
            if let Some(o) = self.prefix_owner.get(&k.prefix)
                && *o != idx
            {
                return Err(format!(
                    "prefix {} of kind {} belongs to plugin {}",
                    k.prefix,
                    k.name,
                    self.plugins[*o].name()
                ));
            }
            seen_kinds.push(&k.name);
        }
        for l in plugin.link_types() {
            if let Some(have) = self.links.iter().find(|x| x.name == l.name)
                && have != l
            {
                return Err(format!(
                    "link type {} is already registered with a different meaning",
                    l.name
                ));
            }
        }
        for k in plugin.kinds() {
            self.owner.insert(k.name.clone(), idx);
            self.prefix_owner.insert(k.prefix.clone(), idx);
            self.kinds.push(k.clone());
        }
        for l in plugin.link_types() {
            if !self.links.iter().any(|x| x.name == l.name) {
                self.links.push(l.clone());
            }
        }
        for (old, now) in plugin.legacy_prefixes() {
            self.legacy.insert(old, now);
        }
        self.name = format!(
            "registry/1[{}{}{}]",
            self.plugins
                .iter()
                .map(|p| p.name().to_owned())
                .collect::<Vec<_>>()
                .join("+"),
            if self.plugins.is_empty() { "" } else { "+" },
            plugin.name()
        );
        self.plugins.push(plugin);
        Ok(())
    }

    /// Builder form of [`Registry::add`].
    pub fn with(mut self, plugin: Arc<dyn Schema>) -> Result<Self, String> {
        self.add(plugin)?;
        Ok(self)
    }

    /// Accept `old` on input as a stand-in for the registered prefix `now`.
    pub fn alias(&mut self, old: &str, now: &str) -> Result<(), String> {
        if !valid_prefix(old) || !self.prefix_owner.contains_key(now) {
            return Err(format!(
                "cannot alias {old:?} to {now:?}: {now} is not a registered prefix"
            ));
        }
        if self.prefix_owner.contains_key(old) {
            return Err(format!(
                "{old} is a registered prefix and cannot be an alias"
            ));
        }
        self.legacy.insert(old.to_owned(), now.to_owned());
        Ok(())
    }

    pub fn plugins(&self) -> &[Arc<dyn Schema>] {
        &self.plugins
    }

    fn plugin_of(&self, kind: &KindSpec) -> Option<&Arc<dyn Schema>> {
        self.owner.get(&kind.name).map(|i| &self.plugins[*i])
    }
}

impl Schema for Registry {
    fn name(&self) -> &str {
        &self.name
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.kinds
    }
    fn link_types(&self) -> &[LinkType] {
        &self.links
    }
    /// The first plugin's columns; a read that names no fields uses these.
    fn summary_fields(&self) -> &[&str] {
        self.plugins.first().map_or(&[], |p| p.summary_fields())
    }
    fn validate(&self, kind: &KindSpec, fields: &FieldMap, path: &str) -> Vec<Problem> {
        self.plugin_of(kind)
            .map(|p| p.validate(kind, fields, path))
            .unwrap_or_default()
    }
    fn waives(&self, kind: &KindSpec, field: &str, fields: &FieldMap) -> bool {
        self.plugin_of(kind)
            .is_some_and(|p| p.waives(kind, field, fields))
    }
    fn validate_set(&self, kind: &KindSpec, fields: &FieldMap, path: &str) -> Vec<Problem> {
        self.plugin_of(kind)
            .map(|p| p.validate_set(kind, fields, path))
            .unwrap_or_default()
    }
    fn text_key(&self, kind: &KindSpec, fields: &FieldMap) -> Option<String> {
        self.plugin_of(kind)?.text_key(kind, fields)
    }
    fn create_warnings(&self, kind: &KindSpec, fields: &FieldMap, path: &str) -> Vec<Warning> {
        self.plugin_of(kind)
            .map(|p| p.create_warnings(kind, fields, path))
            .unwrap_or_default()
    }
    fn retract(&self, kind: &KindSpec, was: &FieldMap, now: &mut FieldMap) {
        if let Some(p) = self.plugin_of(kind) {
            p.retract(kind, was, now);
        }
    }
    fn derived_links(&self, kind: &KindSpec, fields: &FieldMap) -> Vec<(&'static str, String)> {
        self.plugin_of(kind)
            .map(|p| p.derived_links(kind, fields))
            .unwrap_or_default()
    }
    fn view_warnings(
        &self,
        view: &View,
        kind: &KindSpec,
        fields: &FieldMap,
        path: &str,
    ) -> Vec<Warning> {
        self.plugin_of(kind)
            .map(|p| p.view_warnings(view, kind, fields, path))
            .unwrap_or_default()
    }
    fn home_zone(&self, kind: &str) -> Option<crate::schema::HomeZone> {
        self.plugins[*self.owner.get(kind)?].home_zone(kind)
    }
    /// The owning plugin's row fields for `kind`; the first plugin's for a
    /// kind nobody owns.
    fn summary_fields_of(&self, kind: &str) -> Vec<String> {
        match self.owner.get(kind) {
            Some(i) => self.plugins[*i].summary_fields_of(kind),
            None => self
                .summary_fields()
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
        }
    }
    fn hidden_unless(&self, it: &ItemState) -> Option<String> {
        self.plugins[*self.owner.get(&it.kind)?].hidden_unless(it)
    }
    fn create_alias(&self, kind: &str, name: &str) -> Option<(&'static str, &'static str)> {
        self.plugins[*self.owner.get(kind)?].create_alias(kind, name)
    }
    fn append_only(&self, kind: &str) -> bool {
        self.owner
            .get(kind)
            .is_some_and(|i| self.plugins[*i].append_only(kind))
    }
    fn quiet(&self, kind: &str) -> bool {
        self.owner
            .get(kind)
            .is_some_and(|i| self.plugins[*i].quiet(kind))
    }
    fn stands_alone(&self, kind: &str) -> bool {
        self.owner
            .get(kind)
            .is_some_and(|i| self.plugins[*i].stands_alone(kind))
    }
    /// Every plugin's prefixes, each under its own plugin's name.
    fn namespaces(&self) -> flynnos_links::Namespaces {
        let mut n = flynnos_links::Namespaces::new();
        for (prefix, idx) in &self.prefix_owner {
            let _ = n.register(prefix, self.plugins[*idx].name());
        }
        if self.blobs() {
            n.register_blob();
        }
        n
    }
    fn blobs(&self) -> bool {
        self.plugins.iter().any(|p| p.blobs())
    }
    fn legacy_prefix(&self, old: &str) -> Option<String> {
        self.legacy.get(old).cloned()
    }
    fn legacy_prefixes(&self) -> Vec<(String, String)> {
        self.legacy
            .iter()
            .map(|(a, b)| (a.clone(), b.clone()))
            .collect()
    }
    /// The first plugin that has questions.
    fn questions(&self) -> Option<crate::schema::Questions> {
        self.plugins.iter().find_map(|p| p.questions())
    }
    fn waiting_status(&self, kind: &KindSpec) -> Option<String> {
        self.plugin_of(kind)?.waiting_status(kind)
    }
    fn is_waiting_status(&self, kind: &KindSpec, status: &str) -> bool {
        self.plugin_of(kind)
            .is_some_and(|p| p.is_waiting_status(kind, status))
    }
    fn todo_status(&self, kind: &KindSpec) -> Option<String> {
        self.plugin_of(kind)?.todo_status(kind)
    }
    fn status_word(&self, kind: &KindSpec, word: &str) -> Option<String> {
        self.plugin_of(kind)?.status_word(kind, word)
    }
    fn map_status(&self, from: &KindSpec, to: &KindSpec, status: &str) -> Option<String> {
        match self.plugin_of(to) {
            Some(p) => p.map_status(from, to, status),
            None => None,
        }
    }
    fn close_status(
        &self,
        kind: &KindSpec,
        fields: &FieldMap,
        resolution: Option<&str>,
        status: Option<&str>,
    ) -> Result<Option<(String, String)>, Problem> {
        match self.plugin_of(kind) {
            Some(p) => p.close_status(kind, fields, resolution, status),
            None => Ok(None),
        }
    }
    fn create_defaults(&self, kind: &KindSpec) -> FieldMap {
        self.plugin_of(kind)
            .map(|p| p.create_defaults(kind))
            .unwrap_or_default()
    }
    fn fill(&self, kind: &KindSpec, before: Option<&ItemState>, fields: &mut FieldMap) {
        if let Some(p) = self.plugin_of(kind) {
            p.fill(kind, before, fields);
        }
    }
    fn fill_at(
        &self,
        kind: &KindSpec,
        now: i64,
        fields: &mut FieldMap,
        path: &str,
    ) -> Vec<Warning> {
        match self.plugin_of(kind) {
            Some(p) => p.fill_at(kind, now, fields, path),
            None => Vec::new(),
        }
    }
    fn update_warnings(&self, kind: &KindSpec, fields: &FieldMap, path: &str) -> Vec<Warning> {
        self.plugin_of(kind)
            .map(|p| p.update_warnings(kind, fields, path))
            .unwrap_or_default()
    }
    fn reopen_status(&self, kind: &KindSpec, fields: &FieldMap) -> Option<String> {
        self.plugin_of(kind)?.reopen_status(kind, fields)
    }
    fn reopen_statuses(&self, kind: &KindSpec) -> Vec<String> {
        self.plugin_of(kind)
            .map(|p| p.reopen_statuses(kind))
            .unwrap_or_default()
    }
    fn tag_warnings(
        &self,
        view: &View,
        kind: &KindSpec,
        added: &[String],
        path: &str,
    ) -> Vec<Warning> {
        // the model that owns the kind judges its tags (FT-996): an
        // article's tag is not compared with ticket tags
        match self.plugin_of(kind) {
            Some(p) => p.tag_warnings(view, kind, added, path),
            None => Vec::new(),
        }
    }
    fn new_tag_warnings(
        &self,
        view: &View,
        kind: &KindSpec,
        added: &[String],
        path: &str,
    ) -> Vec<Warning> {
        match self.plugin_of(kind) {
            Some(p) => p.new_tag_warnings(view, kind, added, path),
            None => Vec::new(),
        }
    }
    fn computed_fields(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for f in self.plugins.iter().flat_map(|p| p.computed_fields()) {
            if !out.contains(&f) {
                out.push(f);
            }
        }
        out
    }
    fn computed_type(&self, field: &str) -> Option<FieldType> {
        self.plugins.iter().find_map(|p| p.computed_type(field))
    }
    fn computes(&self, kind: &str, field: &str) -> bool {
        self.owner
            .get(kind)
            .is_some_and(|i| self.plugins[*i].computes(kind, field))
    }
    fn computed(&self, view: &View, it: &ItemState, now: i64) -> FieldMap {
        match self.owner.get(&it.kind) {
            Some(i) => self.plugins[*i].computed(view, it, now),
            None => FieldMap::new(),
        }
    }
    fn settled(&self, view: &View, it: &ItemState) -> bool {
        self.owner
            .get(&it.kind)
            .is_some_and(|i| self.plugins[*i].settled(view, it))
    }
    fn listed(&self, kind: &str) -> bool {
        match self.owner.get(kind) {
            Some(i) => self.plugins[*i].listed(kind),
            None => true,
        }
    }
    fn registry(&self, view: &View, now: i64, name: &str) -> Option<serde_json::Value> {
        if name == "@kinds" {
            // every plugin that has kind rows adds them: the first answer is
            // the base, the others' `kinds` rows are appended to it
            let mut answers = self
                .plugins
                .iter()
                .filter_map(|p| p.registry(view, now, name));
            let mut base = answers
                .next()
                .unwrap_or_else(|| serde_json::json!({"kinds": []}));
            for more in answers {
                let rows = more.get("kinds").and_then(|k| k.as_array()).cloned();
                if let (Some(rows), Some(mine)) =
                    (rows, base.get_mut("kinds").and_then(|k| k.as_array_mut()))
                {
                    mine.extend(rows);
                }
            }
            // a kind no plugin wrote a row for (an asset, a stage, an
            // article) gets one from its spec, so every kind find takes is
            // here (FT-627)
            if let Some(mine) = base.get_mut("kinds").and_then(|k| k.as_array_mut()) {
                let mut have: Vec<String> = mine
                    .iter()
                    .filter_map(|r| r.get("kind").and_then(|k| k.as_str()))
                    .map(str::to_owned)
                    .collect();
                for p in &self.plugins {
                    for k in p.kinds() {
                        if !have.contains(&k.name) {
                            have.push(k.name.clone());
                            mine.push(spec_row(p.name(), k));
                        }
                    }
                }
            }
            add_field_types(&mut base, self.plugins.iter().flat_map(|p| p.kinds()));
            return Some(base);
        }
        self.plugins
            .iter()
            .find_map(|p| p.registry(view, now, name))
    }
    fn registries(&self) -> Vec<String> {
        self.plugins.iter().flat_map(|p| p.registries()).collect()
    }
    fn capture_kind(&self) -> Option<&str> {
        self.plugins.iter().find_map(|p| p.capture_kind())
    }
    fn capture_kinds(&self) -> Vec<&str> {
        self.plugins
            .iter()
            .flat_map(|p| p.capture_kinds())
            .collect()
    }
    fn brief(&self, view: &View, now: i64, limit: usize, since: Option<u64>) -> FieldMap {
        let mut out = FieldMap::new();
        for p in &self.plugins {
            out.extend(p.brief(view, now, limit, since));
        }
        out
    }
    /// Each plugin's own short description, one after the other.
    fn describe(&self) -> String {
        self.plugins
            .iter()
            .map(|p| p.describe())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// A field's type in words, with its limits and enum values.
fn shape(t: &crate::schema::FieldType) -> String {
    use crate::schema::FieldType as T;
    match t {
        T::Text { max } => format!("text<={max}"),
        T::Markdown { max } => format!("markdown<={max}"),
        T::Int { min, max } => format!("int {min}..{max}"),
        T::Number { min, max } => format!("number {min}..{max}"),
        T::Bool => "bool".into(),
        T::Enum(v) => v.join("|"),
        T::TextList { max_items, max_len } => format!("list<={max_items} of text<={max_len}"),
        T::SlugList { max_items } => format!("list<={max_items} of slug"),
        T::Slug => "slug".into(),
        T::When => "date or datetime".into(),
        T::Money => "{amount,currency}".into(),
        T::Checklist { max_items } => format!(
            "list<={max_items} of {{text<=200,done:bool,check?:merged|live|ci_green:<n>|kora_quiet:<kind>:<days>,due?:date,how?:{},ref?:text<=200}}",
            crate::schema::HOWS.join("|")
        ),
        T::Ref { namespaces } => format!("id {}", namespaces.join("|")),
        T::Object { fields } => {
            let f: Vec<String> = fields
                .iter()
                .map(|f| format!("{}:{}", f.name, shape(&f.ty)))
                .collect();
            format!("{{{}}}", f.join(","))
        }
        T::Sensitive(inner) => format!("{} (sensitive)", shape(inner)),
        T::List { item, max_items } => format!("list<={max_items} of {}", shape(item)),
        T::OneOf(v) => v.iter().map(shape).collect::<Vec<_>>().join(" or "),
    }
}

/// FT-1646: `@kinds` says each field's type. A name's commonest type is
/// listed once in `field_types`; a row's own `field_types` holds only where
/// its kind differs (and its status values, where the row lists none).
fn add_field_types<'a>(base: &mut serde_json::Value, kinds: impl Iterator<Item = &'a KindSpec>) {
    let kinds: Vec<&KindSpec> = kinds.collect();
    let mut seen: BTreeMap<&str, BTreeMap<String, usize>> = BTreeMap::new();
    for f in kinds.iter().flat_map(|k| &k.fields) {
        if f.name != "status" {
            let shapes = seen.entry(&f.name).or_default();
            *shapes.entry(shape(&f.ty)).or_default() += 1;
        }
    }
    let common: BTreeMap<&str, String> = seen
        .into_iter()
        .filter_map(|(name, shapes)| {
            let top = shapes.into_iter().max_by_key(|(_, n)| *n)?;
            Some((name, top.0))
        })
        .collect();
    if let Some(rows) = base.get_mut("kinds").and_then(|k| k.as_array_mut()) {
        for row in rows {
            let Some(k) = kinds.iter().find(|k| row["kind"] == k.name.as_str()) else {
                continue;
            };
            let listed = row.get("statuses").is_some();
            let own: serde_json::Map<String, serde_json::Value> = k
                .fields
                .iter()
                .filter(|f| !(listed && f.name == "status"))
                .map(|f| (f.name.clone(), shape(&f.ty)))
                .filter(|(name, s)| common.get(name.as_str()) != Some(s))
                .map(|(name, s)| (name, s.into()))
                .collect();
            if !own.is_empty() {
                row["field_types"] = own.into();
            }
        }
    }
    base["field_types"] = serde_json::json!(common);
}

/// The `@kinds` row of a kind from its spec alone: its model, id prefix,
/// fields (`*` = required), statuses and the kinds it may sit under.
fn spec_row(model: &str, k: &KindSpec) -> serde_json::Value {
    use crate::schema::FieldType;
    let mut row = serde_json::json!({
        "kind": k.name,
        "prefix": k.prefix,
        "model": model,
        "fields": k.fields.iter().map(|f| if f.required { format!("{}*", f.name) } else { f.name.clone() }).collect::<Vec<_>>(),
    });
    if let Some(FieldType::Enum(v)) = k.field("status").map(|f| &f.ty) {
        row["statuses"] = serde_json::json!(v);
    }
    if !k.parent_kinds.is_empty() {
        row["parents"] = serde_json::json!(k.parent_kinds);
    }
    row
}

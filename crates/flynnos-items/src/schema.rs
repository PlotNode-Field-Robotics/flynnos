//! The pluggable item schema.
//!
//! The ticket model (kinds, fields, closed lists) is not designed yet, so the
//! store and the MCP layer know nothing about it. They ask a [`Schema`]. A
//! schema names its kinds and fields and may add checks. [`TestSchema`] is a
//! tiny stand-in used by the tests and by the server until the real model
//! lands.

use crate::model::{ItemState, View};
use serde_json::{Map, Value, json};

pub type FieldMap = Map<String, Value>;

/// The type of one field. Values are checked strictly: no coercion.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldType {
    Text {
        max: usize,
    },
    Int {
        min: i64,
        max: i64,
    },
    Bool,
    Enum(Vec<String>),
    TextList {
        max_items: usize,
        max_len: usize,
    },
    /// Text meant to be read as Markdown, at most `max` characters.
    Markdown {
        max: usize,
    },
    /// `[a-z0-9][a-z0-9-]{0,39}`
    Slug,
    SlugList {
        max_items: usize,
    },
    /// A bare date, `"2026-12-08"`, is an all-day date in the home time zone
    /// (F-013); a date-time, `"2026-12-08T09:00-05:00[America/New_York]"`,
    /// is RFC 9557: the offset is required, the zone name optional.
    When,
    /// `{"amount":"42.50","currency":"USD"}`: a canonical decimal string (no
    /// leading zeros, a leading `-` allowed, never `-0`) with exactly the
    /// decimals the ISO 4217 currency has (JPY 0, most 2, KWD 3).
    Money,
    /// `[{"text":"at most 200 characters","done":false}]`; an entry may also
    /// carry `check`, `due`, `how` and `ref` ([`check_entry_extra`])
    Checklist {
        max_items: usize,
    },
    /// An item id such as `AS-7`, of one of the listed prefixes.
    Ref {
        namespaces: Vec<String>,
    },
    /// A nested map checked strictly against its own field list.
    Object {
        fields: Vec<FieldSpec>,
    },
    /// Any other type, flagged: kept out of logs and masked in text mirrors.
    Sensitive(Box<FieldType>),
    /// A JSON number between `min` and `max`. An integer is written as one
    /// (`104230`, never `104230.0`); a fraction (`13.2`) only between 1e-5
    /// and 1e15 in size, so its text is the same in every canonical form.
    Number {
        min: f64,
        max: f64,
    },
    /// A list of at most `max_items` values, each checked as `item`.
    List {
        item: Box<FieldType>,
        max_items: usize,
    },
    /// A value of any one of these types (the first that fits).
    OneOf(Vec<FieldType>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct FieldSpec {
    pub name: String,
    pub ty: FieldType,
    pub required: bool,
    pub description: String,
}

impl FieldSpec {
    pub fn new(name: &str, ty: FieldType, required: bool, description: &str) -> Self {
        FieldSpec {
            name: name.into(),
            ty,
            required,
            description: description.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct KindSpec {
    /// The kind name, e.g. `task`.
    pub name: String,
    /// The id prefix, e.g. `FT` for `FT-21`. Kinds may share a prefix (they then share one counter).
    pub prefix: String,
    /// Kinds this kind may sit under. Empty means it cannot have a parent.
    pub parent_kinds: Vec<String>,
    pub fields: Vec<FieldSpec>,
}

impl KindSpec {
    pub fn field(&self, name: &str) -> Option<&FieldSpec> {
        self.fields.iter().find(|f| f.name == name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkType {
    pub name: String,
    /// A cycle over links of this type is refused.
    pub acyclic: bool,
    /// What the link says, for tool descriptions.
    pub description: String,
}

/// One located problem (a refusal reason).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// A JSON Pointer into the request, e.g. `/ops/2/fields/status`.
    pub path: String,
    /// A code from the closed error set.
    pub code: &'static str,
    pub message: String,
    /// How to fix it, with a valid example when there is one.
    pub fix: Option<Box<str>>,
    /// The id of the rule that refused it (`TK-010`), when a rule did. Kept
    /// out of `message`, which is plain words.
    /// (Boxed: `Problem` is an error type and stays small.)
    pub rule: Option<Box<str>>,
    /// The GEM page of that rule (`rules/TK-010`).
    pub gem: Option<Box<str>>,
    /// Machine-readable fields merged into the problem's JSON (never into
    /// `message`), e.g. a limit and what the caller sent.
    pub extra: Option<Box<Value>>,
}

impl Problem {
    pub fn new(path: impl Into<String>, code: &'static str, message: impl Into<String>) -> Self {
        Problem {
            path: path.into(),
            code,
            message: message.into(),
            fix: None,
            rule: None,
            gem: None,
            extra: None,
        }
    }
    pub fn fix(mut self, f: impl Into<String>) -> Self {
        self.fix = Some(f.into().into_boxed_str());
        self
    }
    /// Attach machine-readable fields (a JSON object) to the problem.
    pub fn extra(mut self, v: Value) -> Self {
        self.extra = Some(Box::new(v));
        self
    }
    pub fn to_json(&self) -> Value {
        let mut v = json!({"path": self.path, "code": self.code, "message": self.message});
        if let Some(Value::Object(m)) = self.extra.as_deref() {
            for (k, x) in m {
                // the core keys are never replaced by an extra
                if !matches!(
                    k.as_str(),
                    "path" | "code" | "message" | "fix" | "rule" | "gem"
                ) {
                    v[k.as_str()] = x.clone();
                }
            }
        }
        if let Some(f) = &self.fix {
            v["fix"] = json!(f);
        }
        if let Some(r) = &self.rule {
            v["rule"] = json!(r);
        }
        if let Some(g) = &self.gem {
            v["gem"] = json!(g);
        }
        v
    }
}

/// A non-blocking note about a plan.
#[derive(Clone, Debug, PartialEq)]
pub struct Warning {
    pub path: String,
    pub code: &'static str,
    pub message: String,
    pub score: Option<f64>,
    /// The id of the rule behind it, when a rule raised it (not in `message`).
    pub rule: Option<String>,
    /// The GEM page of that rule.
    pub gem: Option<String>,
}

impl Warning {
    /// A warning with no rule, gem page or score.
    pub fn new(path: impl Into<String>, code: &'static str, message: impl Into<String>) -> Self {
        Warning {
            path: path.into(),
            code,
            message: message.into(),
            score: None,
            rule: None,
            gem: None,
        }
    }
    pub fn to_json(&self) -> Value {
        let mut v = json!({"path": self.path, "code": self.code, "message": self.message});
        if let Some(r) = &self.rule {
            v["rule"] = json!(r);
        }
        if let Some(g) = &self.gem {
            v["gem"] = json!(g);
        }
        if let Some(s) = self.score {
            v["score"] = json!((s * 100.0).round() / 100.0);
        }
        v
    }
}

/// How questions to the owner work in a model (tickets spec §8.2.1). The
/// field names are the spec's: a question has `status` and `answer`; a
/// ticket waits on the owner with `waiting_on = "owner"`; a question
/// `blocks` each ticket it was asked on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Questions {
    /// The question kind (`question`).
    pub kind: String,
    /// Its status once asked (`asked`).
    pub asked: String,
    /// Its status once answered (`answered`).
    pub answered: String,
}

/// See [`Schema::home_zone`].
pub type HomeZone = std::sync::Arc<dyn Fn(i64) -> i32 + Send + Sync>;

/// The ticket model, as the generic layers see it.
pub trait Schema: Send + Sync {
    /// A short name and version, e.g. `test/1`.
    fn name(&self) -> &str;
    fn kinds(&self) -> &[KindSpec];
    fn link_types(&self) -> &[LinkType];
    /// A name a create takes for one member of an object field, as
    /// `(field, member)`: an asset's `vin` is `external_ids.vin`. The value
    /// is put there beside the object's other members, never over one.
    fn create_alias(&self, _kind: &str, _name: &str) -> Option<(&'static str, &'static str)> {
        None
    }
    /// Fields that an update by anyone but the owner takes off the item in
    /// the same write, given it before (`was`) and after (`now`): words that
    /// vouched for what was there. Default: none.
    fn retract(&self, _kind: &KindSpec, _was: &FieldMap, _now: &mut FieldMap) {}
    /// Fields shown in compact rows when a read names no fields.
    fn summary_fields(&self) -> &[&str];
    /// Extra checks on a whole field map after the built-in type checks.
    /// `path` is the pointer of the field map in the request.
    fn validate(&self, _kind: &KindSpec, _fields: &FieldMap, _path: &str) -> Vec<Problem> {
        Vec::new()
    }
    /// The text used to look for likely duplicates; `None` to skip.
    fn text_key(&self, _kind: &KindSpec, fields: &FieldMap) -> Option<String> {
        fields
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_owned)
    }
    /// Warnings for a created item (beyond duplicates), e.g. a missing
    /// acceptance check.
    fn create_warnings(&self, _kind: &KindSpec, _fields: &FieldMap, _path: &str) -> Vec<Warning> {
        Vec::new()
    }
    /// The links an item of `kind` gets from its own fields, as `(type,
    /// id as written)`, most wanted first: the planner makes those whose
    /// item exists, at create, and keeps them in step when an update changes
    /// the item (FT-2023). Default: none.
    fn derived_links(&self, _kind: &KindSpec, _fields: &FieldMap) -> Vec<(&'static str, String)> {
        Vec::new()
    }
    /// Whether a new item of `kind` may leave out its required field `field`,
    /// given what else it has. Default: never.
    fn waives(&self, _kind: &KindSpec, _field: &str, _fields: &FieldMap) -> bool {
        false
    }
    /// [`Schema::validate`] for the fields one update sets, which are not the
    /// whole item: a check that needs a field to be there belongs in
    /// `validate` alone. Default: the same checks.
    fn validate_set(&self, kind: &KindSpec, fields: &FieldMap, path: &str) -> Vec<Problem> {
        self.validate(kind, fields, path)
    }
    /// Warnings for a created item judged against the live state (a meter
    /// reading lower than the last one: `meter_went_backwards`). Default
    /// none.
    fn view_warnings(
        &self,
        _view: &View,
        _kind: &KindSpec,
        _fields: &FieldMap,
        _path: &str,
    ) -> Vec<Warning> {
        Vec::new()
    }
    /// The home zone's UTC offset in seconds at an instant (ms), for an op
    /// that reads a bare date of an item of `kind` (F-013). Default: none
    /// (UTC).
    fn home_zone(&self, _kind: &str) -> Option<HomeZone> {
        None
    }
    /// The fields a compact row of an item of `kind` shows when a read names
    /// none. Default: [`Schema::summary_fields`].
    fn summary_fields_of(&self, _kind: &str) -> Vec<String> {
        self.summary_fields()
            .iter()
            .map(|s| (*s).to_owned())
            .collect()
    }
    /// An item reads that name no filter on the returned field leave out
    /// (an unconfirmed import is hidden until a query asks for
    /// `confirm`). Default: nothing is hidden.
    fn hidden_unless(&self, _it: &ItemState) -> Option<String> {
        None
    }
    /// Whether `kind` is append-only: its items are never changed after they
    /// are written, so a plain create of one (no parent, links or handle)
    /// cannot conflict with anything and is merge-safe, like a capture.
    /// Default false.
    fn append_only(&self, _kind: &str) -> bool {
        false
    }
    /// Whether a plain create of `kind` (no parent, links or handle) cannot
    /// conflict with any other writer, so `apply` takes it without a plan.
    /// Default: the append-only kinds. A kind whose items may be corrected
    /// later can still say yes.
    fn stands_alone(&self, kind: &str) -> bool {
        self.append_only(kind)
    }
    /// Whether writes to `kind` stay out of every change feed (the brief's
    /// `changes`, `history` without an id, Recent changes): a record that is
    /// the owner's own working surface (a mark on a GEM page, FT-715) and
    /// would only bury the real changes. The item and its history are still
    /// read by id. Default false.
    fn quiet(&self, _kind: &str) -> bool {
        false
    }

    fn kind(&self, name: &str) -> Option<&KindSpec> {
        self.kinds().iter().find(|k| k.name == name)
    }
    fn link_type(&self, name: &str) -> Option<&LinkType> {
        self.link_types().iter().find(|l| l.name == name)
    }
    /// The rules table every link is checked against: the standard link
    /// types of the tickets spec, with whatever this schema declares folded
    /// in (see `LinkTable::declare`).
    fn link_table(&self) -> flynnos_links::LinkTable {
        let mut t = flynnos_links::LinkTable::standard();
        for l in self.link_types() {
            t.declare(&l.name, l.acyclic, &l.description);
        }
        t
    }
    /// The namespaces a link may point into: the id prefix of each kind
    /// (owned by this schema) plus `url:` and `gh:`. A prefix nobody
    /// registered is `not_supported`.
    fn namespaces(&self) -> flynnos_links::Namespaces {
        let mut n = flynnos_links::Namespaces::new();
        for k in self.kinds() {
            let _ = n.register(&k.prefix, self.name());
        }
        if self.blobs() {
            n.register_blob();
        }
        n
    }
    /// Does this schema register the `blob:` namespace (the blob store
    /// plugin, [`crate::blobs::BlobSchema`])? Until one does, an attachment
    /// is `not_supported`.
    fn blobs(&self) -> bool {
        false
    }
    /// The kind that owns an id prefix.
    fn kind_for_prefix(&self, prefix: &str) -> Option<&KindSpec> {
        self.kinds().iter().find(|k| k.prefix == prefix)
    }
    /// Does this schema number items under `prefix`?
    fn prefix_known(&self, prefix: &str) -> bool {
        self.kinds().iter().any(|k| k.prefix == prefix)
    }
    /// An old id prefix this schema still accepts on input (`T` for `FT`),
    /// and the prefix it stands for now.
    fn legacy_prefix(&self, old: &str) -> Option<String> {
        self.legacy_prefixes()
            .into_iter()
            .find(|(o, _)| o == old)
            .map(|(_, n)| n)
    }
    /// All `(old, current)` prefix pairs this schema accepts on input.
    fn legacy_prefixes(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    /// What a `close` of an item of `kind` writes besides the close itself:
    /// `Ok(Some((status, resolution)))` sets the status field and records
    /// that resolution; `Ok(None)` (the default) closes with the resolution
    /// as given and leaves the fields alone. `status` is the status the op
    /// named, if any. A refusal is located at the op by the caller (`at` is
    /// the field of the op, `resolution` or `status`).
    fn close_status(
        &self,
        _kind: &KindSpec,
        _fields: &FieldMap,
        _resolution: Option<&str>,
        _status: Option<&str>,
    ) -> Result<Option<(String, String)>, Problem> {
        Ok(None)
    }
    /// Values a create of `kind` gets for fields it does not set (a
    /// ticket's first status, the `unsorted` category). Default none.
    fn create_defaults(&self, _kind: &KindSpec) -> FieldMap {
        FieldMap::new()
    }
    /// The server's own part of a write, after the caller's fields are
    /// merged and before they are checked: the model may fill in what only
    /// it assigns (a Codex claim's stable id). `before` is the item as it
    /// stands (with its history), `None` for an item made in this plan.
    /// Default: nothing.
    fn fill(&self, _kind: &KindSpec, _before: Option<&ItemState>, _fields: &mut FieldMap) {}
    /// Like [`Schema::fill`] for an item a plan creates, with the time now
    /// (ms): the model may set a field the caller left out and say so in a
    /// warning (`path` points at the item's fields). Default: nothing.
    fn fill_at(
        &self,
        _kind: &KindSpec,
        _now: i64,
        _fields: &mut FieldMap,
        _path: &str,
    ) -> Vec<Warning> {
        Vec::new()
    }
    /// The status a `reopen` puts back, if the kind keeps one (default none).
    fn reopen_status(&self, _kind: &KindSpec, _fields: &FieldMap) -> Option<String> {
        None
    }
    /// The statuses a `reopen` may land on: the one the item had before it
    /// was closed when it is one of these, or the one the caller names.
    /// Default none (the kind keeps no status for reopen).
    fn reopen_statuses(&self, _kind: &KindSpec) -> Vec<String> {
        Vec::new()
    }
    /// Warnings about an item as an `update` would leave it (`fields` are the
    /// merged ones): a state that is allowed but likely not what was meant.
    /// Default none.
    fn update_warnings(&self, _kind: &KindSpec, _fields: &FieldMap, _path: &str) -> Vec<Warning> {
        Vec::new()
    }
    /// Warnings about tags a batch adds to an item of `kind`
    /// (`similar_tag`), judged against the tags already in `view` that
    /// items of the same model carry (FT-996). `added` are the new tags;
    /// `path` points at the op.
    fn tag_warnings(
        &self,
        _view: &View,
        _kind: &KindSpec,
        _added: &[String],
        _path: &str,
    ) -> Vec<Warning> {
        Vec::new()
    }
    /// Warnings about tags a `tag` op adds to an item of `kind` (`new_tag`:
    /// a tag nothing else uses yet). Only `tag` ops: a create or update
    /// that sets `tags` is judged by the rules, which can ask for a reason
    /// and refuse. Default none.
    fn new_tag_warnings(
        &self,
        _view: &View,
        _kind: &KindSpec,
        _added: &[String],
        _path: &str,
    ) -> Vec<Warning> {
        Vec::new()
    }
    /// Names of the computed fields this schema adds (never stored). They
    /// can be filtered, shown and ordered like stored fields.
    fn computed_fields(&self) -> Vec<String> {
        Vec::new()
    }
    /// The type of a computed field's values (a closed list, true or false,
    /// a number), so a filter on it is checked like a stored field's
    /// (FT-984). Default `None`: not checked.
    fn computed_type(&self, _field: &str) -> Option<FieldType> {
        None
    }
    /// Whether this schema computes `field` for items of `kind`, so a read
    /// that needs one computed field (the brief's urgency) asks only the
    /// kinds that have it. Default: any of [`Schema::computed_fields`].
    fn computes(&self, _kind: &str, field: &str) -> bool {
        self.computed_fields().iter().any(|f| f == field)
    }
    /// The computed fields of one item at `now` (ms since 1970 UTC).
    fn computed(&self, _view: &View, _it: &ItemState, _now: i64) -> FieldMap {
        FieldMap::new()
    }
    /// Whether an item that is not closed is finished all the same by its
    /// own status (a stage that is done or deferred), so `state` open or
    /// closed in `find` sorts it as closed (FT-904); a plan's `where`
    /// keeps the stored close, as close and reopen check it. The `view` is
    /// there for an item finished by what it links to. Default false.
    fn settled(&self, _view: &View, _it: &ItemState) -> bool {
        false
    }
    /// Whether items of `kind` show in reads that name no kind (`find`,
    /// `brief`, a `where` without kinds). Registry kinds (categories) are
    /// read through their registry instead.
    fn listed(&self, _kind: &str) -> bool {
        true
    }
    /// A registry read (`@kinds`, `@categories`, `@tags`) as a JSON value,
    /// or `None` when this schema has no registry of that name.
    fn registry(&self, _view: &View, _now: i64, _name: &str) -> Option<Value> {
        None
    }
    /// The names of the registries [`Schema::registry`] answers.
    fn registries(&self) -> Vec<String> {
        Vec::new()
    }
    /// The kind a quick capture creates (`{"op":"capture","subject":"..."}`),
    /// if this schema has one. A create of it that sets only its required
    /// fields, with no parent and no links, cannot conflict: it is merge-safe
    /// and does not count against the batch's create limit.
    fn capture_kind(&self) -> Option<&str> {
        None
    }
    /// Every kind a `capture` op may name in its optional `kind` (the
    /// [`Schema::capture_kind`] first, the default). Each has to be a kind
    /// whose only required field is the one a capture sets.
    fn capture_kinds(&self) -> Vec<&str> {
        self.capture_kind().into_iter().collect()
    }
    /// Extra sections for `brief`, computed over `view` at `now`, at most
    /// `limit` rows each. `since` is the brief's marker (a ledger seq), when
    /// the caller sent one: sections about what is new count from it.
    fn brief(&self, _view: &View, _now: i64, _limit: usize, _since: Option<u64>) -> FieldMap {
        FieldMap::new()
    }

    /// The status an item takes when its kind changes from `from` to `to`.
    /// Default: keep the value if the new kind allows it, else the new
    /// kind's first status. `None` when the new kind has no status field.
    fn map_status(&self, _from: &KindSpec, to: &KindSpec, status: &str) -> Option<String> {
        match &to.field("status")?.ty {
            FieldType::Enum(v) if v.iter().any(|x| x == status) => Some(status.to_owned()),
            FieldType::Enum(v) => v.first().cloned(),
            _ => None,
        }
    }
    /// FT-798: the kind's own status for a common status word that is not
    /// one of its statuses (`doing` on a bug is `fixing`). `None`: the word
    /// is the kind's own, or has no meaning here (the value is then checked
    /// as it is). Default: no mapping.
    fn status_word(&self, _kind: &KindSpec, _word: &str) -> Option<String> {
        None
    }
    /// Questions to the owner (tickets spec §8.2, ops `ask` and `answer`):
    /// the kind that is a question and its statuses. `None` (the default):
    /// this model has no questions, and both ops are `not_supported`.
    fn questions(&self) -> Option<Questions> {
        None
    }
    /// The status a ticket of `kind` takes while it waits (the first status
    /// of its waiting group); `None` when the kind cannot wait. Default: the
    /// first `status` value that starts with `waiting`.
    fn waiting_status(&self, kind: &KindSpec) -> Option<String> {
        match &kind.field("status")?.ty {
            FieldType::Enum(v) => v.iter().find(|s| s.starts_with("waiting")).cloned(),
            _ => None,
        }
    }
    /// Is `status` one of `kind`'s waiting statuses? Leaving one clears
    /// `waiting_on` (a ticket that no longer waits waits on nothing).
    /// Default: any status that starts with `waiting`.
    fn is_waiting_status(&self, _kind: &KindSpec, status: &str) -> bool {
        status.starts_with("waiting")
    }
    /// The kind's first todo status: where a ticket goes back to when its
    /// wait ends and history has no status from before it. Default: `todo`
    /// when the kind has it, else its first status.
    fn todo_status(&self, kind: &KindSpec) -> Option<String> {
        match &kind.field("status")?.ty {
            FieldType::Enum(v) if v.iter().any(|s| s == "todo") => Some("todo".into()),
            FieldType::Enum(v) => v.first().cloned(),
            _ => None,
        }
    }
    /// A short description of the model for tool descriptions.
    fn describe(&self) -> String {
        let mut s = format!("Model {}. Kinds: ", self.name());
        for (i, k) in self.kinds().iter().enumerate() {
            if i > 0 {
                s.push_str("; ");
            }
            s.push_str(&format!("{} (ids {}-N", k.name, k.prefix));
            if !k.parent_kinds.is_empty() {
                s.push_str(&format!(", under {}", k.parent_kinds.join("/")));
            }
            s.push_str(") fields ");
            let f: Vec<String> = k
                .fields
                .iter()
                .map(|f| {
                    format!(
                        "{}{}:{}",
                        f.name,
                        if f.required { "*" } else { "" },
                        type_name(&f.ty)
                    )
                })
                .collect();
            s.push_str(&f.join(", "));
        }
        s.push_str(". Link types: ");
        let l: Vec<&str> = self.link_types().iter().map(|l| l.name.as_str()).collect();
        s.push_str(&l.join(", "));
        s.push('.');
        s
    }
}

/// How something is known to be so: an agent `said` it, FlynnOS `ran` a check,
/// somebody has `seen` it, or the owner `confirmed` it.
pub const HOWS: [&str; 4] = ["said", "ran", "seen", "confirmed"];

/// The keys a checklist entry may carry beside `text` and `done`.
pub const CHECKLIST_EXTRAS: [&str; 4] = ["check", "due", "how", "ref"];

/// A check a checklist line may name: `merged`, `live`, `ci_green:<n>` or
/// `kora_quiet:<kind>:<days>`, with `n` and `days` from 1 to 999.
fn check_name_ok(s: &str) -> bool {
    let count = |n: &str| {
        !n.starts_with('0')
            && n.len() <= 3
            && !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
    };
    match s.split(':').collect::<Vec<_>>().as_slice() {
        ["merged" | "live"] => true,
        ["ci_green", n] => count(n),
        ["kora_quiet", kind, days] => {
            !kind.is_empty()
                && kind.len() <= 40
                && kind
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-.".contains(&b))
                && count(days)
        }
        _ => false,
    }
}

/// What the checklist key `key` must be, when `v` is not it.
pub fn check_entry_extra(key: &str, v: &Value) -> Option<&'static str> {
    let s = v.as_str();
    let (ok, want) = match key {
        "check" => (
            s.is_some_and(check_name_ok),
            "merged, live, ci_green:<n> or kora_quiet:<kind>:<days>",
        ),
        "due" => (
            s.is_some_and(|s| s.len() == 10 && valid_when(s)),
            "a date, like 2026-12-08",
        ),
        "how" => (
            s.is_some_and(|s| HOWS.contains(&s)),
            "said, ran, seen or confirmed",
        ),
        _ => (
            s.is_some_and(|s| !s.is_empty() && s.chars().count() <= 200),
            "a text of 1 to 200 characters",
        ),
    };
    (!ok).then_some(want)
}

pub fn type_name(t: &FieldType) -> String {
    match t {
        FieldType::Text { max } => format!("text<={max}"),
        FieldType::Int { min, max } => format!("int {min}..{max}"),
        FieldType::Bool => "bool".into(),
        FieldType::Enum(v) => v.join("|"),
        FieldType::TextList { max_items, .. } => format!("list<={max_items} of text"),
        FieldType::Markdown { max } => format!("markdown<={max}"),
        FieldType::Slug => "slug".into(),
        FieldType::SlugList { max_items } => format!("list<={max_items} of slug"),
        FieldType::When => "when".into(),
        FieldType::Money => "money".into(),
        FieldType::Checklist { max_items } => format!("checklist<={max_items}"),
        FieldType::Ref { namespaces } => format!("ref {}", namespaces.join("|")),
        FieldType::Object { fields } => format!(
            "object{{{}}}",
            fields
                .iter()
                .map(|f| f.name.as_str())
                .collect::<Vec<_>>()
                .join(",")
        ),
        FieldType::Sensitive(t) => format!("sensitive {}", type_name(t)),
        FieldType::Number { min, max } => format!("number {min}..{max}"),
        FieldType::List { item, max_items } => {
            format!("list<={max_items} of {}", type_name(item))
        }
        FieldType::OneOf(v) => v.iter().map(type_name).collect::<Vec<_>>().join(" or "),
    }
}

/// The text a masked value shows.
pub const MASK: &str = "\u{2022}\u{2022}\u{2022}";

/// Is the field marked sensitive?
pub fn is_sensitive(ty: &FieldType) -> bool {
    matches!(ty, FieldType::Sensitive(_))
}

/// A copy of `fields` for text mirrors and logs: sensitive values shown as
/// [`MASK`] unless `full`. Fields the kind does not know are kept as they are.
pub fn mask_fields(kind: &KindSpec, fields: &FieldMap, full: bool) -> FieldMap {
    fields
        .iter()
        .map(|(k, v)| {
            let hide = !full && kind.field(k).is_some_and(|f| is_sensitive(&f.ty));
            (k.clone(), if hide { json!(MASK) } else { v.clone() })
        })
        .collect()
}

fn is_slug(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 40
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

fn digits(s: &str, n: usize) -> Option<u32> {
    (s.len() == n && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok())?
}

/// The JSON type of `v`, in words, for a refusal (FT-1078).
fn json_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "true or false",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// A date of the right shape (`YYYY-MM-DD`, a month 1 to 12) whose day the
/// month does not have: `2026-02-30`, `2027-02-29` (FT-1078).
fn no_such_day(s: &str) -> bool {
    let d = s.get(..10).unwrap_or("");
    let shaped = d.len() == 10
        && d.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
        && d.get(5..7)
            .and_then(|m| m.parse::<u32>().ok())
            .is_some_and(|m| (1..=12).contains(&m))
        && d.get(8..10)
            .and_then(|x| x.parse::<u32>().ok())
            .is_some_and(|x| (1..=31).contains(&x));
    shaped && !valid_date(d)
}

fn valid_date(s: &str) -> bool {
    let (Some(y), Some(m), Some(d)) = (
        s.get(0..4).and_then(|x| digits(x, 4)),
        s.get(5..7).and_then(|x| digits(x, 2)),
        s.get(8..10).and_then(|x| digits(x, 2)),
    ) else {
        return false;
    };
    if s.len() != 10 || &s[4..5] != "-" || &s[7..8] != "-" || !(1..=12).contains(&m) || d == 0 {
        return false;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let dim = match m {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    d <= dim
}

/// A character a text being written may not hold (FT-982): NUL anywhere.
/// A one-line name (subject, title) also takes no other control character
/// (line breaks and tabs are left to the FT-588 check), no direction
/// override (U+202A..U+202E, U+2066..U+2069) and no zero-width or direction
/// mark (U+200B, U+200E, U+200F, U+FEFF); the joiners U+200C and U+200D
/// stay, as emoji use them. Other text (a body, a note, a device's name)
/// keeps the rest: pasted log lines go in, and readers clean what they show.
fn hidden_char(c: char, one_line: bool) -> bool {
    let overrides = matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    let control = c.is_control() && !matches!(c, '\n' | '\r' | '\t');
    let marks = matches!(c, '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{FEFF}');
    c == '\0' || (one_line && (control || overrides || marks))
}

fn valid_when(s: &str) -> bool {
    if s.len() == 10 {
        return valid_date(s);
    }
    let Some((date, rest)) = s.split_once('T') else {
        return false;
    };
    if !valid_date(date) {
        return false;
    }
    // time, then the offset (required), then an optional [zone]
    let (rest, zone) = match rest.split_once('[') {
        Some((r, z)) => match z.strip_suffix(']') {
            Some(z) => (r, Some(z)),
            None => return false,
        },
        None => (rest, None),
    };
    if let Some(z) = zone
        && (z.is_empty()
            || z.len() > 64
            || !z
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_+-/.".contains(&b)))
    {
        return false;
    }
    let (time, off) = if let Some(t) = rest.strip_suffix('Z') {
        (t, None)
    } else if let Some(i) = rest.rfind(['+', '-']) {
        (&rest[..i], Some(&rest[i + 1..]))
    } else {
        return false;
    };
    let (hm, frac) = match time.split_once('.') {
        Some((a, f)) => (a, Some(f)),
        None => (time, None),
    };
    if frac.is_some_and(|f| f.is_empty() || f.len() > 9 || !f.bytes().all(|b| b.is_ascii_digit())) {
        return false;
    }
    let parts: Vec<&str> = hm.split(':').collect();
    let ok_time = match parts.as_slice() {
        [h, m] => digits(h, 2).is_some_and(|h| h < 24) && digits(m, 2).is_some_and(|m| m < 60),
        [h, m, sec] => {
            digits(h, 2).is_some_and(|h| h < 24)
                && digits(m, 2).is_some_and(|m| m < 60)
                && digits(sec, 2).is_some_and(|x| x < 60)
        }
        _ => false,
    };
    if !ok_time || (frac.is_some() && parts.len() != 3) {
        return false;
    }
    match off {
        None => true,
        Some(o) => match o.split_once(':') {
            Some((h, m)) => {
                digits(h, 2).is_some_and(|h| h < 24) && digits(m, 2).is_some_and(|m| m < 60)
            }
            None => false,
        },
    }
}

/// Minor-unit digits of an ISO 4217 currency; 2 unless listed.
pub fn currency_decimals(c: &str) -> usize {
    match c {
        "JPY" | "KRW" | "VND" | "CLP" | "ISK" | "UGX" | "XAF" | "XOF" | "XPF" | "PYG" | "RWF"
        | "KMF" | "GNF" | "DJF" | "VUV" => 0,
        "BHD" | "KWD" | "OMR" | "JOD" | "TND" | "IQD" | "LYD" => 3,
        "CLF" | "UYW" => 4,
        _ => 2,
    }
}

/// Canonical decimal: optional `-`, an integer part without leading zeros,
/// exactly `dec` fraction digits, and no negative zero.
fn valid_amount(s: &str, dec: usize) -> bool {
    let body = s.strip_prefix('-').unwrap_or(s);
    let (int, frac) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    let int_ok = (1..=15).contains(&int.len())
        && int.bytes().all(|b| b.is_ascii_digit())
        && (int == "0" || !int.starts_with('0'));
    let frac_ok = match (frac, dec) {
        (None, 0) => true,
        (Some(f), d) if d > 0 => f.len() == d && f.bytes().all(|b| b.is_ascii_digit()),
        _ => false,
    };
    let zero = body.bytes().all(|b| b == b'0' || b == b'.');
    int_ok && frac_ok && !(s.starts_with('-') && zero)
}

/// A ref in its canonical form: the padded display form of a padded prefix
/// (`D-006`, `F-058`) loses its zeros, as `plan::parse_id` does. Anything
/// else comes back unchanged.
pub fn canon_ref(s: &str) -> std::borrow::Cow<'_, str> {
    if let Some((p, n)) = s.split_once('-') {
        let w = crate::ids::pad_width(p);
        if w > 0 && n.len() == w && n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()) {
            let t = n.trim_start_matches('0');
            if !t.is_empty() {
                return format!("{p}-{t}").into();
            }
        }
    }
    s.into()
}

/// Store every ref field of `kind` in `fields` canonically (see [`canon_ref`]);
/// also a checklist given as strings and a slug given as `owner/name`.
pub fn canon_refs(kind: &KindSpec, fields: &mut FieldMap) {
    fn walk(ty: &FieldType, v: &mut Value) {
        match (ty, v) {
            (FieldType::Ref { .. }, Value::String(s)) => {
                if let std::borrow::Cow::Owned(c) = canon_ref(s) {
                    *s = c;
                }
            }
            // FT-1064: a checklist sent as plain strings is the same list
            // with nothing done yet
            (FieldType::Checklist { .. }, Value::Array(a)) => {
                for e in a.iter_mut() {
                    if let Value::String(t) = e {
                        *e = serde_json::json!({"text": std::mem::take(t), "done": false});
                    }
                }
            }
            // FT-1064: `owner/name` names the repository by its slug `name`
            (FieldType::Slug, Value::String(s)) => {
                if let Some((owner, name)) = s.split_once('/')
                    && is_slug(&owner.to_lowercase())
                    && is_slug(&name.to_lowercase())
                {
                    *s = name.to_lowercase();
                }
            }
            (FieldType::Sensitive(t), v) => walk(t, v),
            (FieldType::List { item, .. }, Value::Array(a)) => {
                a.iter_mut().for_each(|x| walk(item, x));
            }
            (FieldType::Object { fields }, Value::Object(o)) => {
                for f in fields {
                    if let Some(x) = o.get_mut(&f.name) {
                        walk(&f.ty, x);
                    }
                }
            }
            _ => {}
        }
    }
    for f in &kind.fields {
        if let Some(v) = fields.get_mut(&f.name) {
            walk(&f.ty, v);
        }
    }
}

fn valid_ref(s: &str, namespaces: &[String]) -> bool {
    let s = canon_ref(s);
    let Some((p, n)) = s.split_once('-') else {
        return false;
    };
    namespaces.iter().any(|x| x == p)
        && !n.is_empty()
        && n.len() <= 12
        && !n.starts_with('0')
        && n.bytes().all(|b| b.is_ascii_digit())
        && n.parse::<u64>().is_ok_and(|n| n <= crate::ids::MAX_NUM)
}

/// Check a nested map strictly against `fields`.
fn check_object(fields: &[FieldSpec], v: &Value, path: &str, label: &str) -> Vec<Problem> {
    let Some(o) = v.as_object() else {
        return vec![Problem::new(
            path,
            "invalid_argument",
            format!("{label} must be an object"),
        )];
    };
    let mut out = Vec::new();
    for (k, x) in o {
        let p = format!("{path}/{k}");
        match fields.iter().find(|f| &f.name == k) {
            None => out.push(
                Problem::new(
                    p,
                    "invalid_argument",
                    format!("unknown field {k} in {label}"),
                )
                .fix(format!(
                    "fields of {label}: {}",
                    fields
                        .iter()
                        .map(|f| f.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            ),
            Some(spec) => out.extend(check_value(spec, x, &p)),
        }
    }
    for f in fields.iter().filter(|f| f.required) {
        if !o.contains_key(&f.name) {
            out.push(Problem::new(
                format!("{path}/{}", f.name),
                "invalid_argument",
                format!("{} is required in {label}", f.name),
            ));
        }
    }
    out
}

/// Check one value against its field type. Strict: a number is not a string,
/// nothing is coerced.
pub fn check_value(spec: &FieldSpec, v: &Value, path: &str) -> Vec<Problem> {
    check_type(&spec.name, &spec.ty, v, path)
}

/// Words that mean the same, most preferred first. An unknown value is looked
/// up here before edit distance, so "doing" on a bug reads as `fixing` and
/// "extreme" as `urgent`.
const MEANING_GROUPS: &[&[&str]] = &[
    &[
        "doing",
        "fixing",
        "active",
        "researching",
        "in_progress",
        "inprogress",
        "wip",
        "started",
        "working",
        "underway",
        "in_work",
    ],
    &["review", "reviewing", "in_review", "qa", "testing"],
    &[
        "done",
        "fixed",
        "answered",
        "received",
        "complete",
        "completed",
        "finished",
        "resolved",
        "closed",
    ],
    &[
        "canceled",
        "cancelled",
        "cancel",
        "wont_fix",
        "wontfix",
        "dropped",
        "skipped",
        "abandoned",
        "rejected",
    ],
    &[
        "waiting", "asked", "blocked", "on_hold", "hold", "paused", "pending",
    ],
    &["backlog", "new", "wanted", "later", "icebox", "someday"],
    &[
        "todo",
        "to_do",
        "open",
        "ready",
        "confirmed",
        "planned",
        "scheduled",
        "queued",
    ],
    &[
        "urgent",
        "critical",
        "highest",
        "extreme",
        "emergency",
        "asap",
        "blocker",
        "p0",
        "top",
        "max",
        "severe",
    ],
    &["high", "important", "major", "p1", "elevated"],
    &[
        "normal", "medium", "med", "mid", "default", "average", "moderate", "p2",
    ],
    &["low", "minor", "trivial", "p3", "small", "lowest"],
    &["none", "nothing", "no", "unset", "n/a"],
];

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// The legal value closest to a refused one: first a word of the same
/// meaning that this enum has, then the nearest by edit distance (a prefix
/// counts as near), and only then the first value.
pub fn closest_enum(bad: &str, values: &[String]) -> String {
    near_enum(bad, values).unwrap_or_else(|| values.first().cloned().unwrap_or_default())
}

/// [`closest_enum`] without the last resort: `None` when no legal value is
/// near the refused one (FT-814), so a fix can list the values rather than
/// suggest the first one as if it fit.
pub fn near_enum(bad: &str, values: &[String]) -> Option<String> {
    let low = bad.trim().to_lowercase().replace(['-', ' '], "_");
    if let Some(v) = values.iter().find(|v| v.to_lowercase() == low) {
        return Some(v.clone());
    }
    for g in MEANING_GROUPS {
        if g.contains(&low.as_str())
            && let Some(v) = g
                .iter()
                .find_map(|w| values.iter().find(|v| v.as_str() == *w))
        {
            return Some(v.clone());
        }
    }
    let n = low.chars().count();
    let best = values
        .iter()
        .map(|v| {
            let d = edit_distance(&low, &v.to_lowercase());
            // one is a prefix of the other: as good as one edit
            let d = if !low.is_empty() && (v.starts_with(&low) || low.starts_with(v.as_str())) {
                d.min(1)
            } else {
                d
            };
            (d, v)
        })
        .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    match best {
        Some((d, v)) if d <= (n / 3).max(2) => Some(v.clone()),
        _ => None,
    }
}

/// FT-337: the fix text for a refused enum value. "blocked" and its kin are
/// not a status here; say so and point at `waiting` plus `waiting_on`, or a
/// blocks/blocked_by link, instead of the nearest-looking value.
pub fn enum_fix(name: &str, bad: &str, values: &[String]) -> String {
    let low = bad.trim().to_lowercase().replace(['-', ' '], "_");
    let blocked = ["blocked", "blocker", "on_hold", "hold", "stuck"].contains(&low.as_str());
    if name == "status" && blocked {
        // the message already lists the legal values: print them once
        return if values.iter().any(|v| v == "waiting") {
            "use \"waiting\" with waiting_on set, or add a blocks/blocked_by link".to_owned()
        } else {
            "add a blocks/blocked_by link".to_owned()
        };
    }
    match near_enum(bad, values) {
        Some(v) => format!("use \"{v}\""),
        // nothing near: list them all rather than suggest the first as if
        // it fit (FT-814: "review" on a task was told "backlog")
        None => format!(
            "{bad:?} is not a value of {name}; pick one of: {}",
            values.join(", ")
        ),
    }
}

/// FT-553: a string over its limit says how long it was and what to do.
fn too_long(name: &str, s: &str, max: usize, path: &str) -> Problem {
    let n = s.chars().count();
    Problem::new(
        path,
        "invalid_argument",
        format!("{name} must be at most {max} characters"),
    )
    .fix(format!(
        "{name} is {n} characters, {} over; {}",
        n - max,
        // body is the long field already: there is nowhere longer to move to
        if name == "body" {
            "shorten it, or split it into two (a second item, or a comment on this one)"
        } else {
            "shorten it, or move the detail to a longer field such as body"
        }
    ))
}

fn check_type(name: &str, ty: &FieldType, v: &Value, path: &str) -> Vec<Problem> {
    let bad = |msg: String| Some(Problem::new(path, "invalid_argument", msg));
    let one = |p: Option<Problem>| p.into_iter().collect::<Vec<_>>();
    match ty {
        FieldType::Text { max } => one(match v {
            Value::String(s) if s.chars().count() <= *max => None,
            Value::String(s) => Some(too_long(name, s, *max, path)),
            _ => bad(format!("{} must be a string", name)),
        }),
        FieldType::Int { min, max } => one(match v.as_i64() {
            Some(n) if n >= *min && n <= *max => None,
            Some(_) => bad(format!("{} must be between {min} and {max}", name)),
            None => bad(format!("{} must be an integer", name)),
        }),
        FieldType::Bool => one(if v.is_boolean() {
            None
        } else {
            Some(
                Problem::new(
                    path,
                    "invalid_argument",
                    format!("{} must be true or false", name),
                )
                .fix("send the JSON value true or false, not the text \"true\" or \"false\" and not 0 or 1"),
            )
        }),
        FieldType::Enum(values) => one(match v.as_str() {
            Some(s) if values.iter().any(|x| x == s) => None,
            // the wrong type is the cause, not an empty text (FT-1078)
            None => Some(
                Problem::new(
                    path,
                    "invalid_argument",
                    format!("{} must be text, got {}", name, json_type(v)),
                )
                .fix(format!("send one of these as text: {}", values.join(", "))),
            ),
            Some(_) => Some(
                Problem::new(
                    path,
                    "invalid_argument",
                    format!("{} must be one of {}", name, values.join(", ")),
                )
                .fix(enum_fix(name, v.as_str().unwrap_or(""), values)),
            ),
        }),
        FieldType::TextList { max_items, max_len } => one(match v.as_array() {
            Some(a) if a.len() <= *max_items => {
                if a.iter()
                    .all(|x| x.as_str().is_some_and(|s| s.chars().count() <= *max_len))
                {
                    None
                } else {
                    bad(format!(
                        "{} must be a list of strings of at most {max_len} characters",
                        name
                    ))
                }
            }
            Some(_) => bad(format!("{} must have at most {max_items} entries", name)),
            None => bad(format!("{} must be a list of strings", name)),
        }),
        FieldType::Markdown { max } => one(match v {
            Value::String(s) if s.chars().count() <= *max => None,
            Value::String(s) => Some(too_long(name, s, *max, path)),
            _ => bad(format!("{} must be a string", name)),
        }),
        FieldType::Slug => one(match v.as_str() {
            Some(s) if is_slug(s) => None,
            _ => bad(format!(
                "{} must be a slug: lower-case letters, digits and hyphens, at most 40, not starting with a hyphen",
                name
            )),
        }),
        FieldType::SlugList { max_items } => one(match v.as_array() {
            Some(a) if a.len() > *max_items => {
                bad(format!("{} must have at most {max_items} entries", name))
            }
            Some(a) if a.iter().all(|x| x.as_str().is_some_and(is_slug)) => None,
            Some(a) => {
                let badt: Vec<String> = a
                    .iter()
                    .filter(|x| !x.as_str().is_some_and(is_slug))
                    .map(|x| match x.as_str() {
                        Some(s) => format!("{s:?}"),
                        None => x.to_string(),
                    })
                    .collect();
                let more = match badt.len().saturating_sub(3) {
                    0 => String::new(),
                    n => format!(" and {n} more"),
                };
                let badt: Vec<String> = badt.into_iter().take(3).collect();
                bad(format!(
                    "{} must be a list of slugs; not a slug: {}{more}. A slug is lower-case letters, digits and hyphens, at most 40, not starting with a hyphen",
                    name,
                    badt.join(", ")
                ))
            }
            None => bad(format!(
                "{} must be a list of slugs, like [\"home\", \"mcp-friction\"]",
                name
            )),
        }),
        FieldType::When => one(match v.as_str() {
            Some(s) if valid_when(s) => None,
            // the right shape, but no such day (FT-1078)
            Some(s) if no_such_day(s) => Some(
                Problem::new(
                    path,
                    "invalid_argument",
                    format!("{} {:?} is not a day on the calendar", name, s.get(..10).unwrap_or(s)),
                )
                .fix("check the day of the month: February has 28 days, 29 in a leap year; April, June, September and November have 30"),
            ),
            _ => Some(
                Problem::new(
                    path,
                    "invalid_argument",
                    format!("{} must be a date or a date-time with an offset", name),
                )
                .fix("a date, \"2026-12-08\", or a time with its offset, \"2026-12-08T16:00Z\" (a zone name in [ ] is optional)"),
            ),
        }),
        FieldType::Money => {
            let Some(o) = v.as_object() else {
                return one(bad(format!(
                    "{} must be an object {{amount, currency}}",
                    name
                )));
            };
            let mut out = Vec::new();
            for k in o.keys().filter(|k| *k != "amount" && *k != "currency") {
                out.push(Problem::new(
                    format!("{path}/{k}"),
                    "invalid_argument",
                    format!("unknown field {k} in {}", name),
                ));
            }
            let cur = o
                .get("currency")
                .and_then(Value::as_str)
                .filter(|c| c.len() == 3 && c.bytes().all(|b| b.is_ascii_uppercase()));
            let dec = cur.map_or(2, currency_decimals);
            match o.get("amount").and_then(Value::as_str) {
                Some(a) if valid_amount(a, dec) => {}
                _ => out.push(
                    Problem::new(
                        format!("{path}/amount"),
                        "invalid_argument",
                        format!(
                            "{name} amount must be a canonical decimal string with {dec} decimals{}: no leading zeros, no -0",
                            cur.map(|c| format!(" ({c})")).unwrap_or_default()
                        ),
                    )
                    .fix(if dec == 0 {
                        "{\"amount\":\"1500\",\"currency\":\"JPY\"}".to_owned()
                    } else {
                        format!("{{\"amount\":\"42.{}\",\"currency\":\"{}\"}}", "50".repeat(dec).chars().take(dec).collect::<String>(), cur.unwrap_or("USD"))
                    }),
                ),
            }
            if cur.is_none() {
                out.push(Problem::new(
                    format!("{path}/currency"),
                    "invalid_argument",
                    format!("{name} currency must be three capital letters"),
                ));
            }
            out
        }
        FieldType::Checklist { max_items } => {
            let Some(a) = v.as_array() else {
                return one(bad(format!("{} must be a list of {{text, done}}", name)));
            };
            if a.len() > *max_items {
                return one(bad(format!(
                    "{} must have at most {max_items} entries",
                    name
                )));
            }
            let mut out = Vec::new();
            for (i, e) in a.iter().enumerate() {
                let p = format!("{path}/{i}");
                let ok = e.as_object().is_some_and(|o| {
                    o.keys()
                        .all(|k| k == "text" || k == "done" || CHECKLIST_EXTRAS.contains(&k.as_str()))
                        && o.get("text")
                            .and_then(Value::as_str)
                            .is_some_and(|t| !t.is_empty() && t.chars().count() <= 200)
                        && o.get("done").is_some_and(Value::is_boolean)
                });
                if !ok {
                    out.push(
                        Problem::new(
                            p,
                            "invalid_argument",
                            format!("{} entries are {{text (1 to 200 characters), done (true or false)}}, and may add check, due, how and ref", name),
                        )
                        .fix("{\"text\":\"torque checked\",\"done\":false}"),
                    );
                    continue;
                }
                for k in CHECKLIST_EXTRAS {
                    if let Some(x) = e.get(k)
                        && let Some(want) = check_entry_extra(k, x)
                    {
                        out.push(Problem::new(
                            format!("{p}/{k}"),
                            "invalid_argument",
                            format!("{name} {k} must be {want}"),
                        ));
                    }
                }
            }
            out
        }
        FieldType::Ref { namespaces } => one(match v.as_str() {
            Some(s) if valid_ref(s, namespaces) => None,
            _ => Some(
                Problem::new(
                    path,
                    "invalid_argument",
                    format!("{} must be an id of {}", name, namespaces.join(" or ")),
                )
                .fix(format!(
                    "like \"{}-7\"",
                    namespaces.first().map(String::as_str).unwrap_or("AS")
                )),
            ),
        }),
        FieldType::Object { fields } => check_object(fields, v, path, name),
        FieldType::Sensitive(inner) => check_type(name, inner, v, path),
        FieldType::Number { min, max } => one(number_problem(v, *min, *max).map(|m| {
            Problem::new(path, "invalid_argument", format!("{name} {m}"))
                .fix("a plain number such as 104230 or 13.2")
        })),
        FieldType::List { item, max_items } => {
            let Some(a) = v.as_array() else {
                return one(bad(format!("{name} must be a list")));
            };
            if a.len() > *max_items {
                return one(bad(format!("{name} must have at most {max_items} entries")));
            }
            a.iter()
                .enumerate()
                .flat_map(|(i, x)| check_type(name, item, x, &format!("{path}/{i}")))
                .collect()
        }
        FieldType::OneOf(types) => {
            if types
                .iter()
                .any(|t| check_type(name, t, v, path).is_empty())
            {
                Vec::new()
            } else {
                one(bad(format!(
                    "{name} must be {}",
                    types.iter().map(type_name).collect::<Vec<_>>().join(" or ")
                )))
            }
        }
    }
}

/// Why `v` is not a number in `min..=max`, if it is not. Integers are kept
/// as integers; a fraction must lie between 1e-5 and 1e15 in size so that
/// serde's shortest form and the RFC 8785 (ES6) form print the same text.
fn number_problem(v: &Value, min: f64, max: f64) -> Option<String> {
    let Value::Number(n) = v else {
        return Some("must be a number".into());
    };
    let x = if let Some(i) = n.as_i64() {
        i as f64
    } else if let Some(u) = n.as_u64() {
        u as f64
    } else {
        let f = n.as_f64()?;
        if !f.is_finite() {
            return Some("must be a finite number".into());
        }
        if f.fract() == 0.0 {
            return Some(
                "is a whole number: write it without a fraction (104230, not 104230.0)".into(),
            );
        }
        if !(1e-5..1e15).contains(&f.abs()) {
            return Some("must be between 1e-5 and 1e15 in size when it has a fraction".into());
        }
        f
    };
    (x < min || x > max).then(|| format!("must be between {min} and {max}"))
}

/// FT-551: a name people reach for that this kind spells another way.
fn field_alias(kind_name: &str, given: &str, kind: &KindSpec) -> Option<String> {
    let to = match given {
        "supersedes" | "superseded" | "supersede" | "replaces" => "amends",
        "name" | "heading" if kind.field("title").is_some() => "title",
        "title" | "name" if kind.field("subject").is_some() => "subject",
        "description" | "details" if kind.field("body").is_some() => "body",
        _ => return None,
    };
    let f = kind.field(to)?;
    Some(format!(
        "{kind_name} has no {given}; the field is {to} ({})",
        f.description
    ))
}

/// Built-in checks of a whole field map: unknown fields, types, required
/// fields (only when `require` is set, i.e. on create), then the hook.
pub fn validate_fields(
    schema: &dyn Schema,
    kind: &KindSpec,
    fields: &FieldMap,
    path: &str,
    require: bool,
) -> Vec<Problem> {
    let mut out = Vec::new();
    for (k, v) in fields {
        let p = format!("{path}/{k}");
        match kind.field(k) {
            // FT-860: a computed field (a note's author) is the server's
            None if schema.computes(&kind.name, k) => out.push(
                Problem::new(
                    p,
                    "invalid_argument",
                    format!(
                        "{k} is set by the server for kind {}; a caller cannot set it",
                        kind.name
                    ),
                )
                .fix(format!("leave {k} out; reads show it")),
            ),
            None => {
                let known: Vec<&str> = kind.fields.iter().map(|f| f.name.as_str()).collect();
                let lead = field_alias(&kind.name, k, kind)
                    .map(|a| format!("{a}; "))
                    .unwrap_or_default();
                out.push(
                    Problem::new(
                        p,
                        "invalid_argument",
                        format!("unknown field {k} for kind {}", kind.name),
                    )
                    .fix(format!(
                        "{lead}fields of {}: {}",
                        kind.name,
                        known.join(", ")
                    )),
                );
            }
            Some(spec) => {
                out.extend(check_value(spec, v, &p));
                let text_field =
                    matches!(spec.ty, FieldType::Text { .. } | FieldType::Markdown { .. });
                // FT-982: no NUL in a text being written; a one-line name
                // (subject, title) also takes no control, zero-width or
                // direction character
                let one_line = ["subject", "title"].contains(&k.as_str())
                    && matches!(spec.ty, FieldType::Text { .. });
                if text_field
                    && let Some(s) = v.as_str()
                    && let Some(c) = s.chars().find(|c| hidden_char(*c, one_line))
                {
                    out.push(
                        Problem::new(
                            p.clone(),
                            "invalid_argument",
                            format!(
                                "{k} holds the hidden character U+{:04X}; {}",
                                c as u32,
                                if one_line {
                                    "a one-line field takes no control, zero-width or direction character"
                                } else {
                                    "a text takes no NUL character"
                                }
                            ),
                        )
                        .fix("remove the character and send the text again"),
                    );
                    continue;
                }
                // FT-982: nor anywhere inside a list or an object
                if let Some(at) = find_nul(v, &p) {
                    out.push(
                        Problem::new(
                            at,
                            "invalid_argument",
                            format!(
                                "{k} holds the hidden character U+0000; a text takes no NUL character"
                            ),
                        )
                        .fix("remove the character and send the text again"),
                    );
                    continue;
                }
                // FT-588: a one-line field takes no line break or tab. Only
                // values being written are looked at, never stored ones.
                if one_line
                    && matches!(spec.ty, FieldType::Text { .. })
                    && let Some(s) = v.as_str()
                    && s.contains(['\n', '\r', '\t'])
                {
                    out.push(
                        Problem::new(
                            p,
                            "invalid_argument",
                            format!("{k} must be one line: no line break or tab"),
                        )
                        .fix(format!(
                            "put the detail in body and keep the {k} a short single line"
                        )),
                    );
                }
            }
        }
    }
    if require {
        for f in kind.fields.iter().filter(|f| f.required) {
            if !fields.contains_key(&f.name) && !schema.waives(kind, &f.name, fields) {
                out.push(Problem::new(
                    format!("{path}/{}", f.name),
                    "invalid_argument",
                    format!("{} is required for kind {}", f.name, kind.name),
                ));
            }
        }
    }
    // FT-798: every problem in one pass; the model's own checks run too,
    // except on a field that already has a problem
    let own = if require {
        schema.validate(kind, fields, path)
    } else {
        schema.validate_set(kind, fields, path)
    };
    for p in own {
        if !out.iter().any(|q| q.path == p.path) {
            out.push(p);
        }
    }
    // the status list names the kind it belongs to
    for p in &mut out {
        if p.path == format!("{path}/status") && p.message.starts_with("status must be one of") {
            p.message = p.message.replacen(
                "status must",
                &format!("status of {} {} must", a_or_an(&kind.name), kind.name),
                1,
            );
        }
    }
    out
}

/// The first string in `v` (itself, or inside its lists and objects) that
/// holds a NUL, with its pointer.
fn find_nul(v: &Value, path: &str) -> Option<String> {
    match v {
        Value::String(s) => s.contains('\0').then(|| path.to_owned()),
        Value::Array(a) => a
            .iter()
            .enumerate()
            .find_map(|(i, x)| find_nul(x, &format!("{path}/{i}"))),
        Value::Object(o) => o
            .iter()
            .find_map(|(k, x)| find_nul(x, &format!("{path}/{k}"))),
        _ => None,
    }
}

/// "a" or "an" before a kind name.
pub fn a_or_an(word: &str) -> &'static str {
    if word.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    }
}

/// A tiny schema for tests and for running the server before the ticket
/// model exists. Not the ticket model.
pub struct TestSchema {
    kinds: Vec<KindSpec>,
    links: Vec<LinkType>,
    capture: bool,
}

impl TestSchema {
    /// Turns on the quick `capture` op: it creates a `task` from a subject
    /// (FT-363). Off by default, so a plain `TestSchema::default()` still
    /// answers `capture` with `not_supported`.
    pub fn with_capture(mut self) -> Self {
        self.capture = true;
        self
    }

    /// Adds an optional [`FieldType::Ref`] field `name`, naming items of the
    /// given id prefixes, to every kind (FT-363).
    pub fn with_ref_field(mut self, name: &str, namespaces: &[&str]) -> Self {
        for k in &mut self.kinds {
            k.fields.push(FieldSpec::new(
                name,
                FieldType::Ref {
                    namespaces: namespaces.iter().map(|n| (*n).to_owned()).collect(),
                },
                false,
                "reference to another item",
            ));
        }
        self
    }
}

impl Default for TestSchema {
    fn default() -> Self {
        let common = |req_status: bool| {
            vec![
                FieldSpec::new("title", FieldType::Text { max: 200 }, true, "short title"),
                FieldSpec::new(
                    "status",
                    FieldType::Enum(vec!["todo".into(), "doing".into(), "done".into()]),
                    req_status,
                    "workflow state",
                ),
                FieldSpec::new(
                    "priority",
                    FieldType::Int { min: 0, max: 4 },
                    false,
                    "0 is most urgent",
                ),
                FieldSpec::new(
                    "tags",
                    FieldType::TextList {
                        max_items: 20,
                        max_len: 40,
                    },
                    false,
                    "free tags",
                ),
                FieldSpec::new(
                    "description",
                    FieldType::Text { max: 4000 },
                    false,
                    "longer text",
                ),
            ]
        };
        TestSchema {
            capture: false,
            kinds: vec![
                KindSpec {
                    name: "epic".into(),
                    prefix: "FT".into(),
                    parent_kinds: vec![],
                    fields: common(false),
                },
                KindSpec {
                    name: "task".into(),
                    prefix: "FT".into(),
                    parent_kinds: vec!["epic".into()],
                    fields: common(false),
                },
            ],
            links: vec![
                LinkType {
                    name: "blocks".into(),
                    acyclic: true,
                    description: "from must finish before to can start".into(),
                },
                LinkType {
                    name: "relates".into(),
                    acyclic: false,
                    description: "loose relation".into(),
                },
            ],
        }
    }
}

impl Schema for TestSchema {
    fn name(&self) -> &str {
        "test/1"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.kinds
    }
    fn link_types(&self) -> &[LinkType] {
        &self.links
    }
    fn summary_fields(&self) -> &[&str] {
        &["title", "status"]
    }
    fn capture_kind(&self) -> Option<&str> {
        self.capture.then_some("task")
    }
    /// Before per-prefix numbering this schema's epics were `E-n` and its
    /// tasks `T-n`, one shared counter; they are all `FT-n` now.
    fn legacy_prefixes(&self) -> Vec<(String, String)> {
        vec![("E".into(), "FT".into()), ("T".into(), "FT".into())]
    }
    fn create_warnings(&self, kind: &KindSpec, fields: &FieldMap, path: &str) -> Vec<Warning> {
        if kind.name == "task" && !fields.contains_key("description") {
            return vec![Warning {
                path: format!("{path}/description"),
                code: "missing_acceptance",
                message: "task has no description (no acceptance check written down)".into(),
                score: None,
                rule: None,
                gem: None,
            }];
        }
        Vec::new()
    }
}

/// Word-set similarity of two texts in 0..=1 (Jaccard over lower-case words).
pub fn similarity(a: &str, b: &str) -> f64 {
    overlap(&words(a), &words(b))
}

/// The lower-case words of a text, as [`similarity`] compares them.
pub(crate) fn words(s: &str) -> std::collections::BTreeSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// [`similarity`] of two texts already split into [`words`].
pub(crate) fn overlap(
    x: &std::collections::BTreeSet<String>,
    y: &std::collections::BTreeSet<String>,
) -> f64 {
    if x.is_empty() || y.is_empty() {
        return 0.0;
    }
    let inter = x.intersection(y).count() as f64;
    let union = x.union(y).count() as f64;
    inter / union
}

/// A body shorter than this many words says too little to judge by.
const BODY_MIN_WORDS: usize = 5;
/// Bodies sharing fewer words than this are about different things.
const BODY_DIFFERS: f64 = 0.3;

/// What a create is compared by when looking for likely duplicates (FT-1648):
/// its subject, its body and the file paths the body names.
pub(crate) struct DupText {
    subject: std::collections::BTreeSet<String>,
    body: std::collections::BTreeSet<String>,
    paths: std::collections::BTreeSet<String>,
}

impl DupText {
    pub(crate) fn new(subject: &str, fields: &FieldMap) -> Self {
        let body = fields.get("body").and_then(Value::as_str).unwrap_or("");
        DupText {
            subject: words(subject),
            body: words(body),
            paths: file_paths(body),
        }
    }

    /// 0..=1, advisory. The subjects' word overlap, except that two bodies
    /// that differ outweigh the words a templated subject shares, and two
    /// that agree (or name the same files) find a reworded twin.
    pub(crate) fn score(&self, other: &Self) -> f64 {
        let subject = overlap(&self.subject, &other.subject);
        if self.body.len() < BODY_MIN_WORDS || other.body.len() < BODY_MIN_WORDS {
            return subject;
        }
        let body = overlap(&self.body, &other.body);
        let paths = overlap(&self.paths, &other.paths);
        let same_files = paths >= 0.5;
        if subject < 1.0 && body < BODY_DIFFERS && !same_files {
            0.0
        } else if body >= crate::plan::DUPLICATE_THRESHOLD && same_files {
            subject.max(body)
        } else if same_files && subject >= BODY_DIFFERS {
            subject.max((subject + paths) / 2.0)
        } else {
            subject
        }
    }
}

/// The file paths a text names: `a/b.rs`, `plan.rs`.
fn file_paths(s: &str) -> std::collections::BTreeSet<String> {
    s.split(|c: char| !(c.is_alphanumeric() || "/._-".contains(c)))
        .map(|t| t.trim_matches(['.', '/']))
        .filter(|t| {
            let name = t.rsplit('/').next().unwrap_or("");
            name.rsplit_once('.').is_some_and(|(stem, ext)| {
                stem.len() >= 2
                    && (1..=5).contains(&ext.len())
                    && ext.starts_with(|c: char| c.is_ascii_alphabetic())
            })
        })
        .map(str::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vals(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    /// FT-337: "blocked" is never suggested as a backlog-like value.
    #[test]
    fn enum_fix_suggestion_table() {
        let task = vals(&["backlog", "todo", "doing", "waiting", "done"]);
        let f = enum_fix("status", "blocked", &task);
        assert!(f.contains("\"waiting\"") && f.contains("waiting_on"), "{f}");
        assert!(
            f.contains("blocked_by") && !f.contains("backlog, todo"),
            "{f}"
        );
        assert!(!f.contains("use \"backlog\""));
        let nowait = vals(&["backlog", "todo", "done"]);
        let f = enum_fix("status", "Blocked", &nowait);
        assert!(f.starts_with("add a blocks/blocked_by link"), "{f}");
        assert_eq!(enum_fix("status", "in progress", &task), "use \"doing\"");
        assert_eq!(enum_fix("priority", "blocked", &task), "use \"waiting\"");
        // FT-814: nothing near "review" on a task: the values are listed,
        // never the first one suggested as if it fit
        let f = enum_fix("status", "review", &task);
        assert!(!f.contains("use \"backlog\""), "{f}");
        assert!(f.contains("backlog, todo, doing, waiting, done"), "{f}");
    }

    /// FT-353: a refused enum value suggests the closest legal one, by
    /// meaning first and then by edit distance, not the first value.
    #[test]
    fn closest_enum_prefers_meaning_then_distance() {
        let bug = vals(&[
            "new",
            "confirmed",
            "fixing",
            "review",
            "waiting",
            "fixed",
            "wont_fix",
        ]);
        assert_eq!(closest_enum("doing", &bug), "fixing");
        assert_eq!(closest_enum("in progress", &bug), "fixing");
        assert_eq!(closest_enum("done", &bug), "fixed");
        assert_eq!(closest_enum("fixd", &bug), "fixed");
        assert_eq!(closest_enum("cancelled", &bug), "wont_fix");
        let task = vals(&["todo", "doing", "done"]);
        assert_eq!(closest_enum("in_progress", &task), "doing");
        let prio = vals(&["none", "low", "normal", "high", "urgent"]);
        assert_eq!(closest_enum("extreme", &prio), "urgent");
        assert_eq!(closest_enum("critical", &prio), "urgent");
        assert_eq!(closest_enum("medium", &prio), "normal");
        assert_eq!(closest_enum("urgnt", &prio), "urgent");
        let sev = vals(&["low", "normal", "high", "critical"]);
        assert_eq!(closest_enum("extreme", &sev), "critical");
        // nothing close: the first value is the fallback
        assert_eq!(closest_enum("zzzzzzzz", &prio), "none");
        let p = check_value(
            &FieldSpec::new("priority", FieldType::Enum(prio.clone()), false, ""),
            &json!("extreme"),
            "/ops/0/fields/priority",
        );
        assert_eq!(p[0].fix.as_deref(), Some("use \"urgent\""));
    }

    /// FT-1648: a templated subject is not a twin when the bodies differ; a
    /// reworded twin with the same body and files is.
    #[test]
    fn duplicates_weigh_the_body_and_its_files() {
        let text = |subject: &str, body: &str| {
            let mut f = FieldMap::new();
            f.insert("body".into(), serde_json::json!(body));
            DupText::new(subject, &f)
        };
        let web = text(
            "Audit 12-22: small fixes in web",
            "the lamp list in web/src/lamps.ts sorts wrong and loses the filter",
        );
        let mcp = text(
            "Audit 12-22: small fixes in mcp",
            "a refused claim in src/claims.rs says nothing about who holds it",
        );
        assert!(web.score(&mcp) < 0.6, "{}", web.score(&mcp));
        // the subjects alone would have been flagged
        assert!(
            similarity(
                "Audit 12-22: small fixes in web",
                "Audit 12-22: small fixes in mcp"
            ) >= 0.6
        );
        let one = text(
            "Brief preview drops the status",
            "brief_preview in src/writes.rs removes the new status of an update row",
        );
        let two = text(
            "Short plan answer loses what a row changes to",
            "brief_preview in src/writes.rs removes the new status of each update row",
        );
        assert!(one.score(&two) >= 0.6, "{}", one.score(&two));
        // the same subject stays a likely duplicate whatever the bodies say
        let again = text(
            "Audit 12-22: small fixes in web",
            "something else entirely was written down here this time",
        );
        assert!(web.score(&again) >= 0.6);
    }

    #[test]
    fn similarity_basics() {
        assert!((similarity("Fix the login bug", "fix login BUG the") - 1.0).abs() < 1e-9);
        assert!(similarity("a b c", "x y z") == 0.0);
        assert!(similarity("fix login bug", "fix login page") > 0.4);
    }

    #[test]
    fn strict_types() {
        let s = TestSchema::default();
        let k = s.kind("task").unwrap();
        let mut f = FieldMap::new();
        f.insert("title".into(), json!(5));
        f.insert("nope".into(), json!(1));
        f.insert("priority".into(), json!("1"));
        let p = validate_fields(&s, k, &f, "/f", true);
        assert_eq!(p.len(), 3);
        assert!(p.iter().all(|x| x.code == "invalid_argument"));
    }

    fn ok(ty: FieldType, v: Value) -> bool {
        check_value(&FieldSpec::new("f", ty, false, ""), &v, "/f").is_empty()
    }

    #[test]
    fn markdown_and_slugs() {
        assert!(ok(FieldType::Markdown { max: 5 }, json!("# hi")));
        assert!(!ok(FieldType::Markdown { max: 3 }, json!("# hi")));
        assert!(!ok(FieldType::Markdown { max: 9 }, json!(5)));
        for good in ["a", "home-solar", "0day", &"a".repeat(40)] {
            assert!(ok(FieldType::Slug, json!(good)), "{good}");
        }
        for bad in ["", "-a", "A", "a_b", "a b", &"a".repeat(41)] {
            assert!(!ok(FieldType::Slug, json!(bad)), "{bad}");
        }
        assert!(!ok(FieldType::Slug, json!(1)));
        assert!(ok(FieldType::SlugList { max_items: 2 }, json!(["a", "b"])));
        assert!(!ok(FieldType::SlugList { max_items: 1 }, json!(["a", "b"])));
        assert!(!ok(FieldType::SlugList { max_items: 2 }, json!(["a", "B"])));
        assert!(!ok(FieldType::SlugList { max_items: 2 }, json!("a")));
        // FT-624: the message names the bad tag and what a slug is
        let e = check_type(
            "tags",
            &FieldType::SlugList { max_items: 2 },
            &json!(["a", "Bad Tag"]),
            "/t",
        );
        assert!(e[0].message.contains("\"Bad Tag\"") && e[0].message.contains("lower-case"));
    }

    #[test]
    fn when_dates_and_datetimes() {
        for good in [
            "2026-12-08",
            "2024-02-29",
            "2026-12-08T09:00-05:00",
            "2026-12-08T09:00:30+00:00",
            "2026-12-08T09:00Z",
            "2026-12-08T09:00:30.123Z",
            "2026-12-08T09:00-05:00[America/New_York]",
            "2026-06-01T00:00+09:00[Asia/Tokyo]",
        ] {
            assert!(ok(FieldType::When, json!(good)), "{good}");
        }
        for bad in [
            "",
            "2026-13-01",
            "2026-02-29",
            "2026-00-10",
            "2026-12-00",
            "2026-12-32",
            "2026-1-8",
            "26-12-08",
            "2026-12-08T09:00", // offset is required
            "2026-12-08T09:00[America/New_York]",
            "2026-12-08T24:00Z",
            "2026-12-08T09:60Z",
            "2026-12-08T09:00:61Z",
            "2026-12-08T09:00-0500",
            "2026-12-08T09:00-05:00[]",
            "2026-12-08T09:00-05:00[bad zone]",
            "2026-12-08T09:00-05:00[America/New_York",
            "2026-12-08T09.5Z",
            "2026-12-08 09:00Z",
        ] {
            assert!(!ok(FieldType::When, json!(bad)), "{bad}");
        }
        assert!(!ok(FieldType::When, json!(20261208)));
    }

    #[test]
    fn money_is_canonical_with_the_currencys_decimals() {
        for good in [
            json!({"amount":"42.50","currency":"USD"}),
            json!({"amount":"0.00","currency":"EUR"}),
            json!({"amount":"-5.25","currency":"USD"}),
            json!({"amount":"1500","currency":"JPY"}),
            json!({"amount":"-1500","currency":"JPY"}),
            json!({"amount":"1.500","currency":"KWD"}),
            json!({"amount":"10.00","currency":"ZZZ"}),
        ] {
            assert!(ok(FieldType::Money, good.clone()), "{good}");
        }
        for bad in [
            json!({"amount":42.5,"currency":"USD"}),
            json!({"amount":"42","currency":"USD"}),
            json!({"amount":"42.5","currency":"USD"}),
            json!({"amount":"42.","currency":"USD"}),
            json!({"amount":".50","currency":"USD"}),
            json!({"amount":"-1","currency":"USD"}),
            json!({"amount":"007.00","currency":"USD"}),
            json!({"amount":"00.50","currency":"USD"}),
            json!({"amount":"-0.00","currency":"USD"}),
            json!({"amount":"-0","currency":"JPY"}),
            json!({"amount":"1,000.00","currency":"USD"}),
            json!({"amount":"1.234","currency":"USD"}),
            json!({"amount":"1.5","currency":"JPY"}),
            json!({"amount":"1500.0","currency":"JPY"}),
            json!({"amount":"1.50","currency":"KWD"}),
            json!({"amount":"1.00","currency":"usd"}),
            json!({"amount":"1.00","currency":"US"}),
            json!({"amount":"1.00"}),
            json!({"currency":"USD"}),
            json!({"amount":"1.00","currency":"USD","note":"x"}),
            json!("42.50 USD"),
        ] {
            assert!(!ok(FieldType::Money, bad.clone()), "{bad}");
        }
        // every bad part is reported, each at its own place
        let p = check_value(
            &FieldSpec::new("cost", FieldType::Money, false, ""),
            &json!({"amount":"x","currency":"usd"}),
            "/cost",
        );
        let paths: Vec<_> = p.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(paths, ["/cost/amount", "/cost/currency"]);
        assert_eq!(currency_decimals("JPY"), 0);
        assert_eq!(currency_decimals("USD"), 2);
        assert_eq!(currency_decimals("KWD"), 3);
    }

    #[test]
    fn checklists_are_text_and_done() {
        let ty = FieldType::Checklist { max_items: 2 };
        assert!(ok(ty.clone(), json!([])));
        assert!(ok(
            ty.clone(),
            json!([{"text":"a","done":false},{"text":"b","done":true}])
        ));
        assert!(!ok(
            ty.clone(),
            json!([{"text":"a","done":false},{"text":"b","done":true},{"text":"c","done":true}])
        ));
        assert!(!ok(ty.clone(), json!([{"text":"","done":false}])));
        assert!(!ok(
            ty.clone(),
            json!([{"text":"x".repeat(201),"done":false}])
        ));
        assert!(ok(
            ty.clone(),
            json!([{"text":"x".repeat(200),"done":false}])
        ));
        assert!(!ok(ty.clone(), json!([{"text":"a"}])));
        assert!(!ok(ty.clone(), json!([{"text":"a","done":"no"}])));
        assert!(!ok(ty.clone(), json!([{"text":"a","done":false,"by":"x"}])));
        assert!(!ok(ty.clone(), json!("a")));
        // the bad entry is located
        let p = check_value(
            &FieldSpec::new("c", ty, false, ""),
            &json!([{"text":"a","done":false},{"text":1,"done":false}]),
            "/c",
        );
        assert_eq!(p[0].path, "/c/1");
    }

    /// FT-553: a bool wants the JSON value, and says so.
    #[test]
    fn a_bool_field_names_the_json_value() {
        let spec = FieldSpec::new("flag", FieldType::Bool, false, "a flag");
        let p = check_value(&spec, &json!("true"), "/f/flag");
        assert_eq!(p.len(), 1);
        assert!(
            p[0].fix
                .as_deref()
                .unwrap_or("")
                .contains("JSON value true or false")
        );
        assert!(check_value(&spec, &json!(true), "/f/flag").is_empty());
    }

    /// FT-1078: a refusal names the real cause: the wrong type, a day the
    /// month does not have, and how many bad tags it did not list.
    #[test]
    fn a_refusal_names_the_real_cause() {
        let pri = FieldSpec::new(
            "priority",
            FieldType::Enum(vec!["low".into(), "normal".into()]),
            false,
            "how urgent",
        );
        let p = check_value(&pri, &json!(3), "/f/priority");
        assert!(p[0].message.contains("must be text, got a number"), "{p:?}");
        assert!(!format!("{p:?}").contains("\"\""), "{p:?}");
        let p = check_value(&pri, &json!(true), "/f/priority");
        assert!(p[0].message.contains("got true or false"), "{p:?}");
        // a text that is no value still gets the old fix
        let p = check_value(&pri, &json!("nromal"), "/f/priority");
        assert_eq!(p[0].fix.as_deref(), Some("use \"normal\""));

        let due = FieldSpec::new("due", FieldType::When, false, "when");
        for d in ["2026-02-30", "2027-02-29", "2026-04-31T10:00Z"] {
            let p = check_value(&due, &json!(d), "/f/due");
            assert!(
                p[0].message.contains("not a day on the calendar"),
                "{d}: {p:?}"
            );
        }
        assert!(check_value(&due, &json!("2028-02-29"), "/f/due").is_empty());
        let p = check_value(&due, &json!("next week"), "/f/due");
        assert!(p[0].message.contains("must be a date"), "{p:?}");

        let tags = FieldSpec::new(
            "tags",
            FieldType::SlugList { max_items: 20 },
            false,
            "labels",
        );
        let p = check_value(&tags, &json!(["A", "B", "C", "D", "E"]), "/f/tags");
        assert!(p[0].message.contains("and 2 more"), "{p:?}");
        let p = check_value(&tags, &json!(["A"]), "/f/tags");
        assert!(!p[0].message.contains("more"), "{p:?}");
    }

    #[test]
    fn test_schema_builders_add_capture_and_a_ref_field() {
        let plain = TestSchema::default();
        assert_eq!(plain.capture_kind(), None);
        assert!(
            plain
                .kind("task")
                .unwrap()
                .fields
                .iter()
                .all(|f| f.name != "related")
        );
        let s = TestSchema::default()
            .with_capture()
            .with_ref_field("related", &["FT"]);
        assert_eq!(s.capture_kind(), Some("task"));
        for kind in ["epic", "task"] {
            let f = s
                .kind(kind)
                .unwrap()
                .fields
                .iter()
                .find(|f| f.name == "related")
                .unwrap();
            assert!(!f.required);
            assert_eq!(
                f.ty,
                FieldType::Ref {
                    namespaces: vec!["FT".into()]
                }
            );
        }
    }

    #[test]
    fn refs_name_a_prefix_and_a_number() {
        let ty = FieldType::Ref {
            namespaces: vec!["AS".into(), "PL".into()],
        };
        assert!(ok(ty.clone(), json!("AS-7")));
        assert!(ok(ty.clone(), json!("PL-123")));
        for bad in [
            "FT-7",
            "AS-",
            "AS-0",
            "AS-07",
            "AS-x",
            "as-7",
            "AS7",
            "AS-7-1",
            "AS-9999999999999",
            "",
        ] {
            assert!(!ok(ty.clone(), json!(bad)), "{bad}");
        }
        assert!(!ok(ty, json!(7)));
    }

    #[test]
    fn objects_are_strict_and_nest() {
        let ty = FieldType::Object {
            fields: vec![
                FieldSpec::new("ha_device", FieldType::Text { max: 10 }, true, ""),
                FieldSpec::new("rssi", FieldType::Int { min: -150, max: 0 }, false, ""),
                FieldSpec::new(
                    "inner",
                    FieldType::Object {
                        fields: vec![FieldSpec::new("on", FieldType::Bool, true, "")],
                    },
                    false,
                    "",
                ),
            ],
        };
        assert!(ok(ty.clone(), json!({"ha_device":"x"})));
        assert!(ok(
            ty.clone(),
            json!({"ha_device":"x","rssi":-80,"inner":{"on":true}})
        ));
        assert!(!ok(ty.clone(), json!({})));
        assert!(!ok(ty.clone(), json!({"ha_device":"x","other":1})));
        assert!(!ok(ty.clone(), json!({"ha_device":"x","rssi":5})));
        assert!(!ok(ty.clone(), json!([])));
        let p = check_value(
            &FieldSpec::new("ids", ty, false, ""),
            &json!({"ha_device":"x","inner":{"on":1,"nope":2}}),
            "/ids",
        );
        let mut paths: Vec<_> = p.iter().map(|p| p.path.clone()).collect();
        paths.sort();
        assert_eq!(paths, ["/ids/inner/nope", "/ids/inner/on"]);
    }

    #[test]
    fn sensitive_checks_the_inner_type_and_masks() {
        let ty = FieldType::Sensitive(Box::new(FieldType::Slug));
        assert!(ok(ty.clone(), json!("abc")));
        assert!(!ok(ty.clone(), json!("ABC")));
        assert!(is_sensitive(&ty) && !is_sensitive(&FieldType::Slug));
        assert_eq!(type_name(&ty), "sensitive slug");
        let k = KindSpec {
            name: "k".into(),
            prefix: "AS".into(),
            parent_kinds: vec![],
            fields: vec![
                FieldSpec::new("serial", ty, false, ""),
                FieldSpec::new("name", FieldType::Text { max: 5 }, false, ""),
            ],
        };
        let f = json!({"serial":"abc","name":"n","stray":"s"});
        let f = f.as_object().unwrap();
        let m = mask_fields(&k, f, false);
        assert_eq!(
            (
                m["serial"].as_str(),
                m["name"].as_str(),
                m["stray"].as_str()
            ),
            (Some(MASK), Some("n"), Some("s"))
        );
        assert_eq!(mask_fields(&k, f, true), *f);
    }

    #[test]
    fn type_names_describe_every_type() {
        for t in [
            FieldType::Markdown { max: 3 },
            FieldType::Slug,
            FieldType::SlugList { max_items: 2 },
            FieldType::When,
            FieldType::Money,
            FieldType::Checklist { max_items: 2 },
            FieldType::Ref {
                namespaces: vec!["AS".into()],
            },
            FieldType::Object { fields: vec![] },
        ] {
            assert!(!type_name(&t).is_empty());
        }
        assert_eq!(
            type_name(&FieldType::Ref {
                namespaces: vec!["AS".into(), "PL".into()]
            }),
            "ref AS|PL"
        );
    }

    #[test]
    fn numbers_lists_and_one_of() {
        let num = FieldType::Number {
            min: -90.0,
            max: 90.0,
        };
        assert!(ok(num.clone(), json!(12)));
        assert!(ok(num.clone(), json!(-31.5)));
        assert!(!ok(num.clone(), json!(91)));
        assert!(!ok(num.clone(), json!("12")));
        // a whole float is refused: integers are written as integers
        assert!(!ok(num.clone(), json!(12.0)));
        // fractions outside 1e-5..1e15 would print differently in JCS
        assert!(!ok(num.clone(), json!(0.000001)));
        let list = FieldType::List {
            item: Box::new(FieldType::Slug),
            max_items: 2,
        };
        assert!(ok(list.clone(), json!(["a", "b"])));
        assert!(!ok(list.clone(), json!(["a", "b", "c"])));
        assert!(!ok(list.clone(), json!(["A"])));
        let spec = FieldSpec::new("l", list, false, "");
        let p = check_value(&spec, &json!(["ok", "NO"]), "/f/l");
        assert_eq!(p[0].path, "/f/l/1");
        let any = FieldType::OneOf(vec![num, FieldType::Text { max: 5 }]);
        assert!(ok(any.clone(), json!(7.5)));
        assert!(ok(any.clone(), json!("1.4.2")));
        assert!(!ok(any.clone(), json!(true)));
        assert_eq!(type_name(&any), "number -90..90 or text<=5");
    }

    #[test]
    fn map_status_keeps_a_status_the_new_kind_has_else_its_first() {
        let s = TestSchema::default();
        let a = s.kind("task").unwrap();
        let b = s.kind("epic").unwrap();
        assert_eq!(s.map_status(a, b, "doing").as_deref(), Some("doing"));
        assert_eq!(s.map_status(a, b, "gone").as_deref(), Some("todo"));
    }

    /// FT-1594: NUL is refused at any depth, and a title is one line.
    #[test]
    fn nul_and_line_breaks_are_refused_wherever_they_hide() {
        let s = TestSchema::default();
        let k = s.kind("task").unwrap();
        let at = |f: Value| -> Vec<String> {
            validate_fields(&s, k, f.as_object().unwrap(), "/f", false)
                .into_iter()
                .map(|p| p.path)
                .collect()
        };
        assert_eq!(at(serde_json::json!({"tags":["ok","a\0b"]})), ["/f/tags/1"]);
        assert_eq!(at(serde_json::json!({"title":"a\nb"})), ["/f/title"]);
        assert_eq!(at(serde_json::json!({"title":"a\tb"})), ["/f/title"]);
        assert!(at(serde_json::json!({"description":"a\nb","tags":["ok"]})).is_empty());
    }
}

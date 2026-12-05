//! `plan`: the answer across a whole batch before anything moves.
//!
//! [`plan`] parses an ordered list of operations (create, update, move, link,
//! unlink, close, reopen, plus `for_each` templates), expands the templates,
//! runs every check against a copy-on-write overlay of the current view, and
//! returns either every problem with its location, or a [`Planned`] value:
//! the expanded ops, the versions read, a preview, non-blocking warnings and
//! a digest. It changes nothing. `apply` runs the same code again under the
//! store lock, so there is one validation path.
//!
//! Patterns follow sea-lite's `sea_apply` (batch-local refs, templates,
//! cycle check over batch plus existing edges, every error located) and
//! S.A.W.'s `plan` (a refused list gets no id, a digest binds the versions).

use crate::canon::hash_value;
use crate::model::{Actor, FieldMap, ItemState, Link, View};
use crate::schema::{Problem, Schema, Warning, similarity, validate_fields};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_OPS: usize = 200;
pub const MAX_CREATES: usize = 50;
pub const MAX_LINKS: usize = 100;
/// Largest for_each template (serialized bytes) and longest substituted value.
pub const MAX_TEMPLATE_BYTES: usize = 8 * 1024;
pub const MAX_VALUE_CHARS: usize = 200;
pub const DUPLICATE_THRESHOLD: f64 = 0.6;

/// A target: an existing item or one created earlier in the same batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tgt {
    Item(u64),
    New(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Create {
        kind: String,
        fields: FieldMap,
        parent: Option<Ref>,
        links: Vec<(String, Ref)>,
        handle: Option<String>,
    },
    Update {
        id: u64,
        expected: u32,
        set: FieldMap,
        unset: Vec<String>,
    },
    Move {
        id: u64,
        expected: u32,
        parent: Option<Ref>,
    },
    Link {
        from: Ref,
        expected: Option<u32>,
        ty: String,
        to: Ref,
    },
    Unlink {
        id: u64,
        expected: u32,
        ty: String,
        to: u64,
    },
    Close {
        id: u64,
        expected: u32,
        resolution: Option<String>,
    },
    Reopen {
        id: u64,
        expected: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ref {
    Id(u64),
    Handle(String),
}

/// An expanded op with the pointer it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct SrcOp {
    pub src: String,
    pub op: Op,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Create {
        idx: usize,
        kind: String,
        fields: FieldMap,
        parent: Option<Tgt>,
        links: Vec<(String, Tgt)>,
    },
    Patch {
        id: u64,
        set: FieldMap,
        unset: Vec<String>,
    },
    Move {
        id: u64,
        to: Option<Tgt>,
    },
    Link {
        from: Tgt,
        ty: String,
        to: Tgt,
    },
    Unlink {
        id: u64,
        ty: String,
        to: u64,
    },
    Close {
        id: u64,
        resolution: Option<String>,
    },
    Reopen {
        id: u64,
    },
}

/// A claim the caller presents (id and the secret token).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Presented {
    pub claim: u64,
    pub token: String,
}

/// A stale or blocked write, with what the caller needs to recover.
#[derive(Clone, Debug, PartialEq)]
pub struct Conflict {
    pub id: u64,
    pub path: String,
    pub expected: u32,
    pub current: u32,
    pub changed_by: Value,
    pub changed: Vec<String>,
    /// the fields (pointers) the refused op wanted to change
    pub wanted: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Planned {
    pub ops: Vec<SrcOp>,
    pub reads: BTreeMap<u64, u32>,
    pub effects: Vec<Effect>,
    pub preview: Vec<Value>,
    pub warnings: Vec<Warning>,
    pub counts: BTreeMap<&'static str, usize>,
    pub digest: String,
    /// handle -> index of the created item
    pub handles: BTreeMap<String, usize>,
    pub created_kinds: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Refused {
    pub problems: Vec<Problem>,
    pub conflicts: Vec<Conflict>,
    /// a code to lead with when every problem shares one
    pub lead: Option<&'static str>,
}

impl Refused {
    pub fn one(p: Problem) -> Self {
        Refused {
            problems: vec![p],
            ..Default::default()
        }
    }
}

pub fn fmt_id(schema: &dyn Schema, view: &View, id: u64) -> String {
    match view.items.get(&id).and_then(|i| schema.kind(&i.kind)) {
        Some(k) => format!("{}-{}", k.prefix, id),
        None => format!("?-{id}"),
    }
}

pub fn fmt_id_kind(schema: &dyn Schema, kind: &str, id: u64) -> String {
    match schema.kind(kind) {
        Some(k) => format!("{}-{}", k.prefix, id),
        None => format!("?-{id}"),
    }
}

/// `T-12` to 12, checking that the prefix is a known kind's.
pub fn parse_id(schema: &dyn Schema, s: &str) -> Result<u64, String> {
    let Some((p, n)) = s.rsplit_once('-') else {
        return Err(format!(
            "{s:?} is not an item id like {}",
            example_id(schema)
        ));
    };
    if schema.kind_for_prefix(p).is_none() {
        return Err(format!(
            "unknown id prefix {p:?} in {s:?}; ids look like {}",
            example_id(schema)
        ));
    }
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) || n.len() > 15 {
        return Err(format!(
            "{s:?} is not an item id like {}",
            example_id(schema)
        ));
    }
    n.parse::<u64>()
        .map_err(|_| format!("{s:?} is not an item id"))
}

fn example_id(schema: &dyn Schema) -> String {
    schema
        .kinds()
        .first()
        .map(|k| format!("{}-12", k.prefix))
        .unwrap_or_else(|| "T-12".into())
}

fn valid_handle(h: &str) -> bool {
    let b = h.as_bytes();
    b.len() >= 2
        && b.len() <= 33
        && b[0] == b'$'
        && b[1].is_ascii_alphabetic()
        && b[2..]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

// ---------------------------------------------------------------- parsing

struct Parser<'a> {
    schema: &'a dyn Schema,
    problems: Vec<Problem>,
}

const OP_NAMES: &str = "create, update, move, link, unlink, close, reopen, for_each";

impl<'a> Parser<'a> {
    fn bad(&mut self, path: &str, msg: impl Into<String>) {
        self.problems
            .push(Problem::new(path, "invalid_argument", msg));
    }

    fn only_keys(&mut self, o: &serde_json::Map<String, Value>, allowed: &[&str], path: &str) {
        for k in o.keys() {
            if !allowed.contains(&k.as_str()) {
                self.problems.push(
                    Problem::new(
                        format!("{path}/{k}"),
                        "invalid_argument",
                        format!("unknown property {k}"),
                    )
                    .fix(format!("allowed here: {}", allowed.join(", "))),
                );
            }
        }
    }

    fn id_of(&mut self, o: &serde_json::Map<String, Value>, key: &str, path: &str) -> Option<u64> {
        match o.get(key) {
            Some(Value::String(s)) => match parse_id(self.schema, s) {
                Ok(n) => Some(n),
                Err(m) => {
                    self.bad(&format!("{path}/{key}"), m);
                    None
                }
            },
            Some(_) => {
                self.bad(
                    &format!("{path}/{key}"),
                    format!("{key} must be an item id string"),
                );
                None
            }
            None => {
                self.bad(&format!("{path}/{key}"), format!("{key} is required"));
                None
            }
        }
    }

    fn expected_of(
        &mut self,
        o: &serde_json::Map<String, Value>,
        path: &str,
        required: bool,
    ) -> Option<u32> {
        match o.get("expected_version") {
            Some(Value::String(s)) => {
                match s.strip_prefix("v:").and_then(|n| n.parse::<u32>().ok()) {
                    Some(n) if n >= 1 => Some(n),
                    _ => {
                        self.problems.push(
                            Problem::new(
                                format!("{path}/expected_version"),
                                "invalid_argument",
                                format!("{s:?} is not a version token"),
                            )
                            .fix("pass the v field exactly as a read returned it, like \"v:3\""),
                        );
                        None
                    }
                }
            }
            Some(_) => {
                self.bad(
                    &format!("{path}/expected_version"),
                    "expected_version must be a version string like \"v:3\"",
                );
                None
            }
            None if required => {
                self.problems.push(
                    Problem::new(
                        format!("{path}/expected_version"),
                        "version_required",
                        "expected_version is required: read the item and pass its v",
                    )
                    .fix("get {\"ids\":[\"T-1\"]} returns v; send it back as expected_version"),
                );
                None
            }
            None => None,
        }
    }

    fn ref_of(&mut self, v: &Value, path: &str) -> Option<Ref> {
        match v {
            Value::String(s) if s.starts_with('$') => {
                if valid_handle(s) {
                    Some(Ref::Handle(s.clone()))
                } else {
                    self.bad(path, format!("{s:?} is not a valid handle; use $ then a letter then letters, digits or _"));
                    None
                }
            }
            Value::String(s) => match parse_id(self.schema, s) {
                Ok(n) => Some(Ref::Id(n)),
                Err(m) => {
                    self.bad(path, m);
                    None
                }
            },
            _ => {
                self.bad(path, "must be an item id string or a $handle");
                None
            }
        }
    }

    fn fields_of(&mut self, v: Option<&Value>, path: &str) -> FieldMap {
        match v {
            Some(Value::Object(m)) => m.clone(),
            Some(_) => {
                self.bad(path, "must be an object of field values");
                FieldMap::new()
            }
            None => FieldMap::new(),
        }
    }

    fn parse_op(&mut self, v: &Value, path: &str) -> Option<Op> {
        let Some(o) = v.as_object() else {
            self.bad(path, "an operation must be an object with an op property");
            return None;
        };
        let Some(name) = o.get("op").and_then(Value::as_str) else {
            self.problems.push(
                Problem::new(format!("{path}/op"), "invalid_argument", "op is required")
                    .fix(format!("one of: {OP_NAMES}")),
            );
            return None;
        };
        let n0 = self.problems.len();
        let op = match name {
            "create" => {
                self.only_keys(o, &["op", "kind", "fields", "parent", "links", "as"], path);
                let kind = match o.get("kind").and_then(Value::as_str) {
                    Some(k) if self.schema.kind(k).is_some() => k.to_owned(),
                    Some(k) => {
                        let ks: Vec<&str> = self
                            .schema
                            .kinds()
                            .iter()
                            .map(|k| k.name.as_str())
                            .collect();
                        self.problems.push(
                            Problem::new(
                                format!("{path}/kind"),
                                "invalid_argument",
                                format!("unknown kind {k:?}"),
                            )
                            .fix(format!("kinds: {}", ks.join(", "))),
                        );
                        String::new()
                    }
                    None => {
                        self.bad(&format!("{path}/kind"), "kind is required");
                        String::new()
                    }
                };
                let fields = self.fields_of(o.get("fields"), &format!("{path}/fields"));
                let parent = match o.get("parent") {
                    Some(Value::Null) | None => None,
                    Some(p) => self.ref_of(p, &format!("{path}/parent")),
                };
                let mut links = Vec::new();
                if let Some(l) = o.get("links") {
                    match l.as_array() {
                        Some(a) => {
                            for (i, e) in a.iter().enumerate() {
                                let lp = format!("{path}/links/{i}");
                                let Some(lo) = e.as_object() else {
                                    self.bad(&lp, "a link is {\"type\":..., \"to\":...}");
                                    continue;
                                };
                                self.only_keys(lo, &["type", "to"], &lp);
                                let ty = lo.get("type").and_then(Value::as_str);
                                let to = lo
                                    .get("to")
                                    .and_then(|t| self.ref_of(t, &format!("{lp}/to")));
                                match (ty, to) {
                                    (Some(t), Some(to)) => links.push((t.to_owned(), to)),
                                    (None, _) => {
                                        self.bad(&format!("{lp}/type"), "type is required")
                                    }
                                    _ => {}
                                }
                            }
                        }
                        None => self.bad(&format!("{path}/links"), "links must be a list"),
                    }
                }
                let handle = match o.get("as") {
                    None => None,
                    Some(Value::String(h)) if valid_handle(h) => Some(h.clone()),
                    Some(_) => {
                        self.bad(&format!("{path}/as"), "as must be a handle like \"$e1\"");
                        None
                    }
                };
                Op::Create {
                    kind,
                    fields,
                    parent,
                    links,
                    handle,
                }
            }
            "update" => {
                self.only_keys(o, &["op", "id", "expected_version", "set", "unset"], path);
                let id = self.id_of(o, "id", path);
                let expected = self.expected_of(o, path, true);
                let set = self.fields_of(o.get("set"), &format!("{path}/set"));
                let mut unset = Vec::new();
                match o.get("unset") {
                    None => {}
                    Some(Value::Array(a)) => {
                        for (i, x) in a.iter().enumerate() {
                            match x.as_str() {
                                Some(s) => unset.push(s.to_owned()),
                                None => {
                                    self.bad(&format!("{path}/unset/{i}"), "must be a field name")
                                }
                            }
                        }
                    }
                    Some(_) => self.bad(
                        &format!("{path}/unset"),
                        "unset must be a list of field names",
                    ),
                }
                if set.is_empty() && unset.is_empty() && self.problems.len() == n0 {
                    self.problems.push(
                        Problem::new(path, "invalid_argument", "an update must set or unset at least one field")
                            .fix("{\"op\":\"update\",\"id\":\"T-1\",\"expected_version\":\"v:1\",\"set\":{\"status\":\"doing\"}}"),
                    );
                }
                if let Some(k) = set.keys().find(|k| unset.contains(k)) {
                    self.bad(path, format!("field {k} is in both set and unset"));
                }
                match (id, expected) {
                    (Some(id), Some(expected)) => Op::Update {
                        id,
                        expected,
                        set,
                        unset,
                    },
                    _ => return None,
                }
            }
            "move" => {
                self.only_keys(o, &["op", "id", "expected_version", "parent"], path);
                let id = self.id_of(o, "id", path);
                let expected = self.expected_of(o, path, true);
                let parent = match o.get("parent") {
                    Some(Value::Null) => None,
                    Some(p) => self.ref_of(p, &format!("{path}/parent")),
                    None => {
                        self.bad(&format!("{path}/parent"), "parent is required: an item id, a $handle, or null to make it top level");
                        None
                    }
                };
                match (id, expected) {
                    (Some(id), Some(expected))
                        if o.contains_key("parent")
                            && (parent.is_some() || o["parent"].is_null()) =>
                    {
                        Op::Move {
                            id,
                            expected,
                            parent,
                        }
                    }
                    _ => return None,
                }
            }
            "link" | "unlink" => {
                self.only_keys(
                    o,
                    &["op", "from", "id", "expected_version", "type", "to"],
                    path,
                );
                let ty = match o.get("type").and_then(Value::as_str) {
                    Some(t) => Some(t.to_owned()),
                    None => {
                        self.bad(&format!("{path}/type"), "type is required");
                        None
                    }
                };
                if name == "link" {
                    if o.contains_key("id") {
                        self.bad(&format!("{path}/id"), "a link names its source with from");
                    }
                    let from = match o.get("from") {
                        Some(f) => self.ref_of(f, &format!("{path}/from")),
                        None => {
                            self.bad(&format!("{path}/from"), "from is required");
                            None
                        }
                    };
                    let to = match o.get("to") {
                        Some(t) => self.ref_of(t, &format!("{path}/to")),
                        None => {
                            self.bad(&format!("{path}/to"), "to is required");
                            None
                        }
                    };
                    let expected = self.expected_of(o, path, matches!(from, Some(Ref::Id(_))));
                    if matches!(from, Some(Ref::Handle(_))) && o.contains_key("expected_version") {
                        self.bad(
                            &format!("{path}/expected_version"),
                            "a $handle item is created in this batch and has no version yet",
                        );
                    }
                    match (from, to, ty) {
                        (Some(from), Some(to), Some(ty)) => Op::Link {
                            from,
                            expected,
                            ty,
                            to,
                        },
                        _ => return None,
                    }
                } else {
                    if o.contains_key("from") {
                        self.bad(
                            &format!("{path}/from"),
                            "an unlink names its source with id",
                        );
                    }
                    let id = self.id_of(o, "id", path);
                    let expected = self.expected_of(o, path, true);
                    let to = self.id_of(o, "to", path);
                    match (id, expected, to, ty) {
                        (Some(id), Some(expected), Some(to), Some(ty)) => Op::Unlink {
                            id,
                            expected,
                            ty,
                            to,
                        },
                        _ => return None,
                    }
                }
            }
            "close" | "reopen" => {
                self.only_keys(o, &["op", "id", "expected_version", "resolution"], path);
                let id = self.id_of(o, "id", path);
                let expected = self.expected_of(o, path, true);
                let resolution = match o.get("resolution") {
                    None => None,
                    Some(Value::String(s)) if s.chars().count() <= 200 => Some(s.clone()),
                    Some(_) => {
                        self.bad(
                            &format!("{path}/resolution"),
                            "resolution must be a string of at most 200 characters",
                        );
                        None
                    }
                };
                if name == "reopen" && o.contains_key("resolution") {
                    self.bad(&format!("{path}/resolution"), "reopen takes no resolution");
                }
                match (id, expected) {
                    (Some(id), Some(expected)) if name == "close" => Op::Close {
                        id,
                        expected,
                        resolution,
                    },
                    (Some(id), Some(expected)) => Op::Reopen { id, expected },
                    _ => return None,
                }
            }
            other => {
                self.problems.push(
                    Problem::new(
                        format!("{path}/op"),
                        "invalid_argument",
                        format!("unknown op {other:?}"),
                    )
                    .fix(format!("one of: {OP_NAMES}")),
                );
                return None;
            }
        };
        if self.problems.len() > n0 {
            None
        } else {
            Some(op)
        }
    }
}

/// Replace `{i}`, `{value}`, `{prev}` in every string of `v`.
fn subst(v: &Value, i: usize, value: &str, prev: &str) -> Value {
    match v {
        Value::String(s) => Value::String(
            s.replace("{i}", &i.to_string())
                .replace("{value}", value)
                .replace("{prev}", prev),
        ),
        Value::Array(a) => Value::Array(a.iter().map(|x| subst(x, i, value, prev)).collect()),
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, x)| (k.clone(), subst(x, i, value, prev)))
                .collect(),
        ),
        o => o.clone(),
    }
}

/// Expand templates and parse. Returns every problem found.
pub fn parse_ops(schema: &dyn Schema, ops: &Value) -> Result<Vec<SrcOp>, Vec<Problem>> {
    let mut p = Parser {
        schema,
        problems: Vec::new(),
    };
    let Some(arr) = ops.as_array() else {
        return Err(vec![Problem::new(
            "/ops",
            "invalid_argument",
            "ops must be a list of operations",
        )]);
    };
    if arr.is_empty() {
        return Err(vec![
            Problem::new(
                "/ops",
                "invalid_argument",
                "ops is empty; a plan needs at least one operation",
            )
            .fix(
                "{\"ops\":[{\"op\":\"create\",\"kind\":\"task\",\"fields\":{\"title\":\"...\"}}]}",
            ),
        ]);
    }
    let mut out: Vec<SrcOp> = Vec::new();
    for (i, e) in arr.iter().enumerate() {
        let path = format!("/ops/{i}");
        if e.get("op").and_then(Value::as_str) == Some("for_each") {
            let o = e.as_object().unwrap();
            p.only_keys(o, &["op", "values", "template"], &path);
            let values = match o.get("values").and_then(Value::as_array) {
                Some(v) if !v.is_empty() => v.clone(),
                _ => {
                    p.bad(
                        &format!("{path}/values"),
                        "values must be a non-empty list of strings or numbers",
                    );
                    continue;
                }
            };
            // Refuse before expanding anything: a huge values list must not
            // cost memory or time first.
            if out.len() + values.len() > MAX_OPS {
                p.bad(
                    &format!("{path}/values"),
                    format!(
                        "this for_each would expand to {} operations in a batch of at most {MAX_OPS}; split the batch",
                        out.len() + values.len()
                    ),
                );
                break;
            }
            let Some(tmpl) = o.get("template") else {
                p.bad(
                    &format!("{path}/template"),
                    "template is required: an operation using {i}, {value}, {prev}",
                );
                continue;
            };
            if tmpl.to_string().len() > MAX_TEMPLATE_BYTES {
                p.bad(
                    &format!("{path}/template"),
                    format!("template is larger than {MAX_TEMPLATE_BYTES} bytes"),
                );
                continue;
            }
            if tmpl.get("op").and_then(Value::as_str) == Some("for_each") {
                p.bad(&format!("{path}/template"), "templates do not nest");
                continue;
            }
            let mut prev = String::new();
            for (k, val) in values.iter().enumerate() {
                let sval = match val {
                    Value::String(s) if s.chars().count() > MAX_VALUE_CHARS => {
                        p.bad(
                            &format!("{path}/values/{k}"),
                            format!("a value is longer than {MAX_VALUE_CHARS} characters"),
                        );
                        continue;
                    }
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    _ => {
                        p.bad(
                            &format!("{path}/values/{k}"),
                            "each value must be a string or a number",
                        );
                        continue;
                    }
                };
                let inst = subst(tmpl, k + 1, &sval, &prev);
                if let Some(h) = inst.get("as").and_then(Value::as_str) {
                    prev = h.to_owned();
                }
                let sp = format!("{path}/values/{k}");
                if let Some(op) = p.parse_op(&inst, &sp) {
                    out.push(SrcOp { src: sp, op });
                }
            }
        } else if let Some(op) = p.parse_op(e, &path) {
            out.push(SrcOp { src: path, op });
        }
        if out.len() > MAX_OPS {
            p.bad(
                "/ops",
                format!("too many operations after expanding templates (limit {MAX_OPS})"),
            );
            break;
        }
    }
    let creates = out
        .iter()
        .filter(|o| matches!(o.op, Op::Create { .. }))
        .count();
    let links: usize = out
        .iter()
        .map(|o| match &o.op {
            Op::Create { links, .. } => links.len(),
            Op::Link { .. } => 1,
            _ => 0,
        })
        .sum();
    if creates > MAX_CREATES {
        p.bad(
            "/ops",
            format!("too many creates: {creates} (limit {MAX_CREATES}); split the batch"),
        );
    }
    if links > MAX_LINKS {
        p.bad(
            "/ops",
            format!("too many links: {links} (limit {MAX_LINKS}); split the batch"),
        );
    }
    if p.problems.is_empty() {
        Ok(out)
    } else {
        Err(p.problems)
    }
}

// ------------------------------------------------------------- simulation

struct Sim<'a> {
    schema: &'a dyn Schema,
    view: &'a View,
    now: i64,
    presented: Option<&'a Presented>,
    presented_ok: Option<bool>,
    cur: BTreeMap<u64, ItemState>,
    new: Vec<NewItem>,
    handles: BTreeMap<String, usize>,
    reads: BTreeMap<u64, u32>,
    effects: Vec<Effect>,
    preview: Vec<Value>,
    warnings: Vec<Warning>,
    counts: BTreeMap<&'static str, usize>,
    /// Skip the legacy claim gate: the shared engine checks holds itself.
    ungated: bool,
    r: Refused,
}

/// An item created earlier in the batch (not in the view yet).
#[derive(Clone, Debug, PartialEq)]
pub struct NewItem {
    pub kind: String,
    pub fields: FieldMap,
    pub parent: Option<Tgt>,
    pub links: Vec<(String, Tgt)>,
    pub handle: Option<String>,
}

/// What earlier steps of a batch already did, for checking one step on its
/// own (the shared engine's staged view). Items created earlier come first
/// (`Tgt::New(i)` indexes `new`); `items` holds existing items as earlier
/// steps left them.
#[derive(Clone, Debug, Default)]
pub struct Overlay {
    pub new: Vec<NewItem>,
    pub items: BTreeMap<u64, ItemState>,
}

/// What a single-step check leaves behind, for the next step's overlay.
#[derive(Clone, Debug)]
pub struct Stepped {
    pub planned: Planned,
    pub new: Vec<NewItem>,
    pub cur: BTreeMap<u64, ItemState>,
}

impl<'a> Sim<'a> {
    fn err(&mut self, path: impl Into<String>, code: &'static str, msg: impl Into<String>) {
        self.r.problems.push(Problem::new(path, code, msg));
    }
    fn errp(&mut self, p: Problem) {
        self.r.problems.push(p);
    }

    fn id_s(&self, id: u64) -> String {
        fmt_id(self.schema, self.view, id)
    }

    fn state(&mut self, id: u64) -> Option<&ItemState> {
        if !self.cur.contains_key(&id) {
            let s = self.view.items.get(&id)?.clone();
            self.cur.insert(id, s);
        }
        self.cur.get(&id)
    }

    /// Existing, not voided. Records the read.
    fn exists(&mut self, id: u64, path: &str) -> bool {
        let Some(it) = self.view.items.get(&id) else {
            self.errp(
                Problem::new(
                    path,
                    "not_found",
                    format!("{} does not exist", self.id_s(id)),
                )
                .fix("find {\"text\":\"...\"} to look it up"),
            );
            return false;
        };
        if it.voided {
            self.err(
                path,
                "not_found",
                format!("{} was undone and no longer exists", self.id_s(id)),
            );
            return false;
        }
        self.reads.insert(id, it.version);
        true
    }

    fn resolve(&mut self, r: &Ref, path: &str, before: usize) -> Option<Tgt> {
        match r {
            Ref::Id(id) => {
                if self.exists(*id, path) {
                    Some(Tgt::Item(*id))
                } else {
                    None
                }
            }
            Ref::Handle(h) => match self.handles.get(h) {
                Some(i) => Some(Tgt::New(*i)),
                None => {
                    let msg = if before == usize::MAX {
                        format!("handle {h} is not defined in this batch")
                    } else {
                        format!(
                            "handle {h} is not defined before this operation; define it with \"as\" in an earlier create"
                        )
                    };
                    self.err(path, "invalid_argument", msg);
                    None
                }
            },
        }
    }

    fn kind_of(&self, t: Tgt) -> String {
        match t {
            Tgt::Item(id) => self
                .cur
                .get(&id)
                .or_else(|| self.view.items.get(&id))
                .map(|i| i.kind.clone())
                .unwrap_or_default(),
            Tgt::New(i) => self.new[i].kind.clone(),
        }
    }

    fn parent_of(&self, t: Tgt) -> Option<Tgt> {
        match t {
            Tgt::Item(id) => self
                .cur
                .get(&id)
                .or_else(|| self.view.items.get(&id))
                .and_then(|i| i.parent)
                .map(Tgt::Item),
            Tgt::New(i) => self.new[i].parent,
        }
    }

    fn closed(&self, id: u64) -> bool {
        self.cur
            .get(&id)
            .or_else(|| self.view.items.get(&id))
            .is_some_and(|i| i.closed.is_some())
    }

    fn edges(&self, t: Tgt, ty: &str) -> Vec<Tgt> {
        let mut out: Vec<Tgt> = Vec::new();
        match t {
            Tgt::Item(id) => {
                if let Some(it) = self.cur.get(&id).or_else(|| self.view.items.get(&id)) {
                    out.extend(
                        it.links
                            .iter()
                            .filter(|l| l.ty == ty)
                            .map(|l| Tgt::Item(l.to)),
                    );
                }
                // links added in this batch from this existing item to a new item
                for e in &self.effects {
                    if let Effect::Link {
                        from: Tgt::Item(f),
                        ty: t2,
                        to,
                    } = e
                        && *f == id
                        && t2 == ty
                        && matches!(to, Tgt::New(_))
                    {
                        out.push(*to);
                    }
                }
            }
            Tgt::New(i) => out.extend(
                self.new[i]
                    .links
                    .iter()
                    .filter(|(t2, _)| t2 == ty)
                    .map(|(_, to)| *to),
            ),
        }
        out
    }

    fn reaches(&self, from: Tgt, target: Tgt, ty: &str) -> bool {
        let mut seen = BTreeSet::new();
        let mut stack = vec![from];
        while let Some(n) = stack.pop() {
            if n == target {
                return true;
            }
            if !seen.insert(n) {
                continue;
            }
            stack.extend(self.edges(n, ty));
        }
        false
    }

    fn name_t(&self, t: Tgt) -> String {
        match t {
            Tgt::Item(id) => self.id_s(id),
            Tgt::New(i) => self.new[i]
                .handle
                .clone()
                .unwrap_or_else(|| format!("(new item #{})", i + 1)),
        }
    }

    fn claim_ok(&mut self) -> bool {
        if self.ungated {
            return true;
        }
        match (self.presented, self.presented_ok) {
            (_, Some(b)) => b,
            (None, None) => true,
            (Some(p), None) => {
                let ok = match self.view.claims.get(&p.claim) {
                    None => {
                        self.err(
                            "/claim",
                            "claim_not_found",
                            format!("claim cl-{} does not exist", p.claim),
                        );
                        false
                    }
                    Some(c) if c.token_hash != crate::canon::sha256_hex(p.token.as_bytes()) => {
                        self.errp(
                            Problem::new(
                                "/claim/token",
                                "not_permitted",
                                "the claim token does not match",
                            )
                            .fix("pass the token exactly as claim returned it (shown once)"),
                        );
                        false
                    }
                    Some(_) => true,
                };
                self.presented_ok = Some(ok);
                ok
            }
        }
    }

    /// Lease and generation fence for a write to existing item `id`.
    fn gate(&mut self, id: u64, path: &str) -> bool {
        if self.ungated {
            return true;
        }
        if !self.claim_ok() {
            return false;
        }
        let v = self.view;
        if let Some(c) = v.live_claim(id, self.now) {
            let mine = self.presented.is_some_and(|p| p.claim == c.no);
            if mine {
                return true;
            }
            // a claim of ours that was superseded is the more useful answer
            if let Some(pc) = self.presented
                && let Some(oc) = v.claims.get(&pc.claim)
                && let Some(g) = oc.items.get(&id)
                && v.item_gen.get(&id) != Some(g)
            {
                self.errp(Problem::new(
                    path,
                    "stale_generation",
                    format!("claim cl-{} no longer holds {}: it was claimed again since (generation {} now, yours {}), now held by {}", oc.no, self.id_s(id), v.item_gen.get(&id).copied().unwrap_or(0), g, c.holder.agent),
                )
                .fix("read the item again and claim it anew before writing"));
                return false;
            }
            let mut p = Problem::new(
                path,
                "locked",
                format!(
                    "{} is claimed by {} (session {}) until t={} ms (cl-{})",
                    self.id_s(id), c.holder.agent, c.holder.session, c.expires_ms, c.no
                ),
            )
            .fix("wait for the lease to expire, ask the holder to release, or comment instead (comments are never locked)");
            p.code = "locked";
            self.errp(p);
            return false;
        }
        if let Some(p) = self.presented
            && let Some(c) = v.claims.get(&p.claim)
            && let Some(g) = c.items.get(&id)
        {
            if v.item_gen.get(&id) != Some(g) {
                self.errp(
                            Problem::new(
                                path,
                                "stale_generation",
                                format!("claim cl-{} no longer holds {}: it was claimed again since (generation {} now, yours {})", c.no, self.id_s(id), v.item_gen.get(&id).copied().unwrap_or(0), g),
                            )
                            .fix("read the item again and claim it anew before writing"),
                        );
                return false;
            }
            if !c.live(self.now) {
                self.errp(
                    Problem::new(
                        path,
                        "claim_expired",
                        format!(
                            "claim cl-{} expired (or was released); nobody else holds {} now",
                            c.no,
                            self.id_s(id)
                        ),
                    )
                    .fix("renew the claim (claim with renew) or claim again, then retry"),
                );
                return false;
            }
        }
        true
    }

    fn conflict(&mut self, id: u64, expected: u32, path: &str, wanted: Vec<String>) -> bool {
        let Some(it) = self.view.items.get(&id) else {
            return true;
        };
        if it.version == expected {
            return true;
        }
        let newer: Vec<_> = it.history.iter().filter(|h| h.version > expected).collect();
        let mut changed: Vec<String> = newer.iter().flat_map(|h| h.ev.changed()).collect();
        changed.sort();
        changed.dedup();
        let last = newer.last().map(|h| &h.meta).unwrap_or(&it.updated);
        let changed_by = json!({
            "agent": last.agent, "session": last.session, "t": last.t, "receipt": format!("rc-{}", last.rc),
            "versions": format!("v:{}..v:{}", expected + 1, it.version)
        });
        self.r.problems.push(
            Problem::new(
                format!("{path}/expected_version"),
                "conflict",
                format!(
                    "{} is at v:{} but you sent v:{expected}; it changed since you read it (by {}); nothing was written",
                    self.id_s(id), it.version, last.agent
                ),
            )
            .fix(format!("the current state is in conflicts[]; read {} again before writing", self.id_s(id))),
        );
        self.r.conflicts.push(Conflict {
            id,
            path: path.to_owned(),
            expected,
            current: it.version,
            changed_by,
            changed,
            wanted,
        });
        self.r.lead = Some("conflict");
        false
    }

    /// Standard guard for ops on an existing item: exists, fresh, writable.
    fn target(
        &mut self,
        id: u64,
        expected: u32,
        path: &str,
        wanted: Vec<String>,
        allow_closed: bool,
    ) -> bool {
        if !self.exists(id, &format!("{path}/id")) {
            return false;
        }
        let _ = self.state(id);
        if !self.conflict(id, expected, path, wanted) {
            return false;
        }
        if !allow_closed && self.closed(id) {
            self.errp(
                Problem::new(format!("{path}/id"), "illegal_state", format!("{} is closed and cannot be changed", self.id_s(id)))
                    .fix("reopen it first: {\"op\":\"reopen\",\"id\":\"..\",\"expected_version\":\"..\"}"),
            );
            return false;
        }
        self.gate(id, &format!("{path}/id"))
    }

    fn descendants(&self, id: u64) -> usize {
        let mut n = 0;
        let mut stack = vec![id];
        while let Some(x) = stack.pop() {
            if let Some(c) = self.view.children.get(&x) {
                n += c.len();
                stack.extend(c.iter().copied());
            }
        }
        n
    }

    fn add_count(&mut self, k: &'static str) {
        *self.counts.entry(k).or_insert(0) += 1;
    }

    fn run(&mut self, ops: &[SrcOp]) {
        for (i, so) in ops.iter().enumerate() {
            let path = so.src.as_str();
            match &so.op {
                Op::Create {
                    kind,
                    fields,
                    parent,
                    links,
                    handle,
                } => self.create(i, path, kind, fields, parent, links, handle),
                Op::Update {
                    id,
                    expected,
                    set,
                    unset,
                } => self.update(i, path, *id, *expected, set, unset),
                Op::Move {
                    id,
                    expected,
                    parent,
                } => self.mv(i, path, *id, *expected, parent),
                Op::Link {
                    from,
                    expected,
                    ty,
                    to,
                } => self.link(i, path, from, *expected, ty, to),
                Op::Unlink {
                    id,
                    expected,
                    ty,
                    to,
                } => self.unlink(i, path, *id, *expected, ty, *to),
                Op::Close {
                    id,
                    expected,
                    resolution,
                } => self.close(i, path, *id, *expected, resolution),
                Op::Reopen { id, expected } => self.reopen(i, path, *id, *expected),
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn create(
        &mut self,
        i: usize,
        path: &str,
        kind: &str,
        fields: &FieldMap,
        parent: &Option<Ref>,
        links: &[(String, Ref)],
        handle: &Option<String>,
    ) {
        self.add_count("create");
        let Some(ks) = self.schema.kind(kind).cloned() else {
            return;
        };
        let n0 = self.r.problems.len();
        let probs = validate_fields(self.schema, &ks, fields, &format!("{path}/fields"), true);
        self.r.problems.extend(probs);
        if let Some(h) = handle
            && self.handles.contains_key(h)
        {
            self.err(
                format!("{path}/as"),
                "invalid_argument",
                format!("handle {h} is already defined by an earlier create"),
            );
        }
        let mut ptgt = None;
        if let Some(p) = parent {
            ptgt = self.resolve(p, &format!("{path}/parent"), i);
            if let Some(t) = ptgt {
                let pk = self.kind_of(t);
                if !ks.parent_kinds.contains(&pk) {
                    let msg = if ks.parent_kinds.is_empty() {
                        format!("kind {kind} cannot have a parent")
                    } else {
                        format!(
                            "kind {kind} can only sit under {} (this is a {pk})",
                            ks.parent_kinds.join(" or ")
                        )
                    };
                    self.err(format!("{path}/parent"), "invalid_argument", msg);
                } else if let Tgt::Item(pid) = t
                    && self.closed(pid)
                {
                    self.err(
                        format!("{path}/parent"),
                        "illegal_state",
                        format!(
                            "{} is closed; reopen it or choose another parent",
                            self.id_s(pid)
                        ),
                    );
                }
            }
        }
        let mut ltgt = Vec::new();
        for (li, (ty, to)) in links.iter().enumerate() {
            let lp = format!("{path}/links/{li}");
            if self.schema.link_type(ty).is_none() {
                let ls: Vec<&str> = self
                    .schema
                    .link_types()
                    .iter()
                    .map(|l| l.name.as_str())
                    .collect();
                self.errp(
                    Problem::new(
                        format!("{lp}/type"),
                        "invalid_argument",
                        format!("unknown link type {ty:?}"),
                    )
                    .fix(format!("link types: {}", ls.join(", "))),
                );
                continue;
            }
            if let Some(t) = self.resolve(to, &format!("{lp}/to"), i) {
                ltgt.push((ty.clone(), t));
            }
        }
        if self.r.problems.len() > n0 {
            return;
        }
        // warnings: duplicates (against open items and earlier creates), schema notes
        if let Some(key) = self.schema.text_key(&ks, fields) {
            let mut best: Option<(f64, String)> = None;
            for it in self
                .view
                .items
                .values()
                .filter(|x| x.kind == kind && x.closed.is_none() && !x.voided)
            {
                if let Some(k2) = self.schema.text_key(&ks, &it.fields) {
                    let s = similarity(&key, &k2);
                    if s >= DUPLICATE_THRESHOLD && best.as_ref().is_none_or(|b| s > b.0) {
                        best = Some((s, self.id_s(it.id)));
                    }
                }
            }
            for (j, n) in self.new.iter().enumerate() {
                if n.kind == kind
                    && let Some(k2) = self.schema.text_key(&ks, &n.fields)
                {
                    let s = similarity(&key, &k2);
                    if s >= DUPLICATE_THRESHOLD && best.as_ref().is_none_or(|b| s > b.0) {
                        best = Some((s, self.name_t(Tgt::New(j))));
                    }
                }
            }
            if let Some((score, other)) = best {
                self.warnings.push(Warning {
                    path: path.to_owned(),
                    code: "likely_duplicate",
                    message: format!(
                        "looks like {other} (similarity {score:.2}); check before creating"
                    ),
                    score: Some(score),
                });
            }
        }
        self.warnings.extend(
            self.schema
                .create_warnings(&ks, fields, &format!("{path}/fields")),
        );
        let idx = self.new.len();
        self.new.push(NewItem {
            kind: kind.to_owned(),
            fields: fields.clone(),
            parent: ptgt,
            links: ltgt.clone(),
            handle: handle.clone(),
        });
        if let Some(h) = handle {
            self.handles.insert(h.clone(), idx);
        }
        for (ty, t) in &ltgt {
            if self.schema.link_type(ty).is_some_and(|l| l.acyclic)
                && self.reaches(*t, Tgt::New(idx), ty)
            {
                self.err(
                    format!("{path}/links"),
                    "cycle",
                    format!("a {ty} link to {} would make a cycle", self.name_t(*t)),
                );
            }
        }
        self.effects.push(Effect::Create {
            idx,
            kind: kind.to_owned(),
            fields: fields.clone(),
            parent: ptgt,
            links: ltgt,
        });
        self.preview.push(json!({
            "i": i, "op": "create", "at": path, "kind": kind, "handle": handle,
            "parent": ptgt.map(|t| self.name_t(t)),
            "fields": Value::Object(fields.clone()),
            "id": "assigned at apply"
        }));
    }

    fn update(
        &mut self,
        i: usize,
        path: &str,
        id: u64,
        expected: u32,
        set: &FieldMap,
        unset: &[String],
    ) {
        self.add_count("update");
        let wanted: Vec<String> = set
            .keys()
            .chain(unset.iter())
            .map(|k| format!("/fields/{k}"))
            .collect();
        if !self.target(id, expected, path, wanted, false) {
            return;
        }
        let it = self.state(id).cloned().unwrap();
        let Some(ks) = self.schema.kind(&it.kind).cloned() else {
            return;
        };
        let n0 = self.r.problems.len();
        // type-check only what is being set; required fields may not be unset
        let probs = validate_fields(self.schema, &ks, set, &format!("{path}/set"), false);
        self.r.problems.extend(probs);
        for u in unset {
            match ks.field(u) {
                None => self.errp(Problem::new(
                    format!("{path}/unset"),
                    "invalid_argument",
                    format!("unknown field {u} for kind {}", ks.name),
                )),
                Some(f) if f.required => self.err(
                    format!("{path}/unset"),
                    "invalid_argument",
                    format!("{u} is required and cannot be unset"),
                ),
                _ => {}
            }
        }
        let mut merged = it.fields.clone();
        for (k, v) in set {
            merged.insert(k.clone(), v.clone());
        }
        for u in unset {
            merged.remove(u);
        }
        if self.r.problems.len() == n0 {
            let probs = self.schema.validate(&ks, &merged, &format!("{path}/set"));
            self.r.problems.extend(probs);
        }
        if self.r.problems.len() > n0 {
            return;
        }
        let mut changes = Vec::new();
        let mut eff_set = FieldMap::new();
        for (k, v) in set {
            if it.fields.get(k) != Some(v) {
                changes.push(json!({"field": k, "from": it.fields.get(k).cloned().unwrap_or(Value::Null), "to": v}));
                eff_set.insert(k.clone(), v.clone());
            }
        }
        let mut eff_unset = Vec::new();
        for u in unset {
            if it.fields.contains_key(u) {
                changes.push(json!({"field": u, "from": it.fields[u], "to": Value::Null}));
                eff_unset.push(u.clone());
            }
        }
        if changes.is_empty() {
            self.warnings.push(Warning {
                path: path.to_owned(),
                code: "no_change",
                message: format!(
                    "{} already has these values; this op changes nothing",
                    self.id_s(id)
                ),
                score: None,
            });
            self.preview.push(
                json!({"i": i, "op": "update", "at": path, "id": self.id_s(id), "no_change": true}),
            );
            return;
        }
        let c = self.cur.get_mut(&id).unwrap();
        for (k, v) in &eff_set {
            c.fields.insert(k.clone(), v.clone());
        }
        for u in &eff_unset {
            c.fields.remove(u);
        }
        self.effects.push(Effect::Patch {
            id,
            set: eff_set,
            unset: eff_unset,
        });
        self.preview.push(json!({"i": i, "op": "update", "at": path, "id": self.id_s(id), "from_version": format!("v:{expected}"), "changes": changes}));
    }

    fn mv(&mut self, i: usize, path: &str, id: u64, expected: u32, parent: &Option<Ref>) {
        self.add_count("move");
        if !self.target(id, expected, path, vec!["/parent".into()], false) {
            return;
        }
        let it = self.state(id).cloned().unwrap();
        let Some(ks) = self.schema.kind(&it.kind).cloned() else {
            return;
        };
        let mut to = None;
        if let Some(p) = parent {
            let Some(t) = self.resolve(p, &format!("{path}/parent"), i) else {
                return;
            };
            let pk = self.kind_of(t);
            if !ks.parent_kinds.contains(&pk) {
                let msg = if ks.parent_kinds.is_empty() {
                    format!("kind {} cannot have a parent", ks.name)
                } else {
                    format!(
                        "kind {} can only sit under {}",
                        ks.name,
                        ks.parent_kinds.join(" or ")
                    )
                };
                self.err(format!("{path}/parent"), "invalid_argument", msg);
                return;
            }
            if let Tgt::Item(pid) = t {
                if pid == id || self.reaches_parent(pid, id) {
                    self.err(
                        format!("{path}/parent"),
                        "cycle",
                        format!(
                            "moving {} under {} would make it its own ancestor",
                            self.id_s(id),
                            self.id_s(pid)
                        ),
                    );
                    return;
                }
                if self.closed(pid) {
                    self.err(
                        format!("{path}/parent"),
                        "illegal_state",
                        format!("{} is closed", self.id_s(pid)),
                    );
                    return;
                }
            }
            to = Some(t);
        }
        if it.parent.map(Tgt::Item) == to {
            self.warnings.push(Warning {
                path: path.to_owned(),
                code: "no_change",
                message: format!("{} is already there", self.id_s(id)),
                score: None,
            });
            self.preview.push(
                json!({"i": i, "op": "move", "at": path, "id": self.id_s(id), "no_change": true}),
            );
            return;
        }
        let from = it.parent.map(|p| self.id_s(p));
        self.cur.get_mut(&id).unwrap().parent =
            to.and_then(|t| if let Tgt::Item(x) = t { Some(x) } else { None });
        self.effects.push(Effect::Move { id, to });
        let sub = self.descendants(id);
        self.preview.push(json!({
            "i": i, "op": "move", "at": path, "id": self.id_s(id), "from_parent": from,
            "to_parent": to.map(|t| self.name_t(t)), "carries_descendants": sub
        }));
    }

    fn reaches_parent(&self, start: u64, target: u64) -> bool {
        let mut cur = Some(Tgt::Item(start));
        let mut guard = 0;
        while let Some(t) = cur {
            if t == Tgt::Item(target) {
                return true;
            }
            guard += 1;
            if guard > 10_000 {
                return true;
            }
            cur = self.parent_of(t);
        }
        false
    }

    fn link(
        &mut self,
        i: usize,
        path: &str,
        from: &Ref,
        expected: Option<u32>,
        ty: &str,
        to: &Ref,
    ) {
        self.add_count("link");
        let Some(lt) = self.schema.link_type(ty).cloned() else {
            let ls: Vec<&str> = self
                .schema
                .link_types()
                .iter()
                .map(|l| l.name.as_str())
                .collect();
            self.errp(
                Problem::new(
                    format!("{path}/type"),
                    "invalid_argument",
                    format!("unknown link type {ty:?}"),
                )
                .fix(format!("link types: {}", ls.join(", "))),
            );
            return;
        };
        let n0 = self.r.problems.len();
        let f = match from {
            Ref::Id(id) => {
                let ok = self.target(
                    *id,
                    expected.unwrap_or(0),
                    path,
                    vec!["/links".into()],
                    false,
                );
                if ok { Some(Tgt::Item(*id)) } else { None }
            }
            Ref::Handle(_) => self.resolve(from, &format!("{path}/from"), i),
        };
        let t = self.resolve(to, &format!("{path}/to"), i);
        let (Some(f), Some(t)) = (f, t) else { return };
        if self.r.problems.len() > n0 {
            return;
        }
        if f == t {
            self.err(path, "cycle", "an item cannot link to itself");
            return;
        }
        if let (Tgt::Item(fid), Tgt::Item(tid)) = (f, t)
            && self
                .cur
                .get(&fid)
                .is_some_and(|s| s.links.iter().any(|l| l.ty == ty && l.to == tid))
        {
            self.warnings.push(Warning {
                path: path.to_owned(),
                code: "no_change",
                message: format!("{} already has this {ty} link", self.id_s(fid)),
                score: None,
            });
            self.preview
                .push(json!({"i": i, "op": "link", "at": path, "no_change": true}));
            return;
        }
        if lt.acyclic && self.reaches(t, f, ty) {
            self.err(
                path,
                "cycle",
                format!(
                    "a {ty} link from {} to {} would make a cycle",
                    self.name_t(f),
                    self.name_t(t)
                ),
            );
            return;
        }
        if let Tgt::Item(fid) = f {
            if let Tgt::Item(tid) = t {
                self.cur.get_mut(&fid).unwrap().links.push(Link {
                    ty: ty.to_owned(),
                    to: tid,
                });
            }
        } else if let Tgt::New(ni) = f {
            self.new[ni].links.push((ty.to_owned(), t));
        }
        self.effects.push(Effect::Link {
            from: f,
            ty: ty.to_owned(),
            to: t,
        });
        self.preview.push(json!({"i": i, "op": "link", "at": path, "from": self.name_t(f), "type": ty, "to": self.name_t(t)}));
    }

    fn unlink(&mut self, i: usize, path: &str, id: u64, expected: u32, ty: &str, to: u64) {
        self.add_count("unlink");
        if !self.target(id, expected, path, vec!["/links".into()], false) {
            return;
        }
        let has = self
            .cur
            .get(&id)
            .is_some_and(|s| s.links.iter().any(|l| l.ty == ty && l.to == to));
        if !has {
            self.err(
                path,
                "not_found",
                format!("{} has no {ty} link to {}", self.id_s(id), self.id_s(to)),
            );
            return;
        }
        self.cur
            .get_mut(&id)
            .unwrap()
            .links
            .retain(|l| !(l.ty == ty && l.to == to));
        self.effects.push(Effect::Unlink {
            id,
            ty: ty.to_owned(),
            to,
        });
        self.preview.push(json!({"i": i, "op": "unlink", "at": path, "id": self.id_s(id), "type": ty, "to": self.id_s(to)}));
    }

    fn close(&mut self, i: usize, path: &str, id: u64, expected: u32, resolution: &Option<String>) {
        self.add_count("close");
        if !self.target(id, expected, path, vec!["/closed".into()], false) {
            return;
        }
        let open_children: Vec<String> = self
            .view
            .children
            .get(&id)
            .map(|s| {
                s.iter()
                    .filter(|c| self.view.is_open(**c) && !self.closed(**c))
                    .map(|c| self.id_s(*c))
                    .collect()
            })
            .unwrap_or_default();
        if !open_children.is_empty() {
            self.warnings.push(Warning {
                path: path.to_owned(),
                code: "open_children",
                message: format!(
                    "{} has {} open children ({}); they stay open",
                    self.id_s(id),
                    open_children.len(),
                    open_children
                        .iter()
                        .take(5)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                score: None,
            });
        }
        // dependants that become unblocked
        let mut unblocks = Vec::new();
        for l in self
            .view
            .items
            .get(&id)
            .map(|x| x.links.clone())
            .unwrap_or_default()
        {
            if l.ty == "blocks" && self.view.is_open(l.to) {
                let others = self
                    .view
                    .open_blockers(l.to)
                    .into_iter()
                    .filter(|b| *b != id)
                    .count();
                if others == 0 {
                    unblocks.push(self.id_s(l.to));
                }
            }
        }
        self.cur.get_mut(&id).unwrap().closed = Some(crate::model::Closed {
            resolution: resolution.clone(),
            t: self.now,
            agent: String::new(),
        });
        self.effects.push(Effect::Close {
            id,
            resolution: resolution.clone(),
        });
        self.preview.push(json!({"i": i, "op": "close", "at": path, "id": self.id_s(id), "resolution": resolution, "open_children": open_children, "unblocks": unblocks}));
    }

    fn reopen(&mut self, i: usize, path: &str, id: u64, expected: u32) {
        self.add_count("reopen");
        if !self.exists(id, &format!("{path}/id"))
            || !self.conflict(id, expected, path, vec!["/closed".into()])
        {
            return;
        }
        if !self.closed(id) {
            self.err(
                format!("{path}/id"),
                "illegal_state",
                format!("{} is not closed", self.id_s(id)),
            );
            return;
        }
        if !self.gate(id, &format!("{path}/id")) {
            return;
        }
        let _ = self.state(id);
        self.cur.get_mut(&id).unwrap().closed = None;
        self.effects.push(Effect::Reopen { id });
        self.preview
            .push(json!({"i": i, "op": "reopen", "at": path, "id": self.id_s(id)}));
    }
}

fn op_json(schema: &dyn Schema, o: &Op) -> Value {
    let r = |x: &Ref| match x {
        Ref::Id(id) => json!(format!("#{id}")),
        Ref::Handle(h) => json!(h),
    };
    let _ = schema;
    match o {
        Op::Create {
            kind,
            fields,
            parent,
            links,
            handle,
        } => {
            json!({"op":"create","kind":kind,"fields":fields,"parent":parent.as_ref().map(r),"links":links.iter().map(|(t,x)| json!([t, r(x)])).collect::<Vec<_>>(),"as":handle})
        }
        Op::Update {
            id,
            expected,
            set,
            unset,
        } => json!({"op":"update","id":id,"v":expected,"set":set,"unset":unset}),
        Op::Move {
            id,
            expected,
            parent,
        } => json!({"op":"move","id":id,"v":expected,"parent":parent.as_ref().map(r)}),
        Op::Link {
            from,
            expected,
            ty,
            to,
        } => json!({"op":"link","from":r(from),"v":expected,"type":ty,"to":r(to)}),
        Op::Unlink {
            id,
            expected,
            ty,
            to,
        } => json!({"op":"unlink","id":id,"v":expected,"type":ty,"to":to}),
        Op::Close {
            id,
            expected,
            resolution,
        } => json!({"op":"close","id":id,"v":expected,"resolution":resolution}),
        Op::Reopen { id, expected } => json!({"op":"reopen","id":id,"v":expected}),
    }
}

/// Plan a batch against `view`. Changes nothing.
pub fn plan(
    schema: &dyn Schema,
    view: &View,
    now: i64,
    actor: &Actor,
    presented: Option<&Presented>,
    ops: &Value,
) -> Result<Planned, Refused> {
    let parsed = parse_ops(schema, ops).map_err(|problems| Refused {
        problems,
        ..Default::default()
    })?;
    plan_parsed(schema, view, now, actor, presented, parsed)
}

/// Plan already parsed (expanded) ops, as `apply` does with a stored plan.
pub fn plan_parsed(
    schema: &dyn Schema,
    view: &View,
    now: i64,
    actor: &Actor,
    presented: Option<&Presented>,
    ops: Vec<SrcOp>,
) -> Result<Planned, Refused> {
    plan_inner(schema, view, now, actor, presented, ops, None).map(|s| s.planned)
}

/// Check `ops` as the shared engine does: no legacy claim gate (holds are the
/// engine's), starting from what earlier steps of the batch left behind.
pub fn plan_overlay(
    schema: &dyn Schema,
    view: &View,
    now: i64,
    actor: &Actor,
    ops: Vec<SrcOp>,
    overlay: Overlay,
) -> Result<Stepped, Refused> {
    plan_inner(schema, view, now, actor, None, ops, Some(overlay))
}

fn plan_inner(
    schema: &dyn Schema,
    view: &View,
    now: i64,
    actor: &Actor,
    presented: Option<&Presented>,
    ops: Vec<SrcOp>,
    overlay: Option<Overlay>,
) -> Result<Stepped, Refused> {
    let ungated = overlay.is_some();
    let overlay = overlay.unwrap_or_default();
    let handles = overlay
        .new
        .iter()
        .enumerate()
        .filter_map(|(i, n)| n.handle.clone().map(|h| (h, i)))
        .collect();
    let mut s = Sim {
        schema,
        view,
        now,
        presented,
        presented_ok: None,
        cur: overlay.items,
        new: overlay.new,
        handles,
        reads: BTreeMap::new(),
        effects: Vec::new(),
        preview: Vec::new(),
        warnings: Vec::new(),
        counts: BTreeMap::new(),
        ungated,
        r: Refused::default(),
    };
    s.run(&ops);
    if !s.r.problems.is_empty() {
        return Err(s.r);
    }
    let digest = hash_value(&json!({
        "schema": schema.name(),
        "agent": actor.agent,
        "ops": ops.iter().map(|o| op_json(schema, &o.op)).collect::<Vec<_>>(),
        "reads": s.reads.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
    }));
    let created_kinds = s.new.iter().map(|n| n.kind.clone()).collect();
    let planned = Planned {
        ops,
        reads: s.reads,
        effects: s.effects,
        preview: s.preview,
        warnings: s.warnings,
        counts: s.counts,
        digest,
        handles: s.handles,
        created_kinds,
    };
    Ok(Stepped {
        planned,
        new: s.new,
        cur: s.cur,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ItemsProjection, Meta};
    use crate::schema::TestSchema;
    use trail::Projection;

    fn actor() -> Actor {
        Actor {
            agent: "a".into(),
            session: "s".into(),
        }
    }

    #[test]
    fn parse_collects_every_problem() {
        let s = TestSchema::default();
        let r = parse_ops(
            &s,
            &json!([
                {"op":"create","kind":"nope","fields":{}},
                {"op":"update","id":"T-1","set":{"status":"done"}},
                {"op":"update","id":"X-1","expected_version":"v:1","set":{}},
                {"op":"frob"},
                {"op":"create","kind":"task","extra":1,"fields":{"title":"x"}}
            ]),
        )
        .unwrap_err();
        let paths: Vec<&str> = r.iter().map(|p| p.path.as_str()).collect();
        assert!(paths.contains(&"/ops/0/kind"));
        assert!(paths.contains(&"/ops/1/expected_version"));
        assert!(paths.contains(&"/ops/2/id"));
        assert!(paths.contains(&"/ops/3/op"));
        assert!(paths.contains(&"/ops/4/extra"));
    }

    #[test]
    fn for_each_expands_with_handles() {
        let s = TestSchema::default();
        let ops = parse_ops(
            &s,
            &json!([
                {"op":"create","kind":"epic","as":"$e","fields":{"title":"Epic"}},
                {"op":"for_each","values":["a","b","c"],"template":{"op":"create","kind":"task","as":"$t{i}","parent":"$e","fields":{"title":"Do {value}"}}}
            ]),
        )
        .unwrap();
        assert_eq!(ops.len(), 4);
        assert_eq!(ops[3].src, "/ops/1/values/2");
        let v = ItemsProjection::empty();
        let p = plan(&s, &v, 0, &actor(), None, &json!([
            {"op":"create","kind":"epic","as":"$e","fields":{"title":"Epic"}},
            {"op":"for_each","values":["a","b"],"template":{"op":"create","kind":"task","as":"$t{i}","parent":"$e","fields":{"title":"Do {value}","description":"d"}}}
        ])).unwrap();
        assert_eq!(p.effects.len(), 3);
        assert_eq!(p.handles.len(), 3);
        assert!(p.reads.is_empty());
    }

    #[test]
    fn forward_handle_and_wrong_parent_are_located() {
        let s = TestSchema::default();
        let v = ItemsProjection::empty();
        let e = plan(
            &s,
            &v,
            0,
            &actor(),
            None,
            &json!([
                {"op":"create","kind":"task","parent":"$later","fields":{"title":"x"}},
                {"op":"create","kind":"epic","as":"$later","fields":{"title":"y"}},
                {"op":"create","kind":"epic","fields":{"title":"z"},"parent":"$later"}
            ]),
        )
        .unwrap_err();
        assert!(e.problems.iter().any(|p| p.path == "/ops/0/parent"));
        assert!(
            e.problems
                .iter()
                .any(|p| p.path == "/ops/2/parent" && p.message.contains("cannot have a parent"))
        );
    }

    #[test]
    fn duplicate_warning_in_batch() {
        let s = TestSchema::default();
        let v = ItemsProjection::empty();
        let p = plan(&s, &v, 0, &actor(), None, &json!([
            {"op":"create","kind":"task","fields":{"title":"Fix the login bug","description":"d"}},
            {"op":"create","kind":"task","fields":{"title":"fix login bug","description":"d"}}
        ])).unwrap();
        let w: Vec<_> = p
            .warnings
            .iter()
            .filter(|w| w.code == "likely_duplicate")
            .collect();
        assert_eq!(w.len(), 1);
        assert!(w[0].score.unwrap() >= 0.6);
    }

    #[allow(dead_code)]
    fn _meta() -> Meta {
        Meta {
            rc: 1,
            t: 0,
            agent: "a".into(),
            session: "s".into(),
        }
    }
}

//! The pluggable item schema.
//!
//! The ticket model (kinds, fields, closed lists) is not designed yet, so the
//! store and the MCP layer know nothing about it. They ask a [`Schema`]. A
//! schema names its kinds and fields and may add checks. [`TestSchema`] is a
//! tiny stand-in used by the tests and by the server until the real model
//! lands.

use serde_json::{Map, Value, json};

pub type FieldMap = Map<String, Value>;

/// The type of one field. Values are checked strictly: no coercion.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldType {
    Text { max: usize },
    Int { min: i64, max: i64 },
    Bool,
    Enum(Vec<String>),
    TextList { max_items: usize, max_len: usize },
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
    /// The id prefix, e.g. `T` for `T-21`.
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
    pub fix: Option<String>,
}

impl Problem {
    pub fn new(path: impl Into<String>, code: &'static str, message: impl Into<String>) -> Self {
        Problem {
            path: path.into(),
            code,
            message: message.into(),
            fix: None,
        }
    }
    pub fn fix(mut self, f: impl Into<String>) -> Self {
        self.fix = Some(f.into());
        self
    }
    pub fn to_json(&self) -> Value {
        let mut v = json!({"path": self.path, "code": self.code, "message": self.message});
        if let Some(f) = &self.fix {
            v["fix"] = json!(f);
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
}

impl Warning {
    pub fn to_json(&self) -> Value {
        let mut v = json!({"path": self.path, "code": self.code, "message": self.message});
        if let Some(s) = self.score {
            v["score"] = json!((s * 100.0).round() / 100.0);
        }
        v
    }
}

/// The ticket model, as the generic layers see it.
pub trait Schema: Send + Sync {
    /// A short name and version, e.g. `test/1`.
    fn name(&self) -> &str;
    fn kinds(&self) -> &[KindSpec];
    fn link_types(&self) -> &[LinkType];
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

    fn kind(&self, name: &str) -> Option<&KindSpec> {
        self.kinds().iter().find(|k| k.name == name)
    }
    fn link_type(&self, name: &str) -> Option<&LinkType> {
        self.link_types().iter().find(|l| l.name == name)
    }
    /// The kind that owns an id prefix.
    fn kind_for_prefix(&self, prefix: &str) -> Option<&KindSpec> {
        self.kinds().iter().find(|k| k.prefix == prefix)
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

pub fn type_name(t: &FieldType) -> String {
    match t {
        FieldType::Text { max } => format!("text<={max}"),
        FieldType::Int { min, max } => format!("int {min}..{max}"),
        FieldType::Bool => "bool".into(),
        FieldType::Enum(v) => v.join("|"),
        FieldType::TextList { max_items, .. } => format!("list<={max_items} of text"),
    }
}

/// Check one value against its field type. Strict: a number is not a string,
/// nothing is coerced.
pub fn check_value(spec: &FieldSpec, v: &Value, path: &str) -> Option<Problem> {
    let bad = |msg: String| Some(Problem::new(path, "invalid_argument", msg));
    match &spec.ty {
        FieldType::Text { max } => match v {
            Value::String(s) if s.chars().count() <= *max => None,
            Value::String(_) => bad(format!("{} must be at most {max} characters", spec.name)),
            _ => bad(format!("{} must be a string", spec.name)),
        },
        FieldType::Int { min, max } => match v.as_i64() {
            Some(n) if n >= *min && n <= *max => None,
            Some(_) => bad(format!("{} must be between {min} and {max}", spec.name)),
            None => bad(format!("{} must be an integer", spec.name)),
        },
        FieldType::Bool => {
            if v.is_boolean() {
                None
            } else {
                bad(format!("{} must be true or false", spec.name))
            }
        }
        FieldType::Enum(values) => match v.as_str() {
            Some(s) if values.iter().any(|x| x == s) => None,
            _ => Some(
                Problem::new(
                    path,
                    "invalid_argument",
                    format!("{} must be one of {}", spec.name, values.join(", ")),
                )
                .fix(format!(
                    "use \"{}\"",
                    values.first().map(String::as_str).unwrap_or("")
                )),
            ),
        },
        FieldType::TextList { max_items, max_len } => match v.as_array() {
            Some(a) if a.len() <= *max_items => {
                if a.iter()
                    .all(|x| x.as_str().is_some_and(|s| s.chars().count() <= *max_len))
                {
                    None
                } else {
                    bad(format!(
                        "{} must be a list of strings of at most {max_len} characters",
                        spec.name
                    ))
                }
            }
            Some(_) => bad(format!(
                "{} must have at most {max_items} entries",
                spec.name
            )),
            None => bad(format!("{} must be a list of strings", spec.name)),
        },
    }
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
            None => {
                let known: Vec<&str> = kind.fields.iter().map(|f| f.name.as_str()).collect();
                out.push(
                    Problem::new(
                        p,
                        "invalid_argument",
                        format!("unknown field {k} for kind {}", kind.name),
                    )
                    .fix(format!(
                        "fields of {}: {}",
                        kind.name,
                        known.join(", ")
                    )),
                );
            }
            Some(spec) => out.extend(check_value(spec, v, &p)),
        }
    }
    if require {
        for f in kind.fields.iter().filter(|f| f.required) {
            if !fields.contains_key(&f.name) {
                out.push(Problem::new(
                    format!("{path}/{}", f.name),
                    "invalid_argument",
                    format!("{} is required for kind {}", f.name, kind.name),
                ));
            }
        }
    }
    if out.is_empty() {
        out.extend(schema.validate(kind, fields, path));
    }
    out
}

/// A tiny schema for tests and for running the server before the ticket
/// model exists. Not the ticket model.
pub struct TestSchema {
    kinds: Vec<KindSpec>,
    links: Vec<LinkType>,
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
            kinds: vec![
                KindSpec {
                    name: "epic".into(),
                    prefix: "E".into(),
                    parent_kinds: vec![],
                    fields: common(false),
                },
                KindSpec {
                    name: "task".into(),
                    prefix: "T".into(),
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
    fn create_warnings(&self, kind: &KindSpec, fields: &FieldMap, path: &str) -> Vec<Warning> {
        if kind.name == "task" && !fields.contains_key("description") {
            return vec![Warning {
                path: format!("{path}/description"),
                code: "missing_acceptance",
                message: "task has no description (no acceptance check written down)".into(),
                score: None,
            }];
        }
        Vec::new()
    }
}

/// Word-set similarity of two texts in 0..=1 (Jaccard over lower-case words).
pub fn similarity(a: &str, b: &str) -> f64 {
    let words = |s: &str| -> std::collections::BTreeSet<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let (x, y) = (words(a), words(b));
    if x.is_empty() || y.is_empty() {
        return 0.0;
    }
    let inter = x.intersection(&y).count() as f64;
    let union = x.union(&y).count() as f64;
    inter / union
}

#[cfg(test)]
mod tests {
    use super::*;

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
}

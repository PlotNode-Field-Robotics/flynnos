//! A small selector over items, used by bulk plan ops (`where`).
//!
//! `{"kinds":["task"],"state":"open","filter":{"status":"todo"},"text":"fix"}`.
//! It follows the `find` filter language (equality, `eq`, `ne`, `in`, `lt`,
//! `lte`, `gt`, `gte`, `exists`, `contains`, `len_gt`, `len_lt`), but it does
//! not always select what the same `find` shows (FT-1586): date fields
//! (`due`, `start`, `planned`) compare as the stored text, not as instants
//! (a plan refuses a `where` on which the two disagree, in the MCP door);
//! `text` does not search comments, links or file names; `created_by`,
//! `updated_by`, `prov` and the children counts cannot be filtered on; and an
//! item that is only settled (done by its status) is still open here.

use crate::model::{ItemState, View};
use crate::schema::{FieldType, Problem, Schema};
use serde_json::{Map, Value, json};
use std::cmp::Ordering;

/// Fields every item has besides its own: usable in a filter.
pub const PSEUDO: [&str; 9] = [
    "kind",
    "id",
    "parent",
    "closed",
    "claimed",
    "blocked",
    "has_children",
    // ms since 1970, as find reads them; the MCP door turns dates into ms
    // and a whole day into `_within` before a plan sees them (FT-890)
    "created",
    "updated",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    Closed,
    Any,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Where {
    pub kinds: Option<Vec<String>>,
    pub state: State,
    pub filter: Map<String, Value>,
    pub text: Vec<String>,
    /// names of fields that are Sensitive in some kind: never searched
    pub sensitive: Vec<String>,
    /// the schema's computed fields named in the filter (worked out per item)
    pub computed: Vec<String>,
    /// the link filters (`link`, `linked_from`, `pr`), checked
    pub links: Vec<(String, LinkWant)>,
}

fn bad(path: &str, msg: impl Into<String>) -> Problem {
    Problem::new(path, "invalid_argument", msg)
}

impl Where {
    /// Parse and check a `where` object. Every problem is reported.
    pub fn parse(
        schema: &dyn Schema,
        v: &Value,
        path: &str,
        default_state: State,
    ) -> Result<Where, Vec<Problem>> {
        let Some(o) = v.as_object() else {
            return Err(vec![bad(
                path,
                "where must be an object like {\"kinds\":[...],\"filter\":{...}}",
            )]);
        };
        let mut errs = Vec::new();
        for k in o.keys() {
            if !["kinds", "state", "filter", "text"].contains(&k.as_str()) {
                errs.push(
                    bad(&format!("{path}/{k}"), format!("unknown property {k}"))
                        .fix("allowed in where: kinds, state, filter, text"),
                );
            }
        }
        let kinds = match o.get("kinds") {
            None => None,
            Some(Value::Array(a)) => {
                let mut out = Vec::new();
                for (i, x) in a.iter().enumerate() {
                    match x.as_str() {
                        Some(k) if schema.kind(k).is_some() => out.push(k.to_owned()),
                        Some(k) => errs.push(bad(
                            &format!("{path}/kinds/{i}"),
                            format!(
                                "unknown kind {k:?}{}; kinds: {}",
                                kind_hint(schema, k),
                                schema
                                    .kinds()
                                    .iter()
                                    .map(|k| k.name.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                        )),
                        None => errs.push(bad(&format!("{path}/kinds/{i}"), "a kind is a string")),
                    }
                }
                Some(out)
            }
            Some(_) => {
                errs.push(bad(
                    &format!("{path}/kinds"),
                    "kinds must be a list of kind names",
                ));
                None
            }
        };
        let state = match o.get("state").map(|s| s.as_str()) {
            None => default_state,
            Some(Some("open")) => State::Open,
            Some(Some("closed")) => State::Closed,
            Some(Some("any")) => State::Any,
            Some(_) => {
                errs.push(bad(
                    &format!("{path}/state"),
                    "state is open, closed or any",
                ));
                default_state
            }
        };
        let filter = match o.get("filter") {
            None => Map::new(),
            Some(Value::Object(f)) => f.clone(),
            Some(_) => {
                errs.push(bad(&format!("{path}/filter"), "filter must be an object"));
                Map::new()
            }
        };
        let mut filter = filter;
        normalize_filter(schema, &mut filter);
        let mut known: Vec<String> = PSEUDO.iter().map(|s| (*s).to_owned()).collect();
        known.extend(LINK_KEYS.iter().map(|s| (*s).to_owned()));
        let computed_all = schema.computed_fields();
        known.extend(computed_all.iter().cloned());
        for kind in schema.kinds() {
            for f in &kind.fields {
                if !known.contains(&f.name) {
                    known.push(f.name.clone());
                }
            }
        }
        let sensitive: Vec<String> = schema
            .kinds()
            .iter()
            .flat_map(|k| k.fields.iter())
            .filter(|f| crate::schema::is_sensitive(&f.ty))
            .map(|f| f.name.clone())
            .collect();
        let table = schema.link_table();
        let mut links = Vec::new();
        for (k, w) in &filter {
            let p = format!("{path}/filter/{k}");
            // no operator would hold for every item (FT-1585). An empty object
            // on a link key is different: it asks for such a link
            if !LINK_KEYS.contains(&k.as_str()) && w.as_object().is_some_and(Map::is_empty) {
                errs.push(
                    bad(
                        &p,
                        format!("{k} has an empty object, which would match every item"),
                    )
                    .fix(format!("name an operator or a value, or leave {k} out")),
                );
                continue;
            }
            if LINK_KEYS.contains(&k.as_str()) {
                match LinkWant::parse(k, w, &table) {
                    Ok(l) => links.push((k.clone(), l)),
                    Err(m) => errs.push(bad(&p, m)),
                }
                continue;
            }
            if sensitive.contains(k) {
                errs.push(
                    Problem::new(
                        p.clone(),
                        "not_permitted",
                        format!("{k} is sensitive and cannot be used in a filter"),
                    )
                    .fix("filter on a field that is not sensitive"),
                );
                continue;
            }
            if !known.contains(k) {
                errs.push(match near_key(k, &known) {
                    Some(n) => bad(&p, format!("unknown filter key {k}; did you mean {n}?"))
                        .fix(format!("use {n}")),
                    // never the whole key list (hundreds of names, FT-890)
                    None => bad(&p, format!("unknown filter key {k}")).fix(format!(
                        "filter keys are the kinds' fields (get @kinds) and {}",
                        PSEUDO
                            .iter()
                            .chain(LINK_KEYS.iter())
                            .copied()
                            .collect::<Vec<_>>()
                            .join(", ")
                    )),
                });
            }
            if let Some(ops) = w.as_object() {
                for (op, arg) in ops {
                    match op.as_str() {
                        // every text holds, contains and follows the empty
                        // one, and nearly every one a blank (FT-1585, FT-1776)
                        "ne" | "contains" | "gt" | "gte"
                            if arg.as_str().is_some_and(|s| s.trim().is_empty()) => errs.push(
                            bad(&format!("{p}/{op}"), format!("{k} {op} {arg} narrows nothing"))
                                .fix(format!(
                                    "give {op} a value; if every item is meant, leave {k} out and use \"all\":true"
                                )),
                        ),
                        "eq" | "ne" | "contains" | "lt" | "lte" | "gt" | "gte" | "exists" | "len_gt"
                        | "len_lt" => {}
                        "in" if arg.is_array() => {}
                        // a whole day, written by the door, never a caller
                        "_within" | "_outside" if matches!(k.as_str(), "created" | "updated") => {}
                        "in" => errs.push(bad(&format!("{p}/in"), "in needs a list")),
                        other => errs.push(bad(
                            &format!("{p}/{other}"),
                            format!("unknown operator {other}; use eq, ne, in, lt, lte, gt, gte, exists, contains, len_gt, len_lt"),
                        )),
                    }
                }
            }
        }
        if errs.is_empty() {
            let fields: Map<String, Value> = filter
                .iter()
                .filter(|(k, _)| !LINK_KEYS.contains(&k.as_str()))
                .map(|(k, w)| (k.clone(), w.clone()))
                .collect();
            errs.extend(check_values(schema, kinds.as_deref(), &fields, path));
        }
        let text = match o.get("text") {
            None => Vec::new(),
            Some(Value::String(t)) => t
                .to_lowercase()
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
            Some(_) => {
                errs.push(bad(&format!("{path}/text"), "text must be a string"));
                Vec::new()
            }
        };
        let computed = filter
            .keys()
            .filter(|k| computed_all.contains(k) && !PSEUDO.contains(&k.as_str()))
            .cloned()
            .collect();
        if errs.is_empty() {
            Ok(Where {
                kinds,
                state,
                filter,
                text,
                sensitive,
                computed,
                links,
            })
        } else {
            Err(errs)
        }
    }

    /// Does this select everything it can see (no kinds, filter or text)?
    pub fn is_match_all(&self) -> bool {
        self.kinds.is_none() && self.filter.is_empty() && self.text.is_empty()
    }

    fn pseudo(&self, v: &View, it: &ItemState, key: &str, now: i64) -> Value {
        match key {
            "kind" => json!(it.kind),
            "id" => json!(crate::ids::display(it.id)),
            "parent" => it
                .parent
                .map(|p| json!(crate::ids::display(p)))
                .unwrap_or(Value::Null),
            "closed" => json!(it.closed.is_some()),
            "claimed" => json!(v.live_claim(it.id, now).is_some()),
            "blocked" => json!(it.closed.is_none() && !v.open_blockers(it.id).is_empty()),
            "has_children" => json!(v.children.get(&it.id).is_some_and(|c| !c.is_empty())),
            "created" => json!(it.created.t),
            "updated" => json!(it.updated.t),
            _ => Value::Null,
        }
    }

    pub fn matches(&self, v: &View, it: &ItemState, now: i64) -> bool {
        self.matches_in(None, v, it, now)
    }

    /// [`Where::matches`], with the schema that works out computed fields
    /// and says which kinds a selector without `kinds` leaves out.
    pub fn matches_in(
        &self,
        schema: Option<&dyn Schema>,
        v: &View,
        it: &ItemState,
        now: i64,
    ) -> bool {
        if it.voided {
            return false;
        }
        if self.kinds.is_none() && schema.is_some_and(|s| !s.listed(&it.kind)) {
            return false;
        }
        // hidden until the selector filters on the field that hides it
        if let Some(f) = schema.and_then(|s| s.hidden_unless(it))
            && !self.filter.contains_key(&f)
        {
            return false;
        }
        let computed = match schema {
            Some(s) if !self.computed.is_empty() => s.computed(v, it, now),
            _ => Map::new(),
        };
        match self.state {
            State::Open if it.closed.is_some() => return false,
            State::Closed if it.closed.is_none() => return false,
            _ => {}
        }
        if self.kinds.as_ref().is_some_and(|k| !k.contains(&it.kind)) {
            return false;
        }
        if !self.links.iter().all(|(_, l)| l.holds(v, it.id)) {
            return false;
        }
        for (k, w) in &self.filter {
            if LINK_KEYS.contains(&k.as_str()) {
                continue;
            }
            // a name one plugin computes may be a stored field of another
            // kind (a stage's computed waiting_on, a ticket's own): FT-560
            let have = if PSEUDO.contains(&k.as_str()) {
                Some(self.pseudo(v, it, k, now))
            } else if self.computed.contains(k) && schema.is_some_and(|s| s.computes(&it.kind, k)) {
                computed.get(k).cloned()
            } else {
                it.fields.get(k).cloned()
            };
            let rank = schema.and_then(|s| rank_of(s, &it.kind, k));
            let have = absent_as_none(have, rank, w);
            if !cond(have.as_ref(), w, rank) {
                return false;
            }
        }
        if !self.text.is_empty() {
            let mut hay = crate::ids::display(it.id).to_lowercase();
            for (name, x) in &it.fields {
                if self.sensitive.contains(name) {
                    continue;
                }
                match x {
                    Value::String(s) => {
                        hay.push(' ');
                        hay.push_str(&s.to_lowercase());
                    }
                    Value::Array(a) => a.iter().filter_map(Value::as_str).for_each(|s| {
                        hay.push(' ');
                        hay.push_str(&s.to_lowercase());
                    }),
                    _ => {}
                }
            }
            if !self.text.iter().all(|t| hay.contains(t)) {
                return false;
            }
        }
        true
    }

    /// Every match as `(id, version)`, in id order.
    pub fn select(&self, v: &View, now: i64) -> Vec<(u64, u32)> {
        v.items
            .values()
            .filter(|i| self.matches(v, i, now))
            .map(|i| (i.id, i.version))
            .collect()
    }

    /// [`Where::select`] with the schema's computed fields and listing.
    pub fn select_in(&self, schema: &dyn Schema, v: &View, now: i64) -> Vec<(u64, u32)> {
        v.items
            .values()
            .filter(|i| self.matches_in(Some(schema), v, i, now))
            .map(|i| (i.id, i.version))
            .collect()
    }
}

fn cond(have: Option<&Value>, want: &Value, rank: Option<&[String]>) -> bool {
    let Some(ops) = want.as_object() else {
        return value_eq(have, want);
    };
    ops.iter()
        .all(|(op, w)| op_holds(op, have, w, rank).unwrap_or(false))
}

/// The prefix and number parts of an item id (`FT-12`, `F-051.4`), so ids
/// compare by number within one prefix (FT-569).
fn id_parts(s: &str) -> Option<(&str, Vec<u64>)> {
    let (p, n) = s.split_once('-')?;
    if p.is_empty() || !p.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let nums: Option<Vec<u64>> = n
        .split('.')
        .map(|x| {
            if x.is_empty() || !x.bytes().all(|b| b.is_ascii_digit()) {
                None
            } else {
                x.parse().ok()
            }
        })
        .collect();
    Some((p, nums?))
}

/// The order of two filter values: numbers by value, a closed list's values
/// (`rank`, e.g. priority none < low < normal < high < urgent) by their place
/// in it, item ids by number within one prefix, other text as text (FT-569).
pub fn compare(a: &Value, b: &Value, rank: Option<&[String]>) -> Option<Ordering> {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64()?.partial_cmp(&y.as_f64()?),
        (Value::String(x), Value::String(y)) => {
            if let Some(r) = rank {
                let at = |s: &str| r.iter().position(|v| v == s);
                if let (Some(i), Some(j)) = (at(x), at(y)) {
                    return Some(i.cmp(&j));
                }
            }
            match (id_parts(x), id_parts(y)) {
                (Some((p, n)), Some((q, m))) if p == q => Some(n.cmp(&m)),
                _ => Some(x.cmp(y)),
            }
        }
        _ => None,
    }
}

/// One list element against a wanted value: text in any case (FT-572).
fn elem_eq(x: &Value, w: &Value) -> bool {
    match (x, w) {
        (Value::String(a), Value::String(b)) => a.eq_ignore_ascii_case(b),
        _ => x == w,
    }
}

/// Does a list hold `w`? A list `w` means it holds every one of them (FT-645).
fn list_has(a: &[Value], w: &Value) -> bool {
    match w {
        Value::Array(ws) => ws.iter().all(|x| a.iter().any(|e| elem_eq(e, x))),
        x => a.iter().any(|e| elem_eq(e, x)),
    }
}

/// Equality as a filter means it: a list field equals a value it holds (or
/// every value of a list); a missing field equals null.
pub fn value_eq(have: Option<&Value>, w: &Value) -> bool {
    match have {
        Some(Value::Array(a)) => list_has(a, w),
        Some(x) => x == w,
        None => w.is_null(),
    }
}

/// Does one operator hold? `None` for an operator the language has not.
/// `_within` and `_outside` (`[from, to]`, both included) are written by the
/// reader for a whole day of `updated` or `created` (FT-570), never by a
/// caller.
pub fn op_holds(
    op: &str,
    have: Option<&Value>,
    w: &Value,
    rank: Option<&[String]>,
) -> Option<bool> {
    use Ordering::*;
    let within = |h: Option<&Value>| {
        let (Some(h), Some([lo, hi])) = (h, w.as_array().map(Vec::as_slice)) else {
            return false;
        };
        compare(h, lo, None).is_some_and(|o| o != Less)
            && compare(h, hi, None).is_some_and(|o| o != Greater)
    };
    Some(match op {
        "eq" => value_eq(have, w),
        "ne" => !value_eq(have, w),
        "in" => w
            .as_array()
            .is_some_and(|l| l.iter().any(|x| value_eq(have, x))),
        // an empty list is no value: files [] has no files (FT-943)
        "exists" => {
            have.is_some_and(|x| !x.is_null() && x.as_array().is_none_or(|a| !a.is_empty()))
                == w.as_bool().unwrap_or(true)
        }
        // text: a substring in any case; a list: holds the element in any
        // case, or every element of a list (FT-572)
        "contains" => match (have, w) {
            (Some(Value::String(h)), Value::String(x)) => {
                h.to_lowercase().contains(&x.to_lowercase())
            }
            (Some(Value::Array(a)), x) => list_has(a, x),
            _ => false,
        },
        "lt" | "lte" | "gt" | "gte" => match have.and_then(|h| compare(h, w, rank)) {
            Some(o) => match op {
                "lt" => o == Less,
                "lte" => o != Greater,
                "gt" => o == Greater,
                _ => o != Less,
            },
            None => false,
        },
        // the length of a text (in characters) or a list (FT-652)
        "len_gt" | "len_lt" => {
            let n = match have {
                Some(Value::String(h)) => h.chars().count() as u64,
                Some(Value::Array(a)) => a.len() as u64,
                _ => return Some(false),
            };
            match w.as_u64() {
                Some(m) if op == "len_gt" => n > m,
                Some(m) => n < m,
                None => false,
            }
        }
        "_within" => within(have),
        "_outside" => !within(have),
        _ => return None,
    })
}

/// A closed list with a `none` value (priority) reads an unset field as
/// `none`, so `{priority:"none"}` finds the items that have no priority
/// (FT-950). `exists` still asks whether it was set.
pub fn absent_as_none(have: Option<Value>, rank: Option<&[String]>, want: &Value) -> Option<Value> {
    // exists, or a null asked for (unset), still sees the field as unset
    let asks_exists = want.is_null()
        || want.as_object().is_some_and(|o| {
            o.contains_key("exists")
                || o.values().any(|w| {
                    w.is_null() || w.as_array().is_some_and(|l| l.iter().any(Value::is_null))
                })
        });
    match have {
        None if !asks_exists && rank.is_some_and(|r| r.iter().any(|v| v == "none")) => {
            Some(json!("none"))
        }
        h => h,
    }
}

/// Make filter values typed in any case match as `get` reads them (FT-940):
/// `id` and `parent` (` ft-3`, `F-58`) become the item id as shown (`FT-3`,
/// `F-058`); `category` codes are lower case.
pub fn normalize_filter(schema: &dyn Schema, filter: &mut Map<String, Value>) {
    fn each(v: &mut Value, f: &dyn Fn(&str) -> String) {
        match v {
            Value::String(s) => *s = f(s),
            Value::Array(a) => a.iter_mut().for_each(|x| each(x, f)),
            Value::Object(o) => {
                for (op, x) in o.iter_mut() {
                    // exists and the length operators take no text;
                    // contains is a part of an id, in any case already
                    if !["exists", "len_gt", "len_lt", "contains"].contains(&op.as_str()) {
                        each(x, f);
                    }
                }
            }
            _ => {}
        }
    }
    let id = |s: &str| -> String {
        let t = s.trim();
        let t = match t.split_once('-') {
            Some((p, n)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_alphabetic()) => {
                format!("{}-{n}", p.to_ascii_uppercase())
            }
            _ => t.to_owned(),
        };
        match crate::plan::parse_id(schema, &t) {
            Ok(n) => crate::ids::display(n),
            Err(_) => t,
        }
    };
    for k in ["id", "parent"] {
        if let Some(v) = filter.get_mut(k) {
            each(v, &id);
        }
    }
    // a link filter's far end reads the same way (`ft-5`, `F-058`); it is
    // left as typed when it names no item (`gh:...`, a blob)
    let end = |v: &mut Value| {
        if let Value::String(s) = v
            && let Ok(n) = crate::plan::parse_id(schema, s)
            && let Some(r) = crate::model::ref_of_id(n)
        {
            *s = r.to_string();
        }
    };
    for (k, far) in [("link", "to"), ("linked_from", "from")] {
        match filter.get_mut(k) {
            Some(Value::Object(o)) => {
                if let Some(v) = o.get_mut(far) {
                    end(v);
                }
            }
            Some(v) => end(v),
            None => {}
        }
    }
    if let Some(v) = filter.get_mut("category") {
        each(v, &|s: &str| s.trim().to_lowercase());
    }
}

/// The values of a closed list field (an enum) of `kind`, in their order.
pub fn rank_of<'a>(schema: &'a dyn Schema, kind: &str, field: &str) -> Option<&'a [String]> {
    let f = schema.kind(kind)?.field(field)?;
    let mut t = &f.ty;
    while let FieldType::Sensitive(inner) = t {
        t = inner;
    }
    match t {
        FieldType::Enum(v) => Some(v.as_slice()),
        _ => None,
    }
}

/// Pseudo fields that are true or false.
const PSEUDO_BOOL: [&str; 4] = ["closed", "claimed", "blocked", "has_children"];

/// What one value of a field of type `t` must look like, or `None` when `v`
/// fits. `list_ok`: a list of values is allowed (a list field's has-all).
fn value_fits(t: &FieldType, v: &Value) -> Option<String> {
    let text = |v: &Value| v.is_string();
    match t {
        FieldType::Sensitive(inner) => value_fits(inner, v),
        FieldType::Enum(vals) => match v.as_str() {
            Some(s) if vals.iter().any(|x| x == s) => None,
            _ => Some(format!("one of {}", vals.join(", "))),
        },
        FieldType::Bool => (!v.is_boolean()).then(|| "true or false".to_owned()),
        FieldType::Int { .. } | FieldType::Number { .. } => {
            (!v.is_number()).then(|| "a number".to_owned())
        }
        FieldType::Text { .. }
        | FieldType::Markdown { .. }
        | FieldType::Slug
        | FieldType::When
        | FieldType::Ref { .. } => (!text(v)).then(|| "text".to_owned()),
        FieldType::TextList { .. } | FieldType::SlugList { .. } => {
            let ok = text(v)
                || v.as_array()
                    .is_some_and(|a| !a.is_empty() && a.iter().all(text));
            (!ok).then(|| "one text value, or a list of them (has all)".to_owned())
        }
        FieldType::List { item, .. } => match v.as_array() {
            Some(a) if !a.is_empty() => a.iter().find_map(|x| value_fits(item, x)),
            Some(_) => Some("a value, or a non-empty list of them".to_owned()),
            None => value_fits(item, v),
        },
        _ => None,
    }
}

/// Filter values that cannot match their field's type are refused with the
/// type they need, instead of silently matching nothing (FT-645). `kinds`
/// is the query's kinds (or every listed kind). Unknown, computed and
/// sensitive keys, and `updated`/`created`, are checked elsewhere.
pub fn check_values(
    schema: &dyn Schema,
    kinds: Option<&[String]>,
    filter: &Map<String, Value>,
    path: &str,
) -> Vec<Problem> {
    let mut errs = Vec::new();
    let computed = schema.computed_fields();
    for (k, want) in filter {
        let p = format!("{path}/filter/{k}");
        // the types this key has in the kinds in scope
        let types: Vec<FieldType> = if PSEUDO_BOOL.contains(&k.as_str()) {
            vec![FieldType::Bool]
        } else if ["kind", "id", "parent"].contains(&k.as_str()) {
            vec![FieldType::Text { max: 0 }]
        } else if PSEUDO.contains(&k.as_str()) {
            continue;
        } else if computed.contains(k) {
            // a computed field's own type (FT-984), and the stored field of
            // that name in a kind that keeps one (FT-560)
            let Some(t) = schema.computed_type(k) else {
                continue;
            };
            let mut ts = vec![t];
            ts.extend(
                schema
                    .kinds()
                    .iter()
                    .filter(|kd| match kinds {
                        Some(ks) if !ks.is_empty() => ks.contains(&kd.name),
                        _ => schema.listed(&kd.name),
                    })
                    .filter_map(|kd| kd.field(k).map(|f| f.ty.clone())),
            );
            ts
        } else {
            schema
                .kinds()
                .iter()
                .filter(|kd| match kinds {
                    Some(ks) if !ks.is_empty() => ks.contains(&kd.name),
                    _ => schema.listed(&kd.name),
                })
                .filter_map(|kd| kd.field(k).map(|f| f.ty.clone()))
                .collect()
        };
        if types.is_empty() {
            continue;
        }
        // one value against every type the key has: fits any, or the needs
        let fits = |v: &Value| -> Option<String> {
            if v.is_null() {
                return None;
            }
            let mut needs: Vec<String> = Vec::new();
            let mut enums: Vec<String> = Vec::new();
            for t in &types {
                match value_fits(t, v) {
                    None => return None,
                    Some(_) if matches!(t, FieldType::Enum(_)) => {
                        if let FieldType::Enum(vals) = t {
                            for x in vals {
                                if !enums.contains(x) {
                                    enums.push(x.clone());
                                }
                            }
                        }
                    }
                    Some(n) => {
                        if !needs.contains(&n) {
                            needs.push(n);
                        }
                    }
                }
            }
            if !enums.is_empty() {
                needs.insert(0, format!("one of {}", enums.join(", ")));
            }
            Some(needs.join(" or "))
        };
        let check = |at: String, v: &Value| -> Option<Problem> {
            fits(v)
                .map(|n| bad(&at, format!("{k} takes {n}, not {v}")).fix(format!("give {k} {n}")))
        };
        match want.as_object() {
            None => errs.extend(check(p.clone(), want)),
            Some(ops) => {
                for (op, w) in ops {
                    let at = format!("{p}/{op}");
                    match op.as_str() {
                        "exists" if !w.is_boolean() => {
                            errs.push(bad(&at, "exists takes true or false"));
                        }
                        "exists" => {}
                        "in" => {
                            if let Some(l) = w.as_array() {
                                for (i, x) in l.iter().enumerate() {
                                    errs.extend(check(format!("{at}/{i}"), x));
                                }
                            }
                        }
                        // text in any case; a list field also takes a list
                        "contains" if w.is_string() => {}
                        "len_gt" | "len_lt" if w.as_u64().is_some() => {}
                        "len_gt" | "len_lt" => {
                            errs.push(bad(&at, format!("{op} takes a whole number of characters")));
                        }
                        _ => errs.extend(check(at, w)),
                    }
                }
            }
        }
    }
    errs
}

/// The known key nearest a misspelt one (`stauts` -> `status`), when one is
/// close enough to suggest (FT-573).
pub fn near_key(bad: &str, known: &[String]) -> Option<String> {
    let b = bad.to_lowercase();
    let limit = match b.chars().count() {
        0..=3 => 1,
        4..=7 => 2,
        _ => 3,
    };
    known
        .iter()
        .map(|k| (edit_distance(&b, &k.to_lowercase()), k))
        .filter(|(d, _)| *d <= limit)
        .min_by_key(|(d, _)| *d)
        .map(|(_, k)| k.clone())
}

/// Levenshtein distance with adjacent swaps counted as one edit, so
/// `stauts` is one edit from `status`.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, x) in d[0].iter_mut().enumerate() {
        *x = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let c = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + c);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

/// Filter keys over an item's links rather than its fields (FT-646,
/// FT-661): `link` (links out of the item), `linked_from` (links into it)
/// and `pr` (a link to a GitHub pull request, `gh:owner/repo#N`).
pub const LINK_KEYS: [&str; 3] = ["link", "linked_from", "pr"];

/// A checked link filter: which way, which type, which far end.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkWant {
    /// links out of the item (`link`, `pr`), or into it (`linked_from`)
    out: bool,
    ty: Option<String>,
    end: Option<flynnos_links::Ref>,
    /// only links made from text (true), only recorded ones (false), or both
    from_text: Option<bool>,
    /// `pr`: the pull request number, and its repo when given
    pr: Option<(Option<String>, u64)>,
    /// `pr` with no number: any `gh:` end
    gh_only: bool,
    /// match when some link fits (true) or none does (false)
    exists: bool,
    /// link types stored one way round that read from either end (FT-1656)
    symmetric: Vec<String>,
}

impl LinkWant {
    /// Check one link filter key's value. `table` holds the link types the
    /// schema knows. The forms: `"FT-5"` (a link of any type to it),
    /// `{"type":"duplicates","to":"FT-5"}` (`from` for `linked_from`), and
    /// `{"exists":true}` (with or without a type); `pr` takes `572`, `"#572"`
    /// or `"gh:owner/repo#572"`.
    pub fn parse(
        key: &str,
        w: &Value,
        table: &flynnos_links::LinkTable,
    ) -> Result<LinkWant, String> {
        let types = table.names();
        let out = key != "linked_from";
        let far = if out { "to" } else { "from" };
        let mut want = LinkWant {
            out,
            ty: None,
            end: None,
            from_text: None,
            pr: None,
            gh_only: false,
            exists: true,
            symmetric: table
                .rules()
                .iter()
                .filter(|r| r.symmetric)
                .map(|r| r.name.clone())
                .collect(),
        };
        let end_of = |s: &str| -> Result<flynnos_links::Ref, String> {
            flynnos_links::Ref::parse(s.trim()).map_err(|e| e.to_string())
        };
        if key == "pr" {
            let pr = |s: &str| -> Result<(Option<String>, u64), String> {
                let s = s.trim();
                if let Some(n) = s.strip_prefix('#').and_then(|n| n.parse().ok()) {
                    return Ok((None, n));
                }
                if let Ok(n) = s.parse() {
                    return Ok((None, n));
                }
                match end_of(s) {
                    Ok(flynnos_links::Ref::Gh { repo, n }) => Ok((Some(repo), n)),
                    _ => Err(format!(
                        "pr takes a pull request number (572, \"#572\" or \"gh:owner/repo#572\"), not {s:?}"
                    )),
                }
            };
            match w {
                Value::Number(n) => match n.as_u64() {
                    Some(n) => want.pr = Some((None, n)),
                    None => return Err("pr takes a whole number such as 572".into()),
                },
                Value::String(s) => want.pr = Some(pr(s)?),
                Value::Object(o) => {
                    for (k, x) in o {
                        match (k.as_str(), x) {
                            ("exists", Value::Bool(b)) => want.exists = *b,
                            ("exists", _) => return Err("exists takes true or false".into()),
                            ("eq", Value::Number(_) | Value::String(_)) => {
                                want.pr = Self::parse(key, x, table)?.pr;
                            }
                            _ => {
                                return Err(format!(
                                    "pr takes a number, or {{\"exists\":true}}; not {k}"
                                ));
                            }
                        }
                    }
                    want.gh_only = want.pr.is_none();
                }
                _ => return Err("pr takes a pull request number such as 572".into()),
            }
            return Ok(want);
        }
        match w {
            Value::String(s) => want.end = Some(end_of(s)?),
            Value::Object(o) => {
                for (k, x) in o {
                    match (k.as_str(), x) {
                        ("exists", Value::Bool(b)) => want.exists = *b,
                        ("exists", _) => return Err("exists takes true or false".into()),
                        ("from_text", Value::Bool(b)) => want.from_text = Some(*b),
                        ("from_text", _) => return Err("from_text takes true or false".into()),
                        ("type", Value::String(t)) => {
                            if !types.contains(&t.as_str()) {
                                return Err(format!(
                                    "unknown link type {t}; types: {}",
                                    types.join(", ")
                                ));
                            }
                            want.ty = Some(t.clone());
                        }
                        (f, Value::String(s)) if f == far => want.end = Some(end_of(s)?),
                        _ => {
                            return Err(format!(
                                "{key} takes an id such as \"FT-5\", or {{\"type\":\"blocks\",\"{far}\":\"FT-5\"}} (either part), {{\"exists\":true}} or {{\"from_text\":false}}; not {k}"
                            ));
                        }
                    }
                }
            }
            _ => {
                return Err(format!(
                    "{key} takes an id such as \"FT-5\", or {{\"type\":\"blocks\",\"{far}\":\"FT-5\"}}"
                ));
            }
        }
        Ok(want)
    }

    /// Does item `id` have (or, with `exists:false`, lack) a live link that fits?
    pub fn holds(&self, v: &View, id: u64) -> bool {
        self.holds_seen(v, id, &|_| true)
    }

    /// [`Self::holds`], counting only links whose far end, when it is an
    /// item, `seen` lets the reader see: a link to an item a read hides
    /// says nothing about that item (FT-780).
    pub fn holds_seen(&self, v: &View, id: u64, seen: &dyn Fn(u64) -> bool) -> bool {
        // this way round, and the other way for a symmetric type (`relates`
        // is stored once, lower id first: FT-1656)
        let (same, other) = if self.out {
            (v.links_out(id), v.backlinks(id))
        } else {
            (v.backlinks(id), v.links_out(id))
        };
        let same = same
            .into_iter()
            .map(|l| (l, if self.out { &l.to } else { &l.from }));
        let other = other
            .into_iter()
            .filter(|l| self.symmetric.contains(&l.ty))
            .map(|l| (l, if self.out { &l.from } else { &l.to }));
        let fits = same.chain(other).filter(|(l, _)| l.live()).any(|(l, far)| {
            crate::model::id_of_ref(far).is_none_or(seen)
                && self.ty.as_ref().is_none_or(|t| *t == l.ty)
                && self.end.as_ref().is_none_or(|e| e == far)
                && self.from_text.is_none_or(|w| w == l.from_text())
                && match (far, &self.pr) {
                    (flynnos_links::Ref::Gh { repo, n }, Some((r, want))) => {
                        n == want && r.as_ref().is_none_or(|r| r.eq_ignore_ascii_case(repo))
                    }
                    (_, Some(_)) => false,
                    (f, None) => !self.gh_only || matches!(f, flynnos_links::Ref::Gh { .. }),
                }
        });
        fits == self.exists
    }
}

/// ` (did you mean "task"?)` when `k` differs from a kind only by case or
/// surrounding spaces (FT-940), else nothing.
pub fn kind_hint(schema: &dyn Schema, k: &str) -> String {
    let t = k.trim();
    match schema
        .kinds()
        .iter()
        .find(|d| d.name.eq_ignore_ascii_case(t))
    {
        Some(d) => format!(" (did you mean {:?}?)", d.name),
        None => String::new(),
    }
}

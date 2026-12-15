//! A small selector over items, used by bulk plan ops (`where`).
//!
//! `{"kinds":["task"],"state":"open","filter":{"status":"todo"},"text":"fix"}`.
//! It follows the `find` filter language (equality, `eq`, `ne`, `in`, `lt`,
//! `lte`, `gt`, `gte`, `exists`, `contains`) so a `where` selects what the
//! same `find` would show.

use crate::model::{ItemState, View};
use crate::schema::{FieldType, Problem, Schema};
use serde_json::{Map, Value, json};
use std::cmp::Ordering;

/// Fields every item has besides its own: usable in a filter.
pub const PSEUDO: [&str; 7] = [
    "kind",
    "id",
    "parent",
    "closed",
    "claimed",
    "blocked",
    "has_children",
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
                                "unknown kind {k:?}; kinds: {}",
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
        let mut known: Vec<String> = PSEUDO.iter().map(|s| (*s).to_owned()).collect();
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
        for (k, w) in &filter {
            let p = format!("{path}/filter/{k}");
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
                errs.push(
                    bad(&p, format!("unknown filter key {k}"))
                        .fix(format!("keys: {}", known.join(", "))),
                );
            }
            if let Some(ops) = w.as_object() {
                for (op, arg) in ops {
                    match op.as_str() {
                        "eq" | "ne" | "contains" | "lt" | "lte" | "gt" | "gte" | "exists" => {}
                        "in" if arg.is_array() => {}
                        "in" => errs.push(bad(&format!("{p}/in"), "in needs a list")),
                        other => errs.push(bad(
                            &format!("{p}/{other}"),
                            format!("unknown operator {other}; use eq, ne, in, lt, lte, gt, gte, exists, contains"),
                        )),
                    }
                }
            }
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
            "blocked" => json!(!v.open_blockers(it.id).is_empty()),
            "has_children" => json!(v.children.get(&it.id).is_some_and(|c| !c.is_empty())),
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
        for (k, w) in &self.filter {
            let have = if PSEUDO.contains(&k.as_str()) {
                Some(self.pseudo(v, it, k, now))
            } else if self.computed.contains(k) {
                computed.get(k).cloned()
            } else {
                it.fields.get(k).cloned()
            };
            let rank = schema.and_then(|s| rank_of(s, &it.kind, k));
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

/// Does a list hold `w`?
fn list_has(a: &[Value], w: &Value) -> bool {
    a.iter().any(|e| elem_eq(e, w))
}

/// Equality as a filter means it: a list field equals a value it holds; a
/// missing field equals null.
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
        "exists" => have.is_some_and(|x| !x.is_null()) == w.as_bool().unwrap_or(true),
        // text: a substring in any case; a list: holds the element in any
        // case (FT-572)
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
        "_within" => within(have),
        "_outside" => !within(have),
        _ => return None,
    })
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

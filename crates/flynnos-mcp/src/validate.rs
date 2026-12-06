//! Strict argument checking against the tool's own input schema.
//!
//! The published `inputSchema` is the one source of truth: this module
//! checks a call's arguments against the subset of JSON Schema those schemas
//! use (type, enum, minimum, maximum, minLength, maxLength, pattern-free,
//! items, maxItems, minItems, required, additionalProperties:false). No
//! coercion (a string is not an integer), unknown properties are refused and
//! named, and every error carries a JSON Pointer and a fix.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct ArgError {
    pub argument: String,
    pub code: &'static str,
    pub message: String,
}

fn e(p: &str, m: impl Into<String>) -> ArgError {
    ArgError {
        argument: p.to_owned(),
        code: "invalid_argument",
        message: m.into(),
    }
}

fn type_ok(t: &str, v: &Value) -> bool {
    match t {
        "string" => v.is_string(),
        "integer" => v.is_i64() || v.is_u64(),
        "boolean" => v.is_boolean(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        "null" => v.is_null(),
        _ => true,
    }
}

pub fn check(schema: &Value, v: &Value, path: &str, out: &mut Vec<ArgError>) {
    check_in(schema, schema, v, path, out);
}

/// `root` resolves local `$ref`s ("#/$defs/...", a JSON Pointer).
fn check_in(root: &Value, schema: &Value, v: &Value, path: &str, out: &mut Vec<ArgError>) {
    if let Some(r) = schema.get("$ref").and_then(Value::as_str) {
        match r.strip_prefix('#').and_then(|p| root.pointer(p)) {
            Some(target) => check_in(root, target, v, path, out),
            None => out.push(e(path, format!("schema $ref {r} does not resolve"))),
        }
        return;
    }
    let shown = if path.is_empty() { "arguments" } else { path };
    if let Some(t) = schema.get("type") {
        let ok = match t {
            Value::String(t) => type_ok(t, v),
            Value::Array(ts) => ts.iter().filter_map(Value::as_str).any(|t| type_ok(t, v)),
            _ => true,
        };
        if !ok {
            out.push(e(shown, format!("{shown} must be {}", describe_type(t))));
            return;
        }
    }
    if let Some(en) = schema.get("enum").and_then(Value::as_array)
        && !en.contains(v)
    {
        let opts: Vec<String> = en.iter().map(|x| x.to_string()).collect();
        out.push(e(
            shown,
            format!("{shown} must be one of {}", opts.join(", ")),
        ));
        return;
    }
    if let Some(n) = v.as_i64() {
        if let Some(m) = schema.get("minimum").and_then(Value::as_i64)
            && n < m
        {
            out.push(e(shown, format!("{shown} must be at least {m}")));
        }
        if let Some(m) = schema.get("maximum").and_then(Value::as_i64)
            && n > m
        {
            out.push(e(shown, format!("{shown} must be at most {m}")));
        }
    }
    if let Some(s) = v.as_str() {
        let len = s.chars().count();
        if let Some(m) = schema.get("minLength").and_then(Value::as_u64)
            && (len as u64) < m
        {
            out.push(e(
                shown,
                format!("{shown} must have at least {m} characters"),
            ));
        }
        if let Some(m) = schema.get("maxLength").and_then(Value::as_u64)
            && len as u64 > m
        {
            out.push(e(
                shown,
                format!("{shown} must have at most {m} characters"),
            ));
        }
    }
    if let Some(a) = v.as_array() {
        if let Some(m) = schema.get("maxItems").and_then(Value::as_u64)
            && a.len() as u64 > m
        {
            out.push(e(shown, format!("{shown} must have at most {m} entries")));
        }
        if let Some(m) = schema.get("minItems").and_then(Value::as_u64)
            && (a.len() as u64) < m
        {
            out.push(e(shown, format!("{shown} must have at least {m} entries")));
        }
        if let Some(items) = schema.get("items") {
            for (i, x) in a.iter().enumerate() {
                check_in(root, items, x, &format!("{path}/{i}"), out);
            }
        }
    }
    if let Some(o) = v.as_object() {
        // properties of this schema plus those of its `allOf` branches
        let mut merged = serde_json::Map::new();
        let mut branches = vec![schema];
        for b in schema
            .get("allOf")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let t = match b.get("$ref").and_then(Value::as_str) {
                Some(r) => r
                    .strip_prefix('#')
                    .and_then(|p| root.pointer(p))
                    .unwrap_or(b),
                None => b,
            };
            branches.push(t);
        }
        for b in &branches {
            if let Some(p) = b.get("properties").and_then(Value::as_object) {
                merged.extend(p.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
        }
        let props = (!merged.is_empty()).then_some(&merged);
        if let Some(req) = schema.get("required").and_then(Value::as_array) {
            for r in req.iter().filter_map(Value::as_str) {
                if !o.contains_key(r) {
                    out.push(e(&format!("{path}/{r}"), format!("{r} is required")));
                }
            }
        }
        let closed = schema.get("additionalProperties") == Some(&Value::Bool(false))
            || schema.get("unevaluatedProperties") == Some(&Value::Bool(false));
        for (k, x) in o {
            match props.and_then(|p| p.get(k)) {
                Some(s) => check_in(root, s, x, &format!("{path}/{k}"), out),
                None if closed => {
                    let known: Vec<&str> = props
                        .map(|p| p.keys().map(String::as_str).collect())
                        .unwrap_or_default();
                    out.push(e(
                        &format!("{path}/{k}"),
                        format!("unknown argument {k}; accepted here: {}", known.join(", ")),
                    ));
                }
                None => {
                    if let Some(ap) = schema.get("additionalProperties").filter(|a| a.is_object()) {
                        check_in(root, ap, x, &format!("{path}/{k}"), out);
                    }
                }
            }
        }
    }
}

fn describe_type(t: &Value) -> String {
    match t {
        Value::String(s) => match s.as_str() {
            "integer" => "an integer (a JSON number, not a string)".into(),
            "string" => "a string".into(),
            "boolean" => "true or false".into(),
            "array" => "a list".into(),
            "object" => "an object".into(),
            o => o.to_owned(),
        },
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" or "),
        _ => "valid".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn strict_no_coercion_and_unknowns_named() {
        let s = json!({"type":"object","additionalProperties":false,"required":["a"],
            "properties":{"a":{"type":"integer","minimum":1,"maximum":5},"b":{"type":"array","items":{"type":"string"},"maxItems":2}}});
        let mut out = vec![];
        check(&s, &json!({"a":"3","c":1,"b":["x",2,"y"]}), "", &mut out);
        let paths: Vec<&str> = out.iter().map(|x| x.argument.as_str()).collect();
        assert!(
            paths.contains(&"/a")
                && paths.contains(&"/c")
                && paths.contains(&"/b/1")
                && paths.contains(&"/b")
        );
        let mut out = vec![];
        check(&s, &json!({"a":9}), "", &mut out);
        assert_eq!(out.len(), 1);
        let mut out = vec![];
        check(&s, &json!({}), "", &mut out);
        assert_eq!(out[0].argument, "/a");
    }
}

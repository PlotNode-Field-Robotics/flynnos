//! Strict argument checking against the tool's own input schema.
//!
//! The published `inputSchema` is the one source of truth: this module
//! checks a call's arguments against the subset of JSON Schema those schemas
//! use (type, enum, minimum, maximum, minLength, maxLength, pattern-free,
//! items, maxItems, minItems, required, additionalProperties:false). No
//! coercion except one: an integer argument sent as a string of plain decimal
//! digits is read as that number ([`coerce_integers`]; clients that cache an
//! older tool schema send new integer arguments as strings). Unknown properties are refused and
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

/// Turn a string of plain decimal digits into a number wherever the schema
/// says the argument is an integer (and only an integer). Anything else is
/// left for [`check`] to refuse: "1500" is read, "15x", "-3", " 7" and "1.5"
/// are not.
pub fn coerce_integers(schema: &Value, v: &mut Value) {
    if schema.get("type").and_then(Value::as_str) == Some("integer")
        && let Some(s) = v.as_str()
        && !s.is_empty()
        && s.bytes().all(|b| b.is_ascii_digit())
        && let Ok(n) = s.parse::<u64>()
    {
        *v = Value::from(n);
        return;
    }
    match v {
        Value::Array(a) => {
            if let Some(items) = schema.get("items") {
                for x in a {
                    coerce_integers(items, x);
                }
            }
        }
        Value::Object(o) => {
            let props = schema.get("properties").and_then(Value::as_object);
            let rest = schema.get("additionalProperties").filter(|a| a.is_object());
            for (k, x) in o.iter_mut() {
                if let Some(s) = props.and_then(|p| p.get(k)).or(rest) {
                    coerce_integers(s, x);
                }
            }
        }
        _ => {}
    }
}

/// Read a `fields` argument sent as text ("subject,status") as a list, the way
/// a digit string is read as an integer: both are taken, neither is refused.
/// Only a property named `fields` whose schema is a list of strings.
pub fn coerce_field_lists(schema: &Value, v: &mut Value) {
    match v {
        Value::Array(a) => {
            if let Some(items) = schema.get("items") {
                for x in a {
                    coerce_field_lists(items, x);
                }
            }
        }
        Value::Object(o) => {
            let props = schema.get("properties").and_then(Value::as_object);
            let rest = schema.get("additionalProperties").filter(|a| a.is_object());
            for (k, x) in o.iter_mut() {
                let Some(s) = props.and_then(|p| p.get(k)).or(rest) else {
                    continue;
                };
                let list_of_text = s.get("type").and_then(Value::as_str) == Some("array")
                    && s.pointer("/items/type").and_then(Value::as_str) == Some("string");
                if k == "fields"
                    && list_of_text
                    && let Some(t) = x.as_str()
                {
                    let l: Vec<Value> = t
                        .split(|c: char| c == ',' || c.is_whitespace())
                        .filter(|w| !w.is_empty())
                        .map(Value::from)
                        .collect();
                    *x = Value::Array(l);
                } else {
                    coerce_field_lists(s, x);
                }
            }
        }
        _ => {}
    }
}

pub fn check(schema: &Value, v: &Value, path: &str, out: &mut Vec<ArgError>) {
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
            // FT-1077: the write limits in one place, so 201 ops and 200
            // creates are told the same three numbers
            let more = if shown == "/ops" && m == flynnos_items::plan::MAX_OPS as u64 {
                format!(
                    "; at most {} of them creates and {} links; split into several calls",
                    flynnos_items::plan::MAX_CREATES,
                    flynnos_items::plan::MAX_LINKS
                )
            } else {
                String::new()
            };
            out.push(e(
                shown,
                format!("{shown} must have at most {m} entries{more}"),
            ));
        }
        if let Some(m) = schema.get("minItems").and_then(Value::as_u64)
            && (a.len() as u64) < m
        {
            out.push(e(shown, format!("{shown} must have at least {m} entries")));
        }
        if let Some(items) = schema.get("items") {
            for (i, x) in a.iter().enumerate() {
                check(items, x, &format!("{path}/{i}"), out);
            }
        }
    }
    if let Some(o) = v.as_object() {
        let props = schema.get("properties").and_then(Value::as_object);
        if let Some(req) = schema.get("required").and_then(Value::as_array) {
            for r in req.iter().filter_map(Value::as_str) {
                if !o.contains_key(r) {
                    out.push(e(&format!("{path}/{r}"), format!("{r} is required")));
                }
            }
        }
        let closed = schema.get("additionalProperties") == Some(&Value::Bool(false));
        for (k, x) in o {
            match props.and_then(|p| p.get(k)) {
                Some(s) => check(s, x, &format!("{path}/{k}"), out),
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
                        check(ap, x, &format!("{path}/{k}"), out);
                    }
                }
            }
        }
    }
}

fn describe_type(t: &Value) -> String {
    match t {
        Value::String(s) => match s.as_str() {
            "integer" => "a number (a whole number such as 1500)".into(),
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

    #[test]
    fn digit_strings_read_as_integers_and_others_say_a_number() {
        let s = json!({"type":"object","additionalProperties":false,
            "properties":{"budget":{"type":"integer","minimum":1,"maximum":5000},"name":{"type":"string"},
            "l":{"type":"array","items":{"type":"integer"}}}});
        let mut v = json!({"budget":"1500","name":"12","l":["1","2"]});
        coerce_integers(&s, &mut v);
        assert_eq!(v, json!({"budget":1500,"name":"12","l":[1,2]}));
        let mut out = vec![];
        check(&s, &v, "", &mut out);
        assert!(out.is_empty(), "{out:?}");
        for bad in ["15x", "-3", " 7", "1.5", ""] {
            let mut v = json!({"budget": bad});
            coerce_integers(&s, &mut v);
            let mut out = vec![];
            check(&s, &v, "", &mut out);
            assert_eq!(out.len(), 1, "{bad:?}");
            assert_eq!(out[0].argument, "/budget");
            assert!(out[0].message.contains("a number"), "{}", out[0].message);
        }
        // a fields string is read as a list, like a digit string as a number
        let fs = json!({"type":"object","properties":{"fields":{"type":"array","items":{"type":"string"}},
            "q":{"type":"array","items":{"type":"object","properties":{"fields":{"type":"array","items":{"type":"string"}}}}}}});
        let mut v = json!({"q":[{"fields":"subject, status"}]});
        coerce_field_lists(&fs, &mut v);
        assert_eq!(v, json!({"q":[{"fields":["subject","status"]}]}));
        // coerced values still meet the bounds
        let mut v = json!({"budget": "9999"});
        coerce_integers(&s, &mut v);
        let mut out = vec![];
        check(&s, &v, "", &mut out);
        assert!(out[0].message.contains("at most 5000"));
    }
}

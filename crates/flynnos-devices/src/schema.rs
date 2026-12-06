//! A small JSON-schema check for op arguments: `type`, `required`,
//! `properties`, `additionalProperties: false`, `enum`, `items`,
//! `minimum`, `maximum`, `maxLength`. Nothing else is read, and an op's
//! schema may use only these (the hub tests it).

use serde_json::Value;

/// One problem: where (a JSON pointer under the args) and what.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bad {
    pub at: String,
    pub message: String,
}

fn type_ok(t: &str, v: &Value) -> bool {
    match t {
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "boolean" => v.is_boolean(),
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        "null" => v.is_null(),
        _ => false,
    }
}

/// Check `v` against `schema`; every problem is returned.
pub fn check(schema: &Value, v: &Value) -> Vec<Bad> {
    let mut out = Vec::new();
    walk(schema, v, "", &mut out);
    out
}

fn walk(s: &Value, v: &Value, at: &str, out: &mut Vec<Bad>) {
    let bad = |m: String, out: &mut Vec<Bad>| {
        out.push(Bad {
            at: if at.is_empty() { "/".into() } else { at.into() },
            message: m,
        })
    };
    if let Some(t) = s.get("type").and_then(Value::as_str)
        && !type_ok(t, v)
    {
        return bad(format!("must be {t}"), out);
    }
    if let Some(e) = s.get("enum").and_then(Value::as_array)
        && !e.contains(v)
    {
        let list: Vec<String> = e.iter().map(|x| x.to_string()).collect();
        return bad(format!("must be one of {}", list.join(", ")), out);
    }
    if let (Some(n), Some(min)) = (v.as_f64(), s.get("minimum").and_then(Value::as_f64))
        && n < min
    {
        bad(format!("must be at least {min}"), out);
    }
    if let (Some(n), Some(max)) = (v.as_f64(), s.get("maximum").and_then(Value::as_f64))
        && n > max
    {
        bad(format!("must be at most {max}"), out);
    }
    if let (Some(t), Some(max)) = (v.as_str(), s.get("maxLength").and_then(Value::as_u64))
        && t.chars().count() as u64 > max
    {
        bad(format!("must be at most {max} characters"), out);
    }
    if let (Some(m), true) = (v.as_object(), s.get("type").is_some_and(|t| t == "object")) {
        if let Some(req) = s.get("required").and_then(Value::as_array) {
            for k in req.iter().filter_map(Value::as_str) {
                if !m.contains_key(k) {
                    out.push(Bad {
                        at: format!("{at}/{k}"),
                        message: "is required".into(),
                    });
                }
            }
        }
        let props = s.get("properties").and_then(Value::as_object);
        for (k, x) in m {
            match props.and_then(|p| p.get(k)) {
                Some(ps) => walk(ps, x, &format!("{at}/{k}"), out),
                None if s.get("additionalProperties") == Some(&Value::Bool(false)) => {
                    out.push(Bad {
                        at: format!("{at}/{k}"),
                        message: "is not an argument of this op".into(),
                    })
                }
                None => {}
            }
        }
    }
    if let (Some(a), Some(items)) = (v.as_array(), s.get("items")) {
        for (i, x) in a.iter().enumerate() {
            walk(items, x, &format!("{at}/{i}"), out);
        }
    }
}

/// Does `schema` use only the keywords [`check`] reads? (Anything else would
/// be silently ignored, so a plugin's schema is refused at registration.)
pub fn supported(schema: &Value) -> Result<(), String> {
    const OK: &[&str] = &[
        "type",
        "required",
        "properties",
        "additionalProperties",
        "enum",
        "items",
        "minimum",
        "maximum",
        "maxLength",
        "description",
        "default",
    ];
    fn go(s: &Value) -> Result<(), String> {
        let Some(m) = s.as_object() else {
            return Err("a schema must be an object".into());
        };
        for (k, v) in m {
            if !OK.contains(&k.as_str()) {
                return Err(format!("keyword {k:?} is not supported"));
            }
            match k.as_str() {
                "properties" => {
                    for p in v.as_object().into_iter().flat_map(|o| o.values()) {
                        go(p)?;
                    }
                }
                "items" => go(v)?,
                _ => {}
            }
        }
        Ok(())
    }
    go(schema)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn checks_types_required_extra_enum_and_ranges() {
        let s = json!({"type":"object","required":["a"],"additionalProperties":false,
            "properties":{"a":{"type":"integer","minimum":1,"maximum":3},
                          "m":{"type":"string","enum":["x","y"]},
                          "l":{"type":"array","items":{"type":"string","maxLength":2}}}});
        assert!(check(&s, &json!({"a":2,"m":"x","l":["ab"]})).is_empty());
        let bad = check(&s, &json!({"a":9,"m":"z","l":["abc"],"q":1}));
        let at: Vec<&str> = bad.iter().map(|b| b.at.as_str()).collect();
        assert!(
            at.contains(&"/a") && at.contains(&"/m") && at.contains(&"/l/0") && at.contains(&"/q")
        );
        assert_eq!(check(&s, &json!({}))[0].at, "/a");
        assert_eq!(check(&s, &json!(3))[0].message, "must be object");
    }

    #[test]
    fn unsupported_keywords_are_refused() {
        assert!(supported(&json!({"type":"object","properties":{"a":{"type":"string"}}})).is_ok());
        assert!(supported(&json!({"oneOf":[]})).is_err());
        assert!(supported(&json!({"properties":{"a":{"pattern":"x"}}})).is_err());
    }
}

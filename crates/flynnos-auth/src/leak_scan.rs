//! M6: keys stay on ARCADE. A scan for anything token-shaped in an API
//! response, for tests here and for the web CI to reuse later.
//!
//! "Token-shaped" means: one of our secret prefixes (`fos_at_`, `fos_rt_`,
//! `fos_ac_`, `fos_ck_`, `fos_ps_`, `fos_el_`, `fos_xt_`, `fos_xc_`) followed by 20 or more
//! base64url characters; a `Bearer ` header value; a PEM header; or a run of
//! 32 or more `[A-Za-z0-9_-]` characters that holds both a letter and a digit
//! (hashes, base64 keys, API tokens). Long plain-word slugs do not count.
//! This is a tripwire for mistakes, not a proof: the real guard is that the
//! response types hold no secret fields at all.

use serde_json::Value;

const PREFIXES: [&str; 8] = [
    "fos_at_", "fos_rt_", "fos_ac_", "fos_ck_", "fos_ps_", "fos_el_", "fos_xt_", "fos_xc_",
];

fn b64url(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

pub fn token_shaped(s: &str) -> bool {
    if s.contains("Bearer ") || s.contains("-----BEGIN") {
        return true;
    }
    for p in PREFIXES {
        for (at, _) in s.match_indices(p) {
            if s[at + p.len()..].chars().take_while(|c| b64url(*c)).count() >= 20 {
                return true;
            }
        }
    }
    let mut run = String::new();
    for c in s.chars().chain(std::iter::once(' ')) {
        if b64url(c) {
            run.push(c);
            continue;
        }
        if run.len() >= 32
            && run.chars().any(|c| c.is_ascii_digit())
            && run.chars().any(|c| c.is_ascii_alphabetic())
        {
            return true;
        }
        run.clear();
    }
    false
}

/// The JSON paths (`a.b[2].c`) of every token-shaped string value or key.
pub fn scan_json(v: &Value) -> Vec<String> {
    fn walk(v: &Value, path: &str, out: &mut Vec<String>) {
        match v {
            Value::String(s) if token_shaped(s) => out.push(path.to_string()),
            Value::Array(a) => {
                for (i, x) in a.iter().enumerate() {
                    walk(x, &format!("{path}[{i}]"), out);
                }
            }
            Value::Object(m) => {
                for (k, x) in m {
                    if token_shaped(k) {
                        out.push(format!("{path}.{k}"));
                    }
                    walk(x, &format!("{path}.{k}"), out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(v, "$", &mut out);
    out
}

/// What a page shows in place of a string [`mask_json`] took out.
pub const HIDDEN: &str = "[hidden]";

/// Replace every token-shaped string value or key with [`HIDDEN`], so one bad
/// field cannot take a whole page down. Returns where they were, as
/// [`scan_json`] writes paths; a masked key is masked in its path too, so the
/// paths are safe to log.
pub fn mask_json(v: &mut Value) -> Vec<String> {
    fn walk(v: &mut Value, path: &str, out: &mut Vec<String>) {
        match v {
            Value::String(s) if token_shaped(s) => {
                *s = HIDDEN.to_string();
                out.push(path.to_string());
            }
            Value::Array(a) => {
                for (i, x) in a.iter_mut().enumerate() {
                    walk(x, &format!("{path}[{i}]"), out);
                }
            }
            Value::Object(m) => {
                let bad: Vec<String> = m.keys().filter(|k| token_shaped(k)).cloned().collect();
                for k in bad {
                    if let Some(x) = m.remove(&k) {
                        m.insert(HIDDEN.to_string(), x);
                    }
                    out.push(format!("{path}.{HIDDEN}"));
                }
                for (k, x) in m.iter_mut() {
                    walk(x, &format!("{path}.{k}"), out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(v, "$", &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catches_secrets() {
        assert!(token_shaped(&format!("fos_at_{}", "A".repeat(43))));
        assert!(token_shaped(&format!("x fos_ps_{} y", "b1".repeat(15))));
        assert!(token_shaped("Authorization: Bearer abc"));
        assert!(token_shaped("-----BEGIN PRIVATE KEY-----"));
        assert!(token_shaped(&"0123456789abcdef".repeat(4)), "a hex hash");
        assert!(token_shaped("ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1"));
        assert!(token_shaped(&format!("fos_xt_{}", "x".repeat(43))));
        assert!(token_shaped(&format!("fos_xc_{}", "y".repeat(43))));
    }

    #[test]
    fn leaves_ordinary_text() {
        assert!(!token_shaped("iPhone passkey"));
        assert!(!token_shaped("a1b2c3d4e5f6"));
        assert!(!token_shaped(
            "this-is-a-very-long-slug-with-only-words-and-dashes"
        ));
        assert!(!token_shaped("fos_at_short"));
        assert!(!token_shaped("192.0.2.1"));
    }

    #[test]
    fn reports_paths() {
        let v = json!({"a": [{"ok": "fine"}, {"bad": format!("fos_rt_{}", "Z".repeat(43))}]});
        assert_eq!(scan_json(&v), vec!["$.a[1].bad".to_string()]);
        assert!(scan_json(&json!({"n": 1, "s": "text"})).is_empty());
    }

    #[test]
    fn masking_hides_token_shaped_values_and_keys_and_keeps_the_rest() {
        let secret = format!("fos_rt_{}", "Z".repeat(43));
        let mut v = json!({"a": [{"ok": "fine"}, {"bad": secret}], "n": 1});
        v[secret.as_str()] = json!({"inner": secret});
        let paths = mask_json(&mut v);
        assert_eq!(
            v,
            json!({"a": [{"ok": "fine"}, {"bad": HIDDEN}], "n": 1, HIDDEN: {"inner": HIDDEN}})
        );
        assert_eq!(paths.len(), 3, "{paths:?}");
        assert!(paths.contains(&"$.a[1].bad".to_string()));
        assert!(paths.iter().all(|p| !p.contains(&secret)), "{paths:?}");
        assert!(scan_json(&v).is_empty());
        assert!(mask_json(&mut v).is_empty(), "nothing left to mask");
    }
}

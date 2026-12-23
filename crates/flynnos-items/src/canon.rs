//! RFC 8785 style canonical JSON (JCS) and SHA-256 helpers.
//!
//! Keys are sorted by UTF-16 code units, strings use the minimal JSON
//! escapes, integers print as decimal. Floats use serde_json's shortest
//! round-trip form, which matches the ES6 number form for the values this
//! server accepts: a `Number` field takes a fraction only between 1e-5 and
//! 1e15 in size, where the two forms print the same text.

use serde_json::Value;

/// The canonical text of `v`.
pub fn canonical(v: &Value) -> String {
    let mut out = String::new();
    write(v, &mut out);
    out
}

fn write(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => write_str(s, out),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(x, out);
            }
            out.push(']');
        }
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_str(k, out);
                out.push(':');
                write(&m[*k], out);
            }
            out.push('}');
        }
    }
}

fn write_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Lower-case hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(D[(b >> 4) as usize] as char);
        s.push(D[(b & 15) as usize] as char);
    }
    s
}

/// SHA-256 of `data` as lower-case hex.
pub fn sha256_hex(data: &[u8]) -> String {
    hex(&disc_sha256::sha256(data))
}

/// SHA-256 over the canonical text of `v`, as hex.
pub fn hash_value(v: &Value) -> String {
    sha256_hex(canonical(v).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keys_sort_and_whitespace_goes() {
        let a = json!({"b": 1, "a": [true, null, "x\ny"], "c": {"z": 1, "y": 2}});
        assert_eq!(
            canonical(&a),
            r#"{"a":[true,null,"x\ny"],"b":1,"c":{"y":2,"z":1}}"#
        );
        let b: Value =
            serde_json::from_str(r#"{ "c": {"y":2, "z":1}, "a":[true,null,"x\ny"], "b":1 }"#)
                .unwrap();
        assert_eq!(hash_value(&a), hash_value(&b));
    }

    #[test]
    fn sorts_by_utf16_units() {
        // U+1F600 (surrogates D83D DE00) sorts before U+FF5E in UTF-16, after it in UTF-8.
        let v = json!({"\u{ff5e}": 1, "\u{1f600}": 2});
        assert!(canonical(&v).starts_with("{\"\u{1f600}\""));
    }

    #[test]
    fn sha_known_answer() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}

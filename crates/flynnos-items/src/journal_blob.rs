//! A journal entry's receipt as the read model keeps it: compact JSON text,
//! parsed when it is read (FT-1913).
//!
//! A parsed `Value` costs more than ten times its text, and the journal is one
//! of the biggest things the daemon holds. So a read takes only what it asks
//! for: [`JournalBlob::get`] and its helpers walk the top-level members of the
//! text and parse just the one named, and [`JournalBlob::parse`] builds the whole
//! value. Nothing here is written anywhere: the ledger keeps its own bytes and
//! hashes, and this is only the fold's copy.

use std::borrow::Cow;

use serde_json::Value;

/// One receipt. Equal receipts hold equal values.
#[derive(Clone, PartialEq)]
pub struct JournalBlob(Repr);

#[derive(Clone, PartialEq)]
enum Repr {
    /// What `serde_json` writes for the value: no spaces, keys sorted.
    Text(Box<str>),
    /// A value whose text does not read back as the same value (a float the
    /// default parser gets one bit off, or nesting past its depth limit). It
    /// is kept parsed, so every read sees exactly what was written.
    Tree(Box<Value>),
}

impl JournalBlob {
    pub fn new(value: &Value) -> Self {
        let text = value.to_string();
        if serde_json::from_str::<Value>(&text).ok().as_ref() != Some(value) {
            return JournalBlob(Repr::Tree(Box::new(value.clone())));
        }
        JournalBlob(Repr::Text(text.into_boxed_str()))
    }

    /// The whole value. Builds it each time: a loop over the journal reads
    /// members instead, or parses only the entries a member picked.
    pub fn parse(&self) -> Value {
        match &self.0 {
            Repr::Text(t) => read(t),
            Repr::Tree(v) => (**v).clone(),
        }
    }

    /// The top-level member `key`, as `Value::get` would give it.
    pub fn get(&self, key: &str) -> Option<Value> {
        match &self.0 {
            Repr::Text(t) => member(t, key).map(read),
            Repr::Tree(v) => v.get(key).cloned(),
        }
    }

    /// The top-level member `key`, `Null` when there is none (`value[key]`).
    pub fn at(&self, key: &str) -> Value {
        self.get(key).unwrap_or_default()
    }

    /// Whether there is a top-level member `key`.
    pub fn has(&self, key: &str) -> bool {
        match &self.0 {
            Repr::Text(t) => member(t, key).is_some(),
            Repr::Tree(v) => v.get(key).is_some(),
        }
    }

    /// The member `key` when it is a string; borrowed unless it has escapes.
    pub fn str(&self, key: &str) -> Option<Cow<'_, str>> {
        match &self.0 {
            Repr::Text(t) => {
                let raw = member(t, key)?.strip_prefix('"')?.strip_suffix('"')?;
                if raw.contains('\\') {
                    match self.get(key)? {
                        Value::String(s) => Some(Cow::Owned(s)),
                        _ => None,
                    }
                } else {
                    Some(Cow::Borrowed(raw))
                }
            }
            Repr::Tree(v) => v.get(key)?.as_str().map(Cow::Borrowed),
        }
    }

    pub fn u64(&self, key: &str) -> Option<u64> {
        self.get(key)?.as_u64()
    }

    /// The bytes of the compact JSON text.
    pub fn text_len(&self) -> usize {
        match &self.0 {
            Repr::Text(t) => t.len(),
            Repr::Tree(v) => v.to_string().len(),
        }
    }

    /// The parsed value, when this one is kept parsed.
    pub fn tree(&self) -> Option<&Value> {
        match &self.0 {
            Repr::Text(_) => None,
            Repr::Tree(v) => Some(v),
        }
    }
}

impl From<Value> for JournalBlob {
    fn from(value: Value) -> Self {
        JournalBlob::new(&value)
    }
}

impl std::fmt::Debug for JournalBlob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Repr::Text(t) => f.write_str(t),
            Repr::Tree(v) => write!(f, "{v}"),
        }
    }
}

fn read(text: &str) -> Value {
    // `new` read this very text back before keeping it, so a failure means
    // the memory changed under us: never a quiet `Null`
    serde_json::from_str(text).unwrap_or_else(|e| {
        crate::model::note_fault(format!(
            "a journal entry held in memory could not be read back: {e}. Restart the server."
        ));
        Value::Null
    })
}

/// The text of the top-level member `key` of a compact JSON object; `None`
/// for a missing key or a text that is not an object.
fn member<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let b = text.as_bytes();
    if b.first() != Some(&b'{') {
        return None;
    }
    let mut i = 1;
    while b.get(i) == Some(&b'"') {
        let name_end = string_end(b, i)?;
        let start = name_end + 1; // past the ':'
        let end = value_end(b, start)?;
        let name = text.get(i + 1..name_end - 1)?;
        let hit = if name.contains('\\') {
            serde_json::from_str::<String>(&text[i..name_end]).is_ok_and(|n| n == key)
        } else {
            name == key
        };
        if hit {
            return text.get(start..end);
        }
        i = end + 1; // past the ','
    }
    None
}

/// One past the closing quote of the string that opens at `i`.
fn string_end(b: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 1;
    loop {
        match *b.get(j)? {
            b'"' => return Some(j + 1),
            b'\\' => j += 2,
            _ => j += 1,
        }
    }
}

/// One past the value that starts at `i`.
fn value_end(b: &[u8], i: usize) -> Option<usize> {
    match *b.get(i)? {
        b'"' => string_end(b, i),
        b'{' | b'[' => {
            let (mut j, mut depth) = (i, 0usize);
            loop {
                match *b.get(j)? {
                    b'"' => {
                        j = string_end(b, j)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(j + 1);
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
        }
        _ => Some(
            b[i..]
                .iter()
                .position(|c| matches!(c, b',' | b'}' | b']'))
                .map_or(b.len(), |n| i + n),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn regression_ft_1913_journal_blob_reads_match_the_value() {
        for v in [
            json!({}),
            json!({"a": 1, "b": "x", "c": [1, {"d": "]}"}], "e": null, "f": true}),
            json!({"q\"k\\": "v\"a\\l\n\u{1}", "": "", "é": "ü", "n": -5,
                "big": u64::MAX, "low": i64::MIN, "o": {"a": {"b": []}}}),
            json!({"x": 1.5, "y": 0.1 + 0.2, "z": 1e300, "w": -0.0, "t": 1.0}),
            json!([1, 2]),
            json!("s"),
            json!(null),
        ] {
            let r = JournalBlob::new(&v);
            assert_eq!(r.parse(), v);
            assert_eq!(r.parse().to_string(), v.to_string());
            let keys: Vec<String> = v
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            for k in keys.iter().map(String::as_str).chain(["missing", "d"]) {
                assert_eq!(r.get(k), v.get(k).cloned(), "{k} of {v}");
                assert_eq!(r.has(k), v.get(k).is_some());
                assert_eq!(r.at(k), v[k]);
                assert_eq!(r.str(k).as_deref(), v.get(k).and_then(Value::as_str));
                assert_eq!(r.u64(k), v.get(k).and_then(Value::as_u64));
            }
        }
    }

    /// A float the default parser does not read back exactly, found by a
    /// fixed walk over the bit patterns.
    fn inexact_float() -> f64 {
        let mut bits: u64 = 0x3fb9_9999_9999_999a;
        for _ in 0..100_000 {
            bits = bits.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let x = f64::from_bits(bits);
            if x.is_finite() && serde_json::from_str::<f64>(&json!(x).to_string()).ok() != Some(x) {
                return x;
            }
        }
        panic!("every float reads back: the parsed fallback for floats is not needed any more");
    }

    #[test]
    fn regression_ft_1913_a_blob_that_does_not_read_back_stays_parsed() {
        let x = inexact_float();
        let mut deep = json!(1);
        for _ in 0..200 {
            deep = json!([deep]);
        }
        for v in [
            json!({"op": "apply", "n": x, "list": [x]}),
            json!({"op": "apply", "deep": deep}),
        ] {
            let r = JournalBlob::new(&v);
            assert_eq!(r.tree(), Some(&v));
            assert_eq!(r.parse(), v);
            assert_eq!(r.get("n"), v.get("n").cloned());
            assert_eq!(r.get("deep"), v.get("deep").cloned());
            assert_eq!(r.str("op").as_deref(), Some("apply"));
            assert!(r.has("op") && !r.has("missing"));
            assert_eq!(r.text_len(), v.to_string().len());
        }
        assert!(JournalBlob::new(&json!({"n": 1.5})).tree().is_none());
    }
}

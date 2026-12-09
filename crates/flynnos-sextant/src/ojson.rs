//! Ordered JSON writer (spec section 3.2, C-7).
//!
//! `serde_json` has no `preserve_order` in this workspace, so a `Map` is
//! always key-sorted. The brief text mirror needs its top-level keys in a
//! fixed order (stable block first, for the cache prefix), so this writer
//! emits the top-level object itself and delegates every value to
//! `serde_json::to_string`.

use serde_json::{Map, Value};

/// An object whose keys are written in insertion order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ordered {
    entries: Vec<(String, Value)>,
}

impl Ordered {
    pub fn new() -> Self {
        Ordered::default()
    }

    /// Append `key`; if the key is already present its value is replaced in
    /// place (position kept), so a key can never be written twice.
    pub fn push(&mut self, key: impl Into<String>, value: Value) -> &mut Self {
        let key = key.into();
        if let Some(e) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            e.1 = value;
        } else {
            self.entries.push((key, value));
        }
        self
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let i = self.entries.iter().position(|(k, _)| k == key)?;
        Some(self.entries.remove(i).1)
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(k, _)| k.as_str())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Compact JSON text, top-level keys in insertion order.
    pub fn to_text(&self) -> String {
        let mut out = String::from("{");
        for (i, (k, v)) in self.entries.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&json_string(k));
            out.push(':');
            out.push_str(&serde_json::to_string(v).unwrap_or_else(|_| "null".into()));
        }
        out.push('}');
        out
    }

    /// The same data as a (sorted) `Map`, for `structured_content`.
    pub fn to_map(&self) -> Map<String, Value> {
        self.entries.iter().cloned().collect()
    }

    pub fn into_value(self) -> Value {
        Value::Object(self.entries.into_iter().collect())
    }
}

fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

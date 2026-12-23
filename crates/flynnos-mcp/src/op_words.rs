//! Words a plan takes for the ones a schema has, rewritten before the planner
//! reads the ops: `medium` for the priority or severity `normal` (FT-1642),
//! as status words are mapped, and `tag` in a `where` filter for `tags`
//! (FT-1652).

use serde_json::{Value, json};

/// The ops with those words rewritten.
pub(crate) struct Worded {
    pub ops: Value,
    /// per mapped word: the op's index and the note its preview row shows
    pub mapped: Vec<(usize, String)>,
}

/// `None` when no op uses such a word.
pub(crate) fn read(ops: &Value) -> Option<Worded> {
    let mut out = ops.clone();
    let mut mapped = Vec::new();
    let mut changed = false;
    for (i, op) in out.as_array_mut()?.iter_mut().enumerate() {
        changed |= one(i, op, &mut mapped);
        if let Some(t) = op.get_mut("template") {
            changed |= one(i, t, &mut mapped);
        }
    }
    changed.then_some(Worded { ops: out, mapped })
}

fn one(i: usize, op: &mut Value, mapped: &mut Vec<(usize, String)>) -> bool {
    let before = mapped.len();
    for at in [None, Some("fields"), Some("set")] {
        let target = match at {
            None => Some(&mut *op),
            Some(k) => op.get_mut(k),
        };
        let Some(o) = target.and_then(Value::as_object_mut) else {
            continue;
        };
        for field in ["priority", "severity"] {
            if let Some(v) = o.get_mut(field)
                && v.as_str()
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case("medium"))
            {
                *v = json!("normal");
                mapped.push((i, format!("{field} medium → normal")));
            }
        }
    }
    let mut changed = mapped.len() > before;
    if let Some(f) = op
        .pointer_mut("/where/filter")
        .and_then(Value::as_object_mut)
        && !f.contains_key("tags")
        && let Some(t) = f.remove("tag")
    {
        f.insert("tags".into(), t);
        changed = true;
    }
    changed
}

/// Say each mapping on the preview rows of its op (`at` is `/ops/<i>`).
pub(crate) fn note(rows: &mut [Value], mapped: &[(usize, String)]) {
    for (i, word) in mapped {
        let at = format!("/ops/{i}");
        for row in rows.iter_mut() {
            let Some(a) = row["at"].as_str() else {
                continue;
            };
            if a != at && !a.starts_with(&format!("{at}/")) {
                continue;
            }
            match row["mapped"].as_array_mut() {
                Some(m) => m.push(json!(word)),
                None => row["mapped"] = json!([word]),
            }
        }
    }
}

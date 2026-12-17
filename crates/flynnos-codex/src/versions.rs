//! Every version of an article, kept in the item's own history: who, when,
//! what, a diff between any two, and the update that rolls back. A rollback
//! is a new version (history is never erased).

use flynnos_items::model::{Event, FieldMap, ItemState, View};
use serde_json::{Value, json};

/// The history rows, oldest first: one per change that touched fields.
pub fn list(view: &View, it: &ItemState) -> Value {
    let mut rows = Vec::new();
    for h in &it.history {
        let fields: Vec<String> = match &h.ev {
            Event::Created { fields, .. } => fields.keys().cloned().collect(),
            Event::Patched { set, unset, .. } => set.keys().chain(unset.iter()).cloned().collect(),
            Event::Tagged { .. } => vec!["tags".into()],
            Event::KindChanged { .. } => vec!["kind".into()],
            _ => continue,
        };
        let mut j = json!({"v": format!("v:{}", h.version), "at": h.meta.t, "by": h.meta.agent,
            "what": h.ev.name(), "fields": fields});
        // one shape everywhere: `reasons`, a list, left out when empty
        let reasons = view
            .journal
            .get(&h.meta.rc)
            .map(|j| flynnos_items::store::reasons_of(&j.blob, it.id))
            .unwrap_or_default();
        if !reasons.is_empty() {
            j["reasons"] = json!(reasons);
        }
        rows.push(j);
    }
    json!({"id": flynnos_items::ids::display(it.id), "current": it.version, "versions": rows})
}

/// The fields as they stood at version `v`: later changes undone, newest first.
pub fn fields_at(it: &ItemState, v: u32) -> Option<FieldMap> {
    if v == 0 || v > it.version {
        return None;
    }
    let mut f = it.fields.clone();
    for h in it.history.iter().rev().filter(|h| h.version > v) {
        match &h.ev {
            Event::Patched { set, unset, before } => {
                for k in set.keys().chain(unset.iter()) {
                    match before.get(k) {
                        Some(b) => {
                            f.insert(k.clone(), b.clone());
                        }
                        None => {
                            f.remove(k);
                        }
                    }
                }
            }
            Event::Tagged { add, remove } => {
                let mut t: Vec<Value> = f
                    .get("tags")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                t.retain(|x| !x.as_str().is_some_and(|s| add.iter().any(|a| a == s)));
                for r in remove {
                    t.push(Value::String(r.clone()));
                }
                if t.is_empty() {
                    f.remove("tags");
                } else {
                    f.insert("tags".into(), Value::Array(t));
                }
            }
            _ => {}
        }
    }
    Some(f)
}

/// A line diff of two texts, unified style with two lines of context.
pub fn line_diff(a: &str, b: &str) -> String {
    let (x, y): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    if x.len() * y.len() > 4_000_000 {
        return "(too large to diff line by line)".into();
    }
    let n = y.len();
    let mut l = vec![vec![0u32; n + 1]; x.len() + 1];
    for i in (0..x.len()).rev() {
        for j in (0..n).rev() {
            l[i][j] = if x[i] == y[j] {
                l[i + 1][j + 1] + 1
            } else {
                l[i + 1][j].max(l[i][j + 1])
            };
        }
    }
    let mut ops: Vec<(char, &str)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < x.len() && j < n {
        if x[i] == y[j] {
            ops.push((' ', x[i]));
            i += 1;
            j += 1;
        } else if l[i + 1][j] >= l[i][j + 1] {
            ops.push(('-', x[i]));
            i += 1;
        } else {
            ops.push(('+', y[j]));
            j += 1;
        }
    }
    ops.extend(x[i..].iter().map(|s| ('-', *s)));
    ops.extend(y[j..].iter().map(|s| ('+', *s)));
    let keep: Vec<bool> = (0..ops.len())
        .map(|k| {
            let lo = k.saturating_sub(2);
            let hi = (k + 2).min(ops.len().saturating_sub(1));
            ops[lo..=hi].iter().any(|o| o.0 != ' ')
        })
        .collect();
    let mut out = String::new();
    for (k, (c, s)) in ops.iter().enumerate() {
        if keep[k] {
            out.push(*c);
            out.push_str(s);
            out.push('\n');
        }
    }
    out
}

/// What changed from version `a` to `b`, field by field.
pub fn diff(it: &ItemState, a: u32, b: u32) -> Option<Value> {
    let (fa, fb) = (fields_at(it, a)?, fields_at(it, b)?);
    let mut keys: Vec<&String> = fa.keys().chain(fb.keys()).collect();
    keys.sort();
    keys.dedup();
    let mut changes = Vec::new();
    for k in keys {
        let (x, y) = (fa.get(k), fb.get(k));
        if x == y {
            continue;
        }
        let mut c = json!({"field": k});
        match (x.and_then(Value::as_str), y.and_then(Value::as_str)) {
            (xs, ys) if xs.is_some() || ys.is_some() => {
                c["diff"] = json!(line_diff(xs.unwrap_or(""), ys.unwrap_or("")));
            }
            _ => {
                c["from"] = x.cloned().unwrap_or(Value::Null);
                c["to"] = y.cloned().unwrap_or(Value::Null);
            }
        }
        changes.push(c);
    }
    Some(json!({"id": flynnos_items::ids::display(it.id), "from": a, "to": b, "changes": changes}))
}

/// Fields a rollback never touches.
pub const KEEP_ON_ROLLBACK: &[&str] = &["reviewed"];

/// The `update` that makes the article read as it did at version `to`.
pub fn rollback_update(it: &ItemState, to: u32, expected: &str) -> Option<Value> {
    let old = fields_at(it, to)?;
    let mut set = FieldMap::new();
    let mut unset = Vec::new();
    // Flynn's review receipt is not part of what the page says: a rollback
    // leaves it alone (only he writes it, CDX-015), and the rollback, a new
    // version, is judged like any other change
    let kept = |k: &str| KEEP_ON_ROLLBACK.contains(&k);
    for (k, v) in &old {
        if !kept(k) && it.fields.get(k) != Some(v) {
            set.insert(k.clone(), v.clone());
        }
    }
    for k in it.fields.keys() {
        if !kept(k) && !old.contains_key(k) {
            unset.push(k.clone());
        }
    }
    if set.is_empty() && unset.is_empty() {
        return None;
    }
    let mut op = json!({"op": "update", "id": flynnos_items::ids::display(it.id),
        "expected_version": expected, "set": set});
    if !unset.is_empty() {
        op["unset"] = json!(unset);
    }
    Some(op)
}

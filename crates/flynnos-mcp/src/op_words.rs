//! A word a plan's `where` takes for the one a schema has, rewritten before
//! the planner reads the ops: `tag` in a filter for `tags` (FT-1652). Words
//! in field values are the planner's own (`common_words`).

use serde_json::Value;

/// The ops with `tag` rewritten; `None` when no `where` uses it.
pub(crate) fn read(ops: &Value) -> Option<Value> {
    let mut out = ops.clone();
    let mut changed = false;
    for op in out.as_array_mut()? {
        changed |= one(op);
        if let Some(t) = op.get_mut("template") {
            changed |= one(t);
        }
    }
    changed.then_some(out)
}

fn one(op: &mut Value) -> bool {
    if let Some(f) = op
        .pointer_mut("/where/filter")
        .and_then(Value::as_object_mut)
        && !f.contains_key("tags")
        && let Some(t) = f.remove("tag")
    {
        f.insert("tags".into(), t);
        return true;
    }
    false
}

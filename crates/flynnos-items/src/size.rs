//! How many ledger records a planned batch writes, checked at plan time
//! (FT-1503). An op is not one record: a close that also sets the status
//! writes two, and a note on it is a third.

use crate::model::View;
use crate::plan::{Effect, Planned};
use crate::schema::{Problem, Schema};
use serde_json::{Value, json};

/// The most records one batch holds, its journal record included
/// (`disc::Ctx::steps` counts them in a `u8`).
pub const MAX_BATCH_RECORDS: usize = u8::MAX as usize;
/// The most records a plan's ops and comments may write: the batch less its
/// journal record.
pub const MAX_PLAN_RECORDS: usize = MAX_BATCH_RECORDS - 1;

/// The most records one effect writes (a link that is already there writes
/// none).
fn at_most(e: &Effect) -> usize {
    match e {
        Effect::Create { links, .. } => 1 + links.len(),
        _ => 1,
    }
}

/// Refuse a plan that would not fit in one batch together with `comments`
/// comments, with the count, the limit and a split that fits. `ops` are the
/// ops as they were sent to the planner.
pub fn check(
    schema: &dyn Schema,
    view: &View,
    planned: &Planned,
    comments: usize,
    ops: &Value,
) -> Result<(), Problem> {
    let most: usize = planned.effects.iter().map(at_most).sum();
    if most + comments <= MAX_PLAN_RECORDS {
        return Ok(());
    }
    // close to the limit: count what the commit would really write
    let records = crate::rec::resolve(schema, view, planned)
        .and_then(|r| crate::rec::events_for(view, &schema.link_table(), &r.recs))
        .map_or(most, |evs| evs.len());
    let got = records + comments;
    if got <= MAX_PLAN_RECORDS {
        return Ok(());
    }
    let mut per_op = vec![0usize; planned.ops.len()];
    for (e, op) in planned.effects.iter().zip(&planned.effect_op) {
        if let Some(n) = per_op.get_mut(*op) {
            *n += at_most(e);
        }
    }
    // any this many ops fit, each with a note when the plan has comments
    let heaviest = per_op.iter().max().copied().unwrap_or(0) + usize::from(comments > 0);
    let fit = MAX_PLAN_RECORDS / heaviest.max(1);
    let mut extra = json!({
        "limit": MAX_PLAN_RECORDS, "got": got, "unit": "records", "ops_per_plan": fit,
    });
    let mut path = "/ops";
    let fix = if fit == 0 {
        "one op alone writes more than a plan holds: unlink some of its links in plans of their own first".to_owned()
    } else {
        let plans = planned
            .ops
            .len()
            .div_ceil(fit)
            .max(got.div_ceil(MAX_PLAN_RECORDS));
        match lone_where(planned, ops) {
            Some((w, ids)) => {
                path = "/ops/0/where";
                let split = split_where(w, &ids, fit);
                let n = split.len();
                extra["split"] = Value::Array(split);
                format!(
                    "send the same op once per where in split, one plan each ({n} plans): each where names its ids, at most {fit}"
                )
            }
            None => format!("split it into {plans} plans or more, at most {fit} ops (items) each"),
        }
    };
    Err(Problem::new(
        path,
        "too_many",
        format!(
            "this plan would write {got} records; one plan writes at most {MAX_PLAN_RECORDS} (a close or reopen that also sets the status is two, a note or a link one more)"
        ),
    )
    .fix(fix)
    .extra(extra))
}

/// The `where` of a plan that is one `where` op, and the ids it picked.
fn lone_where<'a>(planned: &Planned, ops: &'a Value) -> Option<(&'a Value, Vec<String>)> {
    let [op] = ops.as_array()?.as_slice() else {
        return None;
    };
    let w = op.get("where")?;
    let bound = planned.ops.first()?.bound.as_ref()?;
    let ids = bound.picked.iter().map(|(id, _)| crate::ids::display(*id));
    Some((w, ids.collect()))
}

/// The same `where` once per `size` ids, each naming its ids (FT-972).
pub(crate) fn split_where(w: &Value, ids: &[String], size: usize) -> Vec<Value> {
    ids.chunks(size.max(1))
        .map(|c| {
            let mut w = w.as_object().cloned().unwrap_or_default();
            // the ids are the exact selection: a filter on id beside them is
            // refused, so it goes
            if let Some(Value::Object(f)) = w.get_mut("filter") {
                f.remove("id");
            }
            w.insert("ids".into(), json!(c));
            Value::Object(w)
        })
        .collect()
}

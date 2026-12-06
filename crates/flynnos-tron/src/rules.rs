//! How TRON runs CLU, the rules layer (kernel spec §3.3).
//!
//! - **At plan** ([`crate::Tron::plan`]): the batch is resolved over the live
//!   state and judged; a new violation of an `Enforce` rule refuses the plan
//!   with every violation listed, each at the last step that touched its
//!   item; `Shadow` rules add warnings.
//! - **Under the writer lock** ([`crate::Tron::apply`]): the same rules run
//!   again on the state the commit is about to change, and the verdicts go
//!   through [`crate::core::decide`]. A concurrent writer that made the batch
//!   break a rule since the plan (a merge-safe change, which passes the
//!   version check) gets the rule's code, never `conflict`.
//! - Every write's engine record names the writer's role, so a later batch
//!   can tell a field the owner set (`KR-001`, F-015 #5). K-3 replaces this
//!   with per-field provenance labels.

use crate::core::{self, Decision};
use crate::principal::Principal;
use clu::{Batch, Gate, Judgement, RuleSet, Step};
use flynnos_items::model::{Meta, View};
use flynnos_items::plan::{Op, Planned};
use flynnos_items::rec::WriteRec;
use flynnos_items::schema::Schema;
use flynnos_items::store::Failure;
use serde_json::json;
use std::collections::BTreeMap;

/// The top-level op index of a step pointer (`/ops/3` and `/ops/3/values/1`
/// are both op 3).
fn top_op(src: &str) -> Option<usize> {
    src.strip_prefix("/ops/")?.split('/').next()?.parse().ok()
}

/// One CLU step per write record of `planned`: the op's pointer, where it
/// keeps fields, and the reason its request op gave.
pub(crate) fn steps_of(planned: &Planned, reasons: &BTreeMap<usize, String>) -> Vec<Step> {
    (0..planned.effects.len())
        .map(|i| {
            let op = planned.effect_op.get(i).and_then(|n| planned.ops.get(*n));
            let Some(op) = op else {
                return Step::default();
            };
            Step {
                at: op.src.clone(),
                fields: match op.op {
                    Op::Update { .. } => Some("set"),
                    Op::Create { .. } => Some("fields"),
                    _ => None,
                },
                reason: top_op(&op.src).and_then(|n| reasons.get(&n).cloned()),
            }
        })
        .collect()
}

/// The meta the batch's events would carry, for the after state.
fn meta(view: &View, who: &Principal, now: i64) -> Meta {
    Meta {
        rc: view.next_jn,
        t: now,
        agent: who.agent().to_owned(),
        session: who.session().to_owned(),
    }
}

/// Judge `recs` (a resolved batch) over `view`.
pub(crate) fn judge(
    rules: &RuleSet,
    schema: &dyn Schema,
    view: &View,
    recs: &[WriteRec],
    steps: &[Step],
    who: &Principal,
    now: i64,
) -> Result<Judgement, String> {
    let table = schema.link_table();
    let m = meta(view, who, now);
    let j = rules.judge(&Batch {
        before: view,
        recs,
        steps,
        role: who.role(),
        now,
        table: &table,
        meta: &m,
    })?;
    // a rule that panics is a bug in its pack: say so in the service log
    for p in &j.panics {
        eprintln!("{}", p.log_line());
    }
    Ok(j)
}

/// The commit-time check: judge under the lock and let
/// [`core::decide`] rule on the verdicts. `Err` appends nothing.
#[allow(clippy::too_many_arguments)]
pub(crate) fn under_lock(
    rules: &RuleSet,
    schema: &dyn Schema,
    view: &View,
    live: &Planned,
    recs: &[WriteRec],
    reasons: &BTreeMap<usize, String>,
    who: &Principal,
    now: i64,
) -> Result<(), Failure> {
    let steps = steps_of(live, reasons);
    let j = judge(rules, schema, view, recs, &steps, who, now).map_err(|m| Failure {
        code: "internal_error",
        message: format!("{m}; nothing was written"),
        ..Default::default()
    })?;
    let gate = Gate::for_batch(who.role(), false);
    let verdicts: Vec<core::Verdict> = j
        .verdicts()
        .into_iter()
        .map(|v| core::Verdict {
            before: v.before,
            after: v.after,
        })
        .collect();
    let b = core::Batch {
        key: core::KeyState::Fresh,
        fences: &[],
        reads: &[],
        cycle: false,
        verdicts: &verdicts,
        rights: gate == Gate::Rights,
    };
    match core::decide(&b) {
        Decision::Refuse(core::Refusal::Rule(_)) => Err(refusal(&j, gate)),
        _ => Ok(()),
    }
}

/// A rules refusal as a store failure: the first rule's code leads, every
/// violation is a problem, `details.rules` lists the rule ids.
pub(crate) fn refusal(j: &Judgement, gate: Gate) -> Failure {
    let problems = j.problems(gate);
    let ids: Vec<&str> = j.refusals(gate).iter().map(|f| f.rule).collect();
    let code = problems.first().map(|p| p.code).unwrap_or("illegal_state");
    let message = match problems.as_slice() {
        [one] => format!("{}; nothing was written", one.message),
        many => format!(
            "{} rule violations ({}); nothing was written",
            many.len(),
            ids.join(", ")
        ),
    };
    Failure {
        code,
        message,
        problems,
        details: json!({"rules": ids, "legal_next": ["plan"]}),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn top_op_reads_the_request_index() {
        assert_eq!(super::top_op("/ops/3"), Some(3));
        assert_eq!(super::top_op("/ops/1/values/2"), Some(1));
        assert_eq!(super::top_op(""), None);
    }
}

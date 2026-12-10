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

/// A write that adds the hand-off tag ([`flynnos_items::HANDOFF_TAG`]) from
/// anyone but a signed-in Portal person or the owner. The tag is what makes a
/// note show in the brief as Flynn's words, so an agent must not be able to
/// plant one. This reads the planned effects, so it holds after `for_each`,
/// `where` and `undo` have expanded, and for every way a tag can arrive: a
/// create or capture, an update or kind change that sets `tags`, a `tag` op.
/// Both write paths (the interim one and the MWS domain) call it.
pub(crate) fn handoff_tag_problems(
    who: &Principal,
    planned: &Planned,
) -> Vec<flynnos_items::schema::Problem> {
    use crate::principal::{Channel, Role};
    use flynnos_items::plan::Effect;
    use flynnos_items::schema::{FieldMap, Problem};
    let portal = who.role() == Role::Human && who.channel() == Channel::Web;
    if portal || who.role() == Role::Owner {
        return Vec::new();
    }
    let has = |m: &FieldMap| {
        m.get("tags")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|a| {
                a.iter()
                    .any(|t| t.as_str() == Some(flynnos_items::HANDOFF_TAG))
            })
    };
    let mut out = Vec::new();
    for (i, e) in planned.effects.iter().enumerate() {
        let (bad, fix) = match e {
            Effect::Create { fields, .. } => {
                (has(fields), "use another tag, or comment on the item")
            }
            Effect::Patch { set, .. } | Effect::KindChange { set, .. } => (
                has(set),
                "use tag/untag for tag changes; the handoff tag itself is the Portal's",
            ),
            Effect::Tag { add, .. } => (
                add.iter().any(|t| t == flynnos_items::HANDOFF_TAG),
                "use another tag, or comment on the item",
            ),
            _ => (false, ""),
        };
        if bad {
            let at = planned
                .effect_op
                .get(i)
                .and_then(|n| planned.ops.get(*n))
                .map_or_else(String::new, |o| o.src.clone());
            out.push(
                Problem::new(
                    at,
                    "not_permitted",
                    format!(
                        "the tag {} is added only from the Portal (it marks Flynn's own hand-off notes); this caller is {} on {}",
                        flynnos_items::HANDOFF_TAG,
                        who.role().as_str(),
                        who.channel().as_str()
                    ),
                )
                .fix(fix),
            );
        }
    }
    out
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

    fn planned_with(effects: Vec<flynnos_items::plan::Effect>) -> flynnos_items::plan::Planned {
        flynnos_items::plan::Planned {
            ops: Vec::new(),
            reads: Default::default(),
            effects,
            preview: Vec::new(),
            warnings: Vec::new(),
            counts: Default::default(),
            digest: String::new(),
            handles: Default::default(),
            created_kinds: Vec::new(),
            would_assign: Vec::new(),
            effect_op: Vec::new(),
            replanned: Vec::new(),
            owner: false,
        }
    }

    /// The check both write paths (interim `judge_plan` and the MWS domain's
    /// `validate_batch`) call: the tag comes only from a Portal person.
    #[test]
    fn the_handoff_tag_is_a_portal_persons_alone() {
        use crate::principal::Principal;
        use flynnos_items::plan::Effect;
        let tags = |t: &str| {
            let mut m = flynnos_items::schema::FieldMap::new();
            m.insert("tags".into(), serde_json::json!([t]));
            m
        };
        let bad = |t: &str| {
            planned_with(vec![
                Effect::Create {
                    idx: 0,
                    kind: "idea".into(),
                    fields: tags(t),
                    parent: None,
                    links: Vec::new(),
                },
                Effect::Patch {
                    id: 1,
                    set: tags(t),
                    unset: Vec::new(),
                },
                Effect::Tag {
                    id: 1,
                    add: vec![t.into()],
                    remove: Vec::new(),
                },
            ])
        };
        let p = bad(flynnos_items::HANDOFF_TAG);
        for who in [
            Principal::mcp("claude", "s"),
            Principal::human("flynn", "s"),
            Principal::cli("x", "s"),
            Principal::connector("conn:x", "s"),
            Principal::web("a", "s"),
        ] {
            let ps = super::handoff_tag_problems(&who, &p);
            assert_eq!(ps.len(), 3, "{:?}", who.role());
            assert!(ps.iter().all(|x| x.code == "not_permitted"));
            // an update's refusal points at tag/untag
            assert!(ps[1].fix.as_deref().unwrap().contains("tag/untag"));
        }
        assert!(super::handoff_tag_problems(&Principal::web_human("flynn", "s"), &p).is_empty());
        // any other tag is nobody's business here
        assert!(super::handoff_tag_problems(&Principal::mcp("a", "s"), &bad("garage")).is_empty());
    }
}

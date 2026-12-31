//! Advice on a plan (lane 5A; one file per part): what the ledger knows about
//! this exact write. It never refuses and never changes a write.
//!
//! It runs in **shadow** ([`MODE`]): the block is computed, its shape goes to
//! the journal, and the plan's answer stays as it was. Lane 5E decides
//! whether to show it.
//!
//! A part returns a list or an object, or `None`. It reads the `View` it is
//! given and never the store, whose lock is already held. An entry that names
//! an item or a record names it under `id`.
//!
//! The journal line names the parts that spoke and the rules, nothing else.

mod changed;
mod cites;
mod dead_ends;
mod holders;
mod risk;
mod rules;
mod unticked;

use crate::budget::estimate_tokens;
use crate::core::{Core, Ident};
use crate::journal::{Kind, Note};
use crate::scope::{Scope, scope_of};
use flynnos_items::model::View;
use flynnos_items::plan::{MAX_OPS, parse_id, subst_template};
use flynnos_sextant::{Session, Shown};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Whether the agent is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Computed and logged; the answer is left alone.
    Shadow,
    /// The block is added to the plan's answer as `advice`.
    On,
}

/// The switch. It stays off until the owner has seen the shadow cases.
pub const MODE: Mode = Mode::Shadow;

/// The most a block may cost, by the estimate of [`crate::budget`].
pub const CAP_TOKENS: u64 = 300;

/// The list parts, the first to lose entries first. `risk` is not one: it is
/// four short answers and is kept.
const CUT_ORDER: [&str; 6] = [
    "cites",
    "dead_ends",
    "rules",
    "unticked",
    "changed",
    "held_by",
];

/// One planned op, a `for_each` already spread out.
pub struct Op {
    /// The op's name.
    pub op: String,
    /// The items that exist already which it writes: its `id`, or every
    /// target of the plan for a `where`. Empty for a create.
    pub items: Vec<u64>,
    /// The op as sent.
    pub raw: Value,
}

/// What every part is given. `v` is borrowed under the store lock: a part
/// must not read the store again.
pub struct AdviceCx<'a> {
    pub v: &'a View,
    pub now: i64,
    pub who: &'a Ident,
    /// The caller's session, when the call has one.
    pub session: Option<&'a Session>,
    /// The ops planned.
    pub ops: &'a Value,
    /// The items the plan reads and writes.
    pub targets: &'a [u64],
    /// Empty without a session.
    pub scope: &'a Scope,
}

/// What the session has been shown; empty without one.
fn shown<S: disc::Store>(core: &Core<S>, session: Option<&Session>) -> BTreeMap<u64, Shown>
where
    S::Error: std::fmt::Debug,
{
    core.sextant
        .as_ref()
        .zip(session)
        .map(|(sx, s)| sx.shown(&s.id))
        .unwrap_or_default()
}

/// The ops of the plan, one by one.
fn planned<S: disc::Store>(core: &Core<S>, cx: &AdviceCx<'_>) -> Vec<Op>
where
    S::Error: std::fmt::Debug,
{
    let schema = core.store.schema();
    let mut raw = Vec::new();
    for o in cx.ops.as_array().into_iter().flatten() {
        if o["op"] != "for_each" {
            raw.push(o.clone());
            continue;
        }
        let values = o["values"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        for n in 0..values.len().min(MAX_OPS) {
            if let Ok(copy) = subst_template(&o["template"], values, n) {
                raw.push(copy);
            }
        }
    }
    raw.into_iter()
        .map(|o| {
            let items = match o["id"].as_str() {
                Some(id) => parse_id(&**schema, id).ok().into_iter().collect(),
                None if o.get("where").is_some() => cx.targets.to_vec(),
                None => Vec::new(),
            };
            Op {
                op: o["op"].as_str().unwrap_or_default().to_owned(),
                items,
                raw: o,
            }
        })
        .collect()
}

/// The parts that have something to say, by their key in the advice block.
fn gather<S: disc::Store>(core: &Core<S>, cx: &AdviceCx<'_>) -> Map<String, Value>
where
    S::Error: std::fmt::Debug,
{
    [
        ("rules", rules::part(core, cx)),
        ("changed", changed::part(core, cx)),
        ("held_by", holders::part(core, cx)),
        ("unticked", unticked::part(core, cx)),
        ("dead_ends", dead_ends::part(core, cx)),
        ("risk", risk::part(core, cx)),
        ("cites", cites::part(core, cx)),
    ]
    .into_iter()
    .filter_map(|(k, v)| {
        let v = v?;
        let empty = v.is_null()
            || v.as_array().is_some_and(Vec::is_empty)
            || v.as_object().is_some_and(Map::is_empty);
        (!empty).then(|| (k.to_owned(), v))
    })
    .collect()
}

fn cost(block: &Map<String, Value>) -> u64 {
    estimate_tokens(&Value::Object(block.clone()).to_string())
}

/// Cut `block` to [`CAP_TOKENS`]: the longest list loses its last entry, one
/// at a time; once every list is down to one, whole parts go.
fn cap(block: &mut Map<String, Value>) {
    while cost(block) > CAP_TOKENS {
        let len = |k: &str| block.get(k).and_then(Value::as_array).map_or(0, Vec::len);
        // of equally long lists, the first in the cut order
        let longest = CUT_ORDER
            .iter()
            .rev()
            .copied()
            .max_by_key(|k| len(k))
            .filter(|k| len(k) > 1);
        match longest.and_then(|k| block.get(k)?.as_array().map(|a| (k, a.len()))) {
            Some((k, n)) => {
                if let Some(list) = block.get_mut(k).and_then(Value::as_array_mut) {
                    list.truncate(n - 1);
                }
            }
            None => match CUT_ORDER.iter().find(|k| block.contains_key(**k)) {
                Some(k) => {
                    block.remove(*k);
                }
                // only `risk` is left and it alone is over: send nothing
                None => block.clear(),
            },
        }
    }
}

/// The capped block for one plan, with the session it was built for.
fn compute<S: disc::Store>(
    core: &Core<S>,
    who: &Ident,
    session: Option<&str>,
    ops: &Value,
    targets: &[u64],
) -> (Map<String, Value>, Option<Session>, i64)
where
    S::Error: std::fmt::Debug,
{
    let sx = core.sextant.as_ref();
    let session = sx.zip(session).and_then(|(sx, id)| sx.session(id));
    let shown = shown(core, session.as_ref());
    let (block, now) = core.store.read(|v, now| {
        let scope = session
            .as_ref()
            .map_or_else(Scope::default, |s| scope_of(v, now, s, &shown));
        let cx = AdviceCx {
            v,
            now,
            who,
            session: session.as_ref(),
            ops,
            targets,
            scope: &scope,
        };
        let mut block = gather(core, &cx);
        cap(&mut block);
        (block, now)
    });
    (block, session, now)
}

/// The block a plan of `ops` over `targets` gets, shown or not. `None`: there
/// is nothing to say.
pub fn block<S: disc::Store>(
    core: &Core<S>,
    who: &Ident,
    session: Option<&str>,
    ops: &Value,
    targets: &[u64],
) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let (block, ..) = compute(core, who, session, ops, targets);
    (!block.is_empty()).then_some(Value::Object(block))
}

/// The only place the block reaches an answer.
fn deliver(mode: Mode, block: Map<String, Value>, answer: &mut Value) {
    if mode == Mode::On && !block.is_empty() {
        answer["advice"] = Value::Object(block);
    }
}

/// The line's result code: the parts that spoke, in the journal's alphabet and
/// short enough for it.
fn code_of(block: &Map<String, Value>) -> String {
    let short = |k: &str| {
        match k {
            "held_by" => "held",
            "dead_ends" => "dead",
            k => k,
        }
        .to_owned()
    };
    block.keys().map(|k| short(k)).collect::<Vec<_>>().join("_")
}

/// After a good plan of item ops, before the gate. The journal gets the shape
/// of what there was to say: the parts and the rule ids, never a word of the
/// ops.
pub(crate) fn for_plan<S: disc::Store>(
    core: &Core<S>,
    who: &Ident,
    session: Option<&str>,
    ops: &Value,
    targets: &[u64],
    answer: &mut Value,
) where
    S::Error: std::fmt::Debug,
{
    let started = std::time::Instant::now();
    let (block, session, now) = compute(core, who, session, ops, targets);
    if block.is_empty() {
        return;
    }
    let ids = block
        .get("rules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| r["id"].as_str().map(str::to_owned))
        .collect();
    core.journal.note(Note {
        t: now,
        s: session.as_ref().map(|s| s.id.clone()),
        w: session
            .as_ref()
            .and_then(|s| s.work)
            .map(|n| format!("CP-{n}")),
        tool: "plan".to_owned(),
        ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        code: Some(code_of(&block)),
        ids,
        kind: Kind::Advice,
    });
    deliver(MODE, block, answer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn the_switch_is_off_and_shadow_leaves_the_answer_alone() {
        assert_eq!(MODE, Mode::Shadow);
        let block = map(json!({"rules":[{"id":"RL-1","line":"x"}]}));
        let mut answer = json!({"plan_id":"pl-1"});
        deliver(Mode::Shadow, block.clone(), &mut answer);
        assert_eq!(answer, json!({"plan_id":"pl-1"}));
        deliver(Mode::On, Map::new(), &mut answer);
        assert_eq!(answer, json!({"plan_id":"pl-1"}));
        deliver(Mode::On, block.clone(), &mut answer);
        assert_eq!(answer["advice"], Value::Object(block));
    }

    #[test]
    fn the_code_of_every_part_fits_the_journal() {
        let all: Map<String, Value> = CUT_ORDER
            .iter()
            .chain(&["risk"])
            .map(|k| ((*k).to_owned(), json!(1)))
            .collect();
        let code = code_of(&all);
        assert!(code.len() <= 48, "{code}");
        assert!(code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
    }

    #[test]
    fn a_long_block_is_cut_and_risk_is_kept() {
        let rows: Vec<Value> = (0..40)
            .map(|i| json!({"id":format!("FT-{i}"),"line":"made-up words ".repeat(3)}))
            .collect();
        let mut block = map(json!({"rules":rows,"held_by":rows,
            "risk":{"read_current":false,"way_back":true}}));
        cap(&mut block);
        assert!(cost(&block) <= CAP_TOKENS, "{}", cost(&block));
        assert!(block.contains_key("risk"));
        assert!(!block["held_by"].as_array().unwrap().is_empty());
    }
}

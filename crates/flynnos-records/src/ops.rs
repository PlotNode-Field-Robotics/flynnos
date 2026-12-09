//! The records' plugin ops (Stage 3 WP-B). Each turns into the one core
//! `update` it stands for, which then runs through the same planner, CLU
//! rules and single commit as any other op: the plugin never writes, and the
//! rules in [`crate::rules`] hold even when an op is skipped and the same
//! fields are set by a plain `update`.
//!
//! - `confirm {id, note?}` (owner only): a proposed rule or instruction
//!   becomes `live` (or `confirmed` when it goes live at the switch) and gets
//!   the hash of its content;
//! - `retire {id, by}` (owner only): `retired`, naming the decision;
//! - `switch_live {id}` with a `reason`: a confirmed `on_switch` record goes
//!   live; the owner already said yes, so no owner is needed;
//! - `count_prevented {id}`: a rule stopped a mistake; bumps `prevented`;
//! - `accept_handoff {id}`: the session taking a handoff;
//! - `close_loop {id, note?}`: an open loop is done.

use crate::kinds::{HANDOFF, INSTRUCTION, OPEN_LOOP, RULE};
use crate::rules::content_hash;
use flynnos_items::ids::display;
use flynnos_items::model::ItemState;
use flynnos_items::schema::Problem;
use flynnos_tron::{OpCtx, OpSpec, Role};
use serde_json::{Map, Value, json};

fn bad(path: String, msg: impl Into<String>) -> Problem {
    Problem::new(path, "invalid_argument", msg)
}

fn only_keys(o: &Map<String, Value>, allowed: &[&str], path: &str) -> Vec<Problem> {
    o.keys()
        .filter(|k| !allowed.contains(&k.as_str()))
        .map(|k| {
            bad(format!("{path}/{k}"), format!("unknown property {k}"))
                .fix(format!("allowed: {}", allowed.join(", ")))
        })
        .collect()
}

/// The live item the op names, of one of `kinds`. A `$handle` of an item the
/// same batch creates is refused: the op reads the record as it stands.
fn target<'v>(
    ctx: &OpCtx<'v>,
    o: &Map<String, Value>,
    kinds: &[&str],
) -> Result<&'v ItemState, Vec<Problem>> {
    let path = ctx.path;
    let Some(id) = o.get("id").and_then(Value::as_str) else {
        return Err(vec![bad(format!("{path}/id"), "id is required (a string)")]);
    };
    if id.starts_with('$') {
        return Err(vec![
            bad(
                format!("{path}/id"),
                "this op reads the record as it stands; it cannot name one created in the same batch",
            )
            .fix("create it first, then send the op in the next plan"),
        ]);
    }
    let n = flynnos_items::plan::parse_id(ctx.schema, id)
        .map_err(|m| vec![bad(format!("{path}/id"), m)])?;
    ctx.view
        .items
        .get(&n)
        .filter(|it| !it.voided && kinds.contains(&it.kind.as_str()))
        .ok_or_else(|| {
            vec![
                Problem::new(
                    format!("{path}/id"),
                    "not_found",
                    format!("{id:?} is not a live {}", kinds.join(" or ")),
                )
                .fix("find {\"kinds\":[...]} lists them"),
            ]
        })
}

fn update(o: &Map<String, Value>, it: &ItemState, set: Value) -> Value {
    let v = o
        .get("expected_version")
        .cloned()
        .unwrap_or_else(|| json!(format!("v:{}", it.version)));
    json!({"op": "update", "id": display(it.id), "expected_version": v, "set": set})
}

fn text<'a>(it: &'a ItemState, f: &str) -> Option<&'a str> {
    it.fields.get(f).and_then(Value::as_str)
}

fn owner_only(ctx: &OpCtx<'_>, name: &str) -> Result<(), Vec<Problem>> {
    // the caps check already limits the op to the owner; this is the same
    // check again where the op is built
    if ctx.who.role() == Role::Owner {
        return Ok(());
    }
    Err(vec![
        Problem::new(
            format!("{}/op", ctx.path),
            "not_permitted",
            format!(
                "op {name} is for the owner; this caller is {}",
                ctx.who.role().as_str()
            ),
        )
        .fix("only the owner confirms or retires a rule; propose it and say so in a comment"),
    ])
}

fn note_arg(
    o: &Map<String, Value>,
    key: &str,
    max: usize,
    path: &str,
) -> Result<Option<String>, Vec<Problem>> {
    match o.get(key) {
        None => Ok(None),
        Some(Value::String(s)) if !s.trim().is_empty() && s.chars().count() <= max => {
            Ok(Some(s.clone()))
        }
        Some(_) => Err(vec![bad(
            format!("{path}/{key}"),
            format!("{key} is 1 to {max} characters"),
        )]),
    }
}

fn confirm(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    owner_only(ctx, "confirm")?;
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let mut errs = only_keys(&o, &["op", "id", "expected_version", "note"], path);
    let note = match note_arg(&o, "note", 500, path) {
        Ok(n) => n,
        Err(e) => {
            errs.extend(e);
            None
        }
    };
    if !errs.is_empty() {
        return Err(errs);
    }
    let it = target(ctx, &o, &[RULE, INSTRUCTION])?;
    let state = text(it, "state").unwrap_or("proposed");
    if state != "proposed" {
        return Err(vec![
            Problem::new(
                format!("{path}/id"),
                "illegal_state",
                format!(
                    "{} is {state}; only a proposed record is confirmed",
                    display(it.id)
                ),
            )
            .fix("to change a confirmed record, set it back to proposed, edit it, then confirm"),
        ]);
    }
    let Some(hash) = content_hash(&it.kind, &it.fields) else {
        return Err(vec![Problem::new(
            format!("{path}/id"),
            "illegal_state",
            "the record has no complete content to confirm",
        )]);
    };
    let to = if text(it, "goes_live") == Some("on_switch") {
        "confirmed"
    } else {
        "live"
    };
    let label = if text(it, "label") == Some("owner") {
        "owner"
    } else {
        "owner_confirmed"
    };
    let mut set = json!({"state": to, "confirmed_hash": hash, "label": label});
    if let Some(n) = note {
        set["confirm_note"] = json!(n);
    }
    Ok(update(&o, it, set))
}

/// A decision id as a record names it: `F-069`, `D-174`, `F-069.3`.
fn is_decision_ref(s: &str) -> bool {
    let Some((p, rest)) = s.split_once('-') else {
        return false;
    };
    let (num, part) = match rest.split_once('.') {
        Some((n, q)) => (n, Some(q)),
        None => (rest, None),
    };
    matches!(p, "F" | "D")
        && !num.is_empty()
        && num.bytes().all(|b| b.is_ascii_digit())
        && part.is_none_or(|q| !q.is_empty() && q.bytes().all(|b| b.is_ascii_digit()))
}

fn retire(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    owner_only(ctx, "retire")?;
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let mut errs = only_keys(&o, &["op", "id", "expected_version", "by"], path);
    let by = o.get("by").and_then(Value::as_str).unwrap_or("");
    if !is_decision_ref(by) || by.chars().count() > 40 {
        errs.push(
            bad(
                format!("{path}/by"),
                "by is the decision that retires it, like F-069 or F-069.3",
            )
            .fix("{\"op\":\"retire\",\"id\":\"RL-4\",\"by\":\"F-069.3\"}"),
        );
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let it = target(ctx, &o, &[RULE, INSTRUCTION])?;
    if text(it, "state") == Some("retired") {
        return Err(vec![Problem::new(
            format!("{path}/id"),
            "illegal_state",
            format!("{} is retired already", display(it.id)),
        )]);
    }
    Ok(update(
        &o,
        it,
        json!({"state": "retired", "retired_by": by}),
    ))
}

fn switch_live(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let errs = only_keys(&o, &["op", "id", "expected_version"], path);
    if !errs.is_empty() {
        return Err(errs);
    }
    if ctx.reason.is_none_or(|r| r.trim().is_empty()) {
        return Err(vec![
            bad(format!("{path}/reason"), "switching a record live says why")
                .fix("add \"reason\": \"the switch is done\""),
        ]);
    }
    let it = target(ctx, &o, &[RULE, INSTRUCTION])?;
    if text(it, "state") != Some("confirmed") || text(it, "goes_live") != Some("on_switch") {
        return Err(vec![
            Problem::new(
                format!("{path}/id"),
                "illegal_state",
                format!(
                    "{} is not a confirmed record waiting for the switch",
                    display(it.id)
                ),
            )
            .fix("only the owner's confirm makes a record live otherwise"),
        ]);
    }
    Ok(update(&o, it, json!({"state": "live"})))
}

fn count_prevented(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let errs = only_keys(&o, &["op", "id", "expected_version"], path);
    if !errs.is_empty() {
        return Err(errs);
    }
    let it = target(ctx, &o, &[RULE])?;
    let n = it
        .fields
        .get("prevented")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if n >= 1_000_000_000 {
        return Err(vec![Problem::new(
            format!("{path}/id"),
            "illegal_state",
            "the count is at its limit",
        )]);
    }
    Ok(update(&o, it, json!({"prevented": n + 1})))
}

fn accept_handoff(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let errs = only_keys(&o, &["op", "id", "expected_version"], path);
    if !errs.is_empty() {
        return Err(errs);
    }
    let it = target(ctx, &o, &[HANDOFF])?;
    let state = text(it, "state").unwrap_or("open");
    if state != "open" {
        return Err(vec![Problem::new(
            format!("{path}/id"),
            "illegal_state",
            format!(
                "{} is {state}; only an open handoff is accepted",
                display(it.id)
            ),
        )]);
    }
    let who = if ctx.who.session().is_empty() {
        ctx.who.agent()
    } else {
        ctx.who.session()
    };
    let who: String = who.chars().take(48).collect();
    Ok(update(
        &o,
        it,
        json!({"state": "accepted", "accepted_by": who}),
    ))
}

fn close_loop(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let mut errs = only_keys(&o, &["op", "id", "expected_version", "note"], path);
    let note = match note_arg(&o, "note", 300, path) {
        Ok(n) => n,
        Err(e) => {
            errs.extend(e);
            None
        }
    };
    if !errs.is_empty() {
        return Err(errs);
    }
    let it = target(ctx, &o, &[OPEN_LOOP])?;
    let state = text(it, "state").unwrap_or("open");
    if state != "open" {
        return Err(vec![Problem::new(
            format!("{path}/id"),
            "illegal_state",
            format!("{} is {state} already", display(it.id)),
        )]);
    }
    let mut set = json!({"state": "closed"});
    if let Some(n) = note {
        set["closed_note"] = json!(n);
    }
    Ok(update(&o, it, set))
}

/// The ops the records plugin handles.
pub fn specs() -> Vec<OpSpec> {
    vec![
        OpSpec {
            op: "confirm",
            kinds: &[RULE, INSTRUCTION],
            roles: &[Role::Owner],
            handler: confirm,
        },
        OpSpec {
            op: "retire",
            kinds: &[RULE, INSTRUCTION],
            roles: &[Role::Owner],
            handler: retire,
        },
        OpSpec {
            op: "switch_live",
            kinds: &[RULE, INSTRUCTION],
            roles: &[Role::Owner, Role::Agent],
            handler: switch_live,
        },
        OpSpec {
            op: "count_prevented",
            kinds: &[RULE],
            roles: &[Role::Owner, Role::Agent],
            handler: count_prevented,
        },
        OpSpec {
            op: "accept_handoff",
            kinds: &[HANDOFF],
            roles: &[Role::Owner, Role::Agent],
            handler: accept_handoff,
        },
        OpSpec {
            op: "close_loop",
            kinds: &[OPEN_LOOP],
            roles: &[Role::Owner, Role::Agent],
            handler: close_loop,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::is_decision_ref;

    #[test]
    fn decision_refs() {
        for ok in ["F-069", "F-69.3", "D-174", "F-1"] {
            assert!(is_decision_ref(ok), "{ok}");
        }
        for no in ["", "F-", "X-1", "F-1.", "F-a", "RL-1", "F-1.2.3"] {
            assert!(!is_decision_ref(no), "{no}");
        }
    }
}

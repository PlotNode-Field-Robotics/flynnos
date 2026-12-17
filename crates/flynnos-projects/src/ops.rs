//! The projects plugin's ops (GH #237). Each turns into the one core op it
//! stands for, which then runs through the same planner, CLU rules and
//! single commit as any other op: the plugin never writes.
//!
//! - `depend {stage, on}` -> `link` `needs` from the stage to an earlier one
//!   (a loop is refused `cycle`, batch edges included);
//! - `undepend {stage, on}` -> `unlink` of that dependency;
//! - `track {step, item, note?}` -> `link` `tracks` from a step to a ticket,
//!   an epic, a Codex article or an asset;
//! - `untrack {step, item}` -> `unlink` of it.
//!
//! Projects, stages and steps themselves are made, edited and deleted with
//! the core `create` (`parent` is the project or the stage), `update` and
//! `void`, so a whole roadmap is one `plan` and one `apply`; a `$handle`
//! works in every argument here.

use crate::kinds::{NEEDS, PROJECT_PREFIX, STAGE, STAGE_PREFIX, STEP, STEP_PREFIX, TRACKS};
use flynnos_items::ids::make_id;
use flynnos_items::schema::Problem;
use flynnos_tron::{OpCtx, OpSpec, Role};
use serde_json::{Map, Value, json};

/// Item ids a step never tracks (FT-948): stages, steps, projects and
/// devices. Tickets, epics, articles, assets and outside refs pass.
const NOT_TRACKED: &[&str] = &[STAGE_PREFIX, STEP_PREFIX, PROJECT_PREFIX, "DV"];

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

/// A required string argument: an item id or a `$handle`.
fn arg<'a>(o: &'a Map<String, Value>, k: &str, path: &str, errs: &mut Vec<Problem>) -> &'a str {
    match o.get(k).and_then(Value::as_str) {
        Some(s) if !s.is_empty() => s,
        _ => {
            errs.push(bad(
                format!("{path}/{k}"),
                format!("{k} is required (an id like \"ST-3\" or a $handle)"),
            ));
            ""
        }
    }
}

/// `s` must be a `$handle` or a live item of `prefix`/`kind`.
fn check_end(ctx: &OpCtx<'_>, s: &str, prefix: &str, kind: &str, at: String) -> Option<Problem> {
    if s.is_empty() || s.starts_with('$') {
        return None;
    }
    let live = s
        .strip_prefix(prefix)
        .and_then(|r| r.strip_prefix('-'))
        .filter(|n| !n.starts_with('0'))
        .and_then(|n| n.parse::<u64>().ok())
        .and_then(|n| make_id(prefix, n))
        .and_then(|id| ctx.view.items.get(&id))
        .is_some_and(|i| !i.voided && i.kind == kind);
    (!live).then(|| {
        Problem::new(at, "not_found", format!("{s:?} is not a live {kind}"))
            .fix(format!("an id like \"{prefix}-3\" or a $handle"))
    })
}

fn pair(
    ctx: &OpCtx<'_>,
    op: &Value,
    names: (&str, &str),
    ends: ((&str, &str), Option<(&str, &str)>),
    extra: &[&str],
) -> Result<(String, String, Map<String, Value>), Vec<Problem>> {
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let mut allowed = vec!["op", names.0, names.1];
    allowed.extend_from_slice(extra);
    let mut errs = only_keys(&o, &allowed, path);
    let a = arg(&o, names.0, path, &mut errs).to_owned();
    let b = arg(&o, names.1, path, &mut errs).to_owned();
    errs.extend(check_end(
        ctx,
        &a,
        ends.0.0,
        ends.0.1,
        format!("{path}/{}", names.0),
    ));
    if let Some((p, k)) = ends.1 {
        // the far end of a dependency is a stage; a track may be any item
        errs.extend(check_end(ctx, &b, p, k, format!("{path}/{}", names.1)));
    }
    if !a.is_empty() && a == b {
        errs.push(bad(
            format!("{path}/{}", names.1),
            "an item cannot be linked to itself",
        ));
    }
    if errs.is_empty() {
        Ok((a, b, o))
    } else {
        Err(errs)
    }
}

fn depend(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let (a, b, _) = pair(
        ctx,
        op,
        ("stage", "on"),
        ((STAGE_PREFIX, STAGE), Some((STAGE_PREFIX, STAGE))),
        &[],
    )?;
    Ok(json!({"op": "link", "from": a, "type": NEEDS, "to": b}))
}

fn undepend(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let (a, b, _) = pair(
        ctx,
        op,
        ("stage", "on"),
        ((STAGE_PREFIX, STAGE), Some((STAGE_PREFIX, STAGE))),
        &[],
    )?;
    Ok(json!({"op": "unlink", "id": a, "type": NEEDS, "to": b}))
}

fn track(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let (a, b, o) = pair(
        ctx,
        op,
        ("step", "item"),
        ((STEP_PREFIX, STEP), None),
        &["note"],
    )?;
    // FT-948: a step tracks a ticket (or epic), a Codex article or an
    // asset; never a stage, step, project, device or other record
    if let Some((prefix, n)) = b.split_once('-')
        && !n.is_empty()
        && n.bytes().all(|c| c.is_ascii_digit())
        && NOT_TRACKED.contains(&prefix.to_ascii_uppercase().as_str())
    {
        return Err(vec![
            Problem::new(
                format!("{}/item", ctx.path),
                "invalid_argument",
                format!("a step tracks a ticket, epic, article or asset, not {b:?}"),
            )
            .fix("an id like \"FT-12\", \"CDX-3\" or \"AS-2\"; a stage depends on another with op depend"),
        ]);
    }
    let mut j = json!({"op": "link", "from": a, "type": TRACKS, "to": b});
    if let Some(n) = o.get("note") {
        j["note"] = n.clone();
    }
    Ok(j)
}

fn untrack(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let (a, b, _) = pair(ctx, op, ("step", "item"), ((STEP_PREFIX, STEP), None), &[])?;
    Ok(json!({"op": "unlink", "id": a, "type": TRACKS, "to": b}))
}

/// The plugin's op specs.
pub fn specs() -> Vec<OpSpec> {
    vec![
        OpSpec {
            op: "depend",
            kinds: &[STAGE],
            roles: Role::ALL,
            handler: depend,
        },
        OpSpec {
            op: "undepend",
            kinds: &[STAGE],
            roles: Role::ALL,
            handler: undepend,
        },
        OpSpec {
            op: "track",
            kinds: &[STEP],
            roles: Role::ALL,
            handler: track,
        },
        OpSpec {
            op: "untrack",
            kinds: &[STEP],
            roles: Role::ALL,
            handler: untrack,
        },
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn op_names_are_not_core_ops() {
        for s in super::specs() {
            assert!(!flynnos_tron::plugin::CORE_OPS.contains(&s.op), "{}", s.op);
        }
    }
}

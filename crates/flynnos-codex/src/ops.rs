//! The Codex's plan/apply ops. Each turns into the one core op it stands for.
//!
//! - `rollback_article {id, to, expected_version}`: an `update` that makes the
//!   article read as it did at version `to`. It is a new version; nothing is
//!   erased.
//! - `prune_files {id}`: a `for_each` of `detach` for the versions of large
//!   files past the last five.
//!
//! A whole article in one atomic call needs no op of its own: `apply` takes a
//! batch, all or nothing, and `"as":"$a"` names the new article for the
//! `attach` and `link` ops after it (see `get @codex`).

use crate::files;
use crate::kinds::ARTICLE;
use crate::util::parse_id;
use crate::versions;
use flynnos_items::schema::Problem;
use flynnos_tron::{OpCtx, OpSpec, Role};
use serde_json::{Value, json};

fn bad(path: String, msg: impl Into<String>) -> Problem {
    Problem::new(path, "invalid_argument", msg)
}

fn article<'a>(
    ctx: &'a OpCtx<'_>,
    op: &Value,
    allowed: &[&str],
) -> Result<&'a flynnos_items::model::ItemState, Vec<Problem>> {
    let path = ctx.path;
    let mut errs: Vec<Problem> = op
        .as_object()
        .into_iter()
        .flat_map(|o| o.keys())
        .filter(|k| !allowed.contains(&k.as_str()))
        .map(|k| {
            bad(format!("{path}/{k}"), format!("unknown property {k}"))
                .fix(format!("allowed: {}", allowed.join(", ")))
        })
        .collect();
    let it = op
        .get("id")
        .and_then(Value::as_str)
        .and_then(parse_id)
        .and_then(|n| ctx.view.items.get(&n))
        .filter(|i| !i.voided && i.kind == ARTICLE);
    if it.is_none() {
        errs.push(bad(format!("{path}/id"), "id is an article, like CDX-12"));
    }
    match (errs.is_empty(), it) {
        (true, Some(i)) => Ok(i),
        _ => Err(errs),
    }
}

fn rollback_article(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let it = article(ctx, op, &["op", "kind", "id", "to", "expected_version"])?;
    let to = op.get("to").and_then(Value::as_u64).filter(|n| *n > 0);
    let exp = op.get("expected_version").and_then(Value::as_str);
    let mut errs = Vec::new();
    if to.is_none() {
        errs.push(
            bad(format!("{path}/to"), "to is the version to go back to (a number)")
                .fix("{\"op\":\"rollback_article\",\"id\":\"CDX-3\",\"to\":2,\"expected_version\":\"v:5\"}"),
        );
    }
    if exp.is_none() {
        errs.push(bad(
            format!("{path}/expected_version"),
            "expected_version is required, like v:5, from a read",
        ));
    }
    let (Some(to), Some(exp)) = (to, exp) else {
        return Err(errs);
    };
    let to = u32::try_from(to).unwrap_or(u32::MAX);
    if to > it.version {
        return Err(vec![
            Problem::new(
                format!("{path}/to"),
                "not_found",
                format!(
                    "{} has versions 1 to {}",
                    flynnos_items::ids::display(it.id),
                    it.version
                ),
            )
            .fix("get @codex/versions/CDX-n lists them"),
        ]);
    }
    versions::rollback_update(it, to, exp).ok_or_else(|| {
        vec![Problem::new(
            format!("{path}/to"),
            "illegal_state",
            format!("version {to} reads the same as now; nothing to roll back"),
        )]
    })
}

fn prune_files(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let it = article(ctx, op, &["op", "kind", "id"])?;
    // the parts of a words article are never pruned (CDX-010 says the same
    // for every way of detaching one)
    if it.fields.get("type").and_then(Value::as_str) == Some("words")
        && ctx.who.role() != Role::Owner
    {
        return Err(vec![
            Problem::new(
                format!("{}/id", ctx.path),
                "not_permitted",
                "the parts of a words article are Flynn's words and are never pruned",
            )
            .fix("append a new part instead"),
        ]);
    }
    let links: Vec<String> = files::files(ctx.view, it.id)
        .values()
        .flat_map(|v| files::prunable(v))
        .map(|n| format!("LK-{n}"))
        .collect();
    if links.is_empty() {
        return Err(vec![Problem::new(
            format!("{}/id", ctx.path),
            "not_found",
            "no file has versions past the last 5",
        )]);
    }
    Ok(json!({"op": "for_each", "values": links,
        "template": {"op": "detach", "link": "{value}"}}))
}

pub fn specs() -> Vec<OpSpec> {
    vec![
        OpSpec {
            op: "rollback_article",
            kinds: &[ARTICLE],
            roles: Role::ALL,
            handler: rollback_article,
        },
        OpSpec {
            op: "prune_files",
            kinds: &[ARTICLE],
            roles: Role::ALL,
            handler: prune_files,
        },
    ]
}

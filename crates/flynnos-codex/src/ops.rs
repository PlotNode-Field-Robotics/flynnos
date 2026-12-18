//! The Codex's plan/apply ops. Each turns into the one core op it stands for.
//!
//! - `rollback_article {id, to, expected_version}`: an `update` that makes the
//!   article read as it did at version `to`. It is a new version; nothing is
//!   erased.
//! - `prune_files {id}`: a `for_each` of `detach` for the versions of large
//!   files past the last five.
//! - `review_article {id, expected_version}`: an `update` that sets
//!   `reviewed` to the version Flynn read (only Flynn; FT-1031).
//! - `add_claim {id, claim, expected_version?}`: an `update` that sets
//!   `claims` to the claims there now plus the new one (FT-939), so adding one
//!   needs no read-modify-write.
//!
//! A whole article in one atomic call needs no op of its own: `apply` takes a
//! batch, all or nothing, and `"as":"$a"` names the new article for the
//! `attach` and `link` ops after it (see `get @codex`).

use crate::files;
use crate::kinds::ARTICLE;
use crate::util::parse_id;
use crate::versions;
use flynnos_items::schema::Problem;
use flynnos_tron::{Channel, OpCtx, OpSpec, Role};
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
    // a number, or the v:N a versions row gives (FT-942)
    let to = op
        .get("to")
        .and_then(|v| {
            v.as_u64().or_else(|| {
                v.as_str()
                    .and_then(|s| s.strip_prefix("v:"))
                    .and_then(|n| n.parse().ok())
            })
        })
        .filter(|n| *n > 0);
    let exp = op.get("expected_version").and_then(Value::as_str);
    let mut errs = Vec::new();
    if to.is_none() {
        errs.push(
            bad(format!("{path}/to"), "to is the version to go back to (a number, or v:N as a versions row gives it)")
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
    // Flynn's own words are never rolled back (RL-18): not a words article,
    // and never past a version he wrote himself
    if let Some(why) = versions::rollback_refusal(ctx.view, it, to) {
        return Err(vec![
            Problem::new(format!("{path}/to"), "not_permitted", why)
                .fix("get @codex/versions/CDX-n: pick a version after his last edit"),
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
        // nothing past the last 5 is not a mistake: the plan answers
        // no_change for this op and the rest of it still runs (FT-1064). The
        // stand-in is an update that sets the title to what it is now.
        let title = it.fields.get("title").cloned().unwrap_or(Value::Null);
        return Ok(
            json!({"op": "update", "id": flynnos_items::ids::display(it.id),
            "expected_version": format!("v:{}", it.version), "set": {"title": title}}),
        );
    }
    Ok(json!({"op": "for_each", "values": links,
        "template": {"op": "detach", "link": "{value}"}}))
}

fn add_claim(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    // a `reason` (KR-001 asks one to change a list Flynn wrote) is taken off
    // every op by TRON before this runs, and goes with the update
    // FT-1064: the claim's own keys sent flat get one pointer to the shape
    let flat: Vec<&str> = ["text", "mark", "source", "applies"]
        .into_iter()
        .filter(|k| op.get(*k).is_some())
        .collect();
    if !flat.is_empty() && op.get("claim").is_none() {
        let mut inner = serde_json::Map::new();
        for k in &flat {
            inner.insert((*k).to_string(), op[*k].clone());
        }
        let mut shown = op.clone();
        if let Some(o) = shown.as_object_mut() {
            for k in &flat {
                o.remove(*k);
            }
            o.insert("claim".into(), Value::Object(inner));
        }
        return Err(vec![
            bad(
                format!("{path}/claim"),
                format!(
                    "{} go inside claim: claim is {{text, mark, applies, source}}",
                    flat.join(", ")
                ),
            )
            .fix(shown.to_string()),
        ]);
    }
    let it = article(ctx, op, &["op", "kind", "id", "claim", "expected_version"])?;
    let Some(claim) = op.get("claim").filter(|c| c.is_object()) else {
        return Err(vec![
            bad(format!("{path}/claim"), "claim is {text, mark, applies, source}")
                .fix("{\"op\":\"add_claim\",\"id\":\"CDX-3\",\"claim\":{\"text\":\"Holds 5 quarts\",\"mark\":\"source-says\",\"source\":\"manual p. 42\"}}"),
        ]);
    };
    let exp = match op.get("expected_version") {
        None => format!("v:{}", it.version),
        Some(Value::String(v)) => v.clone(),
        Some(_) => {
            return Err(vec![bad(
                format!("{path}/expected_version"),
                "expected_version is a string like v:5, or leave it out",
            )]);
        }
    };
    let mut all = crate::util::claims(it).to_vec();
    all.push(claim.clone());
    // the update checks the claim and the limit of 100 like any write
    Ok(
        json!({"op": "update", "id": flynnos_items::ids::display(it.id),
        "expected_version": exp, "set": {"claims": all}}),
    )
}

/// `review_article {id, expected_version}`: Flynn's "I've read it" for the
/// version he read (FT-1031). An `update` that sets `reviewed` to that
/// version; the expected version makes it fail as a conflict if the article
/// changed since. Only Flynn (the owner, or a signed-in Portal person) may:
/// said here first, and held by rule CDX-015 for every other way to write
/// the field.
fn review_article(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let it = article(ctx, op, &["op", "kind", "id", "expected_version"])?;
    let flynn = ctx.who.role() == Role::Owner
        || (ctx.who.role() == Role::Human && ctx.who.channel() == Channel::Web);
    if !flynn {
        return Err(vec![
            Problem::new(
                format!("{path}/op"),
                "not_permitted",
                "only Flynn marks an article read: the receipt says he read this version himself",
            )
            .fix(
                "leave it; the article shows unchecked until Flynn presses I've read it in PORTAL",
            ),
        ]);
    }
    let Some(exp) = op.get("expected_version").and_then(Value::as_str) else {
        return Err(vec![
            bad(
                format!("{path}/expected_version"),
                "expected_version is the version read, like v:5",
            )
            .fix("{\"op\":\"review_article\",\"id\":\"CDX-3\",\"expected_version\":\"v:5\"}"),
        ]);
    };
    let read = exp
        .strip_prefix("v:")
        .and_then(|n| n.parse::<u32>().ok())
        .filter(|n| *n >= 1);
    let Some(read) = read else {
        return Err(vec![bad(
            format!("{path}/expected_version"),
            "expected_version is the version read, like v:5",
        )]);
    };
    // a version that is not the article's now is a conflict: he reads it
    // again. Said here, by name, because the update's own version check is
    // per field and would let a stale read through when the change since
    // touched other fields; CDX-015 refuses that too (FT-1104).
    if read != it.version {
        let shown = flynnos_items::ids::display(it.id);
        return Err(vec![
            Problem::new(
                format!("{path}/expected_version"),
                "conflict",
                format!(
                    "{shown} is at v:{} but you read v:{read}; nothing was written",
                    it.version
                ),
            )
            .fix(format!(
                "read {shown} again; I've read it names the version on the screen"
            )),
        ]);
    }
    Ok(
        json!({"op": "update", "id": flynnos_items::ids::display(it.id),
        "expected_version": exp, "set": {"reviewed": read}}),
    )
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
        OpSpec {
            op: "add_claim",
            kinds: &[ARTICLE],
            roles: Role::ALL,
            handler: add_claim,
        },
        OpSpec {
            op: "review_article",
            kinds: &[ARTICLE],
            roles: Role::ALL,
            handler: review_article,
        },
    ]
}

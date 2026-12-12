//! The tickets plugin's ops (tickets-spec §8.2). Each turns into the one
//! core op it stands for, which then runs through the same planner, CLU
//! rules and single commit as any other op: the plugin never writes.
//!
//! - `add_category {code, label, parent?}` -> `create` of a category
//!   (top level owner-only: CLU TK-010).
//! - `archive_category {code}` -> `update` of that category, `archived`.
//! - `unarchive_category {code}` -> the same for showing it again: that one
//!   category alone (an area is the owner's: CLU TK-014; a sub needs its area
//!   live: TK-011).
//! - `merge_tags {from[], into}` -> a `for_each` of merge-safe `tag` ops
//!   (no versions), one per ticket that carries a `from` tag.

use crate::kinds::{self, CATEGORY_KIND, CATEGORY_PREFIX};
use flynnos_items::ids::display;
use flynnos_items::schema::Problem;
use flynnos_tron::{OpCtx, OpSpec, Role};
use serde_json::{Map, Value, json};

/// The most tickets one `merge_tags` may retag.
pub const MAX_MERGE: usize = 200;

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

fn str_arg<'a>(o: &'a Map<String, Value>, k: &str, path: &str, errs: &mut Vec<Problem>) -> &'a str {
    match o.get(k).and_then(Value::as_str) {
        Some(s) => s,
        None => {
            errs.push(bad(
                format!("{path}/{k}"),
                format!("{k} is required (a string)"),
            ));
            ""
        }
    }
}

/// Every category record that is not voided, in id order.
fn categories<'v>(ctx: &OpCtx<'v>) -> Vec<&'v flynnos_items::model::ItemState> {
    let (Some(lo), Some(hi)) = (
        flynnos_items::ids::make_id(CATEGORY_PREFIX, 1),
        flynnos_items::ids::make_id(CATEGORY_PREFIX, flynnos_items::ids::MAX_NUM),
    ) else {
        return Vec::new();
    };
    ctx.view
        .items
        .range(lo..=hi)
        .map(|(_, c)| c)
        .filter(|c| !c.voided)
        .collect()
}

/// The live category with `code`, if any: its id and version.
fn category(ctx: &OpCtx<'_>, code: &str) -> Option<(u64, u32, bool)> {
    let lo = flynnos_items::ids::make_id(CATEGORY_PREFIX, 1)?;
    let hi = flynnos_items::ids::make_id(CATEGORY_PREFIX, flynnos_items::ids::MAX_NUM)?;
    ctx.view
        .items
        .range(lo..=hi)
        .map(|(_, c)| c)
        .find(|c| !c.voided && c.fields.get("code").and_then(Value::as_str) == Some(code))
        .map(|c| {
            (
                c.id,
                c.version,
                c.fields.get("archived").and_then(Value::as_bool) == Some(true),
            )
        })
}

fn add_category(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let mut errs = only_keys(&o, &["op", "kind", "code", "label", "parent"], path);
    let code_in = str_arg(&o, "code", path, &mut errs);
    let label = str_arg(&o, "label", path, &mut errs);
    let parent = match o.get("parent") {
        None | Some(Value::Null) => None,
        Some(Value::String(p)) => Some(p.as_str()),
        Some(_) => {
            errs.push(bad(format!("{path}/parent"), "parent is a top-level code"));
            None
        }
    };
    let code = match parent {
        Some(p) if !code_in.contains('.') => format!("{p}.{code_in}"),
        Some(p) if kinds::parent_code(code_in) != Some(p) => {
            errs.push(bad(
                format!("{path}/code"),
                format!("{code_in} is not under {p}"),
            ));
            code_in.to_owned()
        }
        _ => code_in.to_owned(),
    };
    if !code_in.is_empty() && !kinds::valid_code(&code) {
        errs.push(
            bad(
                format!("{path}/code"),
                "a code is area or area.sub: lower-case letters, digits and hyphens, at most 40 each",
            )
            .fix("\"home\" or \"home.solar\""),
        );
    }
    if code == kinds::UNSORTED {
        errs.push(bad(format!("{path}/code"), "unsorted is built in"));
    }
    // a missing label was reported once by str_arg: no second error for it
    let label_given = o.get("label").is_some_and(Value::is_string);
    if label_given && (label.trim().is_empty() || label.chars().count() > 80) {
        errs.push(bad(format!("{path}/label"), "label is 1 to 80 characters"));
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    if category(ctx, &code).is_some() {
        return Err(vec![
            Problem::new(
                format!("{path}/code"),
                "illegal_state",
                format!("category {code} already exists"),
            )
            .fix("use it, or pick another code"),
        ]);
    }
    Ok(json!({"op": "create", "kind": CATEGORY_KIND, "fields": {"code": code, "label": label}}))
}

fn archive_category(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let mut errs = only_keys(&o, &["op", "kind", "code"], path);
    let code = str_arg(&o, "code", path, &mut errs);
    if !errs.is_empty() {
        return Err(errs);
    }
    match category(ctx, code) {
        None => Err(vec![
            Problem::new(
                format!("{path}/code"),
                "not_found",
                format!("no category {code}"),
            )
            .fix("see get @categories"),
        ]),
        Some((_, _, true)) => Err(vec![Problem::new(
            format!("{path}/code"),
            "illegal_state",
            format!("{code} is already archived"),
        )]),
        Some((id, v, false)) => {
            // an area takes its live second-level categories with it, in the
            // same step, so no area.sub is left live under an archived area
            let mut targets = Map::new();
            targets.insert(display(id), json!(format!("v:{v}")));
            if kinds::parent_code(code).is_none() {
                let prefix = format!("{code}.");
                for c in categories(ctx) {
                    let sub = c.fields.get("code").and_then(Value::as_str).unwrap_or("");
                    let archived = c.fields.get("archived").and_then(Value::as_bool) == Some(true);
                    if sub.starts_with(&prefix) && !archived {
                        targets.insert(display(c.id), json!(format!("v:{}", c.version)));
                    }
                }
            }
            if targets.len() == 1 {
                return Ok(json!({"op": "update", "id": display(id),
                    "expected_version": format!("v:{v}"), "set": {"archived": true}}));
            }
            Ok(json!({"op": "update", "targets": targets, "set": {"archived": true}}))
        }
    }
}

fn unarchive_category(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let mut errs = only_keys(&o, &["op", "kind", "code"], path);
    let code = str_arg(&o, "code", path, &mut errs);
    if !errs.is_empty() {
        return Err(errs);
    }
    match category(ctx, code) {
        None => Err(vec![
            Problem::new(
                format!("{path}/code"),
                "not_found",
                format!("no category {code}"),
            )
            .fix("see get @categories"),
        ]),
        Some((_, _, false)) => Err(vec![Problem::new(
            format!("{path}/code"),
            "illegal_state",
            format!("{code} is not archived"),
        )]),
        Some((id, v, true)) => Ok(json!({"op": "update", "id": display(id),
            "expected_version": format!("v:{v}"), "set": {"archived": false}})),
    }
}

fn slug_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 40
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

fn merge_tags(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let mut errs = only_keys(&o, &["op", "kind", "from", "into"], path);
    let into = str_arg(&o, "into", path, &mut errs);
    if !into.is_empty() && !slug_ok(into) {
        errs.push(bad(format!("{path}/into"), "into is a tag (a slug)"));
    }
    let mut from: Vec<String> = Vec::new();
    match o.get("from").and_then(Value::as_array) {
        Some(a) if !a.is_empty() && a.len() <= 20 => {
            for (i, x) in a.iter().enumerate() {
                match x.as_str() {
                    Some(t) if t == into => errs.push(bad(
                        format!("{path}/from/{i}"),
                        "from must not hold the tag merged into",
                    )),
                    Some(t) => from.push(t.to_owned()),
                    None => errs.push(bad(format!("{path}/from/{i}"), "a tag is a string")),
                }
            }
        }
        _ => errs.push(
            bad(format!("{path}/from"), "from is a list of 1 to 20 tags")
                .fix("{\"op\":\"merge_tags\",\"from\":[\"solar-power\"],\"into\":\"solar\"}"),
        ),
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let ids: Vec<String> = ctx
        .view
        .items
        .values()
        .filter(|it| !it.voided && kinds::is_ticket(&it.kind))
        .filter(|it| {
            it.fields
                .get("tags")
                .and_then(Value::as_array)
                .is_some_and(|t| {
                    t.iter()
                        .any(|x| x.as_str().is_some_and(|s| from.iter().any(|f| f == s)))
                })
        })
        .map(|it| display(it.id))
        .collect();
    if ids.is_empty() {
        return Err(vec![Problem::new(
            format!("{path}/from"),
            "not_found",
            format!("no ticket carries {}", from.join(", ")),
        )]);
    }
    if ids.len() > MAX_MERGE {
        return Err(vec![
            Problem::new(
                format!("{path}/from"),
                "too_many",
                format!(
                    "{} tickets carry these tags; one merge retags at most {MAX_MERGE}",
                    ids.len()
                ),
            )
            .fix("merge one tag at a time"),
        ]);
    }
    Ok(json!({"op": "for_each", "values": ids,
        "template": {"op": "tag", "id": "{value}", "tags": [into], "untag": from}}))
}

/// The plugin's op specs. `merge_tags` names every ticket kind; the
/// category ops name the category record.
pub fn specs() -> Vec<OpSpec> {
    vec![
        OpSpec {
            op: "add_category",
            kinds: &[CATEGORY_KIND],
            roles: Role::ALL,
            handler: add_category,
        },
        OpSpec {
            op: "archive_category",
            kinds: &[CATEGORY_KIND],
            roles: &[Role::Owner, Role::Agent],
            handler: archive_category,
        },
        OpSpec {
            op: "unarchive_category",
            kinds: &[CATEGORY_KIND],
            roles: &[Role::Owner, Role::Agent],
            handler: unarchive_category,
        },
        OpSpec {
            op: "merge_tags",
            kinds: crate::rules::TICKETS,
            roles: &[Role::Owner, Role::Agent],
            handler: merge_tags,
        },
    ]
}

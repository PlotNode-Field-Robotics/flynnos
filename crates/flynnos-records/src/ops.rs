//! The records' plugin ops (Stage 3 WP-B). Each turns into the one core
//! `update` it stands for, which then runs through the same planner, CLU
//! rules and single commit as any other op: the plugin never writes, and the
//! rules in [`crate::rules`] hold even when an op is skipped and the same
//! fields are set by a plain `update`.
//!
//! - `propose {name, files, focus_on?, tags?}`: an agent proposes a
//!   procedure version; the op looks up each file's size in the recorded
//!   blobs, works out the digest and the next version, and stands for one
//!   `create` of a `procedure` (state `proposed`);
//! - `confirm {id, note?}` (owner only): a proposed rule or instruction
//!   becomes `live` (or `confirmed` when it goes live at the switch) and gets
//!   the hash of its content; a proposed procedure becomes `live` with
//!   `confirmed_hash` = its digest (`digest` in the op, when given, must be
//!   that digest: the owner confirms what he read); for a rule or instruction
//!   an `expected_version` that is not the current one is refused, never
//!   merged;
//! - `retire {id, by}` (owner only): `retired`, naming the decision (or, for
//!   a procedure, the newer version);
//! - `switch_live {id}` with a `reason`: a confirmed `on_switch` record goes
//!   live; the owner already said yes, so no owner is needed;
//! - `count_prevented {id}`: a rule stopped a mistake; bumps `prevented`;
//! - `accept_handoff {id, understood?}` and `return_work {id, result,
//!   lines}`: a work order is taken and comes back (`handoff.rs`);
//! - `close_loop {id, note?}`: an open loop is done;
//! - `tick {id, line, done?}` (FT-868): the tick box on one line of a
//!   note's body is ticked (or, with `done: false`, unticked); only that
//!   box's mark changes, so it is allowed on Flynn's own note (RC-050).

use crate::handoff::{accept_handoff, return_work};
use crate::kinds::{HANDOFF, INSTRUCTION, NOTE, OPEN_LOOP, PROCEDURE, RULE};
use crate::procedure::{self, ManifestFile};
use crate::rules::content_hash;
use flynnos_items::ids::display;
use flynnos_items::model::ItemState;
use flynnos_items::schema::Problem;
use flynnos_tron::{OpCtx, OpSpec, Role};
use serde_json::{Map, Value, json};

pub(crate) fn bad(path: String, msg: impl Into<String>) -> Problem {
    Problem::new(path, "invalid_argument", msg)
}

pub(crate) fn only_keys(o: &Map<String, Value>, allowed: &[&str], path: &str) -> Vec<Problem> {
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
pub(crate) fn target<'v>(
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

pub(crate) fn update(o: &Map<String, Value>, it: &ItemState, set: Value) -> Value {
    let v = o
        .get("expected_version")
        .cloned()
        .unwrap_or_else(|| json!(format!("v:{}", it.version)));
    json!({"op": "update", "id": display(it.id), "expected_version": v, "set": set})
}

pub(crate) fn text<'a>(it: &'a ItemState, f: &str) -> Option<&'a str> {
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

pub(crate) fn note_arg(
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
    let mut errs = only_keys(
        &o,
        &["op", "id", "expected_version", "note", "digest"],
        path,
    );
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
    let it = target(ctx, &o, &[RULE, INSTRUCTION, PROCEDURE])?;
    if it.kind == PROCEDURE {
        return confirm_procedure(ctx, &o, it, note);
    }
    if o.contains_key("digest") {
        return Err(vec![bad(
            format!("{path}/digest"),
            "digest goes with a procedure; a rule or instruction is confirmed by its content hash",
        )]);
    }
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
    // The version the owner read, compared here: the planner would merge a
    // stale one when the edit since touched other fields (the text) than the
    // ones confirm writes, and so confirm text nobody read (FT-1550).
    let current = format!("v:{}", it.version);
    if let Some(sent) = o.get("expected_version").filter(|v| !v.is_null())
        && sent.as_str() != Some(current.as_str())
    {
        let id = display(it.id);
        return Err(vec![
            Problem::new(
                format!("{path}/expected_version"),
                "conflict",
                format!(
                    "{id} changed since it was read: it is at {current} now; nothing was confirmed"
                ),
            )
            .fix(format!(
                "run `flynnosd owner show {id}` again, read it, then confirm that version"
            )),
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
    let set = json!({"state": to, "confirmed_hash": hash, "label": label});
    Ok(with_note(update(&o, it, set), it, note))
}

/// A confirm's `update` with the words of this yes. With none sent, an old
/// note is taken off: it would read as the words of this confirm.
fn with_note(mut op: Value, it: &ItemState, note: Option<String>) -> Value {
    if let Some(n) = note {
        op["set"]["confirm_note"] = json!(n);
    } else if it.fields.contains_key("confirm_note") {
        op["unset"] = json!(["confirm_note"]);
    }
    op
}

/// The owner's confirm of a procedure version: it is proposed, its digest is
/// the digest of its files (and the one the owner names, when he names one),
/// and it goes live with that digest as `confirmed_hash`.
fn confirm_procedure(
    ctx: &OpCtx<'_>,
    o: &Map<String, Value>,
    it: &ItemState,
    note: Option<String>,
) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let state = text(it, "state").unwrap_or("proposed");
    if state != "proposed" {
        return Err(vec![
            Problem::new(
                format!("{path}/id"),
                "illegal_state",
                format!(
                    "{} is {state}; only a proposed procedure is confirmed",
                    display(it.id)
                ),
            )
            .fix("a change is a new version: propose it, then confirm that one"),
        ]);
    }
    let Some(digest) = procedure::digest_of(&it.fields) else {
        return Err(vec![Problem::new(
            format!("{path}/id"),
            "illegal_state",
            "the procedure has no well-formed manifest to confirm",
        )]);
    };
    if text(it, "digest") != Some(digest.as_str()) {
        return Err(vec![Problem::new(
            format!("{path}/id"),
            "illegal_state",
            format!(
                "digest mismatch: the record says {:?}, its files give {digest}",
                text(it, "digest").unwrap_or("")
            ),
        )]);
    }
    let Some(asked) = o.get("digest") else {
        return Err(vec![
            bad(
                format!("{path}/digest"),
                format!(
                    "a procedure is confirmed with the digest you read; {} needs digest",
                    display(it.id)
                ),
            )
            .fix("sudo flynnosd owner show PRC-n prints it; then owner confirm PRC-n sha256:<hex>"),
        ]);
    };
    if asked.as_str() != Some(digest.as_str()) {
        return Err(vec![
            Problem::new(
                format!("{path}/digest"),
                "conflict",
                format!(
                    "digest mismatch: {} is {digest}, not the digest named",
                    display(it.id)
                ),
            )
            .fix("read the record again (get its id) and confirm the digest you read"),
        ]);
    }
    let who = format!("{}:{}", ctx.who.agent(), ctx.who.session());
    let who: String = who.chars().take(80).collect();
    let set = json!({"state": "live", "confirmed_hash": digest, "confirmed_by": who});
    Ok(with_note(update(o, it, set), it, note))
}

/// The fields an agent sends to `propose`.
const PROPOSE_KEYS: &[&str] = &["op", "kind", "name", "files", "focus_on", "tags"];

/// `propose {name, files:[{path, sha256}], focus_on?, tags?}`: one `create`
/// of a proposed procedure version, the sizes from the recorded blobs, the
/// digest and the next version worked out here.
fn propose(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let mut errs = only_keys(&o, PROPOSE_KEYS, path);
    if o.get("kind").is_some_and(|k| k.as_str() != Some(PROCEDURE)) {
        errs.push(bad(format!("{path}/kind"), "propose makes a procedure"));
    }
    let name = o.get("name").and_then(Value::as_str).unwrap_or("");
    if let Err(m) = procedure::name_ok(name) {
        errs.push(
            bad(format!("{path}/name"), m)
                .fix("lowercase letters, digits and hyphens: work-ticket"),
        );
    }
    let mut files: Vec<Value> = Vec::new();
    match o.get("files").and_then(Value::as_array) {
        None => errs.push(
            bad(format!("{path}/files"), "files is a list of {path, sha256}")
                .fix("upload each file, then [{\"path\":\"SKILL.md\",\"sha256\":\"<hex>\"}]"),
        ),
        Some(a) => {
            for (i, f) in a.iter().enumerate() {
                let at = format!("{path}/files/{i}");
                let fo = f.as_object().cloned().unwrap_or_default();
                errs.extend(only_keys(&fo, &["path", "sha256"], &at));
                let p = fo.get("path").and_then(Value::as_str).unwrap_or("");
                let sha = fo.get("sha256").and_then(Value::as_str).unwrap_or("");
                let sha = sha.strip_prefix("blob:").unwrap_or(sha);
                let sha = sha.strip_prefix("sha256:").unwrap_or(sha);
                if !procedure::hex64_ok(sha) {
                    errs.push(bad(
                        format!("{at}/sha256"),
                        "sha256 is the 64 hex digits upload returned",
                    ));
                    continue;
                }
                match ctx.view.blobs.get(sha) {
                    Some(b) => files.push(json!({"path": p, "sha256": sha, "size": b.size})),
                    None => errs.push(
                        Problem::new(
                            format!("{at}/sha256"),
                            "not_found",
                            "no blob with this sha256 was uploaded",
                        )
                        .fix("upload the file first"),
                    ),
                }
            }
        }
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let manifest: Vec<ManifestFile> = match procedure::files_of(&json!(files)) {
        Ok(m) => m,
        Err(m) => return Err(vec![bad(format!("{path}/files"), m)]),
    };
    let focus_on: Vec<String> = match o.get("focus_on") {
        None => Vec::new(),
        Some(Value::Array(a)) if a.len() <= 10 => {
            match a
                .iter()
                .map(|x| {
                    x.as_str()
                        .filter(|s| procedure::selector_ok(s))
                        .map(str::to_owned)
                })
                .collect::<Option<Vec<_>>>()
            {
                Some(v) => v,
                None => {
                    return Err(vec![
                        bad(
                            format!("{path}/focus_on"),
                            "a focus is an item kind or tag:<tag>",
                        )
                        .fix("build, project, tag:power"),
                    ]);
                }
            }
        }
        Some(_) => {
            return Err(vec![bad(
                format!("{path}/focus_on"),
                "focus_on is a list of at most 10 item kinds or tag:<tag>",
            )]);
        }
    };
    let agent = ctx.who.agent();
    if agent.is_empty() || agent.chars().count() > 80 {
        return Err(vec![Problem::new(
            format!("{path}/op"),
            "not_permitted",
            "propose records who proposed: this caller's agent name is empty or over 80 characters",
        )]);
    }
    let mut version = 0i64;
    for it in ctx
        .view
        .items
        .values()
        .filter(|i| i.kind == PROCEDURE && !i.voided && text(i, "name") == Some(name))
    {
        let same = it
            .fields
            .get("files")
            .and_then(|f| procedure::files_of(f).ok());
        if same.as_ref() == Some(&manifest) && text(it, "state") == Some("proposed") {
            return Err(vec![
                Problem::new(
                    format!("{path}/files"),
                    "conflict",
                    format!("{} already proposes these files", display(it.id)),
                )
                .fix("nothing to propose: ask the owner to confirm that one"),
            ]);
        }
        version = version.max(
            it.fields
                .get("version")
                .and_then(Value::as_i64)
                .unwrap_or(0),
        );
    }
    let version = version + 1;
    if version > procedure::MAX_VERSION {
        return Err(vec![Problem::new(
            format!("{path}/name"),
            "illegal_state",
            "this procedure has used every version number",
        )]);
    }
    let digest = procedure::Manifest::new(name, version, &focus_on, &manifest).digest();
    let mut fields = json!({
        "name": name,
        "version": version,
        "files": manifest.iter().map(ManifestFile::to_json).collect::<Vec<_>>(),
        "digest": digest,
        "proposed_by": agent,
    });
    if o.contains_key("focus_on") {
        fields["focus_on"] = json!(focus_on);
    }
    if let Some(v) = o.get("tags") {
        fields["tags"] = v.clone();
    }
    Ok(json!({"op": "create", "kind": PROCEDURE, "fields": fields}))
}

/// A procedure's `by` names something real: a newer version of the same
/// procedure, or a decision record that exists.
fn retired_by_exists(ctx: &OpCtx<'_>, it: &ItemState, by: &str) -> Result<(), Vec<Problem>> {
    let path = ctx.path;
    let missing = |m: String| {
        Err(vec![
            Problem::new(format!("{path}/by"), "not_found", m).fix(
                "name a newer version of this procedure (PRC-n) or an existing decision (F-n)",
            ),
        ])
    };
    let head = by.split('.').next().unwrap_or(by);
    let Some(other) = flynnos_items::plan::parse_id(ctx.schema, head)
        .ok()
        .and_then(|n| ctx.view.items.get(&n))
        .filter(|x| !x.voided)
    else {
        return missing(format!("{by} does not exist"));
    };
    if is_procedure_ref(by) {
        let newer = other.kind == PROCEDURE
            && text(other, "name") == text(it, "name")
            && other.fields.get("version").and_then(Value::as_i64)
                > it.fields.get("version").and_then(Value::as_i64);
        if !newer {
            return missing(format!("{by} is not a newer version of {}", display(it.id)));
        }
    } else if !matches!(other.kind.as_str(), "decision" | "legacy_decision") {
        return missing(format!("{by} is not a decision"));
    }
    Ok(())
}

/// A procedure id as a `retired_by` names it: `PRC-12`.
fn is_procedure_ref(s: &str) -> bool {
    s.strip_prefix("PRC-").is_some_and(|n| {
        !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit())
    })
}

/// A rule id as a `retired_by` names it: `RL-12`.
fn is_rule_ref(s: &str) -> bool {
    s.strip_prefix("RL-").is_some_and(|n| {
        !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit())
    })
}

/// A rule retired by a rule names another one that is live, so no retire
/// leaves agents with neither.
fn replaced_by_live_rule(ctx: &OpCtx<'_>, it: &ItemState, by: &str) -> Result<(), Vec<Problem>> {
    let live = flynnos_items::plan::parse_id(ctx.schema, by)
        .ok()
        .and_then(|n| ctx.view.items.get(&n))
        .is_some_and(|x| {
            !x.voided && x.id != it.id && x.kind == RULE && text(x, "state") == Some("live")
        });
    if live {
        return Ok(());
    }
    Err(vec![
        Problem::new(
            format!("{}/by", ctx.path),
            "not_found",
            format!("{by} is not another live rule"),
        )
        .fix("name the live rule that replaces it (RL-n) or a decision (F-n)"),
    ])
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
    let by_version = ctx.kind == PROCEDURE && is_procedure_ref(by);
    let by_rule = ctx.kind == RULE && is_rule_ref(by);
    if !(is_decision_ref(by) || by_version || by_rule) || by.chars().count() > 40 {
        errs.push(
            bad(
                format!("{path}/by"),
                "by is the decision that retires it, like F-069 or F-069.3 (or, for a rule, the live rule that replaces it, RL-n; for a procedure, the newer version PRC-n)",
            )
            .fix("{\"op\":\"retire\",\"id\":\"RL-4\",\"by\":\"F-069.3\"}"),
        );
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let it = target(ctx, &o, &[RULE, INSTRUCTION, PROCEDURE])?;
    if it.kind == PROCEDURE {
        if text(it, "state") != Some("live") {
            return Err(vec![Problem::new(
                format!("{path}/id"),
                "illegal_state",
                format!(
                    "{} is not live; only a live procedure is retired (void a proposal instead)",
                    display(it.id)
                ),
            )]);
        }
        retired_by_exists(ctx, it, by)?;
    }
    if text(it, "state") == Some("retired") {
        return Err(vec![Problem::new(
            format!("{path}/id"),
            "illegal_state",
            format!("{} is retired already", display(it.id)),
        )]);
    }
    if it.kind == RULE && is_rule_ref(by) {
        replaced_by_live_rule(ctx, it, by)?;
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

/// `tick {id, line, done?}`: one `update` of the note's body with the box
/// on `line` (counted from 1) set to `done` (default true). A line that is
/// no tick box, or a box already so, is refused: nothing to change.
fn tick(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let mut errs = only_keys(&o, &["op", "id", "expected_version", "line", "done"], path);
    let line = match o.get("line").and_then(Value::as_u64) {
        Some(n) if n >= 1 => Some(n as usize),
        _ => {
            errs.push(bad(
                format!("{path}/line"),
                "line is the line of the body that holds the box, counted from 1",
            ));
            None
        }
    };
    let done = match o.get("done") {
        None => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            errs.push(bad(format!("{path}/done"), "done is true or false"));
            true
        }
    };
    if !errs.is_empty() {
        return Err(errs);
    }
    let it = target(ctx, &o, &[NOTE])?;
    let line = line.unwrap_or(1);
    let body = text(it, "body").unwrap_or("");
    let new = crate::tick::tick(body, line, done).map_err(|m| {
        vec![
            bad(format!("{path}/line"), m)
                .fix("get the note's body and count its lines from 1; a box is - [ ] or - [x]"),
        ]
    })?;
    if new == body {
        return Err(vec![Problem::new(
            format!("{path}/line"),
            "illegal_state",
            format!(
                "the box on line {line} of {} is {} already",
                display(it.id),
                if done { "ticked" } else { "not ticked" }
            ),
        )]);
    }
    Ok(update(&o, it, json!({"body": new})))
}

/// The ops the records plugin handles.
pub fn specs() -> Vec<OpSpec> {
    vec![
        OpSpec {
            op: "confirm",
            kinds: &[RULE, INSTRUCTION, PROCEDURE],
            roles: &[Role::Owner],
            handler: confirm,
        },
        OpSpec {
            op: "retire",
            kinds: &[RULE, INSTRUCTION, PROCEDURE],
            roles: &[Role::Owner],
            handler: retire,
        },
        OpSpec {
            op: "propose",
            kinds: &[PROCEDURE],
            roles: &[Role::Owner, Role::Agent],
            handler: propose,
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
            op: "return_work",
            kinds: &[HANDOFF],
            roles: &[Role::Owner, Role::Agent],
            handler: return_work,
        },
        OpSpec {
            op: "tick",
            kinds: &[NOTE],
            roles: &[Role::Owner, Role::Agent],
            handler: tick,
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
    use super::{is_decision_ref, is_procedure_ref};

    #[test]
    fn procedure_refs() {
        for ok in ["PRC-1", "PRC-120"] {
            assert!(is_procedure_ref(ok), "{ok}");
        }
        for no in ["PRC-", "PRC-01", "PR-1", "F-1", "PRC-1a"] {
            assert!(!is_procedure_ref(no), "{no}");
        }
    }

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

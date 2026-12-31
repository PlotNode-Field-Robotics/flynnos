//! What a fresh Portal passkey lets Flynn do as the owner (FT-466, RL-55).
//!
//! [`Principal::web_owner`] is the owner on the web channel, made by the
//! Portal's step-up route after a fresh passkey assertion for one action.
//! It is not the owner for everything: TRON lets it run exactly these ops,
//! each in exactly this shape, and refuses any batch with anything else
//! (`not_permitted`, nothing planned). One step-up approves exactly one action:
//! a list of two or more ops is refused, so one touch never approves a batch,
//! except the two records of one device accept (see [`accept_shape`]) and a
//! list of confirms of one kind (below):
//!
//! | op | shape | what it is |
//! |---|---|---|
//! | `confirm` | `{"op":"confirm","id":"AS-n","expected_version":"v:1"}` (+ `reason`) | confirm an asset, whatever its assessment (CLU AS-002 lets the owner), only as it was shown (FT-2012) |
//! | `undo` | `{"op":"undo","receipt":"rc-n"}` (+ `reason`) | undo a change an agent made (the receipt's stamped role is `agent`), inside the usual undo window |
//! | `add_category` | `{"op":"add_category","code":"home","label":"Home"}` (+ `reason`) | add a top-level ticket category (an area); CLU TK-010 lets only the owner (FT-685) |
//! | `archive_category` | `{"op":"archive_category","code":"home"}` (+ `reason`) | hide an area, and with it its live sub-categories (TK-014) |
//! | `accept_device` | `[{"op":"update","id":"DV-n","expected_version":..,"set":{"state":"ready"}}]`, or with a re-set-up device the update of the older record plus a `void` of the new one (FT-747) | accept a device that is `waiting`; the two-record form is still one approved action, and it is the only batch of two a step-up takes |
//! | `answer` | `{"op":"answer","id":"FT-n","expected_version":"v:n","answer":"<his words>"}` (+ `reason`) | answer a question (FT-1262, FT-1940): the question is open or asked, the answer is one of its choices or his own words (not blank), and the version is the one the page showed |
//! | `pin` / `unpin` | `{"op":"update","id":"CDX-n","expected_version":"v:n","set":{"pinned":true}}` (+ `reason`) | pin or unpin a Codex article (CLU CDX-002, FT-1557): the article is live, `set` holds `pinned` and nothing else, and the version is the one the page showed. Any other `update` is refused |
//! | `confirm` | `{"op":"confirm","id":"RL-n","expected_version":"v:n"}` (+ `digest` for a `PRC-n`, `reason`) | confirm a proposed rule or procedure at the version shown (FT-483) |
//! | `void` | `{"op":"void","id":"RL-n","expected_version":"v:n"}` (+ `reason`) | reject a proposed rule or procedure that was never confirmed (FT-483) |
//! | `retire` | `{"op":"retire","id":"RL-n","expected_version":"v:n","by":"RL-m"}` (+ `reason`) | retire a live rule at the version shown; `by` is another live rule or a decision Flynn decided himself (FT-483). The action digest also holds both versions |
//! | `unarchive_category` | `{"op":"unarchive_category","code":"home"}` (+ `reason`) | show a hidden area again, the area alone (TK-014) |
//!
//! **Many records on one check** (FT-2012, Flynn's yes 2026-12-30; FT-483).
//! A list of two to [`CONFIRM_BATCH_MAX`] ops is taken only when every op is
//! a `confirm` that names the version shown (`expected_version`), all of them
//! assets or all of them proposed rules, and no record is named twice.
//! Anything else in the list, or one op more, refuses the whole list before
//! any passkey prompt. The action digest names every id and version. A rule
//! that changed refuses the whole list: nothing is written. An asset that
//! changed before the prompt is left out and named by the Portal's route; one
//! that changed after it refuses the whole list. A procedure is confirmed one
//! at a time, with its files read.
//!
//! The category ops take a top-level code only: a code with a dot
//! (`home.solar`) is refused here, because a person needs no step-up for a
//! sub-category, and `kind` and `parent` are refused like any other extra key.
//!
//! Every other owner-only power stays out of reach: closing a question
//! unanswered, confirming an instruction, retiring an instruction or
//! procedure, any other write to a category record (a raw
//! `create`, `update`, `void` or restore), releasing another's claim,
//! any other change of an article, undoing the owner's or a person's own write, and
//! any `where`, `for_each` or template that would pick targets the passkey
//! check did not name.
//!
//! The action a step-up approves is named by [`action_digest`]: the session,
//! the plan id, each op with its target (for `add_category` the code and the
//! label), and the digest of the plan TRON made for them (which covers the
//! ops and every version the plan read). The Portal binds
//! the passkey challenge to it, so an assertion for one action cannot
//! approve another, and a change to the items in between changes nothing
//! that was approved: apply refuses it as a conflict.

use crate::principal::Principal;
use flynnos_items::canon::hash_value;
use flynnos_items::model::View;
use flynnos_items::plan::Refused;
use flynnos_items::schema::{Problem, Schema};
use serde_json::{Value, json};

/// The ops a step-up owner may run.
pub const STEP_UP_OPS: &[&str] = &[
    "confirm",
    "undo",
    "add_category",
    "archive_category",
    "unarchive_category",
    "answer",
    "pin",
    "unpin",
    "void",
    "retire",
];

/// The kinds a step-up may also confirm or reject, each at the version shown.
const RULE_KIND: &str = "rule";
const PROCEDURE_KIND: &str = "procedure";

/// The kind a step-up pin or unpin may target.
const PIN_KIND: &str = "article";

/// The kind a step-up `confirm` may target.
pub const CONFIRM_KIND: &str = "asset";

/// The most assets (FT-2012, Flynn's yes 2026-12-30) or rules (FT-483) one
/// passkey check confirms. The only lists of ops a step-up runs, besides a
/// device accept.
pub const CONFIRM_BATCH_MAX: usize = 25;

/// The status a question has before it is asked (a step-up may answer it
/// then, or once it is asked, the question kind's `asked` status).
pub const QUESTION_OPEN: &str = "open";

/// The role a receipt must have been stamped with for a step-up `undo`.
pub const UNDO_ROLE: &str = "agent";

/// The op name and what it acts on (the value of each key it takes, in a
/// fixed order: one target, or an area's code and label), for an op of a
/// step-up batch, or `None` when it is not one a step-up may run (the shape
/// alone, no state). Used by [`action_digest`] and [`check`].
fn op_target(op: &Value) -> Option<(&'static str, Vec<String>)> {
    let o = op.as_object()?;
    let name = o.get("op")?.as_str()?;
    // the one `update` a step-up runs, apart from an accept: a pin
    if name == "update" {
        return pin_target(o);
    }
    // the version that was shown is part of what is approved: without it a
    // change between the prompt and the finish would be confirmed too
    // (FT-2012, FT-483). The record's kind picks the check, later
    if name == "void" || name == "confirm" {
        return versioned_target(o, name);
    }
    let (op, keys): (_, &[&str]) = match name {
        "undo" => ("undo", &["receipt"]),
        "add_category" => ("add_category", &["code", "label"]),
        "archive_category" => ("archive_category", &["code"]),
        "unarchive_category" => ("unarchive_category", &["code"]),
        // the question, the version read and the pick: all three are approved
        "answer" => ("answer", &["id", "expected_version", "answer"]),
        // the rule, the version shown and what replaces it
        "retire" => ("retire", &["id", "expected_version", "by"]),
        _ => return None,
    };
    let extra = o
        .keys()
        .any(|k| !matches!(k.as_str(), "op" | "reason") && !keys.contains(&k.as_str()));
    if extra {
        return None;
    }
    // a category op names an area: never a sub-category (`area.sub`)
    if keys[0] == "code" && o.get("code")?.as_str()?.contains('.') {
        return None;
    }
    let target = keys
        .iter()
        .map(|k| Some(o.get(*k)?.as_str()?.to_owned()))
        .collect::<Option<Vec<_>>>()?;
    Some((op, target))
}

/// `confirm` (id, version and, for a procedure, digest) or `void` (id,
/// version) by its shape.
fn versioned_target(
    o: &serde_json::Map<String, Value>,
    name: &str,
) -> Option<(&'static str, Vec<String>)> {
    let op = if name == "void" { "void" } else { "confirm" };
    let digest = op == "confirm" && o.contains_key("digest");
    let extra = o.keys().any(|k| {
        !matches!(k.as_str(), "op" | "id" | "expected_version" | "reason")
            && !(digest && k == "digest")
    });
    if extra {
        return None;
    }
    let text = |k: &str| Some(o.get(k)?.as_str()?.to_owned());
    let mut target = vec![text("id")?, text("expected_version")?];
    if digest {
        target.push(text("digest")?);
    }
    Some((op, target))
}

/// `update` of `pinned` alone, by its shape: `pin` or `unpin`, with the id
/// and the version that was shown.
fn pin_target(o: &serde_json::Map<String, Value>) -> Option<(&'static str, Vec<String>)> {
    let extra = o.keys().any(|k| {
        !matches!(
            k.as_str(),
            "op" | "id" | "expected_version" | "set" | "reason"
        )
    });
    let set = o.get("set")?.as_object()?;
    if extra || set.len() != 1 {
        return None;
    }
    let op = if set.get("pinned")?.as_bool()? {
        "pin"
    } else {
        "unpin"
    };
    let text = |k: &str| Some(o.get(k)?.as_str()?.to_owned());
    Some((op, vec![text("id")?, text("expected_version")?]))
}

/// The stored parts of the `words` article a pin names, as one digest. Such an
/// article's text is its attached parts, and attaching one does not move the
/// item's version, so the approved action names them too (FT-1557). `None`
/// for any other batch.
fn words_parts(schema: &dyn Schema, view: &View, ops: &Value) -> Option<String> {
    let [op] = ops.as_array()?.as_slice() else {
        return None;
    };
    let ("pin" | "unpin", target) = op_target(op)? else {
        return None;
    };
    let id = flynnos_items::plan::parse_id(schema, target.first()?).ok()?;
    let it = view.items.get(&id)?;
    if it.fields.get("type").and_then(Value::as_str) != Some("words") {
        return None;
    }
    let mut parts: Vec<u64> = view
        .links_out(id)
        .into_iter()
        .filter(|l| l.ty == flynnos_items::model::ATTACHMENT && l.live())
        .map(|l| l.no)
        .collect();
    parts.sort_unstable();
    Some(hash_value(&json!(parts)))
}

/// A write that only accepts a waiting device (FT-747), by its shape alone:
/// the id that takes the `waiting` record's place in the ready list, never
/// more than this. `[update new {state: ready}]` is a plain accept, and
/// `[update old {state: ready, + the identity fields}, void new]` is the same
/// device set up again. Returns the new (waiting) record's id and the older
/// record's id. [`refuse_accept`] checks the state.
pub fn accept_shape(ops: &Value) -> Option<(String, Option<String>)> {
    let list = ops.as_array()?;
    let keys_ok = |o: &serde_json::Map<String, Value>, allowed: &[&str]| {
        o.keys().all(|k| allowed.contains(&k.as_str()))
    };
    let id_of = |o: &serde_json::Map<String, Value>| Some(o.get("id")?.as_str()?.to_owned());
    let update = |op: &Value| -> Option<(String, serde_json::Map<String, Value>)> {
        let o = op.as_object()?;
        if o.get("op")?.as_str()? != "update"
            || !keys_ok(o, &["op", "id", "expected_version", "set", "reason"])
        {
            return None;
        }
        let set = o.get("set")?.as_object()?.clone();
        (set.get("state")?.as_str()? == "ready").then_some(())?;
        Some((id_of(o)?, set))
    };
    match &list[..] {
        [one] => {
            let (id, set) = update(one)?;
            (set.len() == 1).then_some((id, None))
        }
        [first, second] => {
            let (old, set) = update(first)?;
            let o = second.as_object()?;
            if o.get("op")?.as_str()? != "void"
                || !keys_ok(o, &["op", "id", "expected_version", "reason"])
            {
                return None;
            }
            let new = id_of(o)?;
            let only_identity = set
                .keys()
                .all(|k| k == "state" || crate::device_accept::COPIED.contains(&k.as_str()));
            (only_identity && new != old).then_some((new, Some(old)))
        }
        _ => None,
    }
}

/// The versions of the two records of a retire, the rule and what replaces it:
/// a change to either after the passkey check was asked for is another action,
/// judged again under the writer lock. `None` for any other batch.
fn retire_versions(schema: &dyn Schema, view: &View, ops: &Value) -> Option<String> {
    let [op] = ops.as_array()?.as_slice() else {
        return None;
    };
    let ("retire", target) = op_target(op)? else {
        return None;
    };
    let version = |i: usize| {
        let id = flynnos_items::plan::parse_id(schema, target.get(i)?).ok()?;
        Some(flynnos_items::engine::version_token(
            view.items.get(&id)?.version,
        ))
    };
    Some(format!("{}+{}", version(0)?, version(2)?))
}

/// The action of plan `n` over the view as it is: [`action_digest`], with the
/// stored parts of a `words` article a pin names (FT-1557), or the versions of
/// a retire's two records (FT-483), added to the plan digest, so a change
/// there after the passkey check was asked for is another action.
pub(crate) fn action_now(
    schema: &dyn Schema,
    view: &View,
    session: &str,
    n: u64,
    ops: &Value,
    plan_digest: &str,
) -> String {
    match words_parts(schema, view, ops).or_else(|| retire_versions(schema, view, ops)) {
        Some(parts) => action_digest(session, n, ops, &format!("{plan_digest}+{parts}")),
        None => action_digest(session, n, ops, plan_digest),
    }
}

/// The digest a step-up approves: hex SHA-256 over the session, the plan id
/// `n`, each op with its target, and the plan digest. Two different actions,
/// the same action planned against other versions, or two identical plans
/// (different ids), never share one.
pub fn action_digest(session: &str, n: u64, ops: &Value, plan_digest: &str) -> String {
    // a device accept names the new record and the older one it replaces
    let named: Vec<Value> = if let Some((new, old)) = accept_shape(ops) {
        vec![json!(["accept_device", new, old.unwrap_or_default()])]
    } else {
        named_ops(ops)
    };
    hash_value(&json!({
        "v": 1,
        "what": "flynnos/owner-step-up",
        "session": session,
        "plan_id": n,
        "ops": named,
        "plan": plan_digest,
    }))
}

fn named_ops(ops: &Value) -> Vec<Value> {
    ops.as_array()
        .map(|l| {
            l.iter()
                .map(|o| match op_target(o) {
                    Some((op, target)) => std::iter::once(op.to_owned()).chain(target).collect(),
                    None => json!(["?", o]),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn not_permitted(path: String, message: impl Into<String>) -> Problem {
    Problem::new(path, "not_permitted", message)
        .fix("a passkey step-up confirms an asset, confirms or rejects a proposed rule or procedure, retires a live rule, undoes an agent's change, answers a question, pins or unpins an article (set holds pinned alone, with expected_version), or adds, hides or shows a top-level category; plan anything else as yourself")
}

/// Refuse a step-up owner's batch unless every op is one of
/// [`STEP_UP_OPS`] in its exact shape, on a live asset (`confirm`), a
/// receipt an agent wrote (`undo`) or a top-level category code (whether the
/// area exists is the op's own check). Any other principal passes untouched.
pub(crate) fn check(
    schema: &dyn Schema,
    view: &View,
    who: &Principal,
    ops: &Value,
) -> Result<(), Refused> {
    if !who.is_step_up() {
        return Ok(());
    }
    let Some(list) = ops.as_array() else {
        return Err(Refused::one(not_permitted(
            "/ops".into(),
            "a step-up runs a list of ops",
        )));
    };
    // accepting a waiting device: its own shape and its own state check
    if let Some((new, old)) = accept_shape(ops) {
        return match refuse_accept(schema, view, &new, old.as_deref(), ops) {
            None => Ok(()),
            Some(p) => Err(Refused {
                problems: vec![p],
                lead: Some("not_permitted"),
                ..Default::default()
            }),
        };
    }
    let mut problems = Vec::new();
    if list.is_empty() {
        problems.push(not_permitted("/ops".into(), "a step-up needs an op"));
    }
    if list.len() > 1
        && let Some(why) = refuse_list(schema, view, list)
    {
        return Err(Refused::one(not_permitted("/ops".into(), why)));
    }
    // a pin, an answer, a confirm or a reject is for the version that was shown, exactly: the
    // planner would plan a stale one again when the fields do not overlap
    // (FT-1557, FT-1940)
    if let Some(p) = stale_pin(schema, view, ops) {
        return Err(Refused {
            problems: vec![p],
            lead: Some("conflict"),
            ..Default::default()
        });
    }
    for (i, op) in list.iter().enumerate() {
        let path = format!("/ops/{i}");
        let Some((name, target)) = op_target(op) else {
            problems.push(not_permitted(
                path,
                format!(
                    "a passkey step-up may run only {} in their plain shape (op, its one target, reason; a confirm also names expected_version; pin and unpin are an update whose set holds pinned alone; a category op takes a top-level code)",
                    STEP_UP_OPS.join(", ")
                ),
            ));
            continue;
        };
        problems.extend(refuse_target(schema, view, name, &target, path));
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(Refused {
            problems,
            lead: Some("not_permitted"),
            ..Default::default()
        })
    }
}

/// The conflict of a pin, unpin, answer, confirm, reject or retire whose item is no
/// longer at the version that was shown. In a list of confirms one such record
/// is the conflict of the whole list.
pub(crate) fn stale_pin(schema: &dyn Schema, view: &View, ops: &Value) -> Option<Problem> {
    ops.as_array()?
        .iter()
        .enumerate()
        .find_map(|(i, op)| stale_op(schema, view, i, op))
}

fn stale_op(schema: &dyn Schema, view: &View, i: usize, op: &Value) -> Option<Problem> {
    let ("pin" | "unpin" | "answer" | "confirm" | "void" | "retire", target) = op_target(op)?
    else {
        return None;
    };
    let [id, shown, ..] = target.as_slice() else {
        return None;
    };
    let it = view
        .items
        .get(&flynnos_items::plan::parse_id(schema, id).ok()?)?;
    let now = flynnos_items::engine::version_token(it.version);
    (now != *shown).then(|| {
        Problem::new(
            format!("/ops/{i}/expected_version"),
            "conflict",
            format!("{id} changed since it was shown (now {now}); nothing was written"),
        )
    })
}

/// Why a list of two or more ops may not run on one check, if it may not.
/// It is a list of confirms of one kind, assets or rules, each naming the
/// version shown and each record once. The targets themselves are judged op by
/// op after this.
fn refuse_list(schema: &dyn Schema, view: &View, list: &[Value]) -> Option<String> {
    let neither = || {
        Some(format!(
            "a passkey step-up approves exactly one op, or a list of asset confirms or of rule confirms that each name their version; this list of {} is neither",
            list.len()
        ))
    };
    // by number, so two spellings of one id are still one record
    let mut ids = std::collections::BTreeSet::new();
    let mut kinds = std::collections::BTreeSet::new();
    for op in list {
        let Some(("confirm", target)) = op_target(op) else {
            return neither();
        };
        let (Some(id), 2) = (target.first(), target.len()) else {
            return neither();
        };
        let Ok(id) = flynnos_items::plan::parse_id(schema, id) else {
            return neither();
        };
        match view.items.get(&id).map(|it| it.kind.as_str()) {
            Some(kind @ (CONFIRM_KIND | RULE_KIND)) => kinds.insert(kind),
            _ => return neither(),
        };
        ids.insert(id);
    }
    if kinds.len() > 1 {
        return neither();
    }
    if list.len() > CONFIRM_BATCH_MAX {
        return Some(format!(
            "one passkey check confirms at most {CONFIRM_BATCH_MAX} records; this list has {}",
            list.len()
        ));
    }
    (ids.len() != list.len()).then(|| "a list of confirms names each record once".into())
}

/// Why a step-up may not run this device accept, if it may not: the new
/// record must be a device that is `waiting`, the older (if any) a device that
/// is `ready`, and what the older record takes over must be exactly the new
/// record's own identity fields, so a step-up changes nothing else.
fn refuse_accept(
    schema: &dyn Schema,
    view: &View,
    new: &str,
    old: Option<&str>,
    ops: &Value,
) -> Option<Problem> {
    let get = |id: &str| {
        flynnos_items::plan::parse_id(schema, id)
            .ok()
            .and_then(|id| view.items.get(&id))
            .filter(|it| it.kind == "device" && !it.voided && it.closed.is_none())
    };
    let state = |it: &flynnos_items::model::ItemState| {
        it.fields
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let bad = |m: String| Some(not_permitted("/ops/0".into(), m));
    let Some(n) = get(new).filter(|it| state(it) == "waiting") else {
        return bad(format!(
            "a passkey step-up accepts only a device that is waiting; {new} is not one"
        ));
    };
    if let Err(m) = crate::device_accept::fully_shown(n) {
        return bad(format!("{new} cannot be approved here: {m}"));
    }
    let Some(old) = old else {
        // a plain accept: no other device on the list has this name
        return crate::device_accept::name_taken(view, n).map(|t| {
            not_permitted(
                "/ops/0".into(),
                format!(
                    "{} has the same name; say it is the same device set up again, or give this one another name first",
                    flynnos_items::ids::display(t.id)
                ),
            )
        });
    };
    let Some(o) = get(old).filter(|it| state(it) == "ready") else {
        return bad(format!(
            "a passkey step-up replaces only a device that is ready; {old} is not one"
        ));
    };
    if crate::device_accept::reach_of(o) != crate::device_accept::reach_of(n) {
        return bad(format!(
            "{old} and {new} are not reached the same way (ssh and screen): not the same device set up again"
        ));
    }
    // the same device set up again carries the same name
    if !crate::device_accept::same_name(
        o.fields.get("name").and_then(Value::as_str).unwrap_or(""),
        n.fields.get("name").and_then(Value::as_str).unwrap_or(""),
    ) {
        return bad(format!("{old} and {new} do not have the same name"));
    }
    let set = ops[0]["set"].as_object()?;
    let want = crate::device_accept::replaces_set(n);
    (Value::Object(set.clone()) != want).then(|| {
        not_permitted(
            "/ops/0/set".into(),
            "a passkey step-up hands over only the new device's own identity",
        )
    })
}

/// Why a step-up may not run op `name` on `target` in this state, if it may
/// not. Every op of [`STEP_UP_OPS`] has its own arm; one without is refused.
fn refuse_target(
    schema: &dyn Schema,
    view: &View,
    name: &str,
    targets: &[String],
    path: String,
) -> Option<Problem> {
    let target = targets.first().map(String::as_str).unwrap_or("");
    match name {
        "confirm" | "void" => {
            let kind = flynnos_items::plan::parse_id(schema, target)
                .ok()
                .and_then(|id| view.items.get(&id))
                .filter(|it| !it.voided)
                .map(|it| it.kind.as_str());
            match kind {
                // an asset is confirmed by its id and version alone
                Some(CONFIRM_KIND) if name == "confirm" && targets.len() == 2 => None,
                Some(RULE_KIND | PROCEDURE_KIND) => {
                    refuse_proposal(schema, view, name, targets, path)
                }
                _ => Some(not_permitted(
                    format!("{path}/id"),
                    format!(
                        "a passkey step-up confirms only an asset or a proposed rule or procedure, and rejects only the last two; {target} is not one for this"
                    ),
                )),
            }
        }
        "undo" => {
            let role = crate::undo::parse_receipt(Some(&Value::String(target.to_owned())))
                .and_then(|rc| view.journal.get(&rc))
                .and_then(|j| j.blob.str("role"));
            (role.as_deref() != Some(UNDO_ROLE)).then(|| {
                not_permitted(
                    format!("{path}/receipt"),
                    format!(
                        "a passkey step-up undoes only an agent's change; {target} was written by {}",
                        role.as_deref().unwrap_or("no agent")
                    ),
                )
            })
        }
        "retire" => refuse_retire(schema, view, targets, &path),
        "answer" => refuse_answer(schema, view, targets, &path),
        "pin" | "unpin" => {
            let live = flynnos_items::plan::parse_id(schema, target)
                .ok()
                .and_then(|id| view.items.get(&id))
                .is_some_and(|it| it.kind == PIN_KIND && !it.voided);
            (!live).then(|| {
                not_permitted(
                    format!("{path}/id"),
                    format!("a passkey step-up pins only an article; {target} is not one"),
                )
            })
        }
        // the shape said it all (an area's code)
        "add_category" | "archive_category" | "unarchive_category" => None,
        // an op added to `op_target` without a check of its own here
        _ => Some(not_permitted(
            path,
            format!("a passkey step-up has no check for {name}, so it may not run it"),
        )),
    }
}

/// Why a step-up may not confirm (`targets`: id, version and, for a
/// procedure, digest) or reject (id, version) this record, if it may not.
fn refuse_proposal(
    schema: &dyn Schema,
    view: &View,
    name: &str,
    targets: &[String],
    path: String,
) -> Option<Problem> {
    let id = targets.first().map(String::as_str).unwrap_or("");
    let it = flynnos_items::plan::parse_id(schema, id)
        .ok()
        .and_then(|n| view.items.get(&n))
        .filter(|it| !it.voided && [RULE_KIND, PROCEDURE_KIND].contains(&it.kind.as_str()));
    let proposed = it.filter(|it| {
        it.fields
            .get("state")
            .and_then(Value::as_str)
            .is_none_or(|s| s == "proposed")
    });
    let Some(it) = proposed else {
        return Some(not_permitted(
            format!("{path}/id"),
            format!(
                "a passkey step-up confirms or rejects only a proposed rule or procedure; {id} is not one"
            ),
        ));
    };
    if name == "void" {
        return it.fields.contains_key("confirmed_hash").then(|| {
            not_permitted(
                format!("{path}/id"),
                format!("{id} was confirmed before, so rejecting it would remove the whole record"),
            )
        });
    }
    // a procedure is confirmed with the digest that was read, a rule without
    let wanted = if it.kind == PROCEDURE_KIND { 3 } else { 2 };
    (targets.len() != wanted).then(|| {
        not_permitted(
            format!("{path}/digest"),
            format!("{id}: a procedure is confirmed with its digest, a rule without one"),
        )
    })
}

/// Is decision `it` one Flynn decided himself? It is `decided`, and the write
/// that last set that status was his (the owner, or him signed in on the
/// Portal). An agent can write a decision, its title and `decided` too, so the
/// status alone says nothing (FT-483). A decided decision is frozen to agents
/// (RC-016). A legacy decision has no status, so it never counts here.
pub fn flynn_decided(view: &View, it: &flynnos_items::model::ItemState) -> bool {
    !it.voided
        && it.kind == "decision"
        && it.fields.get("status").and_then(Value::as_str) == Some("decided")
        && clu::set_by_owner(view, it.id, "status")
}

/// Why a step-up may not retire this (`targets`: id, version and what
/// replaces it): the id must be a live rule, and `by` another live rule or a
/// decision Flynn decided ([`flynn_decided`]).
fn refuse_retire(
    schema: &dyn Schema,
    view: &View,
    targets: &[String],
    path: &str,
) -> Option<Problem> {
    let [id, _version, by] = targets else {
        return Some(not_permitted(
            path.into(),
            "a retire names a rule, its version and what replaces it",
        ));
    };
    let item = |s: &str| {
        flynnos_items::plan::parse_id(schema, s)
            .ok()
            .and_then(|n| view.items.get(&n))
            .filter(|it| !it.voided)
    };
    let live_rule = |it: &flynnos_items::model::ItemState| {
        it.kind == RULE_KIND && it.fields.get("state").and_then(Value::as_str) == Some("live")
    };
    let Some(rule) = item(id).filter(|it| live_rule(it)) else {
        return Some(not_permitted(
            format!("{path}/id"),
            format!("a passkey step-up retires only a live rule; {id} is not one"),
        ));
    };
    let replaces =
        item(by).is_some_and(|it| it.id != rule.id && (live_rule(it) || flynn_decided(view, it)));
    (!replaces).then(|| {
        not_permitted(
            format!("{path}/by"),
            format!("{by} is neither another live rule nor a decision Flynn decided"),
        )
    })
}

/// Why a step-up may not run this answer, if it may not (FT-1262): the id
/// must be a live question that is still open or asked, and the answer must
/// not be blank. It is the owner's own words (FT-1940): one of the choices or
/// anything else, signed exactly as sent (the length cap is the field's). `targets` is the id, the
/// version read and the answer; the version is checked by the planner and
/// bound into the action digest.
fn refuse_answer(
    schema: &dyn Schema,
    view: &View,
    targets: &[String],
    path: &str,
) -> Option<Problem> {
    let [id, _version, answer] = targets else {
        return Some(not_permitted(
            path.into(),
            "an answer names a question, its version and its choice",
        ));
    };
    let Some(q) = schema.questions() else {
        return Some(not_permitted(
            path.into(),
            "this model has no questions to answer",
        ));
    };
    let item = flynnos_items::plan::parse_id(schema, id)
        .ok()
        .and_then(|n| view.items.get(&n))
        .filter(|it| it.kind == q.kind && !it.voided && it.closed.is_none());
    let Some(item) = item else {
        return Some(not_permitted(
            format!("{path}/id"),
            format!(
                "a passkey step-up answers only a question that is still open; {id} is not one"
            ),
        ));
    };
    let status = item
        .fields
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("");
    if status != QUESTION_OPEN && status != q.asked {
        return Some(not_permitted(
            format!("{path}/id"),
            format!(
                "{id} is already {status}; a passkey step-up answers only an open or asked question"
            ),
        ));
    }
    answer.trim().is_empty().then(|| {
        not_permitted(
            format!("{path}/answer"),
            format!("an answer to {id} cannot be blank"),
        )
    })
}

/// A passkey step-up owner's write says so in its journal record: the
/// channel (`web`) and the passkey's short id, beside the role
/// (`owner`), so history and the brief show Flynn's own act. Other writes
/// are unchanged.
pub(crate) fn marks(blob: &mut Value, who: &Principal) {
    model_mark(blob, who);
    if let Some(id) = who.passkey() {
        blob["channel"] = json!(who.channel().as_str());
        blob["passkey"] = json!(id);
    }
}

/// The model the caller claims (RL-77), in the journal record beside the
/// role, and the caller's extra receipt keys
/// ([`Principal::with_server`], [`Principal::with_asked`]). `blob` is
/// free-form: the store never reads these, and no record's encoding changes.
/// An extra never replaces a key the blob already has.
pub(crate) fn model_mark(blob: &mut Value, who: &Principal) {
    if let Some(m) = who.model() {
        blob["model"] = json!(m);
    }
    if let Value::Object(o) = blob {
        for (k, v) in who.extras() {
            o.entry(k).or_insert_with(|| v.clone());
        }
    }
}

/// The request hash of a write by `who`: `request`, plus what the caller asked
/// to have on the receipt ([`Principal::with_asked`]) when there is any.
/// Without it the hash is that of `request` alone.
pub(crate) fn request_hash(mut request: Value, who: &Principal) -> String {
    if !who.asked().is_empty() {
        request["asked"] = json!(who.asked());
    }
    hash_value(&request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_plain_shapes_name_a_target() {
        assert_eq!(
            op_target(
                &json!({"op": "confirm", "id": "AS-1", "expected_version": "v:1", "reason": "seen it"})
            ),
            Some(("confirm", vec!["AS-1".into(), "v:1".into()]))
        );
        assert_eq!(
            op_target(&json!({"op": "undo", "receipt": "rc-4"})),
            Some(("undo", vec!["rc-4".into()]))
        );
        assert_eq!(
            op_target(
                &json!({"op": "answer", "id": "FT-1", "expected_version": "v:2", "answer": "approve", "reason": "r"})
            ),
            Some((
                "answer",
                vec!["FT-1".into(), "v:2".into(), "approve".into()]
            ))
        );
        assert_eq!(
            op_target(&json!({"op": "add_category", "label": "Home", "code": "home"})),
            Some(("add_category", vec!["home".into(), "Home".into()]))
        );
        for op in ["archive_category", "unarchive_category"] {
            assert_eq!(
                op_target(&json!({"op": op, "code": "home", "reason": "r"})).map(|t| t.1),
                Some(vec!["home".to_owned()])
            );
        }
        for bad in [
            json!({"op": "confirm", "id": "AS-1"}),
            json!({"op": "confirm", "id": "AS-1", "expected_version": "v:1", "where": {"all": true}}),
            json!({"op": "confirm", "where": {"all": true}}),
            json!({"op": "undo", "receipt": "rc-4", "id": "FT-1"}),
            json!({"op": "update", "id": "AS-1", "set": {"confirm": "confirmed"}}),
            json!({"op": "answer", "id": "FT-1", "answer": "yes"}),
            json!({"op": "answer", "id": "FT-1", "expected_version": "v:1", "answer": "yes", "where": {"all": true}}),
            json!({"op": "answer", "id": "FT-1", "expected_version": "v:1", "answer": 3}),
            json!({"op": "release", "claim": "cl-1"}),
            json!({"op": "for_each", "values": [1], "template": {"op": "confirm"}}),
            json!({"op": "confirm", "id": 3}),
            json!("confirm"),
            json!({"op": "add_category", "code": "home.solar", "label": "Solar"}),
            json!({"op": "add_category", "code": "solar", "label": "Solar", "parent": "home"}),
            json!({"op": "add_category", "code": "home", "label": "Home", "kind": "category"}),
            json!({"op": "add_category", "code": "home"}),
            json!({"op": "add_category", "code": "home", "label": 3}),
            json!({"op": "archive_category", "code": "home.solar"}),
            json!({"op": "archive_category", "code": "home", "label": "Home"}),
            json!({"op": "archive_category", "code": ["home"]}),
            json!({"op": "unarchive_category", "code": "home.solar"}),
            json!({"op": "unarchive_category", "id": "CAT-1"}),
            json!({"op": "merge_tags", "from": ["a"], "into": "b"}),
        ] {
            assert_eq!(op_target(&bad), None, "{bad}");
        }
    }

    #[test]
    fn only_an_update_of_pinned_alone_is_a_pin() {
        let pin = |set: Value| json!({"op": "update", "id": "CDX-1", "expected_version": "v:2", "set": set, "reason": "r"});
        let named = |op: &str| Some((op.to_owned(), vec!["CDX-1".to_owned(), "v:2".to_owned()]));
        let target = |v: &Value| op_target(v).map(|(o, t)| (o.to_owned(), t));
        assert_eq!(target(&pin(json!({"pinned": true}))), named("pin"));
        assert_eq!(target(&pin(json!({"pinned": false}))), named("unpin"));
        for bad in [
            pin(json!({"pinned": true, "body": "x"})),
            pin(json!({"pinned": "yes"})),
            pin(json!({"favorite": true})),
            json!({"op": "update", "id": "CDX-1", "set": {"pinned": true}}),
            json!({"op": "update", "id": "CDX-1", "expected_version": "v:2", "set": {"pinned": true}, "unset": ["why"]}),
            json!({"op": "update", "expected_version": "v:2", "set": {"pinned": true}, "where": {"all": true}}),
        ] {
            assert_eq!(op_target(&bad), None, "{bad}");
        }
        let d = |set: Value| action_digest("s1", 1, &json!([pin(set)]), "p1");
        assert_ne!(d(json!({"pinned": true})), d(json!({"pinned": false})));
    }

    #[test]
    fn only_the_two_plain_accept_shapes_are_an_accept() {
        let up = |id: &str, set: Value| json!({"op": "update", "id": id, "expected_version": "v:1", "set": set});
        let void =
            |id: &str| json!({"op": "void", "id": id, "expected_version": "v:1", "reason": "r"});
        assert_eq!(
            accept_shape(&json!([up("DV-2", json!({"state": "ready"}))])),
            Some(("DV-2".into(), None))
        );
        assert_eq!(
            accept_shape(&json!([
                up("DV-1", json!({"state": "ready", "port": 22})),
                void("DV-2")
            ])),
            Some(("DV-2".into(), Some("DV-1".into())))
        );
        for bad in [
            json!([up("DV-2", json!({"state": "ready", "name": "x"}))]),
            json!([up("DV-2", json!({"state": "retired"}))]),
            json!([up("DV-2", json!({"notes": "x"}))]),
            json!([
                up("DV-1", json!({"state": "ready", "name": "x"})),
                void("DV-2")
            ]),
            json!([up("DV-1", json!({"state": "ready"})), void("DV-1")]),
            json!([
                up("DV-1", json!({"state": "ready"})),
                up("DV-2", json!({"state": "ready"}))
            ]),
            json!([void("DV-2")]),
            json!([
                up("DV-1", json!({"state": "ready"})),
                void("DV-2"),
                void("DV-3")
            ]),
            json!([{"op": "update", "id": "DV-2", "set": {"state": "ready"}, "where": {"all": true}}]),
        ] {
            assert_eq!(accept_shape(&bad), None, "{bad}");
        }
    }

    #[test]
    fn the_digest_of_a_device_accept_names_both_records() {
        let up = |id: &str| json!({"op": "update", "id": id, "expected_version": "v:1", "set": {"state": "ready"}});
        let void = |id: &str| json!({"op": "void", "id": id, "expected_version": "v:1"});
        let d = |ops: Value| action_digest("s1", 1, &ops, "p1");
        let both = d(json!([up("DV-1"), void("DV-2")]));
        assert_eq!(both, d(json!([up("DV-1"), void("DV-2")])));
        assert_ne!(
            both,
            d(json!([up("DV-3"), void("DV-2")])),
            "another older record"
        );
        assert_ne!(
            both,
            d(json!([up("DV-1"), void("DV-4")])),
            "another new record"
        );
        assert_ne!(both, d(json!([up("DV-2")])), "a plain accept");
    }

    #[test]
    fn the_refusal_names_pin_and_unpin_among_the_step_up_ops() {
        assert!(STEP_UP_OPS.contains(&"pin") && STEP_UP_OPS.contains(&"unpin"));
        let who = Principal::web_owner("flynn", "portal:s1", "pk-1");
        let schema = flynnos_items::TestSchema::default();
        let ops = json!([{"op": "merge_tags"}]);
        let r = check(&schema, &View::default(), &who, &ops).expect_err("refused");
        let said = &r.problems[0].message;
        assert!(said.contains("pin, unpin"), "{said}");
        assert!(said.contains("set holds pinned alone"), "{said}");
    }

    #[test]
    fn an_op_without_a_check_of_its_own_is_refused() {
        let schema = flynnos_items::TestSchema::default();
        let view = View::default();
        let refuse =
            |op: &str| refuse_target(&schema, &view, op, &["home".to_owned()], "/ops/0".into());
        for op in ["add_category", "archive_category", "unarchive_category"] {
            assert!(refuse(op).is_none(), "{op}");
        }
        for op in ["merge_tags", "update", "some_later_op"] {
            let p = refuse(op).expect("refused");
            assert_eq!(p.code, "not_permitted", "{op}");
        }
    }

    #[test]
    fn the_action_digest_names_the_session_the_targets_and_the_plan() {
        let a = json!([{"op": "confirm", "id": "AS-1", "expected_version": "v:1"}]);
        let d = action_digest("s1", 1, &a, "p1");
        assert_eq!(d.len(), 64);
        assert_eq!(d, action_digest("s1", 1, &a, "p1"));
        // a reason is not part of what is approved; everything else is
        let with_reason =
            json!([{"op": "confirm", "id": "AS-1", "expected_version": "v:1", "reason": "x"}]);
        assert_eq!(d, action_digest("s1", 1, &with_reason, "p1"));
        for other in [
            action_digest("s2", 1, &a, "p1"),
            action_digest(
                "s1",
                1,
                &json!([{"op": "confirm", "id": "AS-2", "expected_version": "v:1"}]),
                "p1",
            ),
            action_digest(
                "s1",
                1,
                &json!([{"op": "confirm", "id": "AS-1", "expected_version": "v:2"}]),
                "p1",
            ),
            action_digest("s1", 1, &json!([{"op": "undo", "receipt": "AS-1"}]), "p1"),
            action_digest("s1", 1, &a, "p2"),
            // the same ops and plan digest under another plan id
            action_digest("s1", 2, &a, "p1"),
        ] {
            assert_ne!(d, other);
        }
    }

    #[test]
    fn the_action_digest_of_a_new_area_covers_its_code_and_its_label() {
        let add = |code: &str, label: &str| {
            let ops = json!([{"op": "add_category", "code": code, "label": label}]);
            // the same plan digest on purpose: the op alone must tell them apart
            action_digest("s1", 1, &ops, "p1")
        };
        let d = add("home", "Home");
        assert_eq!(d, add("home", "Home"));
        assert_ne!(d, add("home", "Garden"), "another label");
        assert_ne!(d, add("garden", "Home"), "another code");
        assert_ne!(
            action_digest(
                "s1",
                1,
                &json!([{"op": "archive_category", "code": "home"}]),
                "p1"
            ),
            action_digest(
                "s1",
                1,
                &json!([{"op": "unarchive_category", "code": "home"}]),
                "p1"
            ),
        );
    }
}

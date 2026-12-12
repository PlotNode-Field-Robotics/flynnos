//! What a fresh Portal passkey lets Flynn do as the owner (FT-466, RL-55).
//!
//! [`Principal::web_owner`] is the owner on the web channel, made by the
//! Portal's step-up route after a fresh passkey assertion for one action.
//! It is not the owner for everything: TRON lets it run exactly these ops,
//! each in exactly this shape, and refuses any batch with anything else
//! (`not_permitted`, nothing planned). One step-up approves exactly one op: a
//! list of two or more is refused, so one touch never approves a batch:
//!
//! | op | shape | what it is |
//! |---|---|---|
//! | `confirm` | `{"op":"confirm","id":"AS-n"}` (+ `reason`) | confirm a card in the Review stack: an asset, whatever its assessment (CLU AS-002 lets the owner) |
//! | `undo` | `{"op":"undo","receipt":"rc-n"}` (+ `reason`) | undo a change an agent made (the receipt's stamped role is `agent`), inside the usual undo window |
//! | `add_category` | `{"op":"add_category","code":"home","label":"Home"}` (+ `reason`) | add a top-level ticket category (an area); CLU TK-010 lets only the owner (FT-685) |
//! | `archive_category` | `{"op":"archive_category","code":"home"}` (+ `reason`) | hide an area, and with it its live sub-categories (TK-014) |
//! | `unarchive_category` | `{"op":"unarchive_category","code":"home"}` (+ `reason`) | show a hidden area again, the area alone (TK-014) |
//!
//! The category ops take a top-level code only: a code with a dot
//! (`home.solar`) is refused here, because a person needs no step-up for a
//! sub-category, and `kind` and `parent` are refused like any other extra key.
//!
//! Every other owner-only power stays out of reach: answering or closing a
//! question, confirming or retiring a rule, instruction or procedure (the
//! records plugin's `confirm`), any other write to a category record (a raw
//! `create`, `update`, `void` or restore), releasing another's claim,
//! pinning in the Codex, undoing the owner's or a person's own write, and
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
];

/// The kind a step-up `confirm` may target.
pub const CONFIRM_KIND: &str = "asset";

/// The role a receipt must have been stamped with for a step-up `undo`.
pub const UNDO_ROLE: &str = "agent";

/// The op name and what it acts on (the value of each key it takes, in a
/// fixed order: one target, or an area's code and label), for an op of a
/// step-up batch, or `None` when it is not one a step-up may run (the shape
/// alone, no state). Used by [`action_digest`] and [`check`].
fn op_target(op: &Value) -> Option<(&'static str, Vec<String>)> {
    let o = op.as_object()?;
    let name = o.get("op")?.as_str()?;
    let (op, keys): (_, &[&str]) = match name {
        "confirm" => ("confirm", &["id"]),
        "undo" => ("undo", &["receipt"]),
        "add_category" => ("add_category", &["code", "label"]),
        "archive_category" => ("archive_category", &["code"]),
        "unarchive_category" => ("unarchive_category", &["code"]),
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

/// The digest a step-up approves: hex SHA-256 over the session, the plan id
/// `n`, each op with its target, and the plan digest. Two different actions,
/// the same action planned against other versions, or two identical plans
/// (different ids), never share one.
pub fn action_digest(session: &str, n: u64, ops: &Value, plan_digest: &str) -> String {
    let named: Vec<Value> = ops
        .as_array()
        .map(|l| {
            l.iter()
                .map(|o| match op_target(o) {
                    Some((op, target)) => std::iter::once(op.to_owned()).chain(target).collect(),
                    None => json!(["?", o]),
                })
                .collect()
        })
        .unwrap_or_default();
    hash_value(&json!({
        "v": 1,
        "what": "flynnos/owner-step-up",
        "session": session,
        "plan_id": n,
        "ops": named,
        "plan": plan_digest,
    }))
}

fn not_permitted(path: String, message: impl Into<String>) -> Problem {
    Problem::new(path, "not_permitted", message)
        .fix("a passkey step-up confirms an asset, undoes an agent's change, or adds, hides or shows a top-level category; plan anything else as yourself")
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
    let mut problems = Vec::new();
    if list.is_empty() {
        problems.push(not_permitted("/ops".into(), "a step-up needs an op"));
    }
    if list.len() > 1 {
        return Err(Refused::one(not_permitted(
            "/ops".into(),
            format!(
                "a passkey step-up approves exactly one op; this list has {}",
                list.len()
            ),
        )));
    }
    for (i, op) in list.iter().enumerate() {
        let path = format!("/ops/{i}");
        let Some((name, target)) = op_target(op) else {
            problems.push(not_permitted(
                path,
                format!(
                    "a passkey step-up may run only {} in their plain shape (op, its one target, reason; a category op takes a top-level code)",
                    STEP_UP_OPS.join(", ")
                ),
            ));
            continue;
        };
        problems.extend(refuse_target(schema, view, name, &target[0], path));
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

/// Why a step-up may not run op `name` on `target` in this state, if it may
/// not. Every op of [`STEP_UP_OPS`] has its own arm; one without is refused.
fn refuse_target(
    schema: &dyn Schema,
    view: &View,
    name: &str,
    target: &str,
    path: String,
) -> Option<Problem> {
    match name {
        "confirm" => {
            let kind = flynnos_items::plan::parse_id(schema, target)
                .ok()
                .and_then(|id| view.items.get(&id))
                .filter(|it| !it.voided)
                .map(|it| it.kind.as_str());
            (kind != Some(CONFIRM_KIND)).then(|| {
                not_permitted(
                    format!("{path}/id"),
                    format!("a passkey step-up confirms only an asset; {target} is not one"),
                )
            })
        }
        "undo" => {
            let role = crate::undo::parse_receipt(Some(&Value::String(target.to_owned())))
                .and_then(|rc| view.journal.get(&rc))
                .and_then(|j| j.blob.get("role"))
                .and_then(Value::as_str);
            (role != Some(UNDO_ROLE)).then(|| {
                not_permitted(
                    format!("{path}/receipt"),
                    format!(
                        "a passkey step-up undoes only an agent's change; {target} was written by {}",
                        role.unwrap_or("no agent")
                    ),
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

/// A passkey step-up owner's write says so in its journal record: the
/// channel (`web`) and the passkey's short id, beside the role
/// (`owner`), so history and the brief show Flynn's own act. Other writes
/// are unchanged.
pub(crate) fn marks(blob: &mut Value, who: &Principal) {
    if let Some(id) = who.passkey() {
        blob["channel"] = json!(who.channel().as_str());
        blob["passkey"] = json!(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_plain_shapes_name_a_target() {
        assert_eq!(
            op_target(&json!({"op": "confirm", "id": "AS-1", "reason": "seen it"})),
            Some(("confirm", vec!["AS-1".into()]))
        );
        assert_eq!(
            op_target(&json!({"op": "undo", "receipt": "rc-4"})),
            Some(("undo", vec!["rc-4".into()]))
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
            json!({"op": "confirm", "id": "AS-1", "where": {"all": true}}),
            json!({"op": "confirm", "where": {"all": true}}),
            json!({"op": "undo", "receipt": "rc-4", "id": "FT-1"}),
            json!({"op": "update", "id": "AS-1", "set": {"confirm": "confirmed"}}),
            json!({"op": "answer", "id": "FT-1", "answer": "yes"}),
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
    fn an_op_without_a_check_of_its_own_is_refused() {
        let schema = flynnos_items::TestSchema::default();
        let view = View::default();
        let refuse = |op: &str| refuse_target(&schema, &view, op, "home", "/ops/0".into());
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
        let a = json!([{"op": "confirm", "id": "AS-1"}]);
        let d = action_digest("s1", 1, &a, "p1");
        assert_eq!(d.len(), 64);
        assert_eq!(d, action_digest("s1", 1, &a, "p1"));
        // a reason is not part of what is approved; everything else is
        let with_reason = json!([{"op": "confirm", "id": "AS-1", "reason": "x"}]);
        assert_eq!(d, action_digest("s1", 1, &with_reason, "p1"));
        for other in [
            action_digest("s2", 1, &a, "p1"),
            action_digest("s1", 1, &json!([{"op": "confirm", "id": "AS-2"}]), "p1"),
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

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
//!
//! Every other owner-only power stays out of reach: answering or closing a
//! question, confirming or retiring a rule, instruction or procedure (the
//! records plugin's `confirm`), categories, releasing another's claim,
//! pinning in the Codex, undoing the owner's or a person's own write, and
//! any `where`, `for_each` or template that would pick targets the passkey
//! check did not name.
//!
//! The action a step-up approves is named by [`action_digest`]: the session,
//! the plan id, each op with its target, and the digest of the plan TRON made for them
//! (which covers the ops and every version the plan read). The Portal binds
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
pub const STEP_UP_OPS: &[&str] = &["confirm", "undo"];

/// The kind a step-up `confirm` may target.
pub const CONFIRM_KIND: &str = "asset";

/// The role a receipt must have been stamped with for a step-up `undo`.
pub const UNDO_ROLE: &str = "agent";

/// The op name and its one target, for each op of a step-up batch, or
/// `None` when an op is not one a step-up may run (the shape alone, no
/// state). Used by [`action_digest`] and [`check`].
fn op_target(op: &Value) -> Option<(&'static str, String)> {
    let o = op.as_object()?;
    let name = o.get("op")?.as_str()?;
    let (op, key) = match name {
        "confirm" => ("confirm", "id"),
        "undo" => ("undo", "receipt"),
        _ => return None,
    };
    let extra = o
        .keys()
        .any(|k| !matches!(k.as_str(), "op" | "reason") && k != key);
    if extra {
        return None;
    }
    Some((op, o.get(key)?.as_str()?.to_owned()))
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
                    Some((op, target)) => json!([op, target]),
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
        .fix("a passkey step-up confirms an asset or undoes an agent's change; plan anything else as yourself")
}

/// Refuse a step-up owner's batch unless every op is one of
/// [`STEP_UP_OPS`] in its exact shape, on a live asset (`confirm`) or a
/// receipt an agent wrote (`undo`). Any other principal passes untouched.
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
                    "a passkey step-up may run only {} in their plain shape (op, its one target, reason)",
                    STEP_UP_OPS.join(" and ")
                ),
            ));
            continue;
        };
        match name {
            "confirm" => {
                let kind = flynnos_items::plan::parse_id(schema, &target)
                    .ok()
                    .and_then(|id| view.items.get(&id))
                    .filter(|it| !it.voided)
                    .map(|it| it.kind.as_str());
                if kind != Some(CONFIRM_KIND) {
                    problems.push(not_permitted(
                        format!("{path}/id"),
                        format!("a passkey step-up confirms only an asset; {target} is not one"),
                    ));
                }
            }
            _ => {
                let role = crate::undo::parse_receipt(Some(&Value::String(target.clone())))
                    .and_then(|rc| view.journal.get(&rc))
                    .and_then(|j| j.blob.get("role"))
                    .and_then(Value::as_str);
                if role != Some(UNDO_ROLE) {
                    problems.push(not_permitted(
                        format!("{path}/receipt"),
                        format!(
                            "a passkey step-up undoes only an agent's change; {target} was written by {}",
                            role.unwrap_or("no agent")
                        ),
                    ));
                }
            }
        }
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
            Some(("confirm", "AS-1".into()))
        );
        assert_eq!(
            op_target(&json!({"op": "undo", "receipt": "rc-4"})),
            Some(("undo", "rc-4".into()))
        );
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
        ] {
            assert_eq!(op_target(&bad), None, "{bad}");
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
}

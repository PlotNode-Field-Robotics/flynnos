//! Kora scoring ops in `plan` and `apply` (FT-1363): `kora_score` marks one
//! suggestion or a group of them (by playbook, device and day) right,
//! wrong, noise or missed, and `kora_miss` records a miss Kora never saw.
//! They are ops of the two existing tools, so the tool list does not grow.
//!
//! The kernel here only routes. Kora (the daemon's, behind
//! [`crate::brief::BriefCfg::kora_score_plan`]) parses the ops, counts the
//! rows each one covers in the plan, and writes the marks at `apply`. Who
//! marked is taken from the connection: the agent name and session of the
//! caller and the door (`remote`, `local`, `ssh`, `http`) the transport
//! saw, never from a key of the call. A mark made here is an agent's: it is
//! never shown or counted as Flynn's, and Flynn's own mark on the same row
//! wins over it. Turning an action on stays the owner's decision (RL-55);
//! marks are evidence, not permission.

use crate::brief::{KoraCaller, KoraRefusal};
use crate::core::{Core, Ident, arg_refused};
use crate::result::{CODES, error, read_ok, write_done, write_refused};
use flynnos_items::model::Actor;
use rmcp::model::CallToolResult;
use serde_json::{Value, json};

/// The op names this module takes.
pub const OPS: [&str; 2] = ["kora_score", "kora_miss"];

/// The plan ids Kora's scoring makes (`pl-k` and a random number): they never
/// collide with the kernel's `pl-<number>`.
pub const PLAN_PREFIX: &str = "pl-k";

fn is_kora_op(o: &Value) -> bool {
    o["op"].as_str().is_some_and(|n| OPS.contains(&n))
}

/// Is every op of this batch a Kora scoring op?
pub(crate) fn is_batch(ops: &Value) -> bool {
    ops.as_array()
        .is_some_and(|a| !a.is_empty() && a.iter().all(is_kora_op))
}

/// Does the batch mix Kora scoring ops with other ops?
pub(crate) fn is_mixed(ops: &Value) -> bool {
    ops.as_array()
        .is_some_and(|a| a.iter().any(is_kora_op) && !a.iter().all(is_kora_op))
}

/// Is this plan id one of Kora's?
pub(crate) fn is_plan_id(id: &str) -> bool {
    id.strip_prefix(PLAN_PREFIX)
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The kernel key of the comment a scoring plan applied under `key` leaves on
/// the log ticket. It is how the kernel knows, also after a restart, that
/// `key` was spent on Kora's marks.
pub(crate) fn audit_key(key: &str) -> String {
    format!("kora-score-{key}")
}

fn code_of(c: &'static str) -> &'static str {
    if CODES.contains(&c) {
        c
    } else {
        "internal_error"
    }
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// The caller as Kora keeps it: from the connection only.
    fn kora_caller(who: &Ident, actor: &Actor) -> KoraCaller {
        KoraCaller {
            agent: actor.agent.clone(),
            session: actor.session.clone(),
            door: who.door.as_str().to_string(),
        }
    }

    /// `plan` of Kora scoring ops: how many rows each covers, nothing written.
    pub(crate) fn plan_kora_ops(&self, ops: &Value, who: &Ident, actor: &Actor) -> CallToolResult {
        let Some(plan) = self.brief_cfg.kora_score_plan.as_ref() else {
            return error(
                "not_supported",
                "Kora is off on this server, so there is nothing to score",
                json!({}),
                &[],
            );
        };
        let now = self.store.read(|_, now| now);
        match plan(ops, &Self::kora_caller(who, actor), now) {
            Ok(out) => read_ok(out),
            Err(KoraRefusal { code, message }) => error(code_of(code), message, json!({}), &[]),
        }
    }

    /// `apply` of a Kora scoring plan.
    pub(crate) fn apply_kora_plan(
        &self,
        plan_id: &str,
        key: &str,
        expect_rows: Option<u64>,
        who: &Ident,
        actor: &Actor,
    ) -> CallToolResult {
        let op = "apply";
        let Some(apply) = self.brief_cfg.kora_score_apply.as_ref() else {
            return write_refused(
                op,
                "not_supported",
                "Kora is off on this server; nothing was written".into(),
                json!({}),
                json!({}),
            );
        };
        // a key the kernel already holds stands for another request
        if let Some(rc) = self.tron.key_used(&actor.agent, key) {
            return self.reused(op, key, rc);
        }
        let now = self.store.read(|_, now| now);
        match apply(
            plan_id,
            key,
            expect_rows,
            &Self::kora_caller(who, actor),
            now,
        ) {
            // reserved and not answered: never "nothing was written"
            Ok(data) if data["unknown"] == true => {
                let running = data["in_progress"] == true;
                let mws = json!({"shape": "write-result/0.2", "outcome": "unknown",
                    "repeat": if running { "same_key" } else { "read_first" },
                    "operation": op, "in_progress": running});
                let text = data["note"].as_str().unwrap_or("Not known.").to_string();
                write_done(mws, data, &text, true)
            }
            Ok(mut data) => {
                // one comment on the log ticket for the whole plan: who,
                // from which session and door, which plan, how many, which
                // verdicts. A replay does not write a second one. If it
                // cannot be written the marks stand and the answer says so.
                if data["replayed"] != true {
                    data["ledger_comment"] = self.kora_audit_comment(&data["audit"], key, actor);
                }
                let replayed = data["replayed"] == true;
                let mws = json!({"shape": "write-result/0.2",
                    "outcome": if replayed { "replayed" } else { "applied" },
                    "repeat": "same_key", "operation": op,
                    "applied_count": data["marked"]});
                let text = format!(
                    "Applied: {} Kora mark(s) stored as an agent's ({} counted, {} kept in the history only).",
                    data["marked"], data["counted"], data["kept_as_history_only"]
                );
                write_done(mws, data, &text, false)
            }
            Err(KoraRefusal { code, message }) => {
                write_refused(op, code_of(code), message, json!({}), json!({}))
            }
        }
    }

    fn kora_audit_comment(&self, audit: &Value, key: &str, actor: &Actor) -> Value {
        let log = self.brief_cfg.kora_score_log.as_str();
        if log.is_empty() {
            return json!({"written": false, "why": "no log ticket is set"});
        }
        let item = match self.id_arg(&json!(log), "/id") {
            Ok(i) => i,
            Err(e) => return json!({"written": false, "why": e.message}),
        };
        let body = format!(
            "Kora scoring by agent {} (session {}, door {}): plan {} digest {}, {} rows, {} marks stored, verdicts {}. These are an agent's marks (evidence only, never Flynn's).",
            audit["agent"].as_str().unwrap_or("?"),
            audit["session"].as_str().unwrap_or("?"),
            audit["door"].as_str().unwrap_or("?"),
            audit["plan"].as_str().unwrap_or("?"),
            audit["plan_digest"].as_str().unwrap_or("?"),
            audit["rows"],
            audit["marked"],
            audit["verdicts"],
        );
        let ckey = audit_key(key);
        match self
            .tron
            .comment(&self.principal(actor), item, &body, &ckey)
        {
            Ok(flynnos_tron::Done::Reused { .. }) => json!({"written": false, "on": log,
                "why": "this idempotency_key already noted another plan"}),
            Ok(_) => json!({"written": true, "on": log}),
            Err(f) => json!({"written": false, "on": log, "why": f.message}),
        }
    }

    /// An inline `apply` with Kora ops, or a plan that mixes them with other
    /// ops: refused with the way to do it.
    pub(crate) fn kora_ops_misuse(&self, op: &str, inline: bool) -> CallToolResult {
        let msg = if inline {
            "Kora scoring ops need a plan first, so you see how many rows they cover: send plan with ops, then apply the plan_id"
        } else {
            "Kora scoring ops (kora_score, kora_miss) go alone in a plan, not with item ops"
        };
        arg_refused(
            self.def(op),
            &[crate::validate::ArgError {
                argument: "/ops".into(),
                code: "invalid_argument",
                message: msg.into(),
            }],
        )
    }
}

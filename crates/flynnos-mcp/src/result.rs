//! Results: structuredContent plus a full text mirror, a closed error-code
//! set with `legal_next` hints, and MWS write-result/0.1 for writes.

use crate::validate::ArgError;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Value, json};

/// The closed set of error codes. Anything else is a bug.
pub const CODES: &[&str] = &[
    "invalid_argument",
    "not_found",
    "conflict",
    "locked",
    "stale_generation",
    "claim_expired",
    "claim_not_found",
    "version_required",
    "idempotency_key_reused",
    "plan_not_found",
    "plan_expired",
    "not_permitted",
    "read_only",
    "illegal_state",
    "cycle",
    "cursor_invalid",
    "unavailable",
    "internal_error",
    "too_many",
    "not_supported",
    "payload_too_large",
];

/// What to call next after a code. `args` is a hint, not a promise.
pub fn legal_next(code: &str) -> Vec<Value> {
    let t = |tool: &str, why: &str| json!({"tool": tool, "why": why});
    match code {
        "conflict" => vec![
            t("get", "read the item again (view full) before writing"),
            t("plan", "plan again from what you read"),
        ],
        "locked" => vec![
            t("get", "see who holds it and until when"),
            t("comment", "comments are never locked"),
        ],
        "stale_generation" | "claim_expired" => vec![t(
            "claim",
            "claim the item again, then plan and apply with the new token",
        )],
        "claim_not_found" => vec![t("get", "view work shows the live claim")],
        "version_required" => vec![t("get", "read the item and pass its v as expected_version")],
        "idempotency_key_reused" => vec![
            t("history", "look at what the key did first"),
            t("plan", "send a different request under a new key"),
        ],
        "plan_not_found" | "plan_expired" => {
            vec![t("plan", "plan again; plan ids are single use and expire")]
        }
        "read_only" => vec![t("find", "reads still work"), t("get", "reads still work")],
        "cursor_invalid" => vec![t("find", "run the query again without a cursor")],
        "not_found" => vec![t("find", "search by text")],
        "too_many" => vec![t("find", "count what the filter matches, then narrow it")],
        "illegal_state" | "cycle" => vec![t("get", "read the current state")],
        "invalid_argument" => vec![],
        _ => vec![t("brief", "orient again")],
    }
}

fn mirror(sc: &Value) -> String {
    sc.to_string()
}

/// A successful read.
pub fn read_ok(data: Value) -> CallToolResult {
    let text = mirror(&data);
    let mut r = CallToolResult::structured(data);
    r.content = vec![ContentBlock::text(text)];
    r
}

/// A refused read or write input. `extra` members are merged into the error
/// object (problems, conflicts, held_by, ...).
pub fn error(
    code: &'static str,
    message: impl Into<String>,
    extra: Value,
    args: &[ArgError],
) -> CallToolResult {
    debug_assert!(CODES.contains(&code), "unknown code {code}");
    let mut err = json!({"code": code, "message": message.into(), "legal_next": legal_next(code)});
    if let Some(o) = extra.as_object() {
        for (k, v) in o {
            err[k] = v.clone();
        }
    }
    if !args.is_empty() {
        err["argument_errors"] = args
            .iter()
            .map(|a| json!({"argument": a.argument, "code": a.code, "message": a.message}))
            .collect();
        err["argument"] = json!(args[0].argument);
    }
    let sc = json!({"error": err});
    let text = format!(
        "Error {}: {}\n{}",
        code,
        err["message"].as_str().unwrap_or(""),
        mirror(&sc)
    );
    let mut r = CallToolResult::structured_error(sc);
    r.content = vec![ContentBlock::text(text)];
    r
}

/// Input of a write tool refused: write-result/0.1 with `not_applied`.
pub fn write_refused(
    operation: &str,
    code: &'static str,
    message: String,
    extra: Value,
    mws_extra: Value,
) -> CallToolResult {
    let mut mws = json!({"shape": "write-result/0.1", "outcome": "not_applied", "repeat": "read_first", "operation": operation, "code": code, "message": message});
    if let Some(o) = mws_extra.as_object() {
        for (k, v) in o {
            mws[k] = v.clone();
        }
    }
    let mut err = json!({"code": code, "message": message, "legal_next": legal_next(code)});
    if let Some(o) = extra.as_object() {
        for (k, v) in o {
            err[k] = v.clone();
        }
    }
    let sc = json!({"mws": mws, "error": err});
    let text = format!(
        "Not applied: {message}\nNothing was written.\n{}",
        mirror(&sc)
    );
    let mut r = CallToolResult::structured_error(sc);
    r.content = vec![ContentBlock::text(text)];
    r
}

/// A write that happened (or an honest unknown).
pub fn write_done(mws: Value, data: Value, sentence: &str, is_error: bool) -> CallToolResult {
    let sc = json!({"mws": mws, "data": data});
    let text = format!("{sentence}\n{}", mirror(&sc));
    let mut r = if is_error {
        CallToolResult::structured_error(sc)
    } else {
        CallToolResult::structured(sc)
    };
    r.content = vec![ContentBlock::text(text)];
    r
}

//! The one write shape: a command envelope over the existing `plan` and
//! `apply` operations. The route accepts it and checks the shape; calling the
//! operations comes with sign-in (Stage 2), because a write needs a verified
//! person to stamp it (M5).

use serde::Deserialize;
use serde_json::Value;

/// The most operations one envelope may carry (the same ceiling as `plan`).
pub const MAX_OPS: usize = 200;
/// The idempotency key bounds (the same as the MCP tools: 8 to 128).
pub const KEY_MIN: usize = 8;
pub const KEY_MAX: usize = 128;
/// The only envelope version this build reads.
pub const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Dry run: validate and preview, write nothing.
    Plan,
    /// Commit a `plan_id` from an earlier plan, or merge-safe `ops`.
    Apply,
}

/// `POST /api/v1/command`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandEnvelope {
    /// The envelope version (1).
    pub v: u32,
    pub mode: Mode,
    /// The ops, as `plan` takes them (`plan`), or merge-safe ops for an apply
    /// without a plan.
    #[serde(default)]
    pub ops: Vec<Value>,
    /// The plan to commit (`apply`).
    #[serde(default)]
    pub plan_id: Option<String>,
    /// Resending the same key retries safely.
    pub idempotency_key: String,
    /// Why, recorded with the change.
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvelopeError {
    Json(String),
    Version(u32),
    Key,
    Ops,
    Plan,
}

impl std::fmt::Display for EnvelopeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EnvelopeError::Json(e) => write!(f, "not a command envelope: {e}"),
            EnvelopeError::Version(v) => write!(f, "envelope version {v} is not supported (use 1)"),
            EnvelopeError::Key => write!(
                f,
                "idempotency_key must be {KEY_MIN} to {KEY_MAX} visible characters"
            ),
            EnvelopeError::Ops => write!(f, "ops must hold 1 to {MAX_OPS} objects"),
            EnvelopeError::Plan => write!(
                f,
                "plan takes ops and no plan_id; apply takes a plan_id or ops, not both"
            ),
        }
    }
}

/// Is this an idempotency key a write route takes?
pub(crate) fn key_ok(k: &str) -> bool {
    (KEY_MIN..=KEY_MAX).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_graphic())
}

impl CommandEnvelope {
    /// Parse and check the shape. Looks at nothing else: no state, no actor.
    pub fn parse(body: &[u8]) -> Result<CommandEnvelope, EnvelopeError> {
        let e: CommandEnvelope =
            serde_json::from_slice(body).map_err(|e| EnvelopeError::Json(e.to_string()))?;
        if e.v != VERSION {
            return Err(EnvelopeError::Version(e.v));
        }
        if !key_ok(&e.idempotency_key) {
            return Err(EnvelopeError::Key);
        }
        if e.ops.len() > MAX_OPS || e.ops.iter().any(|o| !o.is_object()) {
            return Err(EnvelopeError::Ops);
        }
        match (e.mode, e.plan_id.is_some(), e.ops.is_empty()) {
            (Mode::Plan, false, false) => {}
            (Mode::Apply, true, true) | (Mode::Apply, false, false) => {}
            (Mode::Plan, _, true) => return Err(EnvelopeError::Ops),
            _ => return Err(EnvelopeError::Plan),
        }
        Ok(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_envelope_parses() {
        let e = CommandEnvelope::parse(
            br#"{"v":1,"mode":"plan","ops":[{"op":"capture","subject":"x"}],"idempotency_key":"k-12345678"}"#,
        )
        .unwrap();
        assert_eq!(e.mode, Mode::Plan);
        assert_eq!(e.ops.len(), 1);
    }

    #[test]
    fn an_apply_envelope_takes_a_plan_id() {
        let e = CommandEnvelope::parse(
            br#"{"v":1,"mode":"apply","plan_id":"pl-1","idempotency_key":"k-12345678"}"#,
        )
        .unwrap();
        assert_eq!(e.plan_id.as_deref(), Some("pl-1"));
    }

    #[test]
    fn bad_shapes_are_refused() {
        let bad: &[&[u8]] = &[
            b"not json",
            br#"{"v":2,"mode":"plan","ops":[{}],"idempotency_key":"k-12345678"}"#,
            br#"{"v":1,"mode":"plan","ops":[{}],"idempotency_key":"short"}"#,
            br#"{"v":1,"mode":"plan","ops":[],"idempotency_key":"k-12345678"}"#,
            br#"{"v":1,"mode":"plan","ops":[1],"idempotency_key":"k-12345678"}"#,
            br#"{"v":1,"mode":"plan","plan_id":"p","ops":[{}],"idempotency_key":"k-12345678"}"#,
            br#"{"v":1,"mode":"apply","plan_id":"p","ops":[{}],"idempotency_key":"k-12345678"}"#,
            br#"{"v":1,"mode":"apply","idempotency_key":"k-12345678"}"#,
            br#"{"v":1,"mode":"plan","ops":[{}],"idempotency_key":"k-12345678","x":1}"#,
        ];
        for b in bad {
            assert!(
                CommandEnvelope::parse(b).is_err(),
                "{}",
                String::from_utf8_lossy(b)
            );
        }
    }
}

//! `device` ops in `plan` and `apply` (docs/design/devices.md §5.2): the
//! rendering of TRON's device plans and results. The kernel decides; this
//! only turns its answers into tool results.

use crate::core::{Core, Ident};
use crate::result::{read_ok, write_done, write_refused};
use flynnos_tron::{DeviceApplyErr, DeviceApplyOk, Done, Principal};
use serde_json::{Value, json};

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// `plan` with device ops.
    pub(crate) fn plan_device_ops(
        &self,
        ops: &Value,
        who: &Ident,
        principal: &Principal,
    ) -> rmcp::model::CallToolResult {
        match self.tron.plan_devices(principal, &who.devices_grant(), ops) {
            Err(r) => self.plan_refused(r, ops, None),
            Ok(out) => {
                let n = out.n;
                read_ok(json!({
                    "plan_id": format!("pl-{n}"),
                    "expires_in_s": out.ttl_ms / 1000,
                    "digest": out.digest,
                    "guarantee": "in_order_stop_on_error",
                    "note": "device ops run in order and stop at the first failure; they are not all-or-nothing",
                    "interim": "plan ids are held in memory and void at restart; replaced when the shared write engine lands",
                    "steps": out.steps,
                    "flags": out.flags,
                    "next_call": {"tool": "apply", "arguments": {"plan_id": format!("pl-{n}"), "idempotency_key": format!("k-pl{n}-{}", &out.digest[..8])}}
                }))
            }
        }
    }

    /// `apply` of a device plan, or inline read ops.
    pub(crate) fn apply_device_ops(
        &self,
        plan_or_ops: Result<u64, &Value>,
        key: &str,
        who: &Ident,
        principal: &Principal,
    ) -> rmcp::model::CallToolResult {
        let op = "apply";
        let grant = who.devices_grant();
        let result = match plan_or_ops {
            Ok(n) => self.tron.apply_devices(principal, &grant, n, key),
            Err(ops) => self.tron.apply_devices_inline(principal, &grant, ops, key),
        };
        match result {
            Ok(Done::Replay { rc, .. }) => self.replay(op, rc, None),
            Ok(Done::Reused { rc }) => self.reused(op, key, rc),
            Ok(Done::Applied(a)) => device_done(op, key, &a),
            Err(DeviceApplyErr::NotFound) => write_refused(
                op,
                "plan_not_found",
                "no such plan for you: it was never made, already used, or the server restarted; nothing was done".into(),
                json!({}),
                json!({}),
            ),
            Err(DeviceApplyErr::Expired) => write_refused(
                op,
                "plan_expired",
                "the plan expired; plan again. Nothing was done.".into(),
                json!({}),
                json!({}),
            ),
            Err(DeviceApplyErr::Refused(r)) => {
                let problems: Vec<Value> = r.problems.iter().map(|p| p.to_json()).collect();
                let code = r
                    .lead
                    .or_else(|| r.problems.first().map(|p| p.code))
                    .filter(|c| crate::result::CODES.contains(c))
                    .unwrap_or("invalid_argument");
                write_refused(
                    op,
                    code,
                    format!("{} problem(s); nothing was done", problems.len()),
                    json!({"problems": problems}),
                    json!({}),
                )
            }
        }
    }
}

fn device_done(op: &str, key: &str, a: &DeviceApplyOk) -> rmcp::model::CallToolResult {
    let steps: Vec<Value> = a.results.iter().map(|r| r.to_json()).collect();
    let ran = a.results.len();
    let ok = a.ok();
    let outcome = if ok {
        "applied"
    } else if a.results.iter().any(|r| r.ok) {
        "partially_applied"
    } else {
        "not_applied"
    };
    let mws = json!({"shape": "write-result/0.1", "outcome": outcome, "repeat": if ok { "same_key" } else { "read_first" },
        "operation": op, "applied_count": a.results.iter().filter(|r| r.ok).count(), "total": a.total, "steps": steps});
    let sentence = if ok {
        format!(
            "Applied: {} device operation(s).\nSend the call again only with the same idempotency_key {key:?}.",
            a.total
        )
    } else {
        let bad = a.results.iter().find(|r| !r.ok);
        format!(
            "Stopped at device operation {} of {}: {}. {} ran; the rest did not run. Read the device, then plan again with a new key.",
            bad.map_or(ran, |b| b.index + 1),
            a.total,
            bad.and_then(|b| b.message.clone()).unwrap_or_default(),
            a.results.iter().filter(|r| r.ok).count()
        )
    };
    write_done(
        mws,
        json!({"steps": steps, "last_receipt": a.last_receipt.map(|r| format!("rc-{r}"))}),
        &sentence,
        !ok,
    )
}

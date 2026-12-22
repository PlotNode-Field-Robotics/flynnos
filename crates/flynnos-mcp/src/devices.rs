//! `device` ops in `plan` and `apply` (docs/design/devices.md §5.2): the
//! rendering of TRON's device plans and results. The kernel decides; this
//! only turns its answers into tool results.

use crate::core::{Core, Ident};
use crate::result::{read_ok, write_done, write_refused};
use flynnos_tron::{DeviceApplyErr, DeviceApplyOk, DeviceOutcome, Done, Principal};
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
            Err(r) => self.plan_refused(r, ops, None, None),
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
            Err(DeviceApplyErr::Finished(o)) => self.device_replayed(op, &o),
            Err(DeviceApplyErr::Started(o)) => started(op, &o),
            Err(DeviceApplyErr::InProgress { intents }) => in_progress(op, &intents),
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

    /// A retry of a device call: the outcome of the first one, a failure
    /// included (FT-1502). Nothing runs.
    pub(crate) fn device_replayed(
        &self,
        op: &str,
        o: &DeviceOutcome,
    ) -> rmcp::model::CallToolResult {
        let (mut mws, first, ok) = outcome_of(op, &o.steps, o.total, o.known);
        mws["replayed"] = json!(true);
        let mut data = json!({"last_receipt": o.last_receipt.map(|r| format!("rc-{r}")),
            "note": "this call ran nothing; the answer describes the first call with this key, without the data its steps returned."});
        let mut by = String::new();
        if let Some(rc) = o.last_receipt {
            data["receipt"] = self.receipt_of(rc);
            // FT-1074: the key may be another chat's
            if let Some(m) = self
                .store
                .read(|v, _| v.journal.get(&rc).map(|j| j.meta.clone()))
            {
                let at = self.local(m.t);
                by = format!(" by {} (session {}) at {at}", m.agent, m.session);
                data["first_call"] = json!({"agent": m.agent, "session": m.session, "t_local": at});
            }
        }
        let sentence = format!(
            "Replayed: this key was already used{by}; nothing ran now. The first call: {first}"
        );
        write_done(mws, data, &sentence, !ok)
    }
}

/// A retry while the first call still runs (FT-1507).
fn in_progress(op: &str, intents: &[u64]) -> rmcp::model::CallToolResult {
    let mws = json!({"shape": "write-result/0.2", "outcome": "unknown", "repeat": "same_key",
        "operation": op, "in_progress": true, "intents": intents});
    write_done(
        mws,
        json!({"note": "intents are the numbers of the device records written so far, one per write that started."}),
        "In progress: this plan is being applied right now, by an earlier call; this call ran nothing. Do not plan it again: send it again a little later, with the idempotency_key of that first call, for its outcome.",
        true,
    )
}

/// A plan an earlier call started and never answered for (the server
/// restarted): what the ledger knows, never "nothing was done".
fn started(op: &str, o: &DeviceOutcome) -> rmcp::model::CallToolResult {
    let (mws, first, _) = outcome_of(op, &o.steps, o.total, o.known);
    write_done(
        mws,
        json!({"note": "this call ran nothing; the steps are what the ledger holds of the earlier call."}),
        &format!("An earlier call already started this plan; nothing ran now. That call: {first}"),
        true,
    )
}

/// The write result and the sentence for a device call, first answer and
/// retry alike, and whether every op went through.
fn outcome_of(op: &str, steps: &[Value], total: usize, known: bool) -> (Value, String, bool) {
    let applied = steps.iter().filter(|s| s["outcome"] == "applied").count();
    let bad = steps.iter().find(|s| s["outcome"] != "applied");
    // a write that timed out, or whose end was not recorded
    let unsure = steps.iter().find(|s| s["outcome"] == "unknown");
    let ok = known && bad.is_none();
    let outcome = if ok {
        "applied"
    } else if !known || unsure.is_some() {
        "unknown"
    } else if applied > 0 {
        "partially_applied"
    } else {
        "not_applied"
    };
    let mws = json!({"shape": "write-result/0.2", "outcome": outcome, "repeat": if ok { "same_key" } else { "read_first" },
        "operation": op, "applied_count": applied, "total": total, "steps": steps});
    let sentence = if ok {
        format!("Applied: {total} device operation(s).")
    } else if let Some(u) = unsure {
        format!(
            "Not known: device operation {} of {total}: {}. The change may still be running or may have run; check the device before trying again. {applied} of {total} are known to have gone through.",
            u["index"].as_u64().unwrap_or(0) + 1,
            u["message"].as_str().unwrap_or_default(),
        )
    } else if let Some(b) = bad {
        format!(
            "Stopped at device operation {} of {total}: {}. {applied} ran; the rest did not run. Read the device, then plan again with a new key.",
            b["index"].as_u64().unwrap_or(0) + 1,
            b["message"].as_str().unwrap_or_default(),
        )
    } else {
        format!(
            "Not known in full: {applied} of {total} device operation(s) are known to have gone through; the others may have run too. Check the device before trying again."
        )
    };
    (mws, sentence, ok)
}

fn device_done(op: &str, key: &str, a: &DeviceApplyOk) -> rmcp::model::CallToolResult {
    let steps: Vec<Value> = a.results.iter().map(|r| r.to_json()).collect();
    let (mws, mut sentence, ok) = outcome_of(op, &steps, a.total, true);
    if ok {
        sentence.push_str(&format!(
            "\nSend the call again only with the same idempotency_key {key:?}."
        ));
    }
    write_done(
        mws,
        json!({"last_receipt": a.last_receipt.map(|r| format!("rc-{r}"))}),
        &sentence,
        !ok,
    )
}

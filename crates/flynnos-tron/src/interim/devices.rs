//! `device` ops in plan and apply (docs/design/devices.md §5.2).
//!
//! ```text
//! plan  {"ops":[{"op":"device","device":"ha","action":"ha.dashboard.set",
//!                "args":{...},"why":"add a solar card"}]}
//! apply {"plan_id":"pl-4","idempotency_key":"..."}
//! ```
//!
//! A device plan holds only `device` ops (a batch is either items or
//! devices, never both: an external write can't be rolled back with a
//! ledger batch). Unlike an item batch it is not all-or-nothing: ops run in
//! order and stop at the first one that fails.
//!
//! Plan checks every op with the hub, with the caller's device scopes: the
//! scope is judged per op type, before any preview. Apply checks them again
//! and then, for each op: takes the device's hold (one write at a time per
//! device), writes a `DeviceAction` *intent* record to DISC, runs the op,
//! writes the *outcome* record (with the snapshot the write saved), and
//! releases the hold. If the intent can't be written, the op does not run:
//! no log, no door. A read leaves no record, except an op marked `audited`
//! (a log read): it leaves one `read` record with the arguments and the
//! summary, never the data, and returns nothing if that record can't be
//! written. Plans live in memory like item plans, single use, bound
//! to the caller, and void at restart.

use super::{Done, Interim, PLAN_TTL_MS, gate};
use crate::Tron;
use crate::principal::Principal;
use flynnos_devices::{Call, Grant, Risk};
use flynnos_items::canon::hash_value;
use flynnos_items::model::{DeviceActionRec, DeviceActionState, View};
use flynnos_items::plan::Refused;
use flynnos_items::schema::Problem;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The most device ops one plan carries.
pub const MAX_DEVICE_OPS: usize = 20;
/// The longest `why`.
pub const MAX_WHY_CHARS: usize = 200;
/// A snapshot larger than this is not copied into the ledger (its hash is).
pub const MAX_SNAPSHOT_BYTES: usize = 16 * 1024;
/// The longest summary or message kept in a DISC record.
const MAX_NOTE_CHARS: usize = 200;

/// One op of a device plan.
#[derive(Clone, Debug)]
pub(crate) struct Step {
    device: String,
    action: String,
    args: Value,
    why: String,
    risk: Risk,
    version: u32,
    timeout_ms: u64,
    /// A read that leaves one `read` record (who, args, summary; never data).
    audited: bool,
}

/// A device plan, in memory.
pub(crate) struct DevicePlan {
    who: Principal,
    steps: Vec<Step>,
    digest: String,
    expires_ms: i64,
    /// creation order ([`Interim::next_made`]), what a full table trims by
    made: u64,
}

/// A new device plan.
#[derive(Debug)]
pub struct DevicePlanOut {
    pub n: u64,
    pub digest: String,
    pub ttl_ms: i64,
    /// One entry per op: what it will do, its class, its scope, flags.
    pub steps: Vec<Value>,
    /// Plan-wide flags (any R2 or R3 step).
    pub flags: Vec<String>,
}

/// How one op ended, in a word. A write that timed out may still be running,
/// or have run: that is not known, never "failed".
fn step_outcome(ok: bool, code: Option<&str>, risk: &str) -> &'static str {
    match code {
        _ if ok => "applied",
        Some("timeout") if risk != Risk::R0Read.as_str() => "unknown",
        _ => "failed",
    }
}

/// What became of one op.
#[derive(Clone, Debug)]
pub struct StepResult {
    pub index: usize,
    pub device: String,
    pub action: String,
    pub risk: &'static str,
    pub ok: bool,
    pub code: Option<&'static str>,
    pub message: Option<String>,
    pub summary: Option<String>,
    /// The op's result, with device text marked untrusted.
    pub data: Value,
    /// The receipt of the outcome record (`rc-N`), when one was written.
    pub receipt: Option<u64>,
    pub hold: Option<String>,
    pub fence: Option<u64>,
}

impl StepResult {
    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "index": self.index, "device": self.device, "action": self.action,
            "risk": self.risk, "outcome": step_outcome(self.ok, self.code, self.risk),
        });
        let o = v.as_object_mut().expect("object");
        if let Some(c) = self.code {
            o.insert("code".into(), json!(c));
        }
        if let Some(m) = &self.message {
            o.insert("message".into(), json!(m));
        }
        if let Some(s) = &self.summary {
            o.insert("summary".into(), json!(s));
        }
        if !self.data.is_null() {
            o.insert("data".into(), self.data.clone());
        }
        if let Some(r) = self.receipt {
            o.insert("receipt".into(), json!(format!("rc-{r}")));
        }
        if let Some(h) = &self.hold {
            o.insert("hold".into(), json!(h));
        }
        if let Some(f) = self.fence {
            o.insert("fence".into(), json!(f));
        }
        v
    }
}

/// An applied device plan.
#[derive(Debug)]
pub struct DeviceApplyOk {
    /// Ops that ran or failed, in order.
    pub results: Vec<StepResult>,
    /// How many ops the plan had; the ones after a failure did not run.
    pub total: usize,
    /// The receipt of the last record written (what a replay returns).
    pub last_receipt: Option<u64>,
}

impl DeviceApplyOk {
    pub fn ok(&self) -> bool {
        self.results.len() == self.total && self.results.iter().all(|r| r.ok)
    }
}

/// What a device call came to, as its first answer said it: what a retry with
/// the same key is told (FT-1502).
#[derive(Clone, Debug)]
pub struct DeviceOutcome {
    /// [`StepResult::to_json`] of each op that ran or failed, without `data`.
    pub steps: Vec<Value>,
    /// How many ops the plan had.
    pub total: usize,
    pub last_receipt: Option<u64>,
    /// `false` when only the ledger is left (the server restarted, or the
    /// call was cut short) and it can't say how every op ended.
    pub known: bool,
}

impl DeviceOutcome {
    fn of(results: &[StepResult], total: usize, last_receipt: Option<u64>) -> DeviceOutcome {
        let steps = results
            .iter()
            .map(|r| {
                let mut v = r.to_json();
                v.as_object_mut().expect("object").remove("data");
                v
            })
            .collect();
        DeviceOutcome {
            steps,
            total,
            last_receipt,
            known: true,
        }
    }
}

/// A writing device plan that was applied: running now, or finished.
pub(crate) struct DeviceRun {
    n: u64,
    agent: String,
    key: String,
    state: RunState,
}

enum RunState {
    /// The numbers of the intents written so far.
    Running(Vec<u64>),
    Finished(DeviceOutcome),
}

/// Takes a run that never finished (a plugin panicked) off the list, so its
/// plan is not "in progress" for ever. What it did is in the ledger: a retry
/// is told from there ([`started_in`]).
struct RunGuard<'a> {
    im: &'a std::sync::Mutex<Interim>,
    n: u64,
}

impl Drop for RunGuard<'_> {
    fn drop(&mut self) {
        let mut im = self.im.lock().unwrap_or_else(|e| e.into_inner());
        im.device_runs
            .retain(|r| r.n != self.n || !matches!(r.state, RunState::Running(_)));
    }
}

/// The key of the call a step runs in, for its outcome record.
struct CallKey<'a> {
    key: &'a str,
    hash: &'a str,
    /// The index of the last op that writes a record.
    bind_at: Option<usize>,
    total: usize,
}

/// Why a device apply ran nothing.
#[derive(Debug)]
pub enum DeviceApplyErr {
    /// The plan is being applied right now; the intents written so far.
    InProgress {
        intents: Vec<u64>,
    },
    /// The key's first call is over and left no receipt: its outcome.
    Finished(Box<DeviceOutcome>),
    /// An earlier call of this agent started the plan and no key is bound to
    /// what it did (it was cut short): what the ledger says of it.
    Started(Box<DeviceOutcome>),
    NotFound,
    Expired,
    Refused(Refused),
}

fn refused(
    path: String,
    code: &'static str,
    message: impl Into<String>,
    fix: Option<&str>,
) -> Refused {
    let mut p = Problem::new(path, code, message);
    if let Some(f) = fix {
        p = p.fix(f);
    }
    Refused::one(p)
}

fn cut(s: &str) -> String {
    s.chars().take(MAX_NOTE_CHARS).collect()
}

impl<S: disc::Store> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    /// Is any op of `ops` a device op?
    pub fn is_device_batch(ops: &Value) -> bool {
        ops.as_array()
            .is_some_and(|a| a.iter().any(|o| o["op"] == "device"))
    }

    /// Is `n` a live device plan (so `apply` takes the device path)?
    pub fn is_device_plan(&self, n: u64) -> bool {
        self.im().device_plans.contains_key(&n)
    }

    /// Is `n` a device plan that is live, running or was started, also before
    /// a restart (so a retry of its `apply` takes the device path too)?
    pub fn is_device_apply(&self, n: u64) -> bool {
        {
            let im = self.im();
            if im.device_plans.contains_key(&n) || im.device_runs.iter().any(|r| r.n == n) {
                return true;
            }
        }
        let plan = format!("pl-{n}");
        self.reader.read(|v, _| {
            v.device_actions
                .values()
                .any(|a| a.rec.phase == "intent" && a.rec.plan == plan)
        })
    }

    /// What the device call that wrote receipt `rc` came to; `None` when `rc`
    /// is not a device plan's. From memory while it is kept there, else from
    /// the ledger's outcome records.
    pub fn device_outcome(&self, rc: u64) -> Option<DeviceOutcome> {
        let kept = self.im().device_runs.iter().find_map(|r| match &r.state {
            RunState::Finished(o) if o.last_receipt == Some(rc) => Some(o.clone()),
            _ => None,
        });
        kept.or_else(|| self.reader.read_chain(|v, s| outcome_in(v, s, rc)))
    }

    fn hub(&self, path: &str) -> Result<&flynnos_devices::Hub, Refused> {
        self.cfg.devices.as_deref().ok_or_else(|| {
            refused(
                path.to_owned(),
                "not_supported",
                "plan's device op is for plugin devices, and this box has none: the device list's machines (DV-n) are worked on with the device tool",
                Some(
                    "use the device tool: {\"do\":\"run\",\"device\":\"DV-1\",\"command\":\"uptime\",\"why\":\"...\"}; get @devices lists them",
                ),
            )
        })
    }

    /// Plan a batch of `device` ops. `grant` is the caller's device scopes.
    /// Nothing is run; previews read only (a writing preview needs the write
    /// scope, which the hub checks).
    pub fn plan_devices(
        &self,
        who: &Principal,
        grant: &Grant,
        ops: &Value,
    ) -> Result<DevicePlanOut, Refused> {
        let list = ops.as_array().map(Vec::as_slice).unwrap_or_default();
        if list.is_empty() || list.len() > MAX_DEVICE_OPS {
            return Err(refused(
                "/ops".into(),
                "invalid_argument",
                format!("a device plan has 1 to {MAX_DEVICE_OPS} ops"),
                None,
            ));
        }
        let mut problems = Vec::new();
        for (i, o) in list.iter().enumerate() {
            if o["op"] != "device" {
                problems.push(
                    Problem::new(
                        format!("/ops/{i}/op"),
                        "not_supported",
                        "a plan holds device ops or item ops, not both",
                    )
                    .fix("plan the item ops and the device ops separately"),
                );
            }
        }
        if !problems.is_empty() {
            return Err(Refused {
                problems,
                ..Default::default()
            });
        }
        let hub = self.hub("/ops/0")?;
        let now = self.reader.now_ms();
        let masker = hub.masker();
        let mut steps = Vec::new();
        let mut shown = Vec::new();
        let mut flags: Vec<String> = Vec::new();
        for (i, o) in list.iter().enumerate() {
            let at = |k: &str| format!("/ops/{i}/{k}");
            let m = o.as_object().expect("op is an object when op == device");
            for k in m.keys() {
                if !["op", "device", "action", "args", "why"].contains(&k.as_str()) {
                    problems.push(Problem::new(
                        at(k),
                        "invalid_argument",
                        "unknown key (a device op has device, action, args, why)",
                    ));
                }
            }
            let text = |k: &str| o[k].as_str().filter(|s| !s.is_empty());
            let (Some(device), Some(action)) = (text("device"), text("action")) else {
                problems.push(Problem::new(
                    at("device"),
                    "invalid_argument",
                    "device and action are required texts",
                ));
                continue;
            };
            let why = text("why").unwrap_or("");
            if why.is_empty()
                || why.chars().count() > MAX_WHY_CHARS
                || why.chars().any(char::is_control)
            {
                problems.push(
                    Problem::new(
                        at("why"),
                        "invalid_argument",
                        format!("why is required: one line, up to {MAX_WHY_CHARS} characters"),
                    )
                    .fix("say in a few words why the op is needed; it is recorded"),
                );
                continue;
            }
            let args = o.get("args").cloned().unwrap_or_else(|| json!({}));
            if !args.is_object() {
                problems.push(Problem::new(
                    at("args"),
                    "invalid_argument",
                    "args must be an object",
                ));
                continue;
            }
            match hub.check(
                grant,
                &Call {
                    device,
                    action,
                    args: &args,
                },
                now,
            ) {
                Err(p) => {
                    let mut pr = Problem::new(at("action"), p.code, p.message);
                    if let Some(f) = p.fix {
                        pr = pr.fix(f);
                    }
                    problems.push(pr);
                }
                Ok(c) if c.op.risk == Risk::R3Secret => {
                    // credentials change through the secrets tools only
                    // (devices.md §4.3): plan/apply never carries one
                    problems.push(
                        Problem::new(
                            at("action"),
                            "not_supported",
                            format!(
                                "{action} changes a secret; plan and apply do not carry secret ops"
                            ),
                        )
                        .fix("change secrets with the secrets tools or `flynnosd secrets`"),
                    );
                }
                Ok(c) => {
                    let (class, note) = match c.op.risk {
                        Risk::R2Service => (
                            "R2",
                            Some("R2 service: may interrupt the device or be hard to reverse"),
                        ),
                        r => (r.as_str(), None),
                    };
                    let mut entry = json!({
                        "n": i, "device": device, "action": action, "risk": class,
                        "scope": c.op.scope().as_str(), "summary": c.preview.summary,
                        "details": c.preview.details, "undoable": c.op.undoable, "why": masker.text(why),
                    });
                    if let Some(n) = note {
                        entry["flag"] = json!(n);
                        if !flags.iter().any(|f| f == n) {
                            flags.push(n.to_owned());
                        }
                    }
                    if c.op.min_interval_ms > 0 {
                        entry["rate_limit_s"] = json!(c.op.min_interval_ms / 1000);
                    }
                    shown.push(entry);
                    steps.push(Step {
                        device: device.to_owned(),
                        action: action.to_owned(),
                        args,
                        why: why.to_owned(),
                        risk: c.op.risk,
                        version: c.op.version,
                        timeout_ms: c.op.timeout_ms,
                        audited: c.op.audited,
                    });
                }
            }
        }
        if !problems.is_empty() {
            let lead = problems.first().map(|p| p.code);
            return Err(Refused {
                problems,
                lead,
                ..Default::default()
            });
        }
        let digest = hash_value(&json!({"device_ops": list}));
        let mut im = self.im();
        im.prune(now);
        im.device_plans.retain(|_, p| p.expires_ms > now);
        // at most 32 live plans per agent: drop the oldest. Plan numbers are
        // random and the clock can step back, so age is the creation number
        let mut mine: Vec<(u64, u64)> = im
            .device_plans
            .iter()
            .filter(|(_, p)| p.who.agent() == who.agent())
            .map(|(n, p)| (p.made, *n))
            .collect();
        if mine.len() >= 32 {
            mine.sort_unstable();
            for (_, n) in &mine[..mine.len() - 31] {
                im.device_plans.remove(n);
            }
        }
        let n = self.plan_number(&mut im)?;
        let made = im.next_made();
        im.device_plans.insert(
            n,
            DevicePlan {
                who: who.clone(),
                steps,
                digest: digest.clone(),
                expires_ms: now + PLAN_TTL_MS,
                made,
            },
        );
        Ok(DevicePlanOut {
            n,
            digest,
            ttl_ms: PLAN_TTL_MS,
            steps: shown,
            flags,
        })
    }

    /// Plan and apply in one call, for ops that only read (every op R0).
    /// Anything else is refused with the fix "plan, then apply".
    pub fn apply_devices_inline(
        &self,
        who: &Principal,
        grant: &Grant,
        ops: &Value,
        key: &str,
    ) -> Result<Done<DeviceApplyOk>, DeviceApplyErr> {
        let out = self
            .plan_devices(who, grant, ops)
            .map_err(DeviceApplyErr::Refused)?;
        let writes = self
            .im()
            .device_plans
            .get(&out.n)
            .is_some_and(|p| p.steps.iter().any(|s| s.risk.writes()));
        if writes {
            self.im().device_plans.remove(&out.n);
            return Err(DeviceApplyErr::Refused(refused(
                "/ops".into(),
                "not_supported",
                "only read ops (R0) apply without a plan",
                Some("plan, then apply the plan_id"),
            )));
        }
        self.apply_devices(who, grant, out.n, key)
    }

    /// Apply device plan `n` once, under `key`.
    pub fn apply_devices(
        &self,
        who: &Principal,
        grant: &Grant,
        n: u64,
        key: &str,
    ) -> Result<Done<DeviceApplyOk>, DeviceApplyErr> {
        let actor = who.actor();
        let now = self.reader.now_ms();
        let (plan, hash, hub) = {
            let mut im = self.im();
            // the plan of a running call is gone and its key is bound only at
            // the end: say it runs, or a retry plans it a second time (FT-1507)
            if let Some(r) = im
                .device_runs
                .iter()
                .find(|r| r.n == n && r.agent == actor.agent)
            {
                match &r.state {
                    RunState::Running(intents) => {
                        return Err(DeviceApplyErr::InProgress {
                            intents: intents.clone(),
                        });
                    }
                    // with a receipt, the gate below answers
                    RunState::Finished(o) if r.key == key && o.last_receipt.is_none() => {
                        return Err(DeviceApplyErr::Finished(Box::new(o.clone())));
                    }
                    RunState::Finished(_) => {}
                }
            }
            if im.device_runs.iter().any(|r| {
                r.agent == actor.agent && r.key == key && matches!(r.state, RunState::Running(_))
            }) {
                return Err(DeviceApplyErr::Refused(refused(
                    "/idempotency_key".into(),
                    "idempotency_key_reused",
                    "this key belongs to another device call that is still running",
                    Some("use a new key for a new request"),
                )));
            }
            let hash =
                hash_value(&json!({"op": "apply", "plan_id": n, "digest": im.digest_of_device(n)}));
            if let Some(d) = gate::<()>(&im, im.check(&actor.agent, key, &hash)) {
                return Ok(match d {
                    Done::Replay { rc, .. } => Done::Replay { rc, token: None },
                    Done::Reused { rc } => Done::Reused { rc },
                    Done::Applied(_) => unreachable!("the gate never applies"),
                });
            }
            let Some(p) = im.device_plans.get(&n).filter(|p| p.who == *who) else {
                return Err(self
                    .reader
                    .read_chain(|v, s| started_in(v, s, &actor.agent, n))
                    .map_or(DeviceApplyErr::NotFound, |o| {
                        DeviceApplyErr::Started(Box::new(o))
                    }));
            };
            // after the answers above: a retry needs no device
            let hub = self.hub("/plan_id").map_err(DeviceApplyErr::Refused)?;
            // the scope is judged per op type again, for every op, before
            // any op runs: a grant can be narrower than at plan time
            for (i, st) in p.steps.iter().enumerate() {
                let call = Call {
                    device: &st.device,
                    action: &st.action,
                    args: &st.args,
                };
                if let Err(e) = hub.authorize(grant, &call) {
                    let mut pr = Problem::new(format!("/plan_id/ops/{i}"), e.code, e.message);
                    if let Some(f) = e.fix {
                        pr = pr.fix(f);
                    }
                    return Err(DeviceApplyErr::Refused(Refused {
                        lead: Some(pr.code),
                        problems: vec![pr],
                        ..Default::default()
                    }));
                }
            }
            // single use: gone after this call, whatever happens
            let plan = im.device_plans.remove(&n).expect("checked just above");
            if plan.expires_ms <= now {
                return Err(DeviceApplyErr::Expired);
            }
            // a plan of reads changes nothing: a retry reads again
            if plan.steps.iter().any(|s| s.risk != Risk::R0Read) {
                im.start_run(n, &actor.agent, key);
            }
            (plan, hash, hub)
        };
        // the lock is not held while ops run: they can take a while
        let total = plan.steps.len();
        let _guard = RunGuard {
            im: &self.interim,
            n,
        };
        // reads leave no record, so the key is bound by the last op that
        // wrote one
        let call = CallKey {
            key,
            hash: &hash,
            bind_at: plan.steps.iter().rposition(|s| s.risk != Risk::R0Read),
            total,
        };
        let mut results: Vec<StepResult> = Vec::new();
        let mut last_receipt = None;
        for (i, st) in plan.steps.iter().enumerate() {
            let r = self.run_step(hub, who, grant, n, &plan.digest, i, st, &call);
            // an audited read's record is not what a key replays: a retry
            // of a read reads again
            if let Some(rc) = r.receipt.filter(|_| st.risk != Risk::R0Read) {
                last_receipt = Some(rc);
            }
            let failed = !r.ok;
            results.push(r);
            if failed {
                break;
            }
        }
        let mut im = self.im();
        if let Some(rc) = last_receipt {
            im.bind(&actor.agent, key, &hash, rc);
        }
        im.note_applied(n, &plan.digest);
        im.end_run(n, DeviceOutcome::of(&results, total, last_receipt));
        Ok(Done::Applied(DeviceApplyOk {
            results,
            total,
            last_receipt,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    fn run_step(
        &self,
        hub: &flynnos_devices::Hub,
        who: &Principal,
        grant: &Grant,
        plan: u64,
        digest: &str,
        index: usize,
        st: &Step,
        bind: &CallKey<'_>,
    ) -> StepResult {
        let mut res = StepResult {
            index,
            device: st.device.clone(),
            action: st.action.clone(),
            risk: st.risk.as_str(),
            ok: false,
            code: None,
            message: None,
            summary: None,
            data: Value::Null,
            receipt: None,
            hold: None,
            fence: None,
        };
        let now = self.reader.now_ms();
        if st.risk == Risk::R0Read {
            // a read changes nothing: no hold, no record per poll
            let call = Call {
                device: &st.device,
                action: &st.action,
                args: &st.args,
            };
            let run = hub.run(grant, &call, now);
            if st.audited {
                // recorded before anything is returned: no record, no data
                match self.record_read(hub, who, plan, digest, st, &run) {
                    Ok(rc) => res.receipt = Some(rc),
                    Err(m) => {
                        res.code = Some("unavailable");
                        res.message = Some(format!(
                            "the read could not be recorded ({m}); nothing is returned"
                        ));
                        return res;
                    }
                }
            }
            match run {
                Ok(o) => {
                    res.ok = true;
                    res.summary = Some(cut(&o.summary));
                    res.data = flynnos_devices::untrusted::mark_value(
                        &format!("device.{}", st.device),
                        &o.data,
                    );
                }
                Err(p) => {
                    res.code = Some(p.code);
                    res.message = Some(p.message);
                }
            }
            return res;
        }
        let ttl = flynnos_devices::holds::hold_ttl_ms(st.timeout_ms);
        let held = match hub.holds().acquire(&st.device, who.agent(), now, ttl) {
            Ok(h) => h,
            Err(p) => {
                res.code = Some(p.code);
                res.message = Some(p.message);
                return res;
            }
        };
        let actor = who.actor();
        let stamp = self.stamp(who);
        // what is written down passes the masker, the hash included
        let masker = hub.masker();
        let args_hash = if st.risk == Risk::R3Secret {
            String::new()
        } else {
            hash_value(&masker.json(&st.args))
        };
        let base = DeviceActionRec {
            phase: "intent".into(),
            device: st.device.clone(),
            action: st.action.clone(),
            version: st.version,
            risk: st.risk.as_str().into(),
            plan: format!("pl-{plan}"),
            // a secret op's arguments are never written down
            args: (st.risk != Risk::R3Secret).then(|| masker.json(&st.args)),
            args_hash,
            why: masker.text(&st.why),
            hold: held.id.clone(),
            fence: held.fence,
            intent: None,
            ok: None,
            code: None,
            summary: None,
            snapshot: None,
            snapshot_hash: None,
        };
        let role = who.role().as_str();
        let intent_no = match self.writer.device_action(&actor, &stamp, base.clone(), |no| {
            let mut b = json!({"interim": 1, "op": "device", "phase": "intent", "da": no, "plan": format!("pl-{plan}"), "role": role, "step": index, "steps": bind.total});
            crate::step_up::model_mark(&mut b, who);
            b
        }) {
            Ok((no, _)) => no,
            Err(f) => {
                // no log, no door: nothing ran
                res.code = Some("unavailable");
                res.message = Some(format!(
                    "the intent could not be recorded ({}); the op did not run",
                    cut(&f.message)
                ));
                return res;
            }
        };
        self.im().note_intent(plan, intent_no);
        // the intent is in the ledger: only now is the fence given out
        res.hold = Some(held.id.clone());
        res.fence = Some(held.fence);
        let call = Call {
            device: &st.device,
            action: &st.action,
            args: &st.args,
        };
        let run = hub.run(grant, &call, self.reader.now_ms());
        let mut rec = DeviceActionRec {
            phase: "outcome".into(),
            intent: Some(intent_no),
            ..base
        };
        match &run {
            Ok(o) => {
                res.ok = true;
                res.summary = Some(cut(&o.summary));
                rec.ok = Some(true);
                rec.summary = Some(cut(&o.summary));
                if let Some(s) = &o.snapshot {
                    let text = flynnos_items::canon::canonical(s);
                    rec.snapshot_hash = Some(hash_value(s));
                    if text.len() <= MAX_SNAPSHOT_BYTES {
                        rec.snapshot = Some(s.clone());
                    }
                }
                res.data = flynnos_devices::untrusted::mark_value(
                    &format!("device.{}", st.device),
                    &o.data,
                );
            }
            Err(p) => {
                res.code = Some(p.code);
                res.message = Some(p.message.clone());
                rec.ok = Some(false);
                rec.code = Some(p.code.into());
                rec.summary = Some(cut(&p.message));
            }
        }
        let ok = res.ok;
        let digest = digest.to_owned();
        let write = self.writer.device_action(&actor, &stamp, rec, |no| {
            let mut b = json!({"interim": 1, "op": "device", "phase": "outcome", "da": no, "plan": format!("pl-{plan}"), "digest": digest, "role": role, "step": index, "steps": bind.total});
            // the key is bound by the last record of the call: the last
            // write's, or the one of the write that failed and ended it
            if !ok || bind.bind_at == Some(index) {
                b["key"] = json!(bind.key);
                b["hash"] = json!(bind.hash);
            }
            crate::step_up::model_mark(&mut b, who);
            b
        });
        match write {
            Ok((_, c)) => res.receipt = Some(c.no),
            Err(f) => {
                // the op ran; say so, and that it is not in the ledger
                res.message = Some(format!(
                    "the outcome could not be recorded ({}); check the device",
                    cut(&f.message)
                ));
            }
        }
        if matches!(&run, Err(p) if p.code == "timeout") {
            // the op may still be running: the device stays held until the
            // hold's time is up, so nothing else writes under it
            held.keep();
        } else {
            drop(held);
        }
        res
    }
}

impl<S: disc::Store> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    /// One `read` record for an audited read: who (the record's actor), when,
    /// why, the arguments and the summary or failure code. The data (log
    /// text) is never written down. No hold and no fence: a read changes
    /// nothing.
    fn record_read(
        &self,
        hub: &flynnos_devices::Hub,
        who: &Principal,
        plan: u64,
        digest: &str,
        st: &Step,
        run: &Result<flynnos_devices::Outcome, flynnos_devices::Problem>,
    ) -> Result<u64, String> {
        let masker = hub.masker();
        let (ok, code, summary) = match run {
            Ok(o) => (true, None, cut(&o.summary)),
            Err(p) => (false, Some(p.code.to_owned()), cut(&p.message)),
        };
        let rec = DeviceActionRec {
            phase: "read".into(),
            device: st.device.clone(),
            action: st.action.clone(),
            version: st.version,
            risk: st.risk.as_str().into(),
            plan: format!("pl-{plan}"),
            args: Some(masker.json(&st.args)),
            args_hash: hash_value(&masker.json(&st.args)),
            why: masker.text(&st.why),
            hold: String::new(),
            fence: 0,
            intent: None,
            ok: Some(ok),
            code,
            summary: Some(masker.text(&summary)),
            snapshot: None,
            snapshot_hash: None,
        };
        let role = who.role().as_str();
        let digest = digest.to_owned();
        self.writer
            .device_action(&who.actor(), &self.stamp(who), rec, |no| {
                let mut b = json!({"interim": 1, "op": "device", "phase": "read", "da": no, "plan": format!("pl-{plan}"), "digest": digest, "role": role});
                crate::step_up::model_mark(&mut b, who);
                b
            })
            .map(|(_, c)| c.no)
            .map_err(|f| cut(&f.message))
    }
}

impl Interim {
    /// The digest of device plan `n`, live or already applied.
    pub(crate) fn digest_of_device(&self, n: u64) -> Option<String> {
        self.device_plans
            .get(&n)
            .map(|p| p.digest.clone())
            .or_else(|| self.applied.get(&n).cloned())
    }

    fn start_run(&mut self, n: u64, agent: &str, key: &str) {
        // forget the oldest finished run; one that runs is never dropped
        if self.device_runs.len() >= super::SPENT_KEPT
            && let Some(i) = self
                .device_runs
                .iter()
                .position(|r| matches!(r.state, RunState::Finished(_)))
        {
            self.device_runs.remove(i);
        }
        self.device_runs.push_back(DeviceRun {
            n,
            agent: agent.to_owned(),
            key: key.to_owned(),
            state: RunState::Running(Vec::new()),
        });
    }

    fn note_intent(&mut self, n: u64, intent: u64) {
        for r in self.device_runs.iter_mut().filter(|r| r.n == n) {
            if let RunState::Running(list) = &mut r.state {
                list.push(intent);
            }
        }
    }

    fn end_run(&mut self, n: u64, out: DeviceOutcome) {
        if let Some(r) = self.device_runs.iter_mut().find(|r| r.n == n) {
            r.state = RunState::Finished(out);
        }
    }
}

/// The outcome of the device call whose key is bound to receipt `rc`, from
/// the ledger alone.
fn outcome_in(v: &View, ledger: &disc::State, rc: u64) -> Option<DeviceOutcome> {
    let last = &v.journal.get(&rc)?.blob;
    if last.str("op").as_deref() != Some("device")
        || last.str("phase").as_deref() != Some("outcome")
    {
        return None;
    }
    let last = last.parse();
    let plan = last["plan"].as_str()?;
    let mut steps = Vec::new();
    for (no, j) in v.journal.range(..=rc) {
        if j.blob.str("op").as_deref() != Some("device")
            || j.blob.str("phase").as_deref() != Some("outcome")
            || j.blob.str("plan").as_deref() != Some(plan)
        {
            continue;
        }
        let b = j.blob.parse();
        let Some(a) = b["da"].as_u64().and_then(|n| v.device_actions.get(&n)) else {
            continue;
        };
        let index = b["step"].as_u64().unwrap_or(steps.len() as u64);
        steps.push(recorded_step(a, ledger, index, *no));
    }
    let failed = steps.last().is_some_and(|s| s["outcome"] != "applied");
    // the ops before the bound one all ran (reads among them leave no
    // record); how the ones after it ended is not in the ledger. A record of
    // before FT-1502 has no `step`: its key says every write went through
    let (total, known) = match (last["step"].as_u64(), last["steps"].as_u64()) {
        (Some(i), Some(t)) => (t as usize, failed || i + 1 == t),
        _ => (steps.len(), true),
    };
    Some(DeviceOutcome {
        steps,
        total,
        last_receipt: Some(rc),
        known,
    })
}

/// [`StepResult::to_json`] of a write, from its outcome record.
fn recorded_step(a: &DeviceActionState, ledger: &disc::State, index: u64, rc: u64) -> Value {
    let r = &a.rec;
    let ok = r.ok == Some(true);
    let mut s = json!({
        "index": index, "device": r.device, "action": r.action, "risk": r.risk,
        "outcome": step_outcome(ok, r.code.as_deref(), &r.risk),
        "receipt": format!("rc-{rc}"), "hold": r.hold, "fence": r.fence,
    });
    if let Some(c) = &r.code {
        s["code"] = json!(c);
    }
    let text = match a.full_rec(ledger) {
        Ok(full) => full.summary,
        Err(e) => Some(e.to_string()),
    };
    if let Some(t) = text {
        s[if ok { "summary" } else { "message" }] = json!(t);
    }
    s
}

/// What the ledger says of a call of `agent` that started device plan `n` and
/// bound no key: the server stopped, or the op panicked, before the end.
/// `None` when the plan wrote no intent, or a key answers for it.
fn started_in(v: &View, ledger: &disc::State, agent: &str, n: u64) -> Option<DeviceOutcome> {
    let plan = format!("pl-{n}");
    let (mut intents, mut outcomes) = (Vec::new(), BTreeMap::new());
    for a in v.device_actions.values() {
        if a.rec.plan != plan || a.meta.agent != agent {
            continue;
        }
        match (a.rec.phase.as_str(), a.rec.intent) {
            ("intent", _) => intents.push(a),
            ("outcome", Some(i)) => {
                if v.journal.get(&a.meta.rc)?.blob.str("key").is_some() {
                    return None;
                }
                outcomes.insert(i, a);
            }
            _ => {}
        }
    }
    let first = v.journal.get(&intents.first()?.meta.rc);
    let total = first.and_then(|j| j.blob.at("steps").as_u64());
    let steps: Vec<Value> = intents
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let index = v
                .journal
                .get(&a.meta.rc)
                .and_then(|j| j.blob.at("step").as_u64())
                .unwrap_or(i as u64);
            match outcomes.get(&a.no) {
                Some(o) => recorded_step(o, ledger, index, o.meta.rc),
                None => json!({
                    "index": index, "device": a.rec.device, "action": a.rec.action,
                    "risk": a.rec.risk, "outcome": "unknown",
                    "message": "it was started, and how it ended was not recorded",
                    "hold": a.rec.hold, "fence": a.rec.fence,
                }),
            }
        })
        .collect();
    Some(DeviceOutcome {
        total: total.map_or(steps.len(), |t| t as usize),
        // a call ends at its first failure
        known: steps.last().is_some_and(|s| s["outcome"] == "failed"),
        steps,
        last_receipt: None,
    })
}

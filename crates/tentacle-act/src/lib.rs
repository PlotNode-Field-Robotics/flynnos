//! `tentacle-act`: the Tentacle's small root helper (FT-792, design v2
//! section 2).
//!
//! It reads **one** [`Order`] as JSON on stdin and refuses it unless every
//! one of these holds, in this order:
//!
//! 1. the input is at most [`MAX_INPUT`] bytes of valid order JSON;
//! 2. the config says `act = "enabled"` (off by default: defence in depth,
//!    the Tentacle also never calls it unless that is set);
//! 3. [`Order::check`] passes for this device and the current time (known
//!    version, this device, not expired, mode `enforce` or an approved
//!    `ask`, every verb on kora-core's list, every argument a safe one);
//! 4. the order was not issued too far in the future ([`MAX_SKEW_MS`]);
//! 5. the ed25519 signature over [`Order::signed_payload`] checks against
//!    Kora's pinned public key ([`verify`]);
//! 6. every action is on this helper's own **compiled-in allowlist**
//!    ([`allow`]) with per-verb argument checks: unit names match a fixed
//!    pattern, mount points lie under a configured list, container names
//!    are on a configured list, and nothing else runs; and the actions'
//!    worst-case time together is at most [`MAX_ORDER_RUN`]; a unit a step
//!    changes is also asked for its other names ([`alias`]), read only;
//! 7. the nonce was never seen before ([`nonce`]); it is stored before
//!    anything runs, so a crash cannot turn into a replay.
//!
//! Only then are the actions run, in order, each with a fixed argv (never a
//! shell), a cleared environment and a time limit; it stops at the first
//! failure. The answer is one JSON [`ActResult`] on stdout.
//!
//! Before any of that, `main` serves only root or the Tentacle's user on
//! the socket (`SO_PEERCRED`) and gives the order [`socket::READ_DEADLINE`]
//! to arrive ([`socket`]).
//!
//! Log text is data, never instructions: nothing in an order chooses a
//! program; a verb picks one fixed routine and arguments only fill checked
//! slots.

#![deny(unsafe_code)]

pub mod alias;
pub mod allow;
pub mod config;
pub mod hex;
pub mod nonce;
pub mod run;
pub mod secure;
pub mod socket;
pub mod verify;

use std::time::Instant;

use kora_core::Order;
use serde::{Deserialize, Serialize};

pub use allow::{Action, ActionPlan};
pub use config::ActConfig;
pub use nonce::NonceStore;
pub use run::{ExecOutcome, Runner, SystemRunner};

/// Largest order accepted on stdin.
pub const MAX_INPUT: usize = 64 * 1024;
/// How far in the future an order's `issued_ms` may be (clock skew).
pub const MAX_SKEW_MS: i64 = 5 * 60 * 1000;
/// Longest an order may live (`expires_ms - issued_ms`).
pub const MAX_LIFETIME_MS: i64 = 60 * 60 * 1000;
/// Most actions in one order.
pub const MAX_ACTIONS: usize = 32;
/// The longest one order may run, adding up each action's worst case
/// ([`Action::budget`]). The socket unit's `TimeoutStartSec` sits a little
/// above it.
pub const MAX_ORDER_RUN: std::time::Duration = std::time::Duration::from_secs(20 * 60);
/// Schema version of [`ActResult`].
pub const RESULT_V: u32 = 1;

/// The outcome of one action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepResult {
    /// The action as written (`restart_unit:foo.service`).
    pub step: String,
    /// What it ran (the argv) or checked, for the record.
    pub plan: String,
    /// It worked.
    pub ok: bool,
    /// The exit code, when a program ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    /// How long it took.
    pub ms: u64,
    /// Scrubbed, shortened output or the reason it failed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output: String,
}

/// The JSON printed on stdout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActResult {
    /// Schema version, [`RESULT_V`].
    pub v: u32,
    /// The order id (empty when the input did not parse).
    pub order: String,
    /// Every action ran and worked.
    pub ok: bool,
    /// Why the order was refused before anything ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// True when nothing was run on purpose (`--dry-run`).
    pub dry_run: bool,
    /// One entry per action that ran (or would have, in a dry run).
    #[serde(default)]
    pub steps: Vec<StepResult>,
}

impl ActResult {
    fn refuse(order: &str, why: impl Into<String>, dry_run: bool) -> ActResult {
        ActResult {
            v: RESULT_V,
            order: order.chars().take(80).collect(),
            ok: false,
            refused: Some(why.into()),
            dry_run,
            steps: Vec::new(),
        }
    }

    /// The process exit code: 0 all ran, 1 an action failed, 2 refused.
    pub fn exit_code(&self) -> i32 {
        if self.refused.is_some() {
            2
        } else if self.ok {
            0
        } else {
            1
        }
    }
}

/// Everything [`handle`] needs besides the input.
pub struct Ctx<'a> {
    /// The config.
    pub config: &'a ActConfig,
    /// Now, unix ms.
    pub now_ms: i64,
    /// The nonce store (saved before anything runs).
    pub nonces: &'a mut NonceStore,
    /// Runs the programs.
    pub runner: &'a mut dyn Runner,
    /// Check everything, run nothing, report the plans.
    pub dry_run: bool,
}

/// Check one order and, if it passes, run it.
pub fn handle(input: &[u8], ctx: Ctx<'_>) -> ActResult {
    let dry = ctx.dry_run;
    if input.len() > MAX_INPUT {
        return ActResult::refuse("", "order is too large", dry);
    }
    let order: Order = match serde_json::from_slice(input) {
        Ok(o) => o,
        Err(_) => return ActResult::refuse("", "input is not an order", dry),
    };
    let id = order.id.clone();
    if !ctx.config.enabled() {
        return ActResult::refuse(&id, "act is not enabled in the config", dry);
    }
    if let Err(e) = order.check(&ctx.config.device, ctx.now_ms) {
        return ActResult::refuse(&id, e.message, dry);
    }
    if order.issued_ms > ctx.now_ms.saturating_add(MAX_SKEW_MS) {
        return ActResult::refuse(&id, "order was issued in the future", dry);
    }
    if order.expires_ms.saturating_sub(order.issued_ms) > MAX_LIFETIME_MS {
        return ActResult::refuse(&id, "order lives too long", dry);
    }
    if order.actions.len() > MAX_ACTIONS {
        return ActResult::refuse(&id, "too many actions", dry);
    }
    if let Err(why) = verify::verify_order(&order, &ctx.config.kora_public_key) {
        return ActResult::refuse(&id, why, dry);
    }
    // Every action is checked before the first one runs.
    let mut plans = Vec::with_capacity(order.actions.len());
    for step in &order.actions {
        match allow::plan(step, ctx.config) {
            Ok(p) => plans.push((step.to_string(), p)),
            Err(why) => return ActResult::refuse(&id, format!("{step}: {why}"), dry),
        }
    }
    // A unit a step changes is also judged by its other names (`Alias=`).
    for (step, p) in &plans {
        if let Action::Exec(argv) = p
            && argv.first().is_some_and(|a| a == allow::SYSTEMCTL)
            && let Some(unit) = argv.last()
            && let Err(why) = alias::check(unit, ctx.runner.unit_names(unit))
        {
            return ActResult::refuse(&id, format!("{step}: {why}"), dry);
        }
    }
    let worst: std::time::Duration = plans.iter().map(|(_, p)| p.budget()).sum();
    if worst > MAX_ORDER_RUN {
        return ActResult::refuse(
            &id,
            format!(
                "order could run {}s, over the {}s limit",
                worst.as_secs(),
                MAX_ORDER_RUN.as_secs()
            ),
            dry,
        );
    }
    if dry {
        return ActResult {
            v: RESULT_V,
            order: id,
            ok: true,
            refused: None,
            dry_run: true,
            steps: plans
                .into_iter()
                .map(|(step, p)| StepResult {
                    step,
                    plan: p.describe(),
                    ok: true,
                    exit: None,
                    ms: 0,
                    output: String::new(),
                })
                .collect(),
        };
    }
    match ctx.nonces.claim(&order.nonce, order.expires_ms, ctx.now_ms) {
        Ok(true) => {}
        Ok(false) => return ActResult::refuse(&id, "nonce was already used (replay)", dry),
        Err(why) => return ActResult::refuse(&id, format!("nonce store: {why}"), dry),
    }
    let mut steps = Vec::with_capacity(plans.len());
    let mut ok = true;
    for (step, p) in plans {
        let t = Instant::now();
        let out = run::execute(&p, ctx.runner);
        let worked = out.ok;
        steps.push(StepResult {
            step,
            plan: p.describe(),
            ok: worked,
            exit: out.exit,
            ms: u64::try_from(t.elapsed().as_millis()).unwrap_or(u64::MAX),
            output: out.output,
        });
        if !worked {
            ok = false;
            break;
        }
    }
    ActResult {
        v: RESULT_V,
        order: id,
        ok,
        refused: None,
        dry_run: false,
        steps,
    }
}

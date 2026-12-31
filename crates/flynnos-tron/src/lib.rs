//! TRON: the FlynnOS kernel's single writer (kernel spec, K-1).
//!
//! [`Tron`] owns the item store's one [`ItemWriter`]; nothing else in a
//! running box can append to the ledger. Every write comes in with a
//! [`Principal`] (agent, session, role, channel) and takes one path: caps and
//! plugin ops, plan, apply, one atomic DISC batch.
//!
//! - [`Tron::plan`] / [`Tron::apply`] and the fused writers
//!   ([`Tron::comment`], [`Tron::claim`], [`Tron::release`], ...) run on the
//!   interim engine ([`interim`]) until `mws-engine` ships `plan` and
//!   `invoke_safe` (WP-12); the MCP server calls these and renders them.
//! - [`mws`] is the FlynnOS side of the shared engine (`Domain`, atomic
//!   `Journal`, `HoldStore`, `PrincipalSource`), moved here from the removed
//!   `flynnos-mws` crate. Until the engine drives writes (WP-12) the journal
//!   and holds over the kernel's writer are handed out only in builds with
//!   the `conformance` feature (dev-dependencies), since the journal appends
//!   whatever batch it is handed.
//! - The writer itself: `ItemStore::open` takes only [`KernelKey`], which
//!   only this crate can construct. That check is defense in depth (a type
//!   name, pinned to the first `TypeId` accepted). The real guarantee that
//!   only TRON writes is the `one_writer` source scan plus the data-dir lock
//!   taken by the two places that boot a kernel.
//! - [`core::decide`] is the decision under the writer lock as a pure
//!   function, for the K-4 proofs.
//! - [`plugin`] is registration: kinds, ops and the roles that may call
//!   them, and the plugins' CLU rule packs.
//! - `rules` runs CLU (the rules layer, crate `clu`) at plan time and
//!   under the writer lock.
//!
//! Time and randomness are injected: the store's clock, and the [`Rng`]
//! passed to [`Tron::open`]. TRON reads neither itself.
#![forbid(unsafe_code)]
#![allow(clippy::result_large_err)]

pub mod core;
pub mod day_hash;
pub mod device_accept;
pub mod interim;
pub mod mws;
pub mod plugin;
pub mod principal;
mod rules;
pub mod said;
pub mod settings;
pub mod step_up;
pub mod undo;

/// CLU, the rules layer, for plugins and tests that build rule packs.
pub use clu;
pub use interim::{
    ApplyErr, ApplyOk, DeviceApplyErr, DeviceApplyOk, DeviceOutcome, DevicePlanOut, Done,
    MAX_INLINE_OPS, NOTHING_RC, PLAN_TTL_MS, PlanOut, StepResult,
};
pub use plugin::{
    Mode, OpCtx, OpHandler, OpSpec, Plugin, Plugins, PluginsBuilder, Rule, RulePack, RuleSet,
};
pub use principal::{Channel, OwnerProof, OwnerVerifier, Principal, Role};
pub use rules::CARD_STEP_OWNED;
pub use settings::{SeenChange, SeenOut, SeenRow};
pub use undo::UNDO_WINDOW_MS;

use flynnos_items::store::{Clock, ItemReader, ItemStore, ItemWriter, Loaded, Rng, Stamp};
use std::sync::{Arc, Mutex};

/// The kernel's key: the only type [`ItemStore::open`] accepts. Its field is
/// private, so only this crate can make one. A guard, not a seal: the
/// `one_writer` scan and the data-dir lock are what keep TRON the only
/// writer.
pub struct KernelKey(());

/// Writes the export archive (kernel spec §4.2). K-1 stubs the online path
/// to the existing archive writer, which `flynnosd` supplies.
pub trait Exporter: Send + Sync {
    /// Write the whole archive to `out`; a summary line on success.
    fn export(&self, out: &mut dyn std::io::Write) -> Result<String, String>;
}

/// TRON's settings.
#[derive(Clone, Default)]
pub struct TronConfig {
    /// Checks owner proofs (K-6). `None`: every owner proof is refused.
    pub owner_verifier: Option<Arc<dyn OwnerVerifier>>,
    /// The archive writer for [`Tron::export`].
    pub exporter: Option<Arc<dyn Exporter>>,
    /// The device hub: `device` ops in plan and apply run through it.
    /// `None`: this box has no devices and refuses device ops.
    pub devices: Option<Arc<flynnos_devices::Hub>>,
}

/// Why TRON would not start.
#[derive(Debug, PartialEq, Eq)]
pub enum OpenErr {
    /// The reader and the writer are not of the same store.
    NotOneStore,
    /// The store was opened with another schema than the plugins'.
    SchemaMismatch,
}

impl std::fmt::Display for OpenErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenErr::NotOneStore => {
                f.write_str("the reader and the writer are of different stores")
            }
            OpenErr::SchemaMismatch => {
                f.write_str("the item store was opened with another schema than the plugins'")
            }
        }
    }
}

impl std::error::Error for OpenErr {}

/// The kernel. See the crate docs.
pub struct Tron<S: disc::Store> {
    /// The store's only writer. Shared only with TRON's own engine parts.
    writer: Arc<ItemWriter<S>>,
    reader: ItemReader<S>,
    plugins: Plugins,
    cfg: TronConfig,
    interim: Mutex<interim::Interim>,
    /// The settings namespace (seen markers), folded from the ledger.
    settings: Mutex<settings::Settings>,
    /// Held from reading a job's record to writing its next outcome, so no
    /// verdict is replaced by none (FT-2016).
    outcomes: Mutex<()>,
    /// Plan ids are drawn from it.
    rng: Arc<dyn Rng>,
}

impl<S: disc::Store> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    /// Take the store's writer. The store must have been opened with
    /// `plugins.schema()`.
    pub fn open(
        reader: ItemReader<S>,
        writer: ItemWriter<S>,
        plugins: Plugins,
        cfg: TronConfig,
        rng: Arc<dyn Rng>,
    ) -> Result<Tron<S>, OpenErr> {
        if !writer.same_store(&reader) {
            return Err(OpenErr::NotOneStore);
        }
        let a = Arc::as_ptr(reader.schema()) as *const ();
        let b = Arc::as_ptr(plugins.schema()) as *const ();
        if a != b {
            return Err(OpenErr::SchemaMismatch);
        }
        // a device's fence never repeats: lift each above every fence the
        // ledger holds
        if let Some(hub) = &cfg.devices {
            reader.read(|v, _| {
                for a in v.device_actions.values() {
                    hub.holds().seed(&a.rec.device, a.rec.fence);
                }
            });
        }
        let interim = interim::Interim::rebuild(&reader);
        let settings = settings::Settings::rebuild(&reader);
        Ok(Tron {
            writer: Arc::new(writer),
            reader,
            plugins,
            cfg,
            interim: Mutex::new(interim),
            settings: Mutex::new(settings),
            outcomes: Mutex::new(()),
            rng,
        })
    }

    /// Open the item store over `store` with the plugins' schema and take its
    /// writer: the one call a service makes to start the kernel, so no
    /// caller outside TRON ever holds a writer.
    pub fn boot(
        store: S,
        plugins: Plugins,
        cfg: TronConfig,
        clock: Arc<dyn Clock>,
        rng: Arc<dyn Rng>,
    ) -> Result<Tron<S>, String> {
        Self::boot_loaded(Loaded::unverified(store), plugins, cfg, clock, rng)
    }

    /// [`Tron::boot`] for a store that may be verified already, so the chain
    /// is not replayed a second time.
    pub fn boot_loaded(
        ledger: Loaded<S>,
        plugins: Plugins,
        cfg: TronConfig,
        clock: Arc<dyn Clock>,
        rng: Arc<dyn Rng>,
    ) -> Result<Tron<S>, String> {
        let (reader, writer) = ItemStore::open_loaded(
            KernelKey(()),
            ledger,
            plugins.schema().clone(),
            clock,
            rng.clone(),
        )?;
        Tron::open(reader, writer, plugins, cfg, rng).map_err(|e| e.to_string())
    }

    /// A reader of the store. Readers never write.
    pub fn reader(&self) -> ItemReader<S> {
        self.reader.clone()
    }

    pub fn plugins(&self) -> &Plugins {
        &self.plugins
    }

    /// The active CLU rules (the kernel's and every plugin's).
    pub fn rules(&self) -> &RuleSet {
        self.plugins.rules()
    }

    /// The same caller as the owner, if `proof` is a valid owner signature
    /// for its session. Never for MCP callers (F-015 #6).
    pub fn owner(&self, who: &Principal, proof: &OwnerProof) -> Option<Principal> {
        if !matches!(who.channel(), Channel::Cli | Channel::Web) {
            return None;
        }
        let v = self.cfg.owner_verifier.as_ref()?;
        v.verify(who.session(), proof).then(|| who.as_owner())
    }

    /// How a batch by `who` is stamped.
    pub(crate) fn stamp(&self, who: &Principal) -> Stamp {
        stamp_for(who, self.plugins.rules().fingerprint())
    }

    /// Export the archive while running (stub: the configured archive writer).
    pub fn export(&self, out: &mut dyn std::io::Write) -> Result<String, String> {
        match &self.cfg.exporter {
            Some(e) => e.export(out),
            None => Err("export is not configured on this kernel".into()),
        }
    }

    /// Flush everything written so far to stable storage.
    pub fn sync(&self) -> Result<(), String> {
        self.writer.sync()
    }

    /// The `mws-engine` domain over this kernel's store. Test and
    /// conformance builds only: until WP-12 nothing in the box drives the
    /// engine, and its journal trusts the batch it is handed.
    #[cfg(feature = "conformance")]
    pub fn mws_domain(&self) -> mws::ItemsMws<S> {
        mws::ItemsMws::new(self.reader.clone(), self.plugins.rules_shared())
    }

    /// The `mws-engine` atomic journal over this kernel's store (test and
    /// conformance builds only, see [`Tron::mws_domain`]).
    #[cfg(feature = "conformance")]
    pub fn mws_journal(&self) -> mws::DiscJournal<S> {
        mws::DiscJournal::new(self.writer.clone(), self.plugins.rules_shared())
    }

    /// The `mws-engine` hold store over this kernel's store (test and
    /// conformance builds only, see [`Tron::mws_domain`]).
    #[cfg(feature = "conformance")]
    pub fn mws_holds(&self, max_ttl_ms: u64, max_per_principal: usize) -> mws::DiscHolds<S> {
        mws::DiscHolds::new(
            self.writer.clone(),
            self.plugins.rules().fingerprint(),
            max_ttl_ms,
            max_per_principal,
        )
    }
}

/// A cancel as ordinary ops (see [`Tron::cancel_ops`]).
#[derive(Clone, Debug, PartialEq)]
pub struct CancelOps {
    /// `close` ops with resolution [`clu::CANCEL_RESOLUTION`], ready for
    /// [`Tron::plan`].
    pub ops: serde_json::Value,
    /// Open descendants the cancel leaves open (empty when they are closed
    /// too).
    pub left_open: Vec<u64>,
}

impl<S: disc::Store> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    /// The ops that cancel `ids`: each open target is closed as canceled
    /// (`wont_do`); one already closed or voided is left as it is (a no-op).
    /// By default the open children of a canceled epic stay open and are
    /// listed in `left_open` (F-015 #3); with `close_children` every open
    /// descendant is closed in the same batch. CLU judges the batch like any
    /// other: an agent's cancel is an ordinary close (F-015 #1).
    ///
    /// **Interim until SENTRY (K-3).** This is a cancel built from ordinary
    /// ops, not the owner's always-works right. Its gaps, which SENTRY's own
    /// cancel path closes:
    /// - the close ops pin each target's version (`expected_version`), so a
    ///   concurrent change refuses them; SENTRY's cancel needs no version;
    /// - another principal's claim on a target blocks them; SENTRY's cancel
    ///   breaks the claim (owner beats claims, F-015 #2, F-021 #4);
    /// - rules judge them with the normal gate; SENTRY judges in report mode
    ///   (`clu::Gate::Rights`) and lists what it went past.
    pub fn cancel_ops(&self, ids: &[u64], close_children: bool) -> Result<CancelOps, String> {
        use flynnos_items::ids::display;
        self.reader.read(|v, _| {
            let mut ops = Vec::new();
            let mut left_open = Vec::new();
            let mut done = std::collections::BTreeSet::new();
            let open = |id: u64| {
                v.items
                    .get(&id)
                    .is_some_and(|i| i.closed.is_none() && !i.voided)
            };
            let close = |id: u64| {
                serde_json::json!({
                    "op": "close",
                    "id": display(id),
                    "expected_version": format!("v:{}", v.items[&id].version),
                    "resolution": clu::CANCEL_RESOLUTION,
                })
            };
            for id in ids {
                if !v.items.contains_key(id) {
                    return Err(format!("{} does not exist", display(*id)));
                }
                if open(*id) && done.insert(*id) {
                    ops.push(close(*id));
                }
                for c in v.descendants(*id) {
                    if !open(c) || ids.contains(&c) {
                        continue;
                    }
                    if close_children {
                        if done.insert(c) {
                            ops.push(close(c));
                        }
                    } else if !left_open.contains(&c) {
                        left_open.push(c);
                    }
                }
            }
            left_open.sort();
            Ok(CancelOps {
                ops: serde_json::Value::Array(ops),
                left_open,
            })
        })
    }
}

/// The stamp of a batch written by `who` under the rule set with fingerprint
/// `rules` (K-3 slice, Stage 3 C-19). The role TRON gave the writer sets the
/// ledger label: an owner write (proven by the owner key) is `owner`, a
/// connector's is `outside`, a person signed in on the Portal (role human, channel web) is written with the person's own provenance (`owner`, the top label; only a label, never the owner role), everyone else's is `ai_guess`. The label is also
/// the ceiling, so a writer never stamps above its role. The seal carries the
/// fingerprint.
pub(crate) fn stamp_for(who: &Principal, rules: [u8; 32]) -> Stamp {
    let label = match (who.role(), who.channel()) {
        (Role::Owner, _) => disc::LABEL_OWNER,
        (Role::Connector, _) => disc::LABEL_OUTSIDE,
        // a person signed in with a passkey on the Portal: the highest
        // provenance (RL-78, "Flynn"). This is a label only: the role the
        // gates see is still an agent's, and nothing here makes an owner.
        (Role::Human, Channel::Web) => disc::LABEL_OWNER,
        (Role::Agent | Role::Human | Role::FormAgent | Role::AcceptAgent, _) => {
            disc::LABEL_AI_GUESS
        }
    };
    Stamp {
        label,
        ceiling: label,
        rules,
    }
}

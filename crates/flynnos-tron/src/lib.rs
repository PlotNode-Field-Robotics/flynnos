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
//!   `flynnos-mws` crate. [`Tron::mws_domain`], [`Tron::mws_journal`] and
//!   [`Tron::mws_holds`] hand them out over the kernel's writer.
//! - [`core::decide`] is the decision under the writer lock as a pure
//!   function, for the K-4 proofs.
//! - [`plugin`] is registration: kinds, ops and the roles that may call them.
//!
//! Time and randomness are injected: the store's clock, and the [`Rng`]
//! passed to [`Tron::open`]. TRON reads neither itself.
#![forbid(unsafe_code)]
#![allow(clippy::result_large_err)]

pub mod core;
pub mod interim;
pub mod mws;
pub mod plugin;
pub mod principal;

pub use interim::{ApplyErr, ApplyOk, Done, PLAN_TTL_MS, PlanOut};
pub use plugin::{
    Mode, OpCtx, OpHandler, OpSpec, Plugin, Plugins, PluginsBuilder, Rule, RulePack, RuleSet,
};
pub use principal::{Channel, OwnerProof, OwnerVerifier, Principal, Role};

use flynnos_items::store::{Clock, ItemReader, ItemStore, ItemWriter, Rng, Stamp};
use std::sync::{Arc, Mutex};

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
        let interim = interim::Interim::rebuild(&reader, &*rng);
        Ok(Tron {
            writer: Arc::new(writer),
            reader,
            plugins,
            cfg,
            interim: Mutex::new(interim),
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
        let (reader, writer) =
            ItemStore::open(store, plugins.schema().clone(), clock, rng.clone())?;
        Tron::open(reader, writer, plugins, cfg, rng).map_err(|e| e.to_string())
    }

    /// A reader of the store. Readers never write.
    pub fn reader(&self) -> ItemReader<S> {
        self.reader.clone()
    }

    pub fn plugins(&self) -> &Plugins {
        &self.plugins
    }

    /// The active rules (empty until K-2).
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

    /// How a batch by `who` is stamped. K-1: every principal is stamped
    /// `ai_guess` as before; ceilings per principal arrive with K-3. The
    /// seal carries the rule set's fingerprint.
    pub(crate) fn stamp(&self, _who: &Principal) -> Stamp {
        Stamp {
            rules: self.plugins.rules().fingerprint(),
            ..Stamp::AI_GUESS
        }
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

    /// The `mws-engine` domain over this kernel's store.
    pub fn mws_domain(&self) -> mws::ItemsMws<S> {
        mws::ItemsMws::new(self.reader.clone())
    }

    /// The `mws-engine` atomic journal over this kernel's store.
    pub fn mws_journal(&self) -> mws::DiscJournal<S> {
        mws::DiscJournal::new(self.writer.clone(), self.stamp(&Principal::kernel("mws")))
    }

    /// The `mws-engine` hold store over this kernel's store.
    pub fn mws_holds(&self, max_ttl_ms: u64, max_per_principal: usize) -> mws::DiscHolds<S> {
        mws::DiscHolds::new(
            self.writer.clone(),
            self.stamp(&Principal::kernel("mws")),
            max_ttl_ms,
            max_per_principal,
        )
    }
}

//! [`HoldStore`] on DISC: a hold is a claim in the ledger.
//!
//! The fence is the item's claim generation. It rises with every acquire, is
//! written into the ledger by the acquire itself, and so never repeats, not
//! even across a restart. A renewal by the holder keeps the fence.
//!
//! A hold is a single-item claim marked with the engine's note. Claims made
//! with the interim `claim` tool are not holds: they block engine writes (the
//! journal sees them as live holds), but the engine cannot take, renew or
//! release one, even for the same agent.
//!
//! `now_ms` must be wall-clock epoch milliseconds from the same clock as the
//! store's. A storage failure cannot be said through [`HoldRefusal`]; the
//! trait methods report it as `Locked { held_by: None }` and
//! [`DiscHolds::try_acquire`] / [`DiscHolds::try_release`] report it as
//! [`HoldFailure::Storage`].
//!
//! The ledger does not record how sure the host was of a holder, so a hold
//! read back (`on`) reports `self_asserted`; `acquire` echoes the caller's own
//! assurance.

use crate::{actor_of, ms};
use flynnos_items::plan::{fmt_id, parse_id};
use flynnos_items::store::{HoldErr, HoldInfo, is_engine_hold};
use flynnos_items::{Actor, ItemStore};
use mws_engine::config::EngineConfig;
use mws_engine::hold::{Fence, Hold, HoldRefusal, HoldStore};
use mws_engine::principal::{Assurance, Principal};
use std::sync::Arc;

/// Holds kept in the item ledger.
pub struct DiscHolds<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    store: Arc<ItemStore<S>>,
    max_ttl_ms: u64,
    max_per_principal: usize,
}

impl<S: disc::Store> DiscHolds<S>
where
    S::Error: std::fmt::Debug,
{
    /// Holds over `store` with the host's limits.
    pub fn new(store: Arc<ItemStore<S>>, max_ttl_ms: u64, max_per_principal: usize) -> Self {
        Self {
            store,
            max_ttl_ms,
            max_per_principal,
        }
    }

    /// Holds with the limits in `config`.
    pub fn from_config(store: Arc<ItemStore<S>>, config: &EngineConfig) -> Self {
        Self::new(
            store,
            config.hold_max_ttl_ms,
            config.max_holds_per_principal,
        )
    }

    fn item(&self, target: &str) -> Option<u64> {
        parse_id(&**self.store.schema(), target).ok()
    }

    fn hold_of(&self, info: &HoldInfo, assurance: Assurance) -> Hold {
        let target = self
            .store
            .read(|v, _| fmt_id(&**self.store.schema(), v, info.item));
        Hold {
            id: format!("cl-{}", info.claim),
            target,
            holder: principal_of(&info.holder, assurance),
            fence: Fence(u64::from(info.fence)),
            expires_ms: u64::try_from(info.expires_ms).unwrap_or(0),
        }
    }
}

/// Why a hold call failed, with storage told apart from a refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HoldFailure {
    /// The call was refused.
    Refused(HoldRefusal),
    /// The ledger could not take the write (the message says why).
    Storage(String),
}

fn principal_of(a: &Actor, assurance: Assurance) -> Principal {
    Principal {
        agent: a.agent.clone(),
        session: a.session.clone(),
        assurance,
    }
}

fn failure(e: HoldErr) -> HoldFailure {
    HoldFailure::Refused(match e {
        HoldErr::NoSuchItem | HoldErr::NoSuchHold => HoldRefusal::NoSuchHold,
        HoldErr::Locked { held_by } => HoldRefusal::Locked {
            held_by: held_by.map(|a| a.agent),
        },
        HoldErr::TooMany => HoldRefusal::TooMany,
        HoldErr::BadTtl => HoldRefusal::BadTtl,
        HoldErr::Failed(f) => return HoldFailure::Storage(f.message),
    })
}

/// The trait cannot carry a storage failure: the caller could not take the
/// hold now and may try again.
fn refusal(f: HoldFailure) -> HoldRefusal {
    match f {
        HoldFailure::Refused(r) => r,
        HoldFailure::Storage(_) => HoldRefusal::Locked { held_by: None },
    }
}

impl<S: disc::Store> DiscHolds<S>
where
    S::Error: std::fmt::Debug,
{
    /// [`HoldStore::acquire`] with a storage failure told apart.
    pub fn try_acquire(
        &self,
        who: &Principal,
        target: &str,
        ttl_ms: u64,
        now_ms: u64,
    ) -> Result<Hold, HoldFailure> {
        if ttl_ms == 0 || ttl_ms > self.max_ttl_ms {
            return Err(HoldFailure::Refused(HoldRefusal::BadTtl));
        }
        let item = self
            .item(target)
            .ok_or(HoldFailure::Refused(HoldRefusal::NoSuchHold))?;
        let info = self
            .store
            .hold_acquire(
                &actor_of(who),
                item,
                ms(ttl_ms),
                ms(now_ms),
                ms(self.max_ttl_ms),
                self.max_per_principal,
            )
            .map_err(failure)?;
        Ok(self.hold_of(&info, who.assurance))
    }

    /// [`HoldStore::release`] with a storage failure told apart.
    pub fn try_release(
        &self,
        who: &Principal,
        hold_id: &str,
        now_ms: u64,
    ) -> Result<(), HoldFailure> {
        let claim = hold_id
            .strip_prefix("cl-")
            .and_then(|n| n.parse::<u64>().ok())
            .ok_or(HoldFailure::Refused(HoldRefusal::NoSuchHold))?;
        self.store
            .hold_release(&actor_of(who), claim, ms(now_ms))
            .map_err(failure)
    }
}

impl<S: disc::Store> HoldStore for DiscHolds<S>
where
    S::Error: std::fmt::Debug,
{
    fn acquire(
        &mut self,
        who: &Principal,
        target: &str,
        ttl_ms: u64,
        now_ms: u64,
    ) -> Result<Hold, HoldRefusal> {
        self.try_acquire(who, target, ttl_ms, now_ms)
            .map_err(refusal)
    }

    fn release(&mut self, who: &Principal, hold_id: &str, now_ms: u64) -> Result<(), HoldRefusal> {
        self.try_release(who, hold_id, now_ms).map_err(refusal)
    }

    /// An interim claim is never open to a principal and a fence: it is
    /// guarded by a token the engine does not have. (`on` still shows it, so
    /// a caller can see who holds the item.)
    fn check(
        &self,
        who: &Principal,
        target: &str,
        fence: Option<Fence>,
        now_ms: u64,
    ) -> Result<(), HoldRefusal> {
        if let Some(item) = self.item(target) {
            let interim = self.store.read(|v, _| {
                v.live_claim(item, ms(now_ms))
                    .filter(|c| !is_engine_hold(c))
                    .map(|c| c.holder.agent.clone())
            });
            if let Some(held_by) = interim {
                return Err(HoldRefusal::Locked {
                    held_by: Some(held_by),
                });
            }
        }
        match self.on(target, now_ms) {
            None if fence.is_some() => Err(HoldRefusal::Locked { held_by: None }),
            None => Ok(()),
            Some(h) if h.holder.plan_scope() == who.plan_scope() && fence == Some(h.fence) => {
                Ok(())
            }
            Some(h) => Err(HoldRefusal::Locked {
                held_by: Some(h.holder.agent),
            }),
        }
    }

    fn on(&self, target: &str, now_ms: u64) -> Option<Hold> {
        let item = self.item(target)?;
        let info = self.store.read(|v, _| {
            v.live_claim(item, ms(now_ms)).map(|c| HoldInfo {
                claim: c.no,
                item,
                holder: c.holder.clone(),
                fence: c.items[&item],
                expires_ms: c.expires_ms,
            })
        })?;
        Some(self.hold_of(&info, Assurance::SelfAsserted))
    }
}

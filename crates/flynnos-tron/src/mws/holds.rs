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
//! store's. A target that is not an item, or not a live one, is refused as
//! [`HoldRefusal::NoSuchTarget`]; a storage failure as
//! [`HoldRefusal::Unavailable`].
//!
//! The ledger does not record how sure the host was of a holder, so a hold
//! read back (`on`) reports `self_asserted`; `acquire` echoes the caller's own
//! assurance.

use super::{actor_of, caller_of, ms};
use flynnos_items::Actor;
use flynnos_items::plan::{fmt_id, parse_id};
use flynnos_items::store::{HoldErr, HoldInfo, ItemWriter, is_engine_hold};
use mws_engine::config::EngineConfig;
use mws_engine::hold::{Fence, Hold, HoldRefusal, HoldStore};
use mws_engine::principal::{Assurance, Principal};
use std::sync::Arc;

/// Holds kept in the item ledger.
pub struct DiscHolds<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    store: Arc<ItemWriter<S>>,
    /// The rule set's fingerprint, for each write's stamp.
    rules: [u8; 32],
    max_ttl_ms: u64,
    max_per_principal: usize,
}

impl<S: disc::Store> DiscHolds<S>
where
    S::Error: std::fmt::Debug,
{
    /// Holds over the kernel's writer with the host's limits (built by
    /// [`crate::Tron::mws_holds`]).
    #[allow(dead_code)]
    pub(crate) fn new(
        store: Arc<ItemWriter<S>>,
        rules: [u8; 32],
        max_ttl_ms: u64,
        max_per_principal: usize,
    ) -> Self {
        Self {
            store,
            rules,
            max_ttl_ms,
            max_per_principal,
        }
    }

    /// The limits in `config`.
    pub fn limits(config: &EngineConfig) -> (u64, usize) {
        (config.hold_max_ttl_ms, config.max_holds_per_principal)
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

fn principal_of(a: &Actor, assurance: Assurance) -> Principal {
    Principal {
        agent: a.agent.clone(),
        session: a.session.clone(),
        assurance,
    }
}

fn refusal(e: HoldErr) -> HoldRefusal {
    match e {
        HoldErr::NoSuchItem => HoldRefusal::NoSuchTarget,
        HoldErr::NoSuchHold => HoldRefusal::NoSuchHold,
        HoldErr::Locked { held_by } => HoldRefusal::Locked {
            held_by: held_by.map(|a| a.agent),
        },
        HoldErr::TooMany => HoldRefusal::TooMany,
        HoldErr::BadTtl => HoldRefusal::BadTtl,
        HoldErr::Failed(f) => HoldRefusal::Unavailable(f.message),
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
        if ttl_ms == 0 || ttl_ms > self.max_ttl_ms {
            return Err(HoldRefusal::BadTtl);
        }
        let item = self.item(target).ok_or(HoldRefusal::NoSuchTarget)?;
        let info = self
            .store
            .hold_acquire(
                &actor_of(who),
                &crate::stamp_for(&caller_of(who), self.rules),
                item,
                ms(ttl_ms),
                ms(now_ms),
                ms(self.max_ttl_ms),
                self.max_per_principal,
            )
            .map_err(refusal)?;
        Ok(self.hold_of(&info, who.assurance))
    }

    fn release(&mut self, who: &Principal, hold_id: &str, now_ms: u64) -> Result<(), HoldRefusal> {
        let claim = hold_id
            .strip_prefix("cl-")
            .and_then(|n| n.parse::<u64>().ok())
            .ok_or(HoldRefusal::NoSuchHold)?;
        self.store
            .hold_release(
                &actor_of(who),
                &crate::stamp_for(&caller_of(who), self.rules),
                claim,
                ms(now_ms),
            )
            .map_err(refusal)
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

    /// Every live engine hold. Interim claims share the ledger but are not
    /// engine holds, so they are left out (as the trait asks of a store that
    /// shares storage with locks of its own).
    fn list(&self, now_ms: u64) -> Result<Vec<Hold>, HoldRefusal> {
        let infos: Vec<HoldInfo> = self.store.read(|v, _| {
            v.item_claim
                .keys()
                .filter_map(|&item| {
                    v.live_claim(item, ms(now_ms))
                        .filter(|c| is_engine_hold(c))
                        .map(|c| HoldInfo {
                            claim: c.no,
                            item,
                            holder: c.holder.clone(),
                            fence: c.items[&item],
                            expires_ms: c.expires_ms,
                        })
                })
                .collect()
        });
        Ok(infos
            .iter()
            .map(|i| self.hold_of(i, Assurance::SelfAsserted))
            .collect())
    }
}

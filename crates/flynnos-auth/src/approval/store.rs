//! `auth/approvals.json` under the auth dir's lock: read-modify-write from
//! disk, atomic, 0600, `generation` bumped on a change. A damaged file is an
//! error (fail closed), never an empty store.
//!
//! The lock is the auth dir's exclusive `flock`, the same one the grant and
//! portal stores take, so two processes (or two handles in one process)
//! never interleave a change. That is what makes [`ApprovalStore::consume`]
//! single use.

use super::device::{self, DeviceBook, DeviceCheck, SessionLimits};
use super::model::ApprovalBook;
use super::service::{self, ApprovalError, Consumed};
use crate::portal_session::PortalState;
use crate::store::{AuthDir, StoreError};

pub const FILE: &str = "approvals.json";

#[derive(Clone, Debug)]
pub struct ApprovalStore {
    dir: AuthDir,
}

impl ApprovalStore {
    pub fn new(dir: AuthDir) -> ApprovalStore {
        ApprovalStore { dir }
    }

    pub fn read(&self) -> Result<ApprovalBook, StoreError> {
        match self.dir.read_file(FILE)? {
            None => Ok(ApprovalBook::default()),
            Some(t) => ApprovalBook::from_json(&t).map_err(StoreError::Corrupt),
        }
    }

    /// `f` sees the book as on disk now. If it changed anything the new
    /// book is saved (even when `f`'s own result is an error value: failure
    /// counts and expiries must stick).
    pub fn update<R>(&self, f: impl FnOnce(&mut ApprovalBook) -> R) -> Result<R, StoreError> {
        self.dir.update_file(FILE, |cur| {
            let before = match cur {
                None => ApprovalBook::default(),
                Some(t) => ApprovalBook::from_json(t)?,
            };
            let mut b = before.clone();
            let r = f(&mut b);
            if b == before {
                return Ok((r, None));
            }
            b.generation = before.generation + 1;
            Ok((r, Some(b.to_json())))
        })
    }

    /// [`ApprovalStore::update`], with the approval device binding and the
    /// sign-in state read in the same lock section ([`DeviceCheck`]). The
    /// device check and the decision it allows see one view: a binding
    /// cleared, or a session signed out, cannot land between them. A
    /// damaged binding or sign-in file fails closed (an error, nothing
    /// changed).
    pub fn update_on_device<R>(
        &self,
        limits: SessionLimits,
        f: impl FnOnce(&mut ApprovalBook, DeviceCheck<'_>) -> R,
    ) -> Result<R, StoreError> {
        self.dir.update_file_reading(
            FILE,
            &[device::FILE, crate::portal_session::store::FILE],
            |cur, others| {
                let binding = match &others[0] {
                    None => DeviceBook::default(),
                    Some(t) => DeviceBook::from_json(t)?,
                };
                let portal = match &others[1] {
                    None => PortalState::default(),
                    Some(t) => PortalState::from_json(t)?,
                };
                let before = match cur {
                    None => ApprovalBook::default(),
                    Some(t) => ApprovalBook::from_json(t)?,
                };
                let mut b = before.clone();
                let check = DeviceCheck {
                    binding: &binding,
                    portal: &portal,
                    limits,
                };
                let r = f(&mut b, check);
                if b == before {
                    return Ok((r, None));
                }
                b.generation = before.generation + 1;
                Ok((r, Some(b.to_json())))
            },
        )
    }

    /// [`service::consume`] under the lock: the executor's one call right
    /// before it runs the change. Of two concurrent calls, one wins.
    pub fn consume(
        &self,
        id: &str,
        plan_hash: &str,
        now: i64,
    ) -> Result<Result<Consumed, ApprovalError>, StoreError> {
        self.update(|b| service::consume(b, id, plan_hash, now))
    }
}

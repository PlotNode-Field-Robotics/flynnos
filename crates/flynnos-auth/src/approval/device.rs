//! The approval device (FT-316, "iPhone only"): the one signed-in Portal
//! session that may open, approve or deny an approval.
//!
//! Synced passkeys cannot tell the iPhone from the Mac (the same passkey
//! lives on both), so the passkey check alone cannot say "this was the
//! phone". The session can: Flynn binds the session his iPhone signed in
//! with, once, through the owner path (`sudo flynnosd owner
//! approval-device --session <id>`). After that only that session, with a
//! fresh Face ID check by the passkey it signed in with, can approve or
//! deny. A session on the Mac, or any other session, is refused
//! ([`ApprovalError::NotApprovalDevice`]); so is everything while no device
//! is bound. Agent tokens never get this far: they cannot become a
//! [`PortalPrincipal`].
//!
//! The binding names the session's short id (never its cookie). It ends by
//! itself when that session ends (signed out, revoked, idle or too old):
//! a new sign-in makes a new session id, so Flynn binds again.
//!
//! Stored in `auth/approval_device.json` (format 1, fail closed like the
//! other auth files), under the auth dir's lock.

use super::service::ApprovalError;
use crate::portal_session::{OwnerPath, PortalConfig, PortalPrincipal, PortalState, Session};
use crate::store::{AuthDir, StoreError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const FILE: &str = "approval_device.json";
pub const FORMAT: u32 = 1;

/// The bound session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalDevice {
    /// The session's short id (the security page's id, not the cookie).
    pub session_id: String,
    /// The passkey that session signed in with: the only one it may sign
    /// approvals with.
    pub passkey_id: String,
    pub bound_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceBook {
    pub format: u32,
    /// Bumped by the store on every write.
    pub generation: u64,
    pub device: Option<ApprovalDevice>,
}

impl Default for DeviceBook {
    fn default() -> Self {
        DeviceBook {
            format: FORMAT,
            generation: 0,
            device: None,
        }
    }
}

impl DeviceBook {
    /// Only format 1 exists; another format, a missing one, an unknown field
    /// or junk is an error (fail closed), never "no device".
    pub fn from_json(text: &str) -> Result<DeviceBook, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        match v.get("format").and_then(Value::as_u64) {
            Some(1) => serde_json::from_value(v).map_err(|e| e.to_string()),
            Some(n) => Err(format!("approval device format {n} is not {FORMAT}")),
            None => Err("approval device file has no format".into()),
        }
    }

    pub fn to_json(&self) -> Vec<u8> {
        let mut b = serde_json::to_vec_pretty(self).expect("device book serialises");
        b.push(b'\n');
        b
    }
}

/// The Portal's session limits ([`PortalConfig`]'s `idle_ms` and
/// `absolute_ms`). A session past them is still in the store until the next
/// sign-in tidies it, but it can no longer act, so it is never the approval
/// device either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionLimits {
    pub idle_ms: i64,
    pub absolute_ms: Option<i64>,
}

impl SessionLimits {
    pub fn of(cfg: &PortalConfig) -> SessionLimits {
        SessionLimits {
            idle_ms: cfg.idle_ms,
            absolute_ms: cfg.absolute_ms,
        }
    }

    /// The session could still authenticate at `now` (the same test as
    /// `Portal::authenticate`).
    pub fn alive(&self, s: &Session, now: i64) -> bool {
        now - s.last_seen <= self.idle_ms && self.absolute_ms.is_none_or(|a| now - s.created <= a)
    }
}

/// What the approval flow checks the device against, read under the same
/// lock as the approval book ([`super::ApprovalStore::update_on_device`]):
/// the binding, the sign-in state, the session limits and the time. The
/// flow's [`open`](super::open), [`approve`](super::approve) and
/// [`deny_signed`](super::deny_signed) take it and call [`require`]
/// themselves, so no caller can skip the check.
#[derive(Clone, Copy, Debug)]
pub struct DeviceCheck<'a> {
    pub binding: &'a DeviceBook,
    pub portal: &'a PortalState,
    pub limits: SessionLimits,
}

impl DeviceCheck<'_> {
    /// [`require`] for `who` at `now`.
    pub fn require(&self, who: &PortalPrincipal, now: i64) -> Result<(), ApprovalError> {
        require(self.binding, self.portal, self.limits, who, now)
    }
}

/// Bind the session `session_id` as the approval device (the owner path
/// only: [`OwnerPath`] is made by the root-run owner CLI, no HTTP route has
/// one). The session must be signed in now (inside `limits`); its passkey
/// is recorded with it. Replaces any earlier binding.
pub fn bind(
    _owner: &OwnerPath,
    book: &mut DeviceBook,
    st: &PortalState,
    limits: SessionLimits,
    session_id: &str,
    now: i64,
) -> Result<ApprovalDevice, ApprovalError> {
    let s = st
        .sessions
        .iter()
        .find(|s| s.id == session_id && limits.alive(s, now))
        .ok_or(ApprovalError::NotFound)?;
    if st.passkey(&s.passkey_id).is_none() {
        return Err(ApprovalError::NotFound);
    }
    let d = ApprovalDevice {
        session_id: s.id.clone(),
        passkey_id: s.passkey_id.clone(),
        bound_ms: now,
    };
    book.device = Some(d.clone());
    Ok(d)
}

/// Remove the binding (owner path only). True when there was one.
pub fn clear(_owner: &OwnerPath, book: &mut DeviceBook) -> bool {
    book.device.take().is_some()
}

/// The bound device, if its session is still signed in with the same
/// passkey and inside the session limits at `now`. A binding whose session
/// has ended (signed out, revoked, idle or too old) is as good as none.
pub fn live<'a>(
    book: &'a DeviceBook,
    st: &PortalState,
    limits: SessionLimits,
    now: i64,
) -> Option<&'a ApprovalDevice> {
    book.device.as_ref().filter(|d| {
        st.sessions
            .iter()
            .any(|s| s.id == d.session_id && s.passkey_id == d.passkey_id && limits.alive(s, now))
            && st.passkey(&d.passkey_id).is_some()
    })
}

/// Is `who` the approval device? `Ok` only for the bound session, signed in
/// with the bound passkey, inside the session limits at `now`.
pub fn require(
    book: &DeviceBook,
    st: &PortalState,
    limits: SessionLimits,
    who: &PortalPrincipal,
    now: i64,
) -> Result<(), ApprovalError> {
    match live(book, st, limits, now) {
        Some(d) if d.session_id == who.session_id() && d.passkey_id == who.passkey_id() => Ok(()),
        _ => Err(ApprovalError::NotApprovalDevice),
    }
}

/// `auth/approval_device.json` under the auth dir's lock.
#[derive(Clone, Debug)]
pub struct DeviceStore {
    dir: AuthDir,
}

impl DeviceStore {
    pub fn new(dir: AuthDir) -> DeviceStore {
        DeviceStore { dir }
    }

    pub fn read(&self) -> Result<DeviceBook, StoreError> {
        match self.dir.read_file(FILE)? {
            None => Ok(DeviceBook::default()),
            Some(t) => DeviceBook::from_json(&t).map_err(StoreError::Corrupt),
        }
    }

    /// `f` sees the book as on disk now; a change is saved with the
    /// generation bumped.
    pub fn update<R>(&self, f: impl FnOnce(&mut DeviceBook) -> R) -> Result<R, StoreError> {
        self.dir.update_file(FILE, |cur| {
            let before = match cur {
                None => DeviceBook::default(),
                Some(t) => DeviceBook::from_json(t)?,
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portal_session::model::{Passkey, Session};

    /// A format-1 file as written by the first release. Never edit this
    /// literal; a new format adds a migration and a second fixture.
    const V1_FIXTURE: &str = r#"{
  "format": 1,
  "generation": 2,
  "device": {"session_id": "0a0b0c0d0e0f", "passkey_id": "a1b2c3d4e5f6", "bound_ms": 1000}
}"#;

    fn state() -> PortalState {
        let pk = |id: &str| Passkey {
            id: id.into(),
            credential_id: format!("cred-{id}"),
            alg: "eddsa".into(),
            key: "AQ".into(),
            counter: 0,
            created: 1,
            last_used: None,
            label: "test".into(),
            backup_eligible: true,
        };
        let sess = |id: &str, passkey: &str| Session {
            id: id.into(),
            hash: format!("hash-{id}"),
            passkey_id: passkey.into(),
            created: 1,
            last_seen: 1,
            source: "192.0.2.1".into(),
        };
        PortalState {
            passkeys: vec![pk("a1b2c3d4e5f6"), pk("b1b2c3d4e5f6")],
            sessions: vec![
                sess("0a0b0c0d0e0f", "a1b2c3d4e5f6"),
                sess("1a1b1c1d1e1f", "a1b2c3d4e5f6"),
            ],
            ..PortalState::default()
        }
    }

    #[test]
    fn reads_the_v1_fixture_and_fails_closed_on_anything_else() {
        let b = DeviceBook::from_json(V1_FIXTURE).unwrap();
        assert_eq!(b.device.as_ref().unwrap().session_id, "0a0b0c0d0e0f");
        let again = DeviceBook::from_json(std::str::from_utf8(&b.to_json()).unwrap()).unwrap();
        assert_eq!(again, b);
        let v2 = V1_FIXTURE.replace("\"format\": 1", "\"format\": 2");
        assert!(DeviceBook::from_json(&v2).is_err());
        assert!(DeviceBook::from_json(&V1_FIXTURE.replace("\"format\": 1,", "")).is_err());
        assert!(DeviceBook::from_json("").is_err());
        assert!(DeviceBook::from_json(&V1_FIXTURE[..20]).is_err());
        let extra = V1_FIXTURE.replace("\"bound_ms\": 1000", "\"bound_ms\": 1000, \"x\": 1");
        assert!(DeviceBook::from_json(&extra).is_err());
    }

    /// Sessions die after 100 ms idle or 1000 ms in all (test limits).
    const LIMITS: SessionLimits = SessionLimits {
        idle_ms: 100,
        absolute_ms: Some(1000),
    };

    #[test]
    fn bind_needs_a_live_session_and_only_that_session_passes() {
        let st = state();
        let owner = OwnerPath::from_local_owner_cli();
        let mut b = DeviceBook::default();
        assert_eq!(
            bind(&owner, &mut b, &st, LIMITS, "ffffffffffff", 5),
            Err(ApprovalError::NotFound)
        );
        assert!(b.device.is_none());
        let d = bind(&owner, &mut b, &st, LIMITS, "0a0b0c0d0e0f", 5).unwrap();
        assert_eq!(d.passkey_id, "a1b2c3d4e5f6");
        assert!(live(&b, &st, LIMITS, 5).is_some());
        // the session ends: the binding is as good as none
        let mut gone = st.clone();
        gone.sessions.retain(|s| s.id != "0a0b0c0d0e0f");
        assert!(live(&b, &gone, LIMITS, 5).is_none());
        // its passkey is revoked: the same
        let mut revoked = st.clone();
        revoked.passkeys.retain(|p| p.id != "a1b2c3d4e5f6");
        assert!(live(&b, &revoked, LIMITS, 5).is_none());
        assert!(clear(&owner, &mut b));
        assert!(!clear(&owner, &mut b));
        assert!(live(&b, &st, LIMITS, 5).is_none());
    }

    #[test]
    fn a_stored_session_past_its_limits_is_not_the_device() {
        let st = state();
        let owner = OwnerPath::from_local_owner_cli();
        let who = PortalPrincipal::for_test("0a0b0c0d0e0f", "a1b2c3d4e5f6");
        let mut b = DeviceBook::default();
        // last seen at 1: alive through 101, idle from 102
        bind(&owner, &mut b, &st, LIMITS, "0a0b0c0d0e0f", 101).unwrap();
        assert!(live(&b, &st, LIMITS, 101).is_some());
        assert_eq!(require(&b, &st, LIMITS, &who, 101), Ok(()));
        assert!(live(&b, &st, LIMITS, 102).is_none(), "idle too long");
        assert_eq!(
            require(&b, &st, LIMITS, &who, 102),
            Err(ApprovalError::NotApprovalDevice)
        );
        // an idle session cannot be bound, though it is still stored
        let mut fresh = DeviceBook::default();
        assert_eq!(
            bind(&owner, &mut fresh, &st, LIMITS, "0a0b0c0d0e0f", 102),
            Err(ApprovalError::NotFound)
        );
        assert!(fresh.device.is_none());
        // kept in use, but older than the absolute limit: refused too
        let mut busy = st.clone();
        busy.sessions[0].last_seen = 1000;
        assert!(live(&b, &busy, LIMITS, 1001).is_some());
        assert!(live(&b, &busy, LIMITS, 1002).is_none(), "too old");
        assert_eq!(
            bind(&owner, &mut fresh, &busy, LIMITS, "0a0b0c0d0e0f", 1002),
            Err(ApprovalError::NotFound)
        );
        // no absolute limit: only idle counts
        let idle_only = SessionLimits {
            absolute_ms: None,
            ..LIMITS
        };
        assert!(live(&b, &busy, idle_only, 1002).is_some());
        // the DeviceCheck form asks the same
        let check = DeviceCheck {
            binding: &b,
            portal: &st,
            limits: LIMITS,
        };
        assert_eq!(check.require(&who, 101), Ok(()));
        assert_eq!(
            check.require(&who, 102),
            Err(ApprovalError::NotApprovalDevice)
        );
    }

    #[test]
    fn the_store_round_trips_and_a_damaged_file_fails_closed() {
        // AuthDir::open refuses a parent it does not own (the shared temp dir
        // may belong to root), so the store lives in a private parent of its own
        let root = std::env::temp_dir().join(format!(
            "approval-device-{}-{}",
            std::process::id(),
            line!()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let p = root.join("auth");
        let store = DeviceStore::new(AuthDir::open(&p).unwrap());
        assert_eq!(store.read().unwrap(), DeviceBook::default());
        let st = state();
        store
            .update(|b| {
                bind(
                    &OwnerPath::from_local_owner_cli(),
                    b,
                    &st,
                    LIMITS,
                    "1a1b1c1d1e1f",
                    9,
                )
            })
            .unwrap()
            .unwrap();
        let back = store.read().unwrap();
        assert_eq!(back.generation, 1);
        assert_eq!(back.device.unwrap().session_id, "1a1b1c1d1e1f");
        std::fs::write(p.join(FILE), "{\"format\": 1, \"generation\": 1").unwrap();
        assert!(store.read().is_err(), "truncated");
        assert!(store.update(|_| ()).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}

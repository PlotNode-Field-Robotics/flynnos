//! `auth/portal.json` under the auth dir's lock: read-modify-write from disk,
//! atomic, 0600, `generation` bumped on a change. A damaged file is an error
//! (fail closed), never an empty store.

use super::model::PortalState;
use crate::store::{AuthDir, StoreError};

pub const FILE: &str = "portal.json";

#[derive(Clone, Debug)]
pub struct PortalStore {
    dir: AuthDir,
}

impl PortalStore {
    pub fn new(dir: AuthDir) -> PortalStore {
        PortalStore { dir }
    }

    pub fn read(&self) -> Result<PortalState, StoreError> {
        match self.dir.read_file(FILE)? {
            None => Ok(PortalState::default()),
            Some(t) => PortalState::from_json(&t).map_err(StoreError::Corrupt),
        }
    }

    /// `f` sees the state as on disk now. If it changed anything the new
    /// state is saved (even when `f`'s own result is an error value: try
    /// counts must stick).
    pub fn update<R>(&self, f: impl FnOnce(&mut PortalState) -> R) -> Result<R, StoreError> {
        self.dir.update_file(FILE, |cur| {
            let before = match cur {
                None => PortalState::default(),
                Some(t) => PortalState::from_json(t)?,
            };
            let mut st = before.clone();
            let r = f(&mut st);
            if st == before {
                return Ok((r, None));
            }
            st.generation = before.generation + 1;
            Ok((r, Some(st.to_json())))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmp() -> PathBuf {
        let mut b = [0u8; 8];
        crate::Rng::fill(&crate::OsRng, &mut b);
        let p =
            std::env::temp_dir().join(format!("flynnos-portal-test-{}", crate::secret::hex(&b)));
        std::fs::create_dir_all(&p).unwrap();
        p.join("auth")
    }

    #[test]
    fn empty_update_read_and_fail_closed() {
        let p = tmp();
        let s = PortalStore::new(AuthDir::open(&p).unwrap());
        assert_eq!(s.read().unwrap(), PortalState::default());
        s.update(|st| st.enrol_links.clear()).unwrap();
        assert_eq!(s.read().unwrap().generation, 0, "no change, no write");
        s.update(|st| {
            st.passkeys.push(super::super::model::Passkey {
                id: "a".into(),
                credential_id: "b".into(),
                alg: "eddsa".into(),
                key: "c".into(),
                counter: 0,
                created: 1,
                last_used: None,
                label: "x".into(),
                backup_eligible: false,
            })
        })
        .unwrap();
        let back = s.read().unwrap();
        assert_eq!(back.generation, 1);
        assert_eq!(back.passkeys.len(), 1);
        // damage the file: reads and updates refuse
        std::fs::write(p.join(FILE), "{ not json").unwrap();
        assert!(s.read().is_err());
        assert!(s.update(|_| ()).is_err());
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }
}

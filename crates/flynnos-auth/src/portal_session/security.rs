//! The security page's data and its actions (S-should-1): passkeys, sessions,
//! agent tokens and extension tokens, revoke one, sign out everywhere.
//!
//! The row types hold no secrets at all: ids are short random labels, never a
//! cookie, token or hash. A test serialises a full page and runs the M6
//! scanner over it.

use super::model::PortalState;
use super::principal::PortalPrincipal;
use super::service::{Portal, PortalError};
use crate::engine::revoke_grant;
use crate::state::State;
use flynnos_webauthn::VerifiedAssertion;
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PasskeyRow {
    pub id: String,
    pub label: String,
    pub alg: String,
    pub created: i64,
    pub last_used: Option<i64>,
    pub backup_eligible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SessionRow {
    pub id: String,
    pub passkey_label: String,
    pub created: i64,
    pub last_seen: i64,
    pub source: String,
    /// This is the session asking.
    pub current: bool,
}

/// An agent grant (what the page calls a token).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TokenRow {
    /// The grant id (`flynnosd grants` shows the same one).
    pub id: String,
    pub agent: String,
    pub client_id: String,
    pub label: String,
    pub scopes: Vec<String>,
    pub created: i64,
    pub last_used: i64,
    pub approved_by: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SecurityPage {
    pub passkeys: Vec<PasskeyRow>,
    pub sessions: Vec<SessionRow>,
    pub tokens: Vec<TokenRow>,
    /// The browser extension's live tokens (F-064.5). Filled by the caller,
    /// which reads `auth/ext.json` ([`super::ext::rows`]); empty here.
    pub extensions: Vec<super::ext::ExtTokenRow>,
}

/// Build the page. `current_session` is the asking session's id.
pub fn security_page(portal: &PortalState, grants: &State, current_session: &str) -> SecurityPage {
    let label_of = |id: &str| {
        portal
            .passkey(id)
            .map_or_else(String::new, |p| p.label.clone())
    };
    SecurityPage {
        passkeys: portal
            .passkeys
            .iter()
            .map(|p| PasskeyRow {
                id: p.id.clone(),
                label: p.label.clone(),
                alg: p.alg.clone(),
                created: p.created,
                last_used: p.last_used,
                backup_eligible: p.backup_eligible,
            })
            .collect(),
        sessions: portal
            .sessions
            .iter()
            .map(|s| SessionRow {
                id: s.id.clone(),
                passkey_label: label_of(&s.passkey_id),
                created: s.created,
                last_seen: s.last_seen,
                source: s.source.clone(),
                current: s.id == current_session,
            })
            .collect(),
        tokens: grants
            .grants
            .iter()
            .filter(|g| g.live())
            .map(|g| TokenRow {
                id: g.id.clone(),
                agent: g.agent.clone(),
                client_id: g.client_id.clone(),
                label: g.label.clone(),
                scopes: g.scopes.iter().map(str::to_string).collect(),
                created: g.created,
                last_used: g.last_used,
                approved_by: g.approved_by.clone(),
            })
            .collect(),
        extensions: Vec::new(),
    }
}

/// Remove a passkey and every session it started. Needs a fresh passkey
/// check bound to this session (`Portal::finish_reauth`), which it consumes:
/// a stolen cookie alone cannot delete the owner's passkeys. Refuses the
/// last one (recovery is an owner-minted link, which needs no passkey, but a
/// lone passkey is never removed by one tap).
pub fn revoke_passkey(
    st: &mut PortalState,
    who: &PortalPrincipal,
    proof: VerifiedAssertion,
    id: &str,
    now: i64,
) -> Result<(), PortalError> {
    Portal::check_proof(st, who, &proof, now)?;
    let i = st
        .passkeys
        .iter()
        .position(|p| p.id == id)
        .ok_or(PortalError::NotFound)?;
    if st.passkeys.len() == 1 {
        return Err(PortalError::LastPasskey);
    }
    st.passkeys.remove(i);
    st.sessions.retain(|s| s.passkey_id != id);
    Ok(())
}

pub fn revoke_session(st: &mut PortalState, id: &str) -> bool {
    let n = st.sessions.len();
    st.sessions.retain(|s| s.id != id);
    st.sessions.len() != n
}

/// End one session by its cookie value (sign out on this device).
pub fn sign_out(st: &mut PortalState, cookie_secret: &str) -> bool {
    let h = crate::secret::hash(cookie_secret);
    let n = st.sessions.len();
    st.sessions.retain(|s| s.hash != h);
    st.sessions.len() != n
}

/// Sign out everywhere: every Portal session. Returns how many ended.
/// (Passkeys and agent tokens are untouched.)
pub fn sign_out_everywhere(st: &mut PortalState) -> usize {
    let n = st.sessions.len();
    st.sessions.clear();
    n
}

/// Revoke one agent grant from the page. Needs the same fresh passkey check
/// as `revoke_passkey`, consumed here. `Ok(false)`: no such live grant.
pub fn revoke_token(
    portal: &PortalState,
    grants: &mut State,
    who: &PortalPrincipal,
    proof: VerifiedAssertion,
    id: &str,
    now: i64,
) -> Result<bool, PortalError> {
    Portal::check_proof(portal, who, &proof, now)?;
    Ok(revoke_grant(
        grants,
        id,
        "revoked on the security page",
        now,
    ))
}

//! The browser extension's scoped token (Portal stage 9, F-064.5).
//!
//! The extension never sees a passkey and never holds a long-lived secret:
//!
//! 1. It opens the Portal's authorize page (`launchWebAuthFlow`) with its
//!    extension id, its redirect address, the scopes it wants, a `state` and
//!    a PKCE S256 challenge. The page checks them ([`AuthorizeRequest::check`])
//!    and asks for a passkey (user verification required). The passkey's
//!    challenge is bound to [`AuthorizeRequest::digest`], so the tap approves
//!    exactly that extension, that redirect and those scopes.
//! 2. After the tap the Portal mints a one-time code ([`mint_code`]): single
//!    use, [`EXT_CODE_TTL_MS`], stored only as its SHA-256.
//! 3. The extension trades the code and its PKCE verifier for a token
//!    ([`exchange`]): opaque, `fos_xt_` + 256 random bits, shown once in that
//!    reply, stored only as its SHA-256, alive [`EXT_TOKEN_TTL_MS`]. There is
//!    no refresh token: refreshing is the passkey step again.
//! 4. Every call checks the token ([`check`]): known (so not revoked), not
//!    expired, its extension still registered, the passkey that approved it
//!    still enrolled, and the route's scope among its scopes. Revoking
//!    ([`revoke`], [`revoke_all`]) deletes the hash, so the next call fails.
//!
//! Only extension ids Flynn registered (`[portal] extension_ids`) can ask,
//! and the code only ever goes to `https://<that id>.chromiumapp.org/`, the
//! address Chrome hands to that extension alone.
//!
//! What a token can never do: sign in to the Portal (Portal routes take only
//! the session cookie), act as an agent (agent routes take only `fos_at_`),
//! confirm or edit anything (its three scopes are create-only capture, Codex
//! upload and reads of the digest).
//!
//! The store is its own file (`auth/ext.json`, format 1) so the Portal
//! sign-in file keeps its format.

use super::model::PortalState;
use crate::Rng;
use crate::secret::{self, ct_eq};
use crate::store::{AuthDir, StoreError};
use serde::{Deserialize, Serialize};

pub const FILE: &str = "ext.json";
pub const FORMAT: u32 = 1;

/// A token lives 30 minutes (the owner's decision, 2026-12-10, F-064.5: short
/// enough to be short-lived, long enough for a working session).
pub const EXT_TOKEN_TTL_MS: i64 = 30 * 60 * 1000;
/// A code lives 60 seconds and is single use.
pub const EXT_CODE_TTL_MS: i64 = 60 * 1000;
/// Live tokens kept at most (the oldest go first).
pub const MAX_TOKENS: usize = 16;
/// Codes waiting at most.
pub const MAX_CODES: usize = 8;
/// Registered extension ids, at most.
pub const MAX_EXTENSIONS: usize = 4;
/// The longest `state` accepted.
pub const MAX_STATE: usize = 128;
/// The longest path after the redirect base.
const MAX_REDIRECT_PATH: usize = 64;

const DIGEST_TAG: &str = "flynnos/ext-authorize/1";

/// What a token may do. Nothing here confirms, edits or reads chats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExtScope {
    /// Pins and capture proposals (create only).
    Capture,
    /// File upload into the Codex, as outside data.
    CodexUpload,
    /// The digest, tiles, orient card, brief text and PR ticket status.
    DigestRead,
}

impl ExtScope {
    pub const ALL: [ExtScope; 3] = [
        ExtScope::Capture,
        ExtScope::CodexUpload,
        ExtScope::DigestRead,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ExtScope::Capture => "capture",
            ExtScope::CodexUpload => "codex-upload",
            ExtScope::DigestRead => "digest-read",
        }
    }

    pub fn parse(s: &str) -> Option<ExtScope> {
        ExtScope::ALL.into_iter().find(|x| x.name() == s)
    }
}

/// A space-separated scope list: at least one, every one known (an unknown
/// scope refuses the whole request), duplicates folded, sorted.
pub fn parse_scopes(s: &str) -> Result<Vec<ExtScope>, ExtError> {
    if s.len() > crate::MAX_SCOPE_PARAM {
        return Err(ExtError::BadScope);
    }
    let mut out = Vec::new();
    for w in s.split(' ').filter(|w| !w.is_empty()) {
        out.push(ExtScope::parse(w).ok_or(ExtError::BadScope)?);
    }
    out.sort();
    out.dedup();
    if out.is_empty() {
        return Err(ExtError::BadScope);
    }
    Ok(out)
}

/// The scope list as the token reply spells it.
pub fn scope_string(scopes: &[ExtScope]) -> String {
    scopes
        .iter()
        .map(|s| s.name())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A Chrome extension id: 32 characters `a` to `p`.
pub fn extension_id_ok(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// The only redirect address an extension may name: what
/// `chrome.identity.getRedirectURL()` gives that extension.
pub fn redirect_base(id: &str) -> String {
    format!("https://{id}.chromiumapp.org/")
}

/// The redirect is the extension's own base, optionally with a short plain
/// path (no query, fragment, `..` or anything to reinterpret).
pub fn redirect_ok(id: &str, uri: &str) -> bool {
    let Some(path) = uri.strip_prefix(&redirect_base(id)) else {
        return false;
    };
    path.len() <= MAX_REDIRECT_PATH
        && !path.contains("..")
        && !path.contains("//")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b))
}

/// `state` is echoed back in the redirect: printable, no spaces or URL
/// syntax, 1 to [`MAX_STATE`] characters.
fn state_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_STATE
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtError {
    /// The extension id is not one Flynn registered (or is malformed).
    UnknownClient,
    /// The redirect is not that extension's own address.
    BadRedirect,
    /// No scope, or one that does not exist.
    BadScope,
    /// A malformed `state`, or a challenge method other than S256, or a
    /// malformed challenge.
    BadRequest,
    /// The code is unknown, used, expired, for another extension or
    /// redirect, or the verifier does not match.
    BadGrant,
    /// `grant_type` other than `authorization_code`.
    UnsupportedGrant,
}

impl ExtError {
    /// The OAuth error code (RFC 6749 §4.1.2.1 and §5.2).
    pub fn code(self) -> &'static str {
        match self {
            ExtError::UnknownClient => "unauthorized_client",
            ExtError::BadRedirect | ExtError::BadRequest => "invalid_request",
            ExtError::BadScope => "invalid_scope",
            ExtError::BadGrant => "invalid_grant",
            ExtError::UnsupportedGrant => "unsupported_grant_type",
        }
    }
}

impl std::fmt::Display for ExtError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for ExtError {}

/// A checked authorize request. Only [`AuthorizeRequest::check`] makes one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorizeRequest {
    client_id: String,
    redirect_uri: String,
    scopes: Vec<ExtScope>,
    state: String,
    code_challenge: String,
}

/// The raw fields of an authorize request.
#[derive(Clone, Copy, Debug)]
pub struct AuthorizeParams<'a> {
    pub client_id: &'a str,
    pub redirect_uri: &'a str,
    pub scope: &'a str,
    pub state: &'a str,
    pub code_challenge: &'a str,
    pub code_challenge_method: &'a str,
}

impl AuthorizeRequest {
    /// Check every field against the registered extension ids.
    pub fn check(p: &AuthorizeParams<'_>, registered: &[String]) -> Result<Self, ExtError> {
        if !extension_id_ok(p.client_id) || !registered.iter().any(|r| r == p.client_id) {
            return Err(ExtError::UnknownClient);
        }
        if !redirect_ok(p.client_id, p.redirect_uri) {
            return Err(ExtError::BadRedirect);
        }
        let scopes = parse_scopes(p.scope)?;
        if !state_ok(p.state)
            || p.code_challenge_method != "S256"
            || !secret::challenge_ok(p.code_challenge)
        {
            return Err(ExtError::BadRequest);
        }
        Ok(AuthorizeRequest {
            client_id: p.client_id.to_string(),
            redirect_uri: p.redirect_uri.to_string(),
            scopes,
            state: p.state.to_string(),
            code_challenge: p.code_challenge.to_string(),
        })
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    pub fn scopes(&self) -> &[ExtScope] {
        &self.scopes
    }

    pub fn state(&self) -> &str {
        &self.state
    }

    /// Hex SHA-256 over every field: what the passkey challenge is bound to,
    /// so a tap for one request cannot approve another.
    pub fn digest(&self) -> String {
        let text = format!(
            "{DIGEST_TAG}\0{}\0{}\0{}\0{}\0{}",
            self.client_id,
            self.redirect_uri,
            scope_string(&self.scopes),
            self.state,
            self.code_challenge
        );
        secret::hex(&disc_sha256::sha256(text.as_bytes()))
    }

    /// Where the page sends the browser after the tap.
    pub fn redirect_with_code(&self, code: &str) -> String {
        format!("{}?code={code}&state={}", self.redirect_uri, self.state)
    }
}

// ------------------------------------------------------------- the store

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtCode {
    /// Hex SHA-256 of the code.
    pub hash: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub scopes: Vec<ExtScope>,
    pub code_challenge: String,
    /// The passkey that approved it (its short id).
    pub passkey_id: String,
    pub expires: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtToken {
    /// Short random id for the security page and the log (not the token).
    pub id: String,
    /// Hex SHA-256 of the token.
    pub hash: String,
    pub client_id: String,
    pub scopes: Vec<ExtScope>,
    pub passkey_id: String,
    pub created: i64,
    pub expires: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtState {
    pub format: u32,
    pub generation: u64,
    pub codes: Vec<ExtCode>,
    pub tokens: Vec<ExtToken>,
}

impl Default for ExtState {
    fn default() -> Self {
        ExtState {
            format: FORMAT,
            generation: 0,
            codes: Vec::new(),
            tokens: Vec::new(),
        }
    }
}

impl ExtState {
    pub fn from_json(text: &str) -> Result<ExtState, String> {
        let s: ExtState = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if s.format != FORMAT {
            return Err(format!(
                "extension store format {} is not {FORMAT}",
                s.format
            ));
        }
        Ok(s)
    }

    pub fn to_json(&self) -> Vec<u8> {
        let mut b = serde_json::to_vec_pretty(self).expect("extension state serialises");
        b.push(b'\n');
        b
    }

    fn prune(&mut self, now: i64) {
        self.codes.retain(|c| c.expires >= now);
        self.tokens.retain(|t| t.expires >= now);
    }
}

/// `auth/ext.json` under the auth dir's lock. A damaged file is an error
/// (fail closed: every token is refused), never an empty store.
#[derive(Clone, Debug)]
pub struct ExtStore {
    dir: AuthDir,
}

impl ExtStore {
    pub fn new(dir: AuthDir) -> ExtStore {
        ExtStore { dir }
    }

    pub fn read(&self) -> Result<ExtState, StoreError> {
        match self.dir.read_file(FILE)? {
            None => Ok(ExtState::default()),
            Some(t) => ExtState::from_json(&t).map_err(StoreError::Corrupt),
        }
    }

    /// Like `PortalStore::update`: what `f` changed is saved even when its
    /// own result is an error (a used code must stay used).
    pub fn update<R>(&self, f: impl FnOnce(&mut ExtState) -> R) -> Result<R, StoreError> {
        self.dir.update_file(FILE, |cur| {
            let before = match cur {
                None => ExtState::default(),
                Some(t) => ExtState::from_json(t)?,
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

// ------------------------------------------------------------- the flow

/// Step 2: the passkey tap passed for `req`; mint its one-time code. The
/// code goes to the browser once (in the redirect) and is stored hashed.
pub fn mint_code(
    st: &mut ExtState,
    req: &AuthorizeRequest,
    passkey_id: &str,
    rng: &dyn Rng,
    now: i64,
) -> String {
    st.prune(now);
    while st.codes.len() >= MAX_CODES {
        st.codes.remove(0);
    }
    let code = secret::new_secret(rng, secret::EXT_CODE);
    st.codes.push(ExtCode {
        hash: secret::hash(&code),
        client_id: req.client_id.clone(),
        redirect_uri: req.redirect_uri.clone(),
        scopes: req.scopes.clone(),
        code_challenge: req.code_challenge.clone(),
        passkey_id: passkey_id.to_string(),
        expires: now.saturating_add(EXT_CODE_TTL_MS),
    });
    code
}

/// The token request's fields (`POST /api/ext/v1/token`).
#[derive(Clone, Copy, Debug)]
pub struct TokenRequest<'a> {
    pub grant_type: &'a str,
    pub code: &'a str,
    pub code_verifier: &'a str,
    pub redirect_uri: &'a str,
    pub client_id: &'a str,
}

/// A new token. Holds the value: it goes into the token reply once and
/// nowhere else (Debug hides it).
pub struct Minted {
    pub id: String,
    pub client_id: String,
    pub scopes: Vec<ExtScope>,
    pub expires_in_s: i64,
    value: String,
}

impl Minted {
    /// The token value, for the one reply that carries it.
    pub fn value(&self) -> &str {
        &self.value
    }
}

impl std::fmt::Debug for Minted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Minted")
            .field("id", &self.id)
            .field("client_id", &self.client_id)
            .field("scopes", &self.scopes)
            .field("value", &"<hidden>")
            .finish()
    }
}

/// Step 3: trade a code and its PKCE verifier for a token. The code is used
/// up on the first try, whether or not the rest matches.
pub fn exchange(
    st: &mut ExtState,
    req: &TokenRequest<'_>,
    registered: &[String],
    rng: &dyn Rng,
    now: i64,
) -> Result<Minted, ExtError> {
    if req.grant_type != "authorization_code" {
        return Err(ExtError::UnsupportedGrant);
    }
    if !secret::shaped(req.code, secret::EXT_CODE) {
        return Err(ExtError::BadGrant);
    }
    let h = secret::hash(req.code);
    let i = st
        .codes
        .iter()
        .position(|c| ct_eq(c.hash.as_bytes(), h.as_bytes()))
        .ok_or(ExtError::BadGrant)?;
    let c = st.codes.remove(i);
    if now > c.expires
        || c.client_id != req.client_id
        || c.redirect_uri != req.redirect_uri
        || !registered.contains(&c.client_id)
        || !secret::verifier_ok(req.code_verifier)
        || !ct_eq(
            secret::s256(req.code_verifier).as_bytes(),
            c.code_challenge.as_bytes(),
        )
    {
        return Err(ExtError::BadGrant);
    }
    st.prune(now);
    while st.tokens.len() >= MAX_TOKENS {
        st.tokens.remove(0);
    }
    let value = secret::new_secret(rng, secret::EXT_TOKEN);
    let id = secret::new_id(rng, 6);
    st.tokens.push(ExtToken {
        id: id.clone(),
        hash: secret::hash(&value),
        client_id: c.client_id.clone(),
        scopes: c.scopes.clone(),
        passkey_id: c.passkey_id,
        created: now,
        expires: now.saturating_add(EXT_TOKEN_TTL_MS),
    });
    Ok(Minted {
        id,
        client_id: c.client_id,
        scopes: c.scopes,
        expires_in_s: EXT_TOKEN_TTL_MS / 1000,
        value,
    })
}

/// Who is asking on an extension route. Only [`check`] makes one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtPrincipal {
    token_id: String,
    client_id: String,
    scopes: Vec<ExtScope>,
}

impl ExtPrincipal {
    /// The writer name an extension call is recorded under (RL-54): never
    /// `flynn`, never an agent's.
    pub const WRITER: &'static str = "extension";

    pub fn token_id(&self) -> &str {
        &self.token_id
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn scopes(&self) -> &[ExtScope] {
        &self.scopes
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtRefusal {
    /// Unknown, revoked, its extension no longer registered, or its passkey
    /// removed: 401.
    BadToken,
    /// A real token past its lifetime: 401 (connect again).
    Expired,
    /// The token does not carry the route's scope: 403.
    MissingScope,
}

impl ExtRefusal {
    pub fn code(self) -> &'static str {
        match self {
            ExtRefusal::BadToken => "bad_token",
            ExtRefusal::Expired => "expired",
            ExtRefusal::MissingScope => "missing_scope",
        }
    }
}

/// Step 4, on every extension call: the token (already pulled out of the
/// request by [`super::principal::ext_bearer`]) against the store, and the
/// scope the route needs.
pub fn check(
    st: &ExtState,
    portal: &PortalState,
    registered: &[String],
    token: &str,
    need: ExtScope,
    now: i64,
) -> Result<ExtPrincipal, ExtRefusal> {
    if !secret::shaped(token, secret::EXT_TOKEN) {
        return Err(ExtRefusal::BadToken);
    }
    let h = secret::hash(token);
    let t = st
        .tokens
        .iter()
        .find(|t| ct_eq(t.hash.as_bytes(), h.as_bytes()))
        .ok_or(ExtRefusal::BadToken)?;
    if !registered.contains(&t.client_id) || portal.passkey(&t.passkey_id).is_none() {
        return Err(ExtRefusal::BadToken);
    }
    if now > t.expires {
        return Err(ExtRefusal::Expired);
    }
    if !t.scopes.contains(&need) {
        return Err(ExtRefusal::MissingScope);
    }
    Ok(ExtPrincipal {
        token_id: t.id.clone(),
        client_id: t.client_id.clone(),
        scopes: t.scopes.clone(),
    })
}

/// Revoke one token by its listed id. `false`: no such token.
pub fn revoke(st: &mut ExtState, id: &str) -> bool {
    let n = st.tokens.len();
    st.tokens.retain(|t| t.id != id);
    st.tokens.len() != n
}

/// Revoke every extension token and drop every waiting code. Returns how
/// many tokens ended.
pub fn revoke_all(st: &mut ExtState) -> usize {
    let n = st.tokens.len();
    st.tokens.clear();
    st.codes.clear();
    n
}

/// A security page row: no token, no hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExtTokenRow {
    pub id: String,
    pub client_id: String,
    pub scopes: Vec<String>,
    pub created: i64,
    pub expires: i64,
}

/// The live tokens, newest first.
pub fn rows(st: &ExtState, now: i64) -> Vec<ExtTokenRow> {
    let mut v: Vec<ExtTokenRow> = st
        .tokens
        .iter()
        .filter(|t| t.expires >= now)
        .map(|t| ExtTokenRow {
            id: t.id.clone(),
            client_id: t.client_id.clone(),
            scopes: t.scopes.iter().map(|s| s.name().to_string()).collect(),
            created: t.created,
            expires: t.expires,
        })
        .collect();
    v.sort_by_key(|r| std::cmp::Reverse(r.created));
    v
}

#[cfg(test)]
#[path = "ext_tests.rs"]
mod tests;

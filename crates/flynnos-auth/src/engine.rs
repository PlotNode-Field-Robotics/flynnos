//! The OAuth state machine: every rule of the authorization server and the
//! resource-server token check, over a [`State`] the caller loads and saves
//! (under the store lock, read-modify-write). No I/O: time is `now` (ms),
//! randomness is an [`Rng`], and the PIN check runs between
//! [`Engine::begin_confirm`] and [`Engine::finish_confirm`], outside the lock.

use crate::client::{self, ClientConfig};
use crate::scope::ScopeSet;
use crate::secret::{self, ct_eq};
use crate::state::{Access, Code, Consent, Grant, Refresh, Revoked, Source, State};
use crate::*;

/// The configured server: the client allowlist and our own URLs.
#[derive(Clone, Debug)]
pub struct Engine {
    pub clients: Vec<ClientConfig>,
    /// The issuer, e.g. `https://mcp.example` (no trailing slash). The same
    /// string is `iss` in responses and `issuer` in the metadata.
    pub issuer: String,
    /// The protected resource, `<issuer>/mcp`.
    pub resource: String,
    /// The absolute lifetime of a grant; 0 = none.
    pub grant_max_ms: i64,
}

/// The query of `GET /authorize`.
#[derive(Clone, Debug, Default)]
pub struct AuthorizeParams {
    pub response_type: Option<String>,
    pub client_id: Option<String>,
    pub redirect_uri: Option<String>,
    pub code_challenge: Option<String>,
    pub code_challenge_method: Option<String>,
    pub resource: Option<String>,
    pub scope: Option<String>,
    pub state: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthorizeError {
    /// Show an error page; never redirect (unknown client or redirect URI).
    Page(String),
    /// Redirect back to the client with `error`.
    Redirect {
        url: String,
        error: &'static str,
        description: String,
    },
    /// This source address is blocked or over its hourly limit (429 page).
    SourceBlocked,
}

/// A checked `/authorize` request.
#[derive(Clone, Debug)]
pub struct Checked {
    pub client: ClientConfig,
    pub redirect_uri: String,
    pub challenge: String,
    pub requested: ScopeSet,
    pub oauth_state: Option<String>,
}

/// A consent page just opened: the id goes in the form, the cookie in the
/// browser.
#[derive(Clone, Debug)]
pub struct Opened {
    pub id: String,
    pub display: String,
    pub cookie: String,
    pub created: i64,
}

/// What the consent page shows.
#[derive(Clone, Debug)]
pub struct ConsentView {
    pub id: String,
    pub display: String,
    pub created: i64,
    pub client_id: String,
    pub client_name: String,
    pub redirect_host: String,
    pub requested: ScopeSet,
    pub choices: ScopeSet,
    pub preselect: ScopeSet,
    pub tries_left: u32,
    pub locally_approved: bool,
    pub pin_locked: bool,
}

#[derive(Clone, Debug)]
pub enum Decision {
    Approve {
        pin: String,
        scopes: ScopeSet,
        label: String,
    },
    Deny,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirmed {
    /// Send the browser here (a code, or `error=access_denied`).
    Redirect { url: String, approved: bool },
    /// Show the page again with this message.
    Retry { message: String, wrong_pin: bool },
    /// The PIN is locked; only `flynnosd grants unlock` opens it.
    Locked,
    /// This source address is blocked.
    SourceBlocked,
    /// Unknown, expired or foreign consent request: an error page.
    Gone,
}

/// The first half of a confirm: either an answer now, or "check this PIN"
/// (the try is already counted in the state the caller saves).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Begin {
    Done(Confirmed),
    VerifyPin { scopes: ScopeSet, label: String },
}

/// The form of `POST /token`.
#[derive(Clone, Debug, Default)]
pub struct TokenRequest {
    pub grant_type: Option<String>,
    pub code: Option<String>,
    pub redirect_uri: Option<String>,
    pub code_verifier: Option<String>,
    pub client_id: Option<String>,
    pub refresh_token: Option<String>,
    pub resource: Option<String>,
    pub scope: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenOk {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: i64,
    pub scope: String,
    pub grant_id: String,
    /// `token.issued`, `token.refreshed` or `refresh.grace`.
    pub event: &'static str,
    /// A grant this one replaced (same client and label).
    pub replaced: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenError {
    pub error: &'static str,
    pub description: String,
    /// A grant revoked because of this request (code or refresh reuse).
    pub revoked_grant: Option<String>,
}

fn terr(error: &'static str, description: impl Into<String>) -> TokenError {
    TokenError {
        error,
        description: description.into(),
        revoked_grant: None,
    }
}

/// Who a valid access token belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessOk {
    pub grant_id: String,
    pub client_id: String,
    pub label: String,
    pub agent: String,
    /// Token scopes ∩ the client's current config scopes. May be empty
    /// (then the caller answers 403 `insufficient_scope`).
    pub scopes: ScopeSet,
    pub token_hash: String,
}

/// Percent-encode for a query value (everything but unreserved).
pub fn pct(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

fn add_query(base: &str, pairs: &[(&str, Option<&str>)]) -> String {
    let mut url = base.to_string();
    let mut sep = if base.contains('?') { '&' } else { '?' };
    for (k, v) in pairs {
        if let Some(v) = v {
            url.push(sep);
            url.push_str(k);
            url.push('=');
            url.push_str(&pct(v));
            sep = '&';
        }
    }
    url
}

fn host_of(uri: &str) -> String {
    let rest = uri.split_once("://").map_or(uri, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or("").to_string()
}

fn source_mut<'s>(st: &'s mut State, addr: &str) -> &'s mut Source {
    if let Some(i) = st.sources.iter().position(|s| s.addr == addr) {
        return &mut st.sources[i];
    }
    st.sources.push(Source {
        addr: addr.to_string(),
        ..Default::default()
    });
    st.sources.last_mut().expect("just pushed")
}

fn source_blocked(st: &State, addr: &str) -> bool {
    st.sources.iter().any(|s| s.addr == addr && s.blocked)
}

impl Engine {
    /// `public_url` must be `https://HOST` with no path.
    pub fn new(
        clients: Vec<ClientConfig>,
        public_url: &str,
        grant_max_days: u32,
    ) -> Result<Engine, String> {
        let issuer = public_url.trim_end_matches('/');
        let host = issuer.strip_prefix("https://").unwrap_or("");
        if host.is_empty() || host.contains(['/', '?', '#', '@']) {
            return Err(format!(
                "public_url {public_url:?} must be https://HOST with no path"
            ));
        }
        Self::build(clients, issuer, grant_max_days)
    }

    /// The same, allowing a plain-http loopback issuer: tests only.
    #[doc(hidden)]
    pub fn for_tests(
        clients: Vec<ClientConfig>,
        issuer: &str,
        grant_max_days: u32,
    ) -> Result<Engine, String> {
        Self::build(clients, issuer, grant_max_days)
    }

    fn build(
        clients: Vec<ClientConfig>,
        issuer: &str,
        grant_max_days: u32,
    ) -> Result<Engine, String> {
        client::check_all(&clients)?;
        Ok(Engine {
            resource: format!("{issuer}/mcp"),
            issuer: issuer.to_string(),
            clients,
            grant_max_ms: i64::from(grant_max_days) * DAY_MS,
        })
    }

    pub fn client(&self, id: &str) -> Option<&ClientConfig> {
        client::find(&self.clients, id)
    }

    fn err_redirect(
        &self,
        uri: &str,
        state: Option<&str>,
        error: &'static str,
        description: &str,
    ) -> AuthorizeError {
        AuthorizeError::Redirect {
            url: add_query(
                uri,
                &[
                    ("error", Some(error)),
                    ("error_description", Some(description)),
                    ("state", state),
                    ("iss", Some(&self.issuer)),
                ],
            ),
            error,
            description: description.to_string(),
        }
    }

    /// Check a `/authorize` request (no state needed).
    pub fn check_authorize(&self, p: &AuthorizeParams) -> Result<Checked, AuthorizeError> {
        let Some(cid) = p.client_id.as_deref() else {
            return Err(AuthorizeError::Page("client_id is missing".into()));
        };
        let Some(client) = self.client(cid) else {
            return Err(AuthorizeError::Page(
                "this app is not on FlynnOS's list of allowed clients".into(),
            ));
        };
        let Some(redirect) = p.redirect_uri.as_deref() else {
            return Err(AuthorizeError::Page("redirect_uri is missing".into()));
        };
        if !client.redirect_allowed(redirect) {
            return Err(AuthorizeError::Page(
                "redirect_uri is not allowed for this app".into(),
            ));
        }
        let st = p.state.as_deref();
        if st.is_some_and(|s| s.len() > 1024) {
            return Err(self.err_redirect(redirect, None, "invalid_request", "state is too long"));
        }
        let e = |error, d: &str| Err(self.err_redirect(redirect, st, error, d));
        if p.response_type.as_deref() != Some("code") {
            return e("unsupported_response_type", "response_type must be code");
        }
        if p.code_challenge_method.as_deref() != Some("S256") {
            return e("invalid_request", "code_challenge_method must be S256");
        }
        let Some(challenge) = p
            .code_challenge
            .as_deref()
            .filter(|c| secret::challenge_ok(c))
        else {
            return e("invalid_request", "code_challenge is missing or malformed");
        };
        if p.resource.as_deref() != Some(self.resource.as_str()) {
            return e("invalid_target", "resource must be this server's /mcp URL");
        }
        let requested = match p.scope.as_deref() {
            None => client.preselect.clone(),
            Some(s) => match ScopeSet::parse(s) {
                Ok(x) => x,
                Err(m) => return e("invalid_scope", &m),
            },
        };
        Ok(Checked {
            client: client.clone(),
            redirect_uri: redirect.to_string(),
            challenge: challenge.to_string(),
            requested,
            oauth_state: p.state.clone(),
        })
    }

    /// Drop what has expired; end grants past their idle or absolute limit.
    pub fn prune(&self, st: &mut State, now: i64) {
        st.consents.retain(|c| c.expires > now);
        st.codes.retain(|c| c.expires > now);
        for g in &mut st.grants {
            g.access.retain(|a| a.expires > now);
            if g.live() && (g.refresh.expires <= now || g.ends <= now) {
                g.revoked = Some(Revoked {
                    at: now,
                    reason: "expired".into(),
                });
                g.access.clear();
            }
        }
        st.grants.retain(|g| {
            g.revoked
                .as_ref()
                .is_none_or(|r| now - r.at < REVOKED_KEEP_MS)
        });
        st.sources
            .retain(|s| s.blocked || s.wrong_pins > 0 || now - s.window_start < 60 * 60 * 1000);
    }

    /// Record a consent request for a checked `/authorize` from `source`.
    pub fn open_consent(
        &self,
        st: &mut State,
        c: &Checked,
        source: &str,
        now: i64,
        rng: &dyn Rng,
    ) -> Result<Opened, AuthorizeError> {
        self.prune(st, now);
        if source_blocked(st, source) {
            return Err(AuthorizeError::SourceBlocked);
        }
        let s = source_mut(st, source);
        if now - s.window_start >= 60 * 60 * 1000 || now < s.window_start {
            s.window_start = now;
            s.consents = 0;
        }
        s.consents += 1;
        if s.consents > SOURCE_CONSENTS_PER_HOUR {
            s.blocked = true;
            return Err(AuthorizeError::SourceBlocked);
        }
        if st.consents.len() >= MAX_OPEN_CONSENTS {
            return Err(self.err_redirect(
                &c.redirect_uri,
                c.oauth_state.as_deref(),
                "temporarily_unavailable",
                "too many approvals are waiting; try again in a few minutes",
            ));
        }
        let cookie = secret::new_secret(rng, secret::COOKIE);
        let o = Opened {
            id: secret::new_id(rng, 16),
            display: secret::display_id(rng),
            cookie: cookie.clone(),
            created: now,
        };
        st.consents.push(Consent {
            id: o.id.clone(),
            display: o.display.clone(),
            cookie_hash: secret::hash(&cookie),
            client_id: c.client.client_id.clone(),
            redirect_uri: c.redirect_uri.clone(),
            challenge: c.challenge.clone(),
            oauth_state: c.oauth_state.clone(),
            requested: c.requested.clone(),
            resource: self.resource.clone(),
            created: now,
            expires: now + CONSENT_TTL_MS,
            tries: 0,
            source: source.to_string(),
            local_approval: None,
        });
        Ok(o)
    }

    fn consent_idx(st: &State, id: &str, cookie: &str, now: i64) -> Option<usize> {
        let i = st
            .consents
            .iter()
            .position(|c| c.id == id && c.expires > now)?;
        ct_eq(
            secret::hash(cookie).as_bytes(),
            st.consents[i].cookie_hash.as_bytes(),
        )
        .then_some(i)
    }

    /// What the page for consent `id` shows (the cookie must match).
    pub fn consent_view(
        &self,
        st: &State,
        id: &str,
        cookie: &str,
        now: i64,
    ) -> Option<ConsentView> {
        let c = &st.consents[Self::consent_idx(st, id, cookie, now)?];
        let client = self.client(&c.client_id)?;
        Some(ConsentView {
            id: c.id.clone(),
            display: c.display.clone(),
            created: c.created,
            client_id: client.client_id.clone(),
            client_name: client.name.clone(),
            redirect_host: host_of(&c.redirect_uri),
            requested: c.requested.clone(),
            choices: client.scopes.clone(),
            preselect: client.preselect.clone(),
            tries_left: CONSENT_TRIES.saturating_sub(c.tries),
            locally_approved: c.local_approval.is_some(),
            pin_locked: st.pin_lock.locked,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn issue_code(
        &self,
        st: &mut State,
        idx: usize,
        scopes: ScopeSet,
        label: String,
        by: &str,
        now: i64,
        rng: &dyn Rng,
    ) -> Confirmed {
        let c = st.consents.remove(idx);
        let code = secret::new_secret(rng, secret::CODE);
        st.codes.push(Code {
            hash: secret::hash(&code),
            client_id: c.client_id,
            redirect_uri: c.redirect_uri.clone(),
            challenge: c.challenge,
            resource: c.resource,
            scopes,
            label,
            approved_by: by.to_string(),
            expires: now + CODE_TTL_MS,
            grant_id: None,
        });
        Confirmed::Redirect {
            url: add_query(
                &c.redirect_uri,
                &[
                    ("code", Some(&code)),
                    ("state", c.oauth_state.as_deref()),
                    ("iss", Some(&self.issuer)),
                ],
            ),
            approved: true,
        }
    }

    fn denied(&self, st: &mut State, idx: usize, why: &str) -> Confirmed {
        let c = st.consents.remove(idx);
        Confirmed::Redirect {
            url: add_query(
                &c.redirect_uri,
                &[
                    ("error", Some("access_denied")),
                    ("error_description", Some(why)),
                    ("state", c.oauth_state.as_deref()),
                    ("iss", Some(&self.issuer)),
                ],
            ),
            approved: false,
        }
    }

    /// First half of `POST /authorize/confirm`, under the store lock. When it
    /// answers [`Begin::VerifyPin`] the try is already counted in `st`: save
    /// it, release the lock, run the (single-flight) PIN check, then call
    /// [`Engine::finish_confirm`] under the lock again.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_confirm(
        &self,
        st: &mut State,
        pin_set: bool,
        id: &str,
        cookie: &str,
        decision: &Decision,
        source: &str,
        now: i64,
        rng: &dyn Rng,
    ) -> Begin {
        self.prune(st, now);
        let Some(idx) = Self::consent_idx(st, id, cookie, now) else {
            return Begin::Done(Confirmed::Gone);
        };
        if self.client(&st.consents[idx].client_id).is_none() {
            return Begin::Done(self.denied(st, idx, "this app is no longer allowed"));
        }
        let (scopes, label) = match decision {
            Decision::Deny => return Begin::Done(self.denied(st, idx, "the owner said no")),
            Decision::Approve { scopes, label, .. } => (scopes.clone(), label.clone()),
        };
        if let Some((sc, lb)) = st.consents[idx].local_approval.clone() {
            return Begin::Done(self.issue_code(st, idx, sc, lb, "local", now, rng));
        }
        if source_blocked(st, source) {
            return Begin::Done(Confirmed::SourceBlocked);
        }
        let client = self
            .client(&st.consents[idx].client_id)
            .expect("checked above");
        if scopes.is_empty() || !scopes.is_subset(&client.scopes) {
            return Begin::Done(Confirmed::Retry {
                message: "pick at least one access level this app may have".into(),
                wrong_pin: false,
            });
        }
        if let Err(m) = scopes.check_consistent() {
            return Begin::Done(Confirmed::Retry {
                message: m,
                wrong_pin: false,
            });
        }
        if !client::label_ok(&label) {
            return Begin::Done(Confirmed::Retry {
                message: "the label must be 1 to 16 of a-z, 0-9 and '-'".into(),
                wrong_pin: false,
            });
        }
        if !pin_set {
            return Begin::Done(Confirmed::Retry {
                message: format!(
                    "no owner PIN is set: run `flynnosd grants set-pin` on ARCADE, or approve this request there with `flynnosd grants approve {}`",
                    st.consents[idx].display
                ),
                wrong_pin: false,
            });
        }
        if st.pin_lock.locked || st.pin_lock.failures >= PIN_FAILURES_TO_LOCK {
            st.pin_lock.locked = true;
            return Begin::Done(Confirmed::Locked);
        }
        // count the try before the check, so parallel tries cannot exceed it
        st.pin_lock.failures += 1;
        st.consents[idx].tries += 1;
        Begin::VerifyPin { scopes, label }
    }

    /// Second half, under the store lock again, with the PIN check's result.
    #[allow(clippy::too_many_arguments)]
    pub fn finish_confirm(
        &self,
        st: &mut State,
        id: &str,
        scopes: ScopeSet,
        label: String,
        pin_ok: bool,
        source: &str,
        now: i64,
        rng: &dyn Rng,
    ) -> Confirmed {
        self.prune(st, now);
        let idx = st.consents.iter().position(|c| c.id == id);
        if pin_ok {
            st.pin_lock.failures = 0;
            if let Some(s) = st.sources.iter_mut().find(|s| s.addr == source) {
                s.wrong_pins = 0;
            }
            return match idx {
                Some(i) if self.client(&st.consents[i].client_id).is_some() => {
                    self.issue_code(st, i, scopes, label, "pin", now, rng)
                }
                _ => Confirmed::Gone,
            };
        }
        if st.pin_lock.failures >= PIN_FAILURES_TO_LOCK {
            st.pin_lock.locked = true;
        }
        let s = source_mut(st, source);
        s.wrong_pins += 1;
        if s.wrong_pins >= SOURCE_WRONG_PINS_TO_BLOCK {
            s.blocked = true;
        }
        let blocked = s.blocked;
        let Some(i) = idx else {
            return Confirmed::Gone;
        };
        if st.consents[i].tries >= CONSENT_TRIES || blocked {
            return self.denied(st, i, "too many wrong PINs");
        }
        if st.pin_lock.locked {
            return Confirmed::Locked;
        }
        Confirmed::Retry {
            message: "wrong PIN".into(),
            wrong_pin: true,
        }
    }

    /// Both halves at once (tests, and callers that hold no lock).
    #[allow(clippy::too_many_arguments)]
    pub fn confirm(
        &self,
        st: &mut State,
        pin_hash: Option<&str>,
        id: &str,
        cookie: &str,
        decision: Decision,
        source: &str,
        now: i64,
        rng: &dyn Rng,
        verify: &dyn Fn(&str, &str) -> bool,
    ) -> Confirmed {
        match self.begin_confirm(
            st,
            pin_hash.is_some(),
            id,
            cookie,
            &decision,
            source,
            now,
            rng,
        ) {
            Begin::Done(c) => c,
            Begin::VerifyPin { scopes, label } => {
                let pin = match &decision {
                    Decision::Approve { pin, .. } => pin.as_str(),
                    Decision::Deny => "",
                };
                let ok = verify(pin_hash.unwrap_or(""), pin);
                self.finish_confirm(st, id, scopes, label, ok, source, now, rng)
            }
        }
    }

    /// `flynnosd grants unlock`: unlock the PIN and every blocked source.
    pub fn unlock(&self, st: &mut State) {
        st.pin_lock = Default::default();
        st.sources.clear();
    }

    /// `flynnosd grants approve <display>`: approve a waiting consent request
    /// from the shell. `scopes` defaults to the client's preselect, `label` to
    /// `main`. The code is issued when the page is next submitted.
    pub fn approve_local(
        &self,
        st: &mut State,
        display: &str,
        scopes: Option<ScopeSet>,
        label: Option<String>,
        now: i64,
    ) -> Result<(ScopeSet, String), String> {
        self.prune(st, now);
        let want = display.trim().to_ascii_uppercase();
        let c = st
            .consents
            .iter_mut()
            .find(|c| c.display == want)
            .ok_or_else(|| format!("no waiting request {want} (they expire after 5 minutes)"))?;
        let client =
            client::find(&self.clients, &c.client_id).ok_or("that app is no longer allowed")?;
        let scopes = scopes.unwrap_or_else(|| client.preselect.clone());
        if scopes.is_empty() || !scopes.is_subset(&client.scopes) {
            return Err(format!(
                "{} may have at most: {}",
                client.name, client.scopes
            ));
        }
        scopes.check_consistent()?;
        let label = label.unwrap_or_else(|| DEFAULT_LABEL.to_string());
        if !client::label_ok(&label) {
            return Err("the label must be 1 to 16 of a-z, 0-9 and '-'".into());
        }
        c.local_approval = Some((scopes.clone(), label.clone()));
        Ok((scopes, label))
    }

    /// `POST /token`.
    pub fn token(
        &self,
        st: &mut State,
        r: &TokenRequest,
        now: i64,
        rng: &dyn Rng,
    ) -> Result<TokenOk, TokenError> {
        self.prune(st, now);
        match r.grant_type.as_deref() {
            Some("authorization_code") => self.exchange_code(st, r, now, rng),
            Some("refresh_token") => self.refresh(st, r, now, rng),
            Some(_) => Err(terr(
                "unsupported_grant_type",
                "grant_type must be authorization_code or refresh_token",
            )),
            None => Err(terr("invalid_request", "grant_type is missing")),
        }
    }

    fn new_pair(g: &mut Grant, scopes: &ScopeSet, now: i64, rng: &dyn Rng) -> (String, String) {
        let at = secret::new_secret(rng, secret::ACCESS);
        let rt = secret::new_secret(rng, secret::REFRESH);
        g.refresh.hash = secret::hash(&rt);
        g.refresh.expires = (now + REFRESH_TTL_MS).min(g.ends);
        g.access.push(Access {
            hash: secret::hash(&at),
            expires: (now + ACCESS_TTL_MS).min(g.ends),
            generation: g.refresh.generation,
            scopes: scopes.clone(),
        });
        g.last_used = now;
        (at, rt)
    }

    fn revoke_idx(st: &mut State, i: usize, reason: &str, now: i64) {
        let g = &mut st.grants[i];
        if g.revoked.is_none() {
            g.revoked = Some(Revoked {
                at: now,
                reason: reason.to_string(),
            });
        }
        g.access.clear();
    }

    fn exchange_code(
        &self,
        st: &mut State,
        r: &TokenRequest,
        now: i64,
        rng: &dyn Rng,
    ) -> Result<TokenOk, TokenError> {
        let cid = r
            .client_id
            .as_deref()
            .ok_or_else(|| terr("invalid_request", "client_id is missing"))?;
        let client = self
            .client(cid)
            .cloned()
            .ok_or_else(|| terr("invalid_client", "unknown client"))?;
        let code = r
            .code
            .as_deref()
            .ok_or_else(|| terr("invalid_request", "code is missing"))?;
        let bad = || terr("invalid_grant", "the code is invalid, expired or used");
        if !secret::shaped(code, secret::CODE) {
            return Err(bad());
        }
        let h = secret::hash(code);
        let Some(ci) = st.codes.iter().position(|c| c.hash == h) else {
            return Err(bad());
        };
        if let Some(gid) = st.codes[ci].grant_id.clone() {
            // a used code came back: revoke what it produced
            if let Some(gi) = st.grants.iter().position(|g| g.id == gid) {
                Self::revoke_idx(st, gi, "authorization code reused", now);
            }
            let mut e = bad();
            e.revoked_grant = Some(gid);
            return Err(e);
        }
        let c = st.codes[ci].clone();
        let fail = |st: &mut State, e: TokenError| {
            st.codes.retain(|x| x.hash != h);
            Err(e)
        };
        if c.client_id != cid {
            return fail(st, bad());
        }
        if r.redirect_uri.as_deref() != Some(c.redirect_uri.as_str()) {
            return fail(st, terr("invalid_grant", "redirect_uri does not match"));
        }
        let Some(v) = r
            .code_verifier
            .as_deref()
            .filter(|v| secret::verifier_ok(v))
        else {
            return fail(
                st,
                terr("invalid_grant", "code_verifier is missing or malformed"),
            );
        };
        if !ct_eq(secret::s256(v).as_bytes(), c.challenge.as_bytes()) {
            return fail(st, terr("invalid_grant", "PKCE verification failed"));
        }
        if let Some(res) = r.resource.as_deref()
            && res != c.resource
        {
            return fail(
                st,
                terr(
                    "invalid_target",
                    "resource does not match the authorization",
                ),
            );
        }
        let scopes = c.scopes.intersect(&client.scopes);
        if scopes.is_empty() {
            return fail(
                st,
                terr("invalid_scope", "this app may no longer have these scopes"),
            );
        }
        // one live grant per client and label: this approval replaces it
        let mut replaced = None;
        for i in 0..st.grants.len() {
            if st.grants[i].client_id == cid && st.grants[i].label == c.label && st.grants[i].live()
            {
                replaced = Some(st.grants[i].id.clone());
                Self::revoke_idx(st, i, "replaced by a new approval", now);
            }
        }
        let ends = if self.grant_max_ms > 0 {
            now + self.grant_max_ms
        } else {
            i64::MAX
        };
        let mut g = Grant {
            id: format!("g{}", secret::new_id(rng, 6)),
            client_id: cid.to_string(),
            label: c.label.clone(),
            agent: client::remote_agent(&client.agent, &c.label),
            scopes: c.scopes.clone(),
            resource: c.resource.clone(),
            created: now,
            ends,
            last_used: now,
            approved_by: c.approved_by.clone(),
            refresh: Refresh {
                hash: String::new(),
                expires: 0,
                generation: 0,
                prev_hash: None,
                rotated_at: now,
                grace_used: 0,
                retired: vec![],
            },
            access: vec![],
            revoked: None,
        };
        let (at, rt) = Self::new_pair(&mut g, &scopes, now, rng);
        st.codes[ci].grant_id = Some(g.id.clone());
        let id = g.id.clone();
        st.grants.push(g);
        Ok(TokenOk {
            access_token: at,
            refresh_token: rt,
            expires_in: ACCESS_TTL_MS / 1000,
            scope: scopes.to_string(),
            grant_id: id,
            event: "token.issued",
            replaced,
        })
    }

    fn refresh(
        &self,
        st: &mut State,
        r: &TokenRequest,
        now: i64,
        rng: &dyn Rng,
    ) -> Result<TokenOk, TokenError> {
        let cid = r
            .client_id
            .as_deref()
            .ok_or_else(|| terr("invalid_request", "client_id is missing"))?;
        let rt = r
            .refresh_token
            .as_deref()
            .ok_or_else(|| terr("invalid_request", "refresh_token is missing"))?;
        let dead = || {
            terr(
                "invalid_grant",
                "the refresh token is invalid, expired or revoked; connect again",
            )
        };
        let Some(client) = self.client(cid).cloned() else {
            return Err(terr("invalid_client", "unknown or disabled client"));
        };
        if !secret::shaped(rt, secret::REFRESH) {
            return Err(dead());
        }
        let h = secret::hash(rt);
        let found = st.grants.iter().position(|g| {
            g.refresh.hash == h
                || g.refresh.prev_hash.as_deref() == Some(h.as_str())
                || g.refresh.retired.contains(&h)
        });
        let Some(gi) = found else {
            return Err(dead());
        };
        // every check below runs for a normal refresh and a grace reuse alike
        let g = &st.grants[gi];
        if g.client_id != cid || !g.live() || g.refresh.expires <= now || g.ends <= now {
            return Err(dead());
        }
        if let Some(res) = r.resource.as_deref()
            && res != g.resource
        {
            return Err(terr("invalid_target", "resource does not match the grant"));
        }
        let allowed = g.scopes.intersect(&client.scopes);
        let scopes = match r.scope.as_deref() {
            None => allowed,
            Some(s) => {
                let x = ScopeSet::parse(s).map_err(|m| terr("invalid_scope", m))?;
                if !x.is_subset(&allowed) {
                    return Err(terr("invalid_scope", "scope may only narrow the grant"));
                }
                x
            }
        };
        if scopes.is_empty() {
            return Err(terr("invalid_scope", "no scope this app may still have"));
        }
        let g = &mut st.grants[gi];
        let since = now - g.refresh.rotated_at;
        let event;
        if g.refresh.hash == h {
            // a normal rotation
            let old = std::mem::take(&mut g.refresh.hash);
            if let Some(p) = g.refresh.prev_hash.take() {
                g.refresh.retired.push(p);
                let n = g.refresh.retired.len();
                if n > RETIRED_KEEP {
                    g.refresh.retired.drain(..n - RETIRED_KEEP);
                }
            }
            g.refresh.prev_hash = Some(old);
            g.refresh.rotated_at = now;
            g.refresh.grace_used = 0;
            g.refresh.generation += 1;
            event = "token.refreshed";
        } else if g.refresh.prev_hash.as_deref() == Some(h.as_str())
            && (0..=REFRESH_GRACE_MS).contains(&since)
            && g.refresh.grace_used < REFRESH_GRACE_REUSES
        {
            // a retry after a lost response: replace the pair issued last
            let last = g.refresh.generation;
            g.access.retain(|a| a.generation != last);
            g.refresh.grace_used += 1;
            g.refresh.generation += 1;
            event = "refresh.grace";
        } else {
            let id = g.id.clone();
            Self::revoke_idx(st, gi, "refresh token reused", now);
            let mut e = dead();
            e.revoked_grant = Some(id);
            return Err(e);
        }
        let (at, rt) = Self::new_pair(g, &scopes, now, rng);
        Ok(TokenOk {
            access_token: at,
            refresh_token: rt,
            expires_in: ACCESS_TTL_MS / 1000,
            scope: scopes.to_string(),
            grant_id: g.id.clone(),
            event,
            replaced: None,
        })
    }

    /// RFC 7009: revoke an access token (just that token) or a refresh token
    /// (the whole grant). Returns the grant touched, if any. Unknown tokens
    /// are not an error.
    pub fn revoke_token(&self, st: &mut State, token: &str, now: i64) -> Option<String> {
        let h = secret::hash(token);
        if secret::shaped(token, secret::ACCESS) {
            for g in &mut st.grants {
                let n = g.access.len();
                g.access.retain(|a| a.hash != h);
                if g.access.len() != n {
                    return Some(g.id.clone());
                }
            }
        } else if secret::shaped(token, secret::REFRESH) {
            let i = st.grants.iter().position(|g| {
                g.refresh.hash == h || g.refresh.prev_hash.as_deref() == Some(h.as_str())
            })?;
            Self::revoke_idx(st, i, "revoked by the client", now);
            return Some(st.grants[i].id.clone());
        }
        None
    }

    /// `flynnosd grants revoke <id>`.
    pub fn revoke_grant(&self, st: &mut State, id: &str, reason: &str, now: i64) -> bool {
        match st.grants.iter().position(|g| g.id == id && g.live()) {
            Some(i) => {
                Self::revoke_idx(st, i, reason, now);
                true
            }
            None => false,
        }
    }

    /// Who an access token belongs to, if it is live, for this resource, and
    /// its client is still enabled. Scopes are the effective scopes.
    pub fn check_access(&self, st: &State, token: &str, now: i64) -> Option<AccessOk> {
        if !secret::shaped(token, secret::ACCESS) {
            return None;
        }
        let h = secret::hash(token);
        for g in &st.grants {
            let Some(a) = g.access.iter().find(|a| a.hash == h) else {
                continue;
            };
            if !g.live() || g.resource != self.resource || a.expires <= now || g.ends <= now {
                return None;
            }
            let client = self.client(&g.client_id)?;
            return Some(AccessOk {
                grant_id: g.id.clone(),
                client_id: g.client_id.clone(),
                label: g.label.clone(),
                agent: g.agent.clone(),
                scopes: a.scopes.intersect(&client.scopes),
                token_hash: h,
            });
        }
        None
    }
}

#[cfg(test)]
pub(crate) mod tests;

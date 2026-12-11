//! Who is asking, and which door they may use (M5, F-007).
//!
//! Two kinds of credential, two kinds of route, no crossing:
//!
//! - A Portal route takes only the `__Host-session` cookie. Any
//!   `Authorization` header there is refused, even next to a good cookie, and
//!   so is an agent token placed in the cookie.
//! - An agent route takes only `Authorization: Bearer fos_at_...`. Any
//!   `__Host-session` cookie there is refused, even next to a good token, and
//!   so is a Portal session secret sent as a bearer token.
//!
//! The server decides the writer from the credential alone. A name the
//! caller reports about itself (a helper name, a header) is kept in
//! [`Stamp::self_reported`] and never becomes the writer. The name `flynn` is
//! reserved for Portal sessions (RL-54): an agent cannot be created with it.

use super::{COOKIE_NAME, PORTAL_SESSION};
use crate::secret;

/// The name Portal writes carry.
pub const FLYNN: &str = "flynn";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Human,
    Agent,
}

/// A checked Portal session. Only [`super::Portal::authenticate`] makes one
/// (the fields are private, so nobody can build or edit one elsewhere).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortalPrincipal {
    session_id: String,
    passkey_id: String,
}

impl PortalPrincipal {
    pub(super) fn new(session_id: String, passkey_id: String) -> PortalPrincipal {
        PortalPrincipal {
            session_id,
            passkey_id,
        }
    }

    /// Test hook for this crate's unit tests (never in a build).
    #[cfg(test)]
    pub(crate) fn for_test(session_id: &str, passkey_id: &str) -> PortalPrincipal {
        PortalPrincipal::new(session_id.into(), passkey_id.into())
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn passkey_id(&self) -> &str {
        &self.passkey_id
    }
}

/// A checked agent token's owner. Made by whoever validated the token
/// (the grant engine); the name is the grant's agent name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentPrincipal {
    name: String,
}

impl AgentPrincipal {
    /// `None` unless `name` passes the same check as a client's agent name
    /// (1 to 48 ASCII letters, digits, `.`, `_`, `-`: no spaces, no zero-width
    /// or look-alike characters) and is not the reserved `flynn`.
    pub fn new(name: &str) -> Option<AgentPrincipal> {
        if !crate::client::name_ok(name) || name.eq_ignore_ascii_case(FLYNN) {
            return None;
        }
        Some(AgentPrincipal {
            name: name.to_string(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Principal {
    Portal(PortalPrincipal),
    Agent(AgentPrincipal),
}

impl Principal {
    pub fn role(&self) -> Role {
        match self {
            Principal::Portal(_) => Role::Human,
            Principal::Agent(_) => Role::Agent,
        }
    }

    /// The name a write is recorded under.
    pub fn writer_name(&self) -> &str {
        match self {
            Principal::Portal(_) => FLYNN,
            Principal::Agent(a) => a.name(),
        }
    }
}

/// The authenticated principal, kept apart from anything the caller says
/// about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    principal: Principal,
    self_reported: Option<String>,
}

impl Stamp {
    pub fn new(principal: Principal, self_reported: Option<&str>) -> Stamp {
        Stamp {
            principal,
            self_reported: self_reported.map(str::to_string),
        }
    }

    pub fn principal(&self) -> &Principal {
        &self.principal
    }

    /// What the caller called itself. Informational only.
    pub fn self_reported(&self) -> Option<&str> {
        self.self_reported.as_deref()
    }

    /// Always comes from the principal, never from `self_reported`.
    pub fn writer_name(&self) -> &str {
        self.principal.writer_name()
    }

    pub fn role(&self) -> Role {
        self.principal.role()
    }
}

/// The two request headers that carry credentials.
#[derive(Clone, Copy, Debug, Default)]
pub struct RequestCreds<'a> {
    /// The raw `Cookie` header, if any.
    pub cookie: Option<&'a str>,
    /// The raw `Authorization` header, if any.
    pub authorization: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteRefusal {
    /// A Portal route was sent an agent credential.
    AgentCredentialOnPortalRoute,
    /// An agent route was sent a Portal credential.
    PortalCredentialOnAgentRoute,
    NoCredential,
    /// Present but malformed, unknown, or repeated.
    BadCredential,
    /// A real session that has been idle too long.
    Expired,
}

impl RouteRefusal {
    pub fn code(self) -> &'static str {
        match self {
            RouteRefusal::AgentCredentialOnPortalRoute => "agent_credential_on_portal_route",
            RouteRefusal::PortalCredentialOnAgentRoute => "portal_credential_on_agent_route",
            RouteRefusal::NoCredential => "no_credential",
            RouteRefusal::BadCredential => "bad_credential",
            RouteRefusal::Expired => "expired",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum CookieLookup<'a> {
    Absent,
    One(&'a str),
    /// The name appears more than once: refused (a tossed cookie).
    Many,
}

/// Find `__Host-session` in a `Cookie` header. Exact name match only.
pub fn find_cookie(header: &str) -> CookieLookup<'_> {
    let mut found = None;
    for part in header.split(';') {
        if let Some((name, value)) = part.trim().split_once('=')
            && name == COOKIE_NAME
        {
            if found.is_some() {
                return CookieLookup::Many;
            }
            found = Some(value);
        }
    }
    found.map_or(CookieLookup::Absent, CookieLookup::One)
}

/// Does the header carry the Portal cookie in any form (even malformed)?
fn mentions_portal_cookie(header: &str) -> bool {
    header
        .split(';')
        .any(|p| p.trim().split('=').next().is_some_and(|n| n == COOKIE_NAME))
}

fn is_agent_secret(s: &str) -> bool {
    [
        secret::ACCESS,
        secret::REFRESH,
        secret::CODE,
        secret::COOKIE,
        secret::EXT_TOKEN,
        secret::EXT_CODE,
    ]
    .iter()
    .any(|p| s.starts_with(p))
}

/// Step 1 of a Portal route: pull the session cookie value out of the request
/// or say why not. Verifying the session is [`super::Portal::authenticate`].
pub fn portal_cookie<'a>(creds: &RequestCreds<'a>) -> Result<&'a str, RouteRefusal> {
    if creds.authorization.is_some() {
        return Err(RouteRefusal::AgentCredentialOnPortalRoute);
    }
    let value = match creds.cookie.map(find_cookie) {
        None | Some(CookieLookup::Absent) => return Err(RouteRefusal::NoCredential),
        Some(CookieLookup::Many) => return Err(RouteRefusal::BadCredential),
        Some(CookieLookup::One(v)) => v,
    };
    if is_agent_secret(value) {
        return Err(RouteRefusal::AgentCredentialOnPortalRoute);
    }
    if !secret::shaped(value, PORTAL_SESSION) {
        return Err(RouteRefusal::BadCredential);
    }
    Ok(value)
}

/// An agent route: the bearer token to hand to the grant engine, or a refusal.
pub fn agent_bearer<'a>(creds: &RequestCreds<'a>) -> Result<&'a str, RouteRefusal> {
    if creds.cookie.is_some_and(mentions_portal_cookie) {
        return Err(RouteRefusal::PortalCredentialOnAgentRoute);
    }
    let h = creds.authorization.ok_or(RouteRefusal::NoCredential)?;
    let token = h
        .strip_prefix("Bearer ")
        .or_else(|| h.strip_prefix("bearer "))
        .ok_or(RouteRefusal::BadCredential)?
        .trim();
    if secret::shaped(token, PORTAL_SESSION) {
        return Err(RouteRefusal::PortalCredentialOnAgentRoute);
    }
    if !secret::shaped(token, secret::ACCESS) {
        return Err(RouteRefusal::BadCredential);
    }
    Ok(token)
}

/// An extension route (F-064.5): the `fos_xt_` bearer token, or a refusal.
/// A Portal cookie (any form) is refused, even beside a good token, and so
/// is a session secret or an agent token sent as the bearer: each door takes
/// its own credential only.
pub fn ext_bearer<'a>(creds: &RequestCreds<'a>) -> Result<&'a str, RouteRefusal> {
    if creds.cookie.is_some_and(mentions_portal_cookie) {
        return Err(RouteRefusal::PortalCredentialOnAgentRoute);
    }
    let h = creds.authorization.ok_or(RouteRefusal::NoCredential)?;
    let token = h
        .strip_prefix("Bearer ")
        .or_else(|| h.strip_prefix("bearer "))
        .ok_or(RouteRefusal::BadCredential)?
        .trim();
    if secret::shaped(token, PORTAL_SESSION) {
        return Err(RouteRefusal::PortalCredentialOnAgentRoute);
    }
    if !secret::shaped(token, secret::EXT_TOKEN) {
        return Err(RouteRefusal::BadCredential);
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session_value() -> String {
        format!("{PORTAL_SESSION}{}", "A".repeat(43))
    }
    fn token_value() -> String {
        format!("{}{}", secret::ACCESS, "B".repeat(43))
    }

    #[test]
    fn cookie_lookup() {
        assert_eq!(find_cookie("a=b"), CookieLookup::Absent);
        assert_eq!(
            find_cookie("a=b; __Host-session=xyz; c=d"),
            CookieLookup::One("xyz")
        );
        assert_eq!(
            find_cookie("__Host-session=1; __Host-session=2"),
            CookieLookup::Many
        );
        assert_eq!(
            find_cookie("x__Host-session=1; session=2"),
            CookieLookup::Absent,
            "exact name only"
        );
    }

    #[test]
    fn portal_route_takes_only_the_cookie() {
        let c = format!("__Host-session={}", session_value());
        let ok = RequestCreds {
            cookie: Some(&c),
            authorization: None,
        };
        assert_eq!(portal_cookie(&ok).unwrap(), session_value());

        let bearer = format!("Bearer {}", token_value());
        let both = RequestCreds {
            cookie: Some(&c),
            authorization: Some(&bearer),
        };
        assert_eq!(
            portal_cookie(&both),
            Err(RouteRefusal::AgentCredentialOnPortalRoute),
            "a token beside a good cookie is still refused"
        );
        let only_token = RequestCreds {
            cookie: None,
            authorization: Some(&bearer),
        };
        assert_eq!(
            portal_cookie(&only_token),
            Err(RouteRefusal::AgentCredentialOnPortalRoute)
        );
        let smuggled = format!("__Host-session={}", token_value());
        let in_cookie = RequestCreds {
            cookie: Some(&smuggled),
            authorization: None,
        };
        assert_eq!(
            portal_cookie(&in_cookie),
            Err(RouteRefusal::AgentCredentialOnPortalRoute)
        );
        assert_eq!(
            portal_cookie(&RequestCreds::default()),
            Err(RouteRefusal::NoCredential)
        );
        let junk = RequestCreds {
            cookie: Some("__Host-session=short"),
            authorization: None,
        };
        assert_eq!(portal_cookie(&junk), Err(RouteRefusal::BadCredential));
    }

    #[test]
    fn agent_route_takes_only_the_bearer() {
        let bearer = format!("Bearer {}", token_value());
        let ok = RequestCreds {
            cookie: None,
            authorization: Some(&bearer),
        };
        assert_eq!(agent_bearer(&ok).unwrap(), token_value());

        let c = format!("__Host-session={}", session_value());
        let both = RequestCreds {
            cookie: Some(&c),
            authorization: Some(&bearer),
        };
        assert_eq!(
            agent_bearer(&both),
            Err(RouteRefusal::PortalCredentialOnAgentRoute),
            "a Portal cookie beside a good token is still refused"
        );
        let cookie_only = RequestCreds {
            cookie: Some(&c),
            authorization: None,
        };
        assert_eq!(
            agent_bearer(&cookie_only),
            Err(RouteRefusal::PortalCredentialOnAgentRoute)
        );
        let junk_cookie = RequestCreds {
            cookie: Some("__Host-session=junk"),
            authorization: Some(&bearer),
        };
        assert_eq!(
            agent_bearer(&junk_cookie),
            Err(RouteRefusal::PortalCredentialOnAgentRoute),
            "even a malformed Portal cookie"
        );
        let as_bearer = format!("Bearer {}", session_value());
        let session_as_token = RequestCreds {
            cookie: None,
            authorization: Some(&as_bearer),
        };
        assert_eq!(
            agent_bearer(&session_as_token),
            Err(RouteRefusal::PortalCredentialOnAgentRoute)
        );
        let other_cookie = RequestCreds {
            cookie: Some("theme=dark"),
            authorization: Some(&bearer),
        };
        assert!(
            agent_bearer(&other_cookie).is_ok(),
            "other cookies are fine"
        );
        assert_eq!(
            agent_bearer(&RequestCreds::default()),
            Err(RouteRefusal::NoCredential)
        );
        let basic = RequestCreds {
            cookie: None,
            authorization: Some("Basic Zm9v"),
        };
        assert_eq!(agent_bearer(&basic), Err(RouteRefusal::BadCredential));
    }

    #[test]
    fn the_server_decides_the_writer() {
        let agent = AgentPrincipal::new("remote-claude.work").unwrap();
        let s = Stamp::new(Principal::Agent(agent), Some("flynn"));
        assert_eq!(s.writer_name(), "remote-claude.work");
        assert_eq!(s.self_reported(), Some("flynn"));
        assert_eq!(s.role(), Role::Agent);

        let p = Principal::Portal(PortalPrincipal::new("s".into(), "p".into()));
        let s = Stamp::new(p, Some("someone-else"));
        assert_eq!(s.writer_name(), "flynn");
        assert_eq!(s.role(), Role::Human);
    }

    #[test]
    fn flynn_is_reserved() {
        assert!(AgentPrincipal::new("flynn").is_none());
        assert!(AgentPrincipal::new(" Flynn ").is_none());
        assert!(AgentPrincipal::new("fl\u{200b}ynn").is_none(), "zero-width");
        assert!(AgentPrincipal::new("flynn\u{200b}").is_none());
        assert!(AgentPrincipal::new("f\u{0430}ke").is_none(), "look-alike");
        assert!(AgentPrincipal::new(&"a".repeat(49)).is_none());
        assert!(AgentPrincipal::new("").is_none());
        assert!(AgentPrincipal::new("code").is_some());
    }

    fn ext_value() -> String {
        format!("{}{}", secret::EXT_TOKEN, "C".repeat(43))
    }

    #[test]
    fn an_extension_token_opens_only_the_extension_door() {
        let bearer = format!("Bearer {}", ext_value());
        let as_bearer = RequestCreds {
            cookie: None,
            authorization: Some(&bearer),
        };
        assert_eq!(ext_bearer(&as_bearer).unwrap(), ext_value());
        // not an agent token
        assert_eq!(
            agent_bearer(&as_bearer),
            Err(RouteRefusal::BadCredential),
            "an extension token is not an agent token"
        );
        // not a session: as a bearer on a Portal route, or in the cookie
        assert_eq!(
            portal_cookie(&as_bearer),
            Err(RouteRefusal::AgentCredentialOnPortalRoute)
        );
        let smuggled = format!("__Host-session={}", ext_value());
        let in_cookie = RequestCreds {
            cookie: Some(&smuggled),
            authorization: None,
        };
        assert_eq!(
            portal_cookie(&in_cookie),
            Err(RouteRefusal::AgentCredentialOnPortalRoute)
        );
        let code = format!("__Host-session={}{}", secret::EXT_CODE, "D".repeat(43));
        assert_eq!(
            portal_cookie(&RequestCreds {
                cookie: Some(&code),
                authorization: None,
            }),
            Err(RouteRefusal::AgentCredentialOnPortalRoute)
        );
    }

    #[test]
    fn the_extension_door_takes_nothing_else() {
        let agent = format!("Bearer {}", token_value());
        assert_eq!(
            ext_bearer(&RequestCreds {
                cookie: None,
                authorization: Some(&agent),
            }),
            Err(RouteRefusal::BadCredential),
            "an agent token is not an extension token"
        );
        let session = format!("Bearer {}", session_value());
        assert_eq!(
            ext_bearer(&RequestCreds {
                cookie: None,
                authorization: Some(&session),
            }),
            Err(RouteRefusal::PortalCredentialOnAgentRoute)
        );
        let good = format!("Bearer {}", ext_value());
        let c = format!("__Host-session={}", session_value());
        assert_eq!(
            ext_bearer(&RequestCreds {
                cookie: Some(&c),
                authorization: Some(&good),
            }),
            Err(RouteRefusal::PortalCredentialOnAgentRoute),
            "a Portal cookie beside a good token is still refused"
        );
        assert_eq!(
            ext_bearer(&RequestCreds::default()),
            Err(RouteRefusal::NoCredential)
        );
        assert_eq!(
            ext_bearer(&RequestCreds {
                cookie: None,
                authorization: Some("Bearer fos_xt_short"),
            }),
            Err(RouteRefusal::BadCredential)
        );
        assert!(
            ext_bearer(&RequestCreds {
                cookie: Some("theme=dark"),
                authorization: Some(&good),
            })
            .is_ok()
        );
    }
}

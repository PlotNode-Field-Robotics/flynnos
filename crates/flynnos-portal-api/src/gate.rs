//! The gate: who is asking on a Portal route (RL-57).
//!
//! A route that needs a person asks the [`Gate`]. The gate that runs in the
//! daemon is [`crate::PortalAuth`]: it accepts only a valid `__Host-session`
//! cookie and answers with a [`PortalPrincipal`]. An agent bearer token is
//! refused on every Portal route (the route guards live in
//! `flynnos_auth::portal_session`; the gate calls them). [`DenyAll`] is the
//! gate when no sign-in is configured: nobody gets in.

use crate::routes::reply;
use axum::response::Response;
use flynnos_auth::portal_session::{PortalPrincipal, RouteRefusal};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use serde_json::json;

/// A request that passed the gate.
pub struct Access {
    /// Who is asking. Only the sign-in code can make one.
    pub principal: PortalPrincipal,
    /// A `Set-Cookie` value that renews the session cookie, set when the
    /// session was last renewed a while ago. Put it on the response.
    pub set_cookie: Option<String>,
    /// The session cookie's value (sign out needs it). Never logged.
    pub(crate) cookie: String,
}

impl std::fmt::Debug for Access {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Access")
            .field("principal", &self.principal)
            .field("cookie", &"<hidden>")
            .finish()
    }
}

/// Why a request did not pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denied {
    /// No valid session: 401 whatever the reason, so the answer teaches
    /// nothing. The refusal is kept for the log and for one case where
    /// naming it helps a confused client (an agent token on a Portal route).
    SignIn(RouteRefusal),
    /// The session store cannot be read. Fail closed: 503.
    Unavailable,
}

impl Denied {
    pub(crate) fn into_response(self) -> Response {
        match self {
            Denied::SignIn(RouteRefusal::AgentCredentialOnPortalRoute) => reply(
                StatusCode::UNAUTHORIZED,
                json!({
                    "error": "sign_in_required",
                    "reason": RouteRefusal::AgentCredentialOnPortalRoute.code(),
                }),
            ),
            Denied::SignIn(_) => reply(
                StatusCode::UNAUTHORIZED,
                json!({"error": "sign_in_required"}),
            ),
            Denied::Unavailable => reply(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({"error": "auth_unavailable"}),
            ),
        }
    }
}

/// Decides whether a request is from a signed-in person.
pub trait Gate: Send + Sync + 'static {
    fn check(&self, headers: &HeaderMap) -> Result<Access, Denied>;
}

/// Nobody is signed in and nobody can: every gated route answers 401. The
/// gate when `[portal] hosts` names no sign-in host.
pub struct DenyAll;

impl Gate for DenyAll {
    fn check(&self, _headers: &HeaderMap) -> Result<Access, Denied> {
        Err(Denied::SignIn(RouteRefusal::NoCredential))
    }
}

/// Add the renewing cookie to a response, if the gate asked for one.
pub(crate) fn with_cookie(mut r: Response, a: &Access) -> Response {
    if let Some(c) = a.set_cookie.as_deref()
        && let Ok(v) = HeaderValue::from_str(c)
    {
        r.headers_mut().append(header::SET_COOKIE, v);
    }
    r
}

//! [`PrincipalSource`]: who is writing.

use mws_engine::principal::{Assurance, Principal};
use mws_mcp::{PRINCIPAL_META_KEY, PrincipalSource};
use serde_json::{Map, Value};

const MAX_LEN: usize = 128;

/// Agent: the request's `_meta["io.mws/principal"]`, else `default_agent`.
/// Session: the same `_meta`, else the transport's connection id (for HTTP,
/// the MCP session header the server hands in as `connection`), else
/// `default_session`. With no agent or no session the request is refused
/// (`None`). The assurance
/// is always `self_asserted`: nothing here authenticates the caller.
#[derive(Debug, Clone, Default)]
pub struct ConfigPrincipals {
    /// The agent name when a request does not state one (for example a
    /// per-install setting).
    pub default_agent: Option<String>,
    /// The session label when neither the request nor the transport gives one.
    pub default_session: Option<String>,
}

fn clean(s: Option<&str>) -> Option<String> {
    s.filter(|s| !s.is_empty() && s.len() <= MAX_LEN)
        .map(str::to_owned)
}

impl PrincipalSource for ConfigPrincipals {
    fn principal(&self, connection: Option<&str>, meta: &Map<String, Value>) -> Option<Principal> {
        let stated = meta.get(PRINCIPAL_META_KEY).and_then(Value::as_object);
        let field = |k: &str| clean(stated.and_then(|o| o.get(k)).and_then(Value::as_str));
        let agent = field("agent").or_else(|| clean(self.default_agent.as_deref()))?;
        let session = field("session")
            .or_else(|| clean(connection))
            .or_else(|| clean(self.default_session.as_deref()))?;
        Some(Principal {
            agent,
            session,
            assurance: Assurance::SelfAsserted,
        })
    }
}

//! The client allowlist: one entry per app (Claude, Claude Code, later Grok),
//! pinned in the config file and never fetched. DCR is off, so a client not
//! listed here (or listed but not `enabled`) gets nothing.

use crate::scope::{self, ScopeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientConfig {
    /// The exact CIMD URL the client presents as `client_id`.
    pub client_id: String,
    /// Shown on the consent page and in `grants list`.
    pub name: String,
    /// The agent name every call under this client's grant writes as.
    pub agent: String,
    /// Exact redirect URIs. A loopback `http://localhost/...` or
    /// `http://127.0.0.1/...` entry matches any port (RFC 8252 §7.3).
    pub redirect_uris: Vec<String>,
    /// The most this client can ever be granted.
    pub scopes: ScopeSet,
    /// Ticked on the consent page.
    pub preselect: ScopeSet,
    pub enabled: bool,
}

/// An agent or session name: 1 to 48 of letters, digits, `.`, `_`, `-`.
pub fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// A grant label: 1 to 16 of `a-z`, `0-9`, `-`, not starting with `-`.
pub fn label_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 16
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The longest client `agent`: `remote-` + agent + `-` + a 16-char label
/// still fits in 48.
pub const MAX_CLIENT_AGENT: usize = 48 - crate::REMOTE_PREFIX.len() - 1 - 16;

/// The agent name a grant writes as: `remote-<agent>` for the default label,
/// else `remote-<agent>.<label>`. Client agents and labels never contain
/// `.`, so two (agent, label) pairs never give the same name.
pub fn remote_agent(agent: &str, label: &str) -> String {
    if label == crate::DEFAULT_LABEL {
        format!("{}{agent}", crate::REMOTE_PREFIX)
    } else {
        format!("{}{agent}.{label}", crate::REMOTE_PREFIX)
    }
}

/// The name the owner's own writes carry when they come through a trusted app
/// (`flynnos-mcp --human flynn`). Reserved: no agent, local or remote, may
/// use it, in any case.
pub const HUMAN_NAME: &str = "flynn";

/// Is this the reserved name of the owner as a person?
pub fn is_human_name(s: &str) -> bool {
    s.eq_ignore_ascii_case(HUMAN_NAME)
}

/// Is this a reserved remote agent name (refused for local clients)?
pub fn is_remote_name(s: &str) -> bool {
    // any case, and the look-alike separators `_` and `.`
    let l = s.to_ascii_lowercase();
    ["remote-", "remote_", "remote."]
        .iter()
        .any(|p| l.starts_with(p))
}

/// Split `http://HOST[:PORT]/PATH...` for a loopback host. `None` when not
/// loopback http or when the port is not digits.
fn loopback_parts(uri: &str) -> Option<(&str, Option<&str>, &str)> {
    let rest = uri.strip_prefix("http://")?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let (host, port) = if let Some(h) = authority.strip_prefix("[::1]") {
        if h.is_empty() {
            ("[::1]", None)
        } else {
            ("[::1]", Some(h.strip_prefix(':')?))
        }
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    if !matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
        return None;
    }
    if let Some(p) = port
        && (p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some((host, port, path))
}

fn plain_uri(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 512
        && !s.contains('#')
        && s.bytes().all(|b| (0x21..0x7f).contains(&b))
}

impl ClientConfig {
    /// Is `uri` one of this client's redirect URIs?
    pub fn redirect_allowed(&self, uri: &str) -> bool {
        if !plain_uri(uri) {
            return false;
        }
        self.redirect_uris.iter().any(|r| {
            if r == uri {
                return true;
            }
            match (loopback_parts(r), loopback_parts(uri)) {
                (Some((rh, None, rp)), Some((uh, _, up))) => rh == uh && rp == up,
                _ => false,
            }
        })
    }

    /// Check one entry on its own.
    pub fn check(&self) -> Result<(), String> {
        let id = &self.client_id;
        if !id.starts_with("https://") || !plain_uri(id) || id.len() <= "https://".len() {
            return Err(format!("client_id {id:?} must be an https URL"));
        }
        if self.name.trim().is_empty() || self.name.len() > 64 {
            return Err(format!("client {id}: name must be 1 to 64 characters"));
        }
        if !name_ok(&self.agent)
            || self.agent.len() > MAX_CLIENT_AGENT
            || self.agent.contains('.')
            || is_remote_name(&self.agent)
            || is_human_name(&self.agent)
        {
            return Err(format!(
                "client {id}: agent {:?} must be 1 to {MAX_CLIENT_AGENT} letters, digits, '_' or '-' (no '.'), not starting with remote",
                self.agent
            ));
        }
        if self.redirect_uris.is_empty() {
            return Err(format!("client {id}: needs at least one redirect URI"));
        }
        for r in &self.redirect_uris {
            let ok = plain_uri(r)
                && !r.contains('?')
                && ((r.starts_with("https://") && r.len() > 8) || loopback_parts(r).is_some());
            if !ok {
                return Err(format!(
                    "client {id}: redirect URI {r:?} must be https, or http on localhost/127.0.0.1/[::1], with no query or fragment"
                ));
            }
        }
        if self.scopes.is_empty() {
            return Err(format!("client {id}: scopes is empty"));
        }
        self.scopes
            .check_consistent()
            .map_err(|e| format!("client {id}: {e}"))?;
        if !scope::AREA_SCOPES_ENFORCED && self.scopes.has_area_scopes() {
            return Err(format!(
                "client {id}: area scopes are not enforced yet; use flynnos:read / flynnos:write"
            ));
        }
        if !self.preselect.is_subset(&self.scopes) {
            return Err(format!("client {id}: preselect must be within scopes"));
        }
        Ok(())
    }
}

/// Check the whole allowlist: every entry, and no duplicate `client_id`.
pub fn check_all(clients: &[ClientConfig]) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for c in clients {
        c.check()?;
        if !seen.insert(c.client_id.as_str()) {
            return Err(format!("client {} is listed twice", c.client_id));
        }
    }
    Ok(())
}

/// The enabled client with this `client_id`.
pub fn find<'a>(clients: &'a [ClientConfig], id: &str) -> Option<&'a ClientConfig> {
    clients.iter().find(|c| c.enabled && c.client_id == id)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn claude() -> ClientConfig {
        ClientConfig {
            client_id: "https://client.example/oauth/metadata.json".into(),
            name: "Claude".into(),
            agent: "claude".into(),
            redirect_uris: vec!["https://app.example/api/mcp/auth_callback".into()],
            scopes: ScopeSet::full_agent(),
            preselect: ScopeSet::full_agent(),
            enabled: true,
        }
    }

    pub fn code_cli() -> ClientConfig {
        ClientConfig {
            client_id: "https://cli.example/oauth/client.json".into(),
            name: "Claude Code".into(),
            agent: "claude-code".into(),
            redirect_uris: vec![
                "http://localhost/callback".into(),
                "http://127.0.0.1/callback".into(),
            ],
            scopes: ScopeSet::full_agent(),
            preselect: ScopeSet::read_only(),
            enabled: true,
        }
    }

    #[test]
    fn exact_https_redirects() {
        let c = claude();
        assert!(c.redirect_allowed("https://app.example/api/mcp/auth_callback"));
        for bad in [
            "https://app.example/api/mcp/auth_callback/",
            "https://app.example/api/mcp/auth_callback?x=1",
            "https://app.example/api/mcp/auth_callback#f",
            "https://evil.example/api/mcp/auth_callback",
            "http://app.example/api/mcp/auth_callback",
            "",
        ] {
            assert!(!c.redirect_allowed(bad), "{bad}");
        }
    }

    #[test]
    fn loopback_any_port() {
        let c = code_cli();
        for ok in [
            "http://localhost:53682/callback",
            "http://localhost/callback",
            "http://127.0.0.1:1/callback",
        ] {
            assert!(c.redirect_allowed(ok), "{ok}");
        }
        for bad in [
            "http://localhost:53682/callbackx",
            "http://localhost:53682/other",
            "http://localhost:abc/callback",
            "http://localhost.evil.example:80/callback",
            "http://localhost@evil.example/callback",
            "https://localhost:53682/callback",
            "http://[::1]:5000/callback",
            "http://localhost:53682/callback#x",
        ] {
            assert!(!c.redirect_allowed(bad), "{bad}");
        }
    }

    #[test]
    fn config_checks() {
        assert!(check_all(&[claude(), code_cli()]).is_ok());
        assert!(check_all(&[claude(), claude()]).is_err());
        let mut c = claude();
        c.client_id = "http://client.example/x".into();
        assert!(c.check().is_err());
        let mut c = claude();
        c.agent = "bad name".into();
        assert!(c.check().is_err());
        let mut c = claude();
        c.redirect_uris = vec!["http://app.example/cb".into()];
        assert!(c.check().is_err());
        let mut c = claude();
        c.redirect_uris = vec!["https://app.example/cb?x=1".into()];
        assert!(c.check().is_err());
        let mut c = claude();
        c.scopes = ScopeSet::read_only();
        assert!(c.check().is_err(), "preselect outside scopes");
        let mut c = claude();
        c.scopes = ScopeSet::parse("flynnos:read tickets:read").unwrap();
        c.preselect = ScopeSet::read_only();
        assert!(c.check().is_err(), "area scopes are refused until enforced");
        let mut c = claude();
        c.scopes = ScopeSet::new();
        c.preselect = ScopeSet::new();
        assert!(c.check().is_err());
    }

    #[test]
    fn labels_and_remote_names() {
        assert!(label_ok("main") && label_ok("work-2") && label_ok("a"));
        for bad in ["", "-x", "Work", "a b", "a_b", "seventeen-chars-x"] {
            assert!(!label_ok(bad), "{bad}");
        }
        assert_eq!(remote_agent("claude", "main"), "remote-claude");
        assert_eq!(remote_agent("claude", "work"), "remote-claude.work");
        // no two (agent, label) pairs collide
        assert_ne!(
            remote_agent("claude-code", "main"),
            remote_agent("claude", "code")
        );
        assert_ne!(
            remote_agent("claude", "code-x"),
            remote_agent("claude-code", "x")
        );
        let longest = remote_agent(&"a".repeat(MAX_CLIENT_AGENT), "abcdefghijklmnop");
        assert!(name_ok(&longest), "{longest}");
        assert!(is_remote_name("remote-claude") && !is_remote_name("claude"));
        for look_alike in [
            "Remote-claude",
            "REMOTE-x",
            "remote_claude",
            "remote.claude",
            "ReMoTe.x",
        ] {
            assert!(is_remote_name(look_alike), "{look_alike}");
        }
        assert!(!is_remote_name("remotely") && !is_remote_name("remote"));
        let mut c = claude();
        c.agent = "remote-x".into();
        assert!(c.check().is_err());
        c.agent = "a".repeat(MAX_CLIENT_AGENT + 1);
        assert!(c.check().is_err());
        c.agent = "claude.x".into();
        assert!(c.check().is_err(), "'.' separates the label");
    }

    #[test]
    fn disabled_is_not_found() {
        let mut c = code_cli();
        c.enabled = false;
        let list = [claude(), c];
        assert!(find(&list, "https://client.example/oauth/metadata.json").is_some());
        assert!(find(&list, "https://cli.example/oauth/client.json").is_none());
        assert!(find(&list, "https://other.example/").is_none());
    }
}

//! Who is calling, and through what.
//!
//! A [`Principal`] is the agent and session the caller names, plus the
//! [`Role`] and [`Channel`] TRON gives it. The caller never picks its role:
//! each constructor is tied to one channel and TRON maps the channel to the
//! role (kernel spec §2.2):
//!
//! | channel | role |
//! |---|---|
//! | `Mcp` | always `Agent` (identity self-asserted, F-007) |
//! | `Connector` | `Connector` |
//! | `Cli` | `Agent` |
//! | `Web` | `Agent` |
//! | `Kernel` | TRON's own writes; not constructible outside this crate |
//!
//! **Owner** is never inferred from a channel, a name or the OS user (F-015
//! #6): a CLI or web caller becomes the owner only through
//! [`crate::Tron::owner`], which checks an [`OwnerProof`] (a signature by an
//! owner key) with the configured [`OwnerVerifier`]. MCP callers can never be
//! the owner. The key and the verifier land with K-6 (#70); until one is
//! configured, every owner proof is refused.

use flynnos_items::Actor;

/// What a principal may do (defined by CLU, which reads it).
pub use clu::Role;

/// How the call reached TRON.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Channel {
    Mcp,
    Cli,
    Web,
    Connector,
    Kernel,
}

impl Channel {
    pub fn as_str(self) -> &'static str {
        match self {
            Channel::Mcp => "mcp",
            Channel::Cli => "cli",
            Channel::Web => "web",
            Channel::Connector => "connector",
            Channel::Kernel => "kernel",
        }
    }
}

/// A claim to be the owner: a signature by an owner key over a challenge.
/// Opaque to TRON; the [`OwnerVerifier`] decides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerProof {
    /// Which owner key signed.
    pub key_id: String,
    /// The bytes that were signed (a challenge naming the session).
    pub signed: Vec<u8>,
    /// The signature.
    pub signature: Vec<u8>,
}

/// Checks owner proofs (K-6: Secure Enclave key with Touch ID, later a
/// passkey or the S.A.W. button).
pub trait OwnerVerifier: Send + Sync {
    /// Whether `proof` is a valid owner signature for `session`.
    fn verify(&self, session: &str, proof: &OwnerProof) -> bool;
}

/// The caller of a TRON call. Fields are read-only: the role comes from the
/// constructor's channel, never from the caller.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Principal {
    agent: String,
    session: String,
    role: Role,
    channel: Channel,
    /// The caller's session was checked by the transport (FT-440): it is a
    /// live session of this agent, not just a name the caller sent.
    session_verified: bool,
}

impl Principal {
    /// A caller on the MCP server: always an agent.
    pub fn mcp(agent: impl Into<String>, session: impl Into<String>) -> Self {
        Self::make(agent, session, Role::Agent, Channel::Mcp)
    }

    /// A person writing through a trusted app on the MCP server (the Mac
    /// app): recorded as role `human`, so the ledger tells it from an agent,
    /// but never the owner. Every op and rule gate treats it as an agent
    /// ([`Role::gate`]); only [`crate::Tron::owner`] can make an owner, and it
    /// accepts only the Cli and Web channels.
    pub fn human(agent: impl Into<String>, session: impl Into<String>) -> Self {
        Self::make(agent, session, Role::Human, Channel::Mcp)
    }

    /// A connector process.
    pub fn connector(agent: impl Into<String>, session: impl Into<String>) -> Self {
        Self::make(agent, session, Role::Connector, Channel::Connector)
    }

    /// The local CLI: an agent until [`crate::Tron::owner`] accepts an owner
    /// proof for it.
    pub fn cli(agent: impl Into<String>, session: impl Into<String>) -> Self {
        Self::make(agent, session, Role::Agent, Channel::Cli)
    }

    /// The web view: an agent until [`crate::Tron::owner`] accepts an owner
    /// proof for it.
    pub fn web(agent: impl Into<String>, session: impl Into<String>) -> Self {
        Self::make(agent, session, Role::Agent, Channel::Web)
    }

    /// TRON's own writes (spawned copies, rights records).
    #[allow(dead_code)]
    pub(crate) fn kernel(session: impl Into<String>) -> Self {
        Self::make("kernel", session, Role::Owner, Channel::Kernel)
    }

    /// The same caller as the owner; only [`crate::Tron::owner`] calls this,
    /// after the proof verified.
    pub(crate) fn as_owner(&self) -> Self {
        Principal {
            role: Role::Owner,
            ..self.clone()
        }
    }

    fn make(agent: impl Into<String>, session: impl Into<String>, role: Role, ch: Channel) -> Self {
        Principal {
            agent: agent.into(),
            session: session.into(),
            role,
            channel: ch,
            session_verified: false,
        }
    }

    /// The same caller, with its session vouched for by the transport (the
    /// MCP server resolved the handle to one of this agent's sessions).
    pub fn with_verified_session(mut self) -> Self {
        self.session_verified = true;
        self
    }

    pub fn session_verified(&self) -> bool {
        self.session_verified
    }

    pub fn agent(&self) -> &str {
        &self.agent
    }
    pub fn session(&self) -> &str {
        &self.session
    }
    pub fn role(&self) -> Role {
        self.role
    }
    pub fn channel(&self) -> Channel {
        self.channel
    }

    /// The ledger's actor for this principal (agent and session).
    pub fn actor(&self) -> Actor {
        Actor {
            agent: self.agent.clone(),
            session: self.session.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_come_from_the_channel() {
        assert_eq!(Principal::mcp("owner", "s").role(), Role::Agent);
        assert_eq!(Principal::web("owner", "s").role(), Role::Agent);
        assert_eq!(Principal::human("flynn", "s").role(), Role::Human);
        assert_eq!(Principal::human("flynn", "s").role().gate(), Role::Agent);
        assert_eq!(Principal::cli("x", "s").role(), Role::Agent);
        assert_eq!(Principal::cli("x", "s").as_owner().role(), Role::Owner);
        assert_eq!(Principal::connector("conn:x", "s").role(), Role::Connector);
        assert_eq!(Principal::kernel("k").channel(), Channel::Kernel);
        assert_eq!(Principal::mcp("a", "b").actor().session, "b");
    }
}

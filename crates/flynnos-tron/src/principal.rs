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
//!
//! One narrow exception (FT-466, RL-55): [`Principal::web_owner`] is the
//! owner on the web channel, made by the Portal's step-up route only after a
//! fresh passkey assertion for that very action verified. It carries the
//! passkey's short id, and TRON lets it run only the ops in
//! [`crate::step_up`] (confirm an asset, undo an agent's change, add, hide
//! or show a top-level category).

use flynnos_items::Actor;
use serde_json::Value;
use std::collections::BTreeMap;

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
#[derive(Clone, Debug)]
pub struct Principal {
    agent: String,
    session: String,
    role: Role,
    channel: Channel,
    /// The passkey's short id (the Portal's `Passkey.id`) of a step-up owner
    /// ([`Principal::web_owner`]); `None` for every other principal.
    passkey: Option<String>,
    /// The model the caller's session says it is (RL-77): a claim, copied into
    /// the journal record of what it writes. Not part of who the caller is, so
    /// left out of equality and hashing (a plan stays its maker's when the
    /// model is first named between `plan` and `apply`).
    model: Option<String>,
    /// Journal receipt keys the server adds ([`Principal::with_server`]).
    /// Left out of equality and hashing, like `model`.
    server: BTreeMap<&'static str, Value>,
    /// Journal receipt keys the caller asked for
    /// ([`Principal::with_asked`]): also part of the request hash. Left out of
    /// equality and hashing, like `model`.
    asked: BTreeMap<&'static str, Value>,
}

impl PartialEq for Principal {
    fn eq(&self, o: &Self) -> bool {
        (
            &self.agent,
            &self.session,
            self.role,
            self.channel,
            &self.passkey,
        ) == (&o.agent, &o.session, o.role, o.channel, &o.passkey)
    }
}

impl Eq for Principal {}

impl std::hash::Hash for Principal {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        (
            &self.agent,
            &self.session,
            self.role,
            self.channel,
            &self.passkey,
        )
            .hash(h);
    }
}

impl Principal {
    /// The same caller, naming the model its session claims.
    pub fn with_model(mut self, model: Option<String>) -> Self {
        self.model = model;
        self
    }

    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// The same caller, whose writes also carry `key` in their journal blob.
    /// For what the server knows by itself: it is not part of the request
    /// hash, so a retry replays even when the value has moved. A key the
    /// engine writes itself keeps the engine's value, and a key also given to
    /// [`Principal::with_asked`] keeps this one.
    pub fn with_server(mut self, key: &'static str, v: Value) -> Self {
        self.server.insert(key, v);
        self
    }

    /// The same caller, whose writes carry `key` in their journal blob and in
    /// their request hash. For what the caller sent: the same key with another
    /// value is a reused idempotency key. A call without it hashes as if this
    /// did not exist.
    ///
    /// Hashed by: comment, upload, claim, renew, release, apply (of a plan or
    /// inline, `mark_seen` included). Not hashed by the apply of a device plan
    /// or of a forget plan, though their receipts carry it.
    pub fn with_asked(mut self, key: &'static str, v: Value) -> Self {
        self.asked.insert(key, v);
        self
    }

    /// What goes into the journal blob beside the engine's own keys. The
    /// server's come first: the first value of a key is the one written.
    pub(crate) fn extras(&self) -> impl Iterator<Item = (&'static str, &Value)> {
        self.server.iter().chain(&self.asked).map(|(k, v)| (*k, v))
    }

    /// What goes into the request hash.
    pub(crate) fn asked(&self) -> &BTreeMap<&'static str, Value> {
        &self.asked
    }

    /// A caller on the MCP server: always an agent.
    pub fn mcp(agent: impl Into<String>, session: impl Into<String>) -> Self {
        Self::make(agent, session, Role::Agent, Channel::Mcp)
    }

    /// The MCP server's own handler, writing the one update that follows a
    /// form its client answered yes (FT-207): role `agent_form`, an agent in
    /// every gate, never the owner, and the only caller RC-015 lets write the
    /// form label. Only the server's confirm handler calls this; no request,
    /// op, Portal route or import can reach it.
    pub fn mcp_form(agent: impl Into<String>, session: impl Into<String>) -> Self {
        Self::make(agent, session, Role::FormAgent, Channel::Mcp)
    }

    /// [`Self::mcp_form`] for the kernel's own unit tests, which may not name
    /// it outside this file (tests/form_principal.rs).
    #[cfg(test)]
    pub(crate) fn form_in_tests() -> Self {
        Self::mcp_form("a", "s")
    }

    /// The MCP server's own `device` accept handler, writing the accept's ops
    /// after the agent relays Flynn's yes (FT-1075): role `agent_accept`, an
    /// agent in every gate, never the owner, and the only non-owner caller
    /// RC-042 lets make an SSH device ready. Only that handler calls this; no
    /// request, op, Portal route or import can reach it.
    pub fn mcp_accept(agent: impl Into<String>, session: impl Into<String>) -> Self {
        Self::make(agent, session, Role::AcceptAgent, Channel::Mcp)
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

    /// A person signed in to the Portal with a passkey: role `human`, channel
    /// `web` (never `mcp`), never the owner (every op and rule gate treats it
    /// as an agent, [`Role::gate`]). The caller is the Portal's own checked
    /// session, so the ledger stamps its writes with the person's own
    /// provenance (`stamp_for`), not an agent's.
    pub fn web_human(agent: impl Into<String>, session: impl Into<String>) -> Self {
        Self::make(agent, session, Role::Human, Channel::Web)
    }

    /// Flynn as the owner on the Portal, for one action approved by a fresh
    /// passkey check (FT-466, RL-55): role `owner`, channel `web`, and the
    /// short id of the passkey that signed. Only the Portal's step-up
    /// route makes one, after the assertion for that action verified; no MCP
    /// or agent path does. TRON refuses every op outside
    /// [`crate::step_up::STEP_UP_OPS`] for it, so it is the owner for
    /// the few things that module lists (confirming an asset, undoing an
    /// agent's change, pinning an article and the rest), and nothing else.
    pub fn web_owner(
        agent: impl Into<String>,
        session: impl Into<String>,
        passkey_id: impl Into<String>,
    ) -> Self {
        Principal {
            passkey: Some(passkey_id.into()),
            ..Self::make(agent, session, Role::Owner, Channel::Web)
        }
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
            passkey: None,
            model: None,
            server: BTreeMap::new(),
            asked: BTreeMap::new(),
        }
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

    /// The passkey's short id of a step-up owner
    /// ([`Principal::web_owner`]), else `None`.
    pub fn passkey(&self) -> Option<&str> {
        self.passkey.as_deref()
    }

    /// Whether this is a step-up owner, limited to the step-up ops.
    pub fn is_step_up(&self) -> bool {
        self.passkey.is_some()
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
    fn a_person_on_the_portal_is_stamped_with_their_own_provenance() {
        let label = |p: &Principal| {
            let s = crate::stamp_for(p, [0; 32]);
            assert_eq!(s.label, s.ceiling, "the label is the ceiling");
            s.label
        };
        // a passkey session: the top label, as a label only
        assert_eq!(
            label(&Principal::web_human("flynn", "s")),
            disc::LABEL_OWNER
        );
        // everything else keeps the label of its role
        assert_eq!(
            label(&Principal::human("flynn", "s")),
            disc::LABEL_AI_GUESS,
            "a person through the MCP server is not a signed-in Portal session"
        );
        assert_eq!(label(&Principal::mcp("a", "s")), disc::LABEL_AI_GUESS);
        assert_eq!(label(&Principal::web("a", "s")), disc::LABEL_AI_GUESS);
        assert_eq!(label(&Principal::cli("a", "s")), disc::LABEL_AI_GUESS);
        assert_eq!(
            label(&Principal::connector("conn:x", "s")),
            disc::LABEL_OUTSIDE
        );
        assert_eq!(
            label(&Principal::cli("a", "s").as_owner()),
            disc::LABEL_OWNER
        );
    }

    #[test]
    fn roles_come_from_the_channel() {
        assert_eq!(Principal::mcp("owner", "s").role(), Role::Agent);
        assert_eq!(Principal::web("owner", "s").role(), Role::Agent);
        assert_eq!(Principal::human("flynn", "s").role(), Role::Human);
        assert_eq!(Principal::human("flynn", "s").role().gate(), Role::Agent);
        let w = Principal::web_human("flynn", "s");
        assert_eq!((w.role(), w.channel()), (Role::Human, Channel::Web));
        assert_eq!(w.role().gate(), Role::Agent);
        assert_eq!(Principal::human("flynn", "s").channel(), Channel::Mcp);
        assert_eq!(Principal::cli("x", "s").role(), Role::Agent);
        assert_eq!(Principal::cli("x", "s").as_owner().role(), Role::Owner);
        assert_eq!(Principal::connector("conn:x", "s").role(), Role::Connector);
        assert_eq!(Principal::kernel("k").channel(), Channel::Kernel);
        assert_eq!(Principal::mcp("a", "b").actor().session, "b");
        // the step-up owner: owner on the web, with its passkey, and no
        // other constructor carries a passkey
        let o = Principal::web_owner("flynn", "portal:s", "cred");
        assert_eq!((o.role(), o.channel()), (Role::Owner, Channel::Web));
        assert_eq!(o.passkey(), Some("cred"));
        assert!(o.is_step_up());
        for p in [
            Principal::mcp("a", "s"),
            Principal::human("flynn", "s"),
            Principal::web_human("flynn", "s"),
            Principal::web("a", "s"),
            Principal::cli("a", "s"),
            Principal::cli("a", "s").as_owner(),
            Principal::connector("conn:x", "s"),
        ] {
            assert!(!p.is_step_up(), "{p:?}");
        }
        assert_ne!(
            o,
            Principal::web_owner("flynn", "portal:s", "other"),
            "another passkey is another principal"
        );
    }
}

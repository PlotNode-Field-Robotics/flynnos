//! Plugin registration: kinds, ops and the roles that may call them.
//!
//! A plugin registers once, at start, in `flynnosd`: its [`Schema`] (kinds
//! with id prefixes, fields, link types; the WP-1 [`Registry`] checks), the
//! [`OpSpec`]s it handles and its [`RulePack`]. Nothing is added or removed
//! while running. A plugin never gets a writer: an op handler is a pure
//! function that reads an [`OpCtx`] and returns the core op it stands for,
//! which then goes through the same planner, checks and commit as any other.
//!
//! Caps (kernel spec §2.4), checked by TRON at the step before anything else
//! runs: an op on a kind its spec does not list (or a kind no plugin owns) is
//! refused `not_supported`; a role the spec does not list is refused
//! `not_permitted`.

use crate::principal::{Principal, Role};
use flynnos_items::model::View;
use flynnos_items::schema::Problem;
use flynnos_items::{Registry, Schema};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::Arc;

/// The op names the item planner handles itself; a plugin op may not reuse them.
pub const CORE_OPS: &[&str] = &[
    "create", "update", "move", "link", "unlink", "close", "reopen", "void", "tag", "untag",
    "for_each",
];

/// What an op handler sees.
pub struct OpCtx<'a> {
    pub view: &'a View,
    pub schema: &'a dyn Schema,
    pub who: &'a Principal,
    /// The op's pointer in the request (`/ops/2`).
    pub path: &'a str,
    /// The kind of the item the op is about.
    pub kind: &'a str,
}

/// An op handler: the plugin op in, the one core op it stands for out (same
/// position in the batch, so every problem keeps its `/ops/N` pointer).
pub type OpHandler = fn(&OpCtx<'_>, &Value) -> Result<Value, Vec<Problem>>;

/// One op a plugin handles.
#[derive(Clone)]
pub struct OpSpec {
    pub op: &'static str,
    /// The kinds of this plugin the op applies to.
    pub kinds: &'static [&'static str],
    /// Who may call it ([`Role::ALL`] for everyone).
    pub roles: &'static [Role],
    pub handler: OpHandler,
}

/// Whether a rule refuses or only warns (K-2 brings the evaluator).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
    Enforce,
    Shadow,
}

/// A rule's identity. K-1 carries identities only (for duplicate checks and
/// the fingerprint); the `check` functions arrive with K-2's `flynnos-rules`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub id: &'static str,
    pub rev: u16,
    pub mode: Mode,
}

/// A plugin's rules.
#[derive(Clone, Debug, Default)]
pub struct RulePack {
    pub plugin: &'static str,
    pub rules: Vec<Rule>,
}

/// The active rules: the union of every pack. Empty in K-1.
#[derive(Clone, Debug, Default)]
pub struct RuleSet {
    rules: Vec<Rule>,
}

impl RuleSet {
    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    /// The fingerprint stamped into every seal: SHA-256 over the sorted
    /// `(id, rev, mode)` of the set. The empty set (K-1) stamps zeros, so
    /// ledgers written before rules existed and after look the same.
    pub fn fingerprint(&self) -> [u8; 32] {
        if self.rules.is_empty() {
            return [0; 32];
        }
        // Each entry is length-prefixed, so no id (whatever characters it
        // holds) can run into the next field or the next entry.
        let mut keys: Vec<String> = self
            .rules
            .iter()
            .map(|r| {
                let k = format!("{}:{}:{}:{:?}", r.id.len(), r.id, r.rev, r.mode);
                format!("{}:{k}", k.len())
            })
            .collect();
        keys.sort();
        let hex = flynnos_items::canon::sha256_hex(keys.concat().as_bytes());
        let mut out = [0u8; 32];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap_or(0);
        }
        out
    }
}

/// One plugin as it registers.
pub struct Plugin {
    pub schema: Arc<dyn Schema>,
    pub ops: Vec<OpSpec>,
    pub rules: RulePack,
}

/// Every registered plugin: one schema (the registry), their ops and rules.
pub struct Plugins {
    schema: Arc<dyn Schema>,
    ops: Vec<OpSpec>,
    rules: RuleSet,
}

/// Builds [`Plugins`]; every check runs at [`PluginsBuilder::add`].
#[derive(Default)]
pub struct PluginsBuilder {
    registry: Registry,
    ops: Vec<OpSpec>,
    rules: RuleSet,
}

impl PluginsBuilder {
    pub fn new() -> Self {
        PluginsBuilder {
            registry: Registry::new(),
            ..Default::default()
        }
    }

    /// Register a plugin. Refuses, changing nothing, on: a duplicate kind,
    /// prefix or link type (the WP-1 checks); an op named like a core op; an
    /// op already registered for one of the same kinds; an op naming a kind
    /// this plugin does not own; an op with no roles; a duplicate rule id.
    pub fn add(&mut self, p: Plugin) -> Result<&mut Self, String> {
        let own: BTreeSet<&str> = p.schema.kinds().iter().map(|k| k.name.as_str()).collect();
        let mut ids: BTreeSet<&str> = self.rules.rules.iter().map(|r| r.id).collect();
        for r in &p.rules.rules {
            if !ids.insert(r.id) {
                return Err(format!("rule {} is already registered", r.id));
            }
        }
        for (i, o) in p.ops.iter().enumerate() {
            if CORE_OPS.contains(&o.op) {
                return Err(format!("op {} is a core op", o.op));
            }
            if o.roles.is_empty() {
                return Err(format!("op {} lists no role that may call it", o.op));
            }
            if o.kinds.is_empty() {
                return Err(format!("op {} lists no kind", o.op));
            }
            for k in o.kinds {
                if !own.contains(k) {
                    return Err(format!(
                        "op {} names kind {k}, which this plugin does not register",
                        o.op
                    ));
                }
                let dup = self
                    .ops
                    .iter()
                    .chain(&p.ops[..i])
                    .any(|x| x.op == o.op && x.kinds.contains(k));
                if dup {
                    return Err(format!("op {} is already registered for kind {k}", o.op));
                }
            }
        }
        self.registry.add(p.schema)?;
        self.ops.extend(p.ops);
        self.rules.rules.extend(p.rules.rules);
        Ok(self)
    }

    pub fn build(self) -> Plugins {
        Plugins {
            schema: Arc::new(self.registry),
            ops: self.ops,
            rules: self.rules,
        }
    }
}

impl Plugins {
    /// A ready-made schema with no plugin ops and no rules (tests, and stores
    /// opened before the plugins are split out).
    pub fn schema_only(schema: Arc<dyn Schema>) -> Self {
        Plugins {
            schema,
            ops: Vec::new(),
            rules: RuleSet::default(),
        }
    }

    pub fn builder() -> PluginsBuilder {
        PluginsBuilder::new()
    }

    /// The schema every item store of this box must be opened with.
    pub fn schema(&self) -> &Arc<dyn Schema> {
        &self.schema
    }

    pub fn ops(&self) -> &[OpSpec] {
        &self.ops
    }

    pub fn rules(&self) -> &RuleSet {
        &self.rules
    }

    /// Whether `op` is a plugin op of any kind.
    pub fn is_op(&self, op: &str) -> bool {
        self.ops.iter().any(|o| o.op == op)
    }

    /// The spec of `op` on `kind`, if a plugin handles that pair.
    pub fn spec(&self, op: &str, kind: &str) -> Option<&OpSpec> {
        self.ops
            .iter()
            .find(|o| o.op == op && o.kinds.contains(&kind))
    }
}

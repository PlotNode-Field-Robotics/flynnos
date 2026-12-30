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
    "create", "update", "move", "link", "unlink", "attach", "detach", "revise", "close", "reopen",
    "void", "unvoid", "tag", "untag", "for_each",
];

/// The op names TRON itself handles before the planner (`undo`); a plugin
/// op may not reuse them either.
pub const KERNEL_OPS: &[&str] = &["undo"];

/// What an op handler sees.
pub struct OpCtx<'a> {
    pub view: &'a View,
    pub schema: &'a dyn Schema,
    pub who: &'a Principal,
    /// The op's pointer in the request (`/ops/2`).
    pub path: &'a str,
    /// The kind of the item the op is about.
    pub kind: &'a str,
    /// The op's `reason`, which TRON takes off the op and records with the
    /// change (F-015 #5); a handler may also store it (an assessment's
    /// reason).
    pub reason: Option<&'a str>,
    /// The time the op is planned (ms since 1970 UTC), from the kernel's
    /// clock: a handler stamps with it, never with its own.
    pub now: i64,
    /// The core ops the batch has turned into so far (FT-959): a handler
    /// reads an item an earlier op creates (a `$handle`) from them.
    pub done: &'a [Value],
}

/// An op handler: the plugin op in, the one core op it stands for out (same
/// position in the batch, so every problem keeps its `/ops/N` pointer).
pub type OpHandler = fn(&OpCtx<'_>, &Value) -> Result<Value, Vec<Problem>>;

/// What a handler returns, in place of one core op, when its op stands for
/// several (`add_asset`): `{"op": EXPAND, "ops": [[path under the request
/// op, op], ...]}`. Each op then goes through the batch as if it had been
/// sent: the same caps, plugin handlers, planner and rules.
pub const EXPAND: &str = "@expand";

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

pub use clu::{Mode, Rule, RulePack, RuleSet};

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
    rules: Arc<RuleSet>,
}

/// Builds [`Plugins`]; every check runs at [`PluginsBuilder::add`]. The
/// rule set starts with the kernel's own rules ([`clu::kernel_pack`]).
pub struct PluginsBuilder {
    registry: Registry,
    ops: Vec<OpSpec>,
    rules: RuleSet,
}

impl Default for PluginsBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl PluginsBuilder {
    pub fn new() -> Self {
        PluginsBuilder {
            registry: Registry::new(),
            ops: Vec::new(),
            rules: RuleSet::kernel(),
        }
    }

    /// Register a plugin. Refuses, changing nothing, on: a duplicate kind,
    /// prefix or link type (the WP-1 checks); an op named like a core op; an
    /// op already registered for one of the same kinds; an op naming a kind
    /// this plugin does not own; an op with no roles; a rule CLU refuses (a
    /// duplicate or malformed id, no says, fix or GEM page).
    pub fn add(&mut self, p: Plugin) -> Result<&mut Self, String> {
        let own: BTreeSet<&str> = p.schema.kinds().iter().map(|k| k.name.as_str()).collect();
        let mut rules = self.rules.clone();
        rules.add(p.rules)?;
        for (i, o) in p.ops.iter().enumerate() {
            if CORE_OPS.contains(&o.op) || KERNEL_OPS.contains(&o.op) {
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
        self.rules = rules;
        Ok(self)
    }

    pub fn build(self) -> Plugins {
        Plugins {
            schema: Arc::new(self.registry),
            ops: self.ops,
            rules: Arc::new(self.rules),
        }
    }
}

impl Plugins {
    /// A ready-made schema with no plugin ops and only the kernel's rules
    /// (tests, and stores opened before the plugins are split out).
    pub fn schema_only(schema: Arc<dyn Schema>) -> Self {
        Plugins {
            schema,
            ops: Vec::new(),
            rules: Arc::new(RuleSet::kernel()),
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

    /// The rule set, shared (the engine journal judges with it too).
    pub fn rules_shared(&self) -> Arc<RuleSet> {
        self.rules.clone()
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

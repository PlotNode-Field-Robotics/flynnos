//! Everything FlynnOS registers, read from the code's own registries (never
//! from grepping source). One [`Item`] per thing that needs a GEM page.

use flynnos_items::schema::Schema;
use flynnos_ui_core::Model;

/// One registered thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The page folder: `mcp-tool`, `plan-op`, `registry`, `item-kind`,
    /// `status`, `link-type`, `cli`, `ui-action`, `ui-screen`, `ui-lens`,
    /// `config-key`.
    pub kind: &'static str,
    pub id: String,
    /// One line for the page's `summary`.
    pub summary: String,
    /// The machine-readable spec the page's `spec_hash` covers.
    pub spec: String,
}

impl Item {
    fn new(
        kind: &'static str,
        id: impl Into<String>,
        summary: impl Into<String>,
        spec: String,
    ) -> Item {
        Item {
            kind,
            id: id.into(),
            summary: one_line(&summary.into()),
            spec,
        }
    }

    /// `kind/id`, how the tool names an item.
    pub fn key(&self) -> String {
        format!("{}/{}", self.kind, self.id)
    }

    /// The page path, relative to the repo root.
    pub fn path(&self) -> String {
        format!("docs/gem/{}/{}.md", self.kind, slug(&self.id))
    }

    /// First 16 hex digits of the SHA-256 of kind, id and spec.
    pub fn spec_hash(&self) -> String {
        let text = format!("{}\n{}\n{}", self.kind, self.id, self.spec);
        let d = disc_sha256::sha256(text.as_bytes());
        d[..8].iter().map(|b| format!("{b:02x}")).collect()
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A file-name-safe form of an id: `@system` is `system`, `[]` is dropped,
/// anything else outside `A-Za-z0-9._-` becomes `_`.
pub fn slug(id: &str) -> String {
    let s: String = id
        .replace("[]", "")
        .chars()
        .filter(|c| *c != '@')
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    s.trim_start_matches('_').to_string()
}

/// Every registered thing, sorted by key. Panics on a clash of two items on
/// one page path (an id scheme bug, found the first time it runs).
pub fn collect() -> Vec<Item> {
    let mut v = Vec::new();
    mcp_tools(&mut v);
    plan_ops(&mut v);
    let schema = flynnos_tickets::TicketSchema::default();
    registries(&mut v, &schema);
    kinds(&mut v, &schema);
    cli(&mut v);
    ui(&mut v);
    config(&mut v);
    v.sort_by_key(Item::key);
    for w in v.windows(2) {
        assert!(
            w[0].path() != w[1].path(),
            "two items on one page path: {}",
            w[0].path()
        );
    }
    v
}

fn mcp_tools(v: &mut Vec<Item>) {
    for t in flynnos_mcp::tools::catalog() {
        let spec = format!(
            "name={}\ntitle={}\ndescription={}\nschema={}\nread_only={} destructive={} idempotent={} write={} always_load={}",
            t.name,
            t.title,
            t.description,
            t.schema,
            t.read_only,
            t.destructive,
            t.idempotent,
            t.write,
            t.always_load
        );
        v.push(Item::new("mcp-tool", t.name, t.title, spec));
    }
}

fn plan_ops(v: &mut Vec<Item>) {
    for op in flynnos_items::plan::OPS {
        // The core ops have no per-op machine-readable spec yet: the name is it.
        v.push(Item::new(
            "plan-op",
            *op,
            format!("plan/apply op `{op}`"),
            format!("core op {op}"),
        ));
    }
    for op in flynnos_tickets::ops::specs() {
        let spec = format!(
            "plugin op {} kinds={:?} roles={:?}",
            op.op, op.kinds, op.roles
        );
        v.push(Item::new(
            "plan-op",
            op.op,
            format!("plan/apply op `{}` (tickets plugin)", op.op),
            spec,
        ));
    }
}

fn registries(v: &mut Vec<Item>, schema: &dyn Schema) {
    let mut names = vec![
        flynnos_mcp::core::SYSTEM_REGISTRY.to_string(),
        flynnos_mcp::logs::REGISTRY.to_string(),
    ];
    names.extend(schema.registries());
    for n in names {
        v.push(Item::new(
            "registry",
            n.clone(),
            format!("`get` registry {n}"),
            format!("registry {n}"),
        ));
    }
}

fn kinds(v: &mut Vec<Item>, schema: &dyn Schema) {
    for k in schema.kinds() {
        v.push(Item::new(
            "item-kind",
            k.name.clone(),
            format!("item kind `{}`", k.name),
            format!("{k:?}"),
        ));
    }
    for k in flynnos_tickets::kinds::KINDS {
        for (status, group) in k.statuses {
            v.push(Item::new(
                "status",
                format!("{}.{status}", k.name),
                format!("status `{status}` of `{}`", k.name),
                format!("kind={} status={status} group={}", k.name, group.as_str()),
            ));
        }
    }
    for l in schema.link_types() {
        v.push(Item::new(
            "link-type",
            l.name.clone(),
            format!("link type `{}`", l.name),
            format!("{l:?}"),
        ));
    }
}

fn cli(v: &mut Vec<Item>) {
    for (name, synopsis) in flynnosd::cli::COMMANDS {
        v.push(Item::new(
            "cli",
            format!("flynnosd {name}"),
            format!("flynnosd {synopsis}"),
            format!("flynnosd command {synopsis}"),
        ));
    }
    for f in flynnosd::cli::FLAGS {
        v.push(Item::new(
            "cli",
            format!("flynnosd {f}"),
            format!("flynnosd flag {f}"),
            format!("flynnosd flag {f}"),
        ));
    }
    for (f, value) in flynnos_mcp::cli::FLAGS {
        v.push(Item::new(
            "cli",
            format!("flynnos-mcp {f}"),
            format!("flynnos-mcp flag {f} {value}"),
            format!("flynnos-mcp flag {f} {value}"),
        ));
    }
}

fn ui(v: &mut Vec<Item>) {
    let mut m = Model::new();
    for l in portal_live::registry_lenses() {
        let id = l.id();
        m.install(l).unwrap_or_else(|e| panic!("lens {id}: {e}"));
        v.push(Item::new(
            "ui-lens",
            id,
            format!("UI lens `{id}`"),
            format!("lens {id}"),
        ));
    }
    for a in m.registry().iter() {
        v.push(Item::new(
            "ui-action",
            a.id.as_str(),
            format!("{} (action {})", a.title, a.id),
            format!("{a:?}"),
        ));
    }
    for s in m.screens() {
        v.push(Item::new(
            "ui-screen",
            s.id.clone(),
            format!("{} (screen {})", s.title, s.id),
            format!("{s:?}"),
        ));
    }
}

fn config(v: &mut Vec<Item>) {
    let mut add = |file: &str, key: String| {
        v.push(Item::new(
            "config-key",
            format!("{file}.{key}"),
            format!("{file} config key `{key}`"),
            format!("config {file} {key}"),
        ));
    };
    for k in flynnosd::config::KEYS {
        add("flynnosd", (*k).to_string());
    }
    for k in portal_live::config::CONNECTOR_KEYS {
        add("flynnos", format!("connectors.arcade.{k}"));
    }
    for k in portal_live::config::TERMINAL_KEYS {
        add("flynnos", format!("portal.terminal.{k}"));
    }
}

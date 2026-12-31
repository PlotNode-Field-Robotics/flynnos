//! Everything FlynnOS registers, read from the code's own registries (never
//! from grepping source). One [`Item`] per thing that needs a GEM page.

use flynnos_items::schema::Schema;

/// One registered thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The page folder: `mcp-tool`, `plan-op`, `registry`, `item-kind`,
    /// `status`, `link-type`, `cli`,
    /// `config-key`, `web-screen`, `mcp-prompt`, `mcp-resource`.
    pub kind: &'static str,
    pub id: String,
    /// One line for the page's `summary`.
    pub summary: String,
    /// The machine-readable spec the page's `spec_hash` covers.
    pub spec: String,
    /// The names its page must explain: a kind's fields, a tool's arguments.
    pub mentions: Vec<String>,
}

impl Item {
    pub(crate) fn new(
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
            mentions: Vec::new(),
        }
    }

    fn mentioning(mut self, names: impl IntoIterator<Item = String>) -> Item {
        self.mentions = names.into_iter().collect();
        self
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

pub use flynnos_gem_pages::section::slug;

/// Every registered thing, sorted by key. Panics on a clash of two items on
/// one page path, compared case-insensitively (an id scheme bug, found the
/// first time it runs; macOS and Windows file systems fold case).
pub fn collect() -> Vec<Item> {
    let mut v = Vec::new();
    mcp_tools(&mut v);
    mcp_wake(&mut v);
    plan_ops(&mut v);
    let schema = flynnos_items::Registry::new()
        .with(std::sync::Arc::new(flynnos_tickets::TicketSchema::default()))
        .and_then(|r| r.with(std::sync::Arc::new(flynnos_assets::AssetSchema::default())))
        .and_then(|r| r.with(std::sync::Arc::new(flynnos_codex::CodexSchema::default())))
        .and_then(|r| {
            r.with(std::sync::Arc::new(
                flynnos_projects::ProjectSchema::default(),
            ))
        })
        .and_then(|r| r.with(std::sync::Arc::new(flynnos_records::RecordSchema::default())))
        .expect("the default plugins register");
    registries(&mut v, &schema);
    kinds(&mut v, &schema);
    cli(&mut v);
    config(&mut v);
    web_screens(&mut v);
    guides(&mut v);
    programs(&mut v);
    v.sort_by_key(Item::key);
    let mut seen = std::collections::BTreeSet::new();
    for i in &v {
        assert!(
            seen.insert(i.path().to_lowercase()),
            "two items on one page path (ignoring case): {}",
            i.path()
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
        // `session` is on every tool and means the same everywhere
        let args = t.schema["properties"]
            .as_object()
            .into_iter()
            .flat_map(|p| p.keys().cloned())
            .filter(|k| k != "session");
        let args: Vec<String> = args.collect();
        v.push(Item::new("mcp-tool", t.name, t.title, spec).mentioning(args));
    }
}

/// The MCP prompt and the read-only resources of the wake contract (FT-178).
fn mcp_wake(v: &mut Vec<Item>) {
    for p in flynnos_mcp::wake::prompts() {
        let args: Vec<String> = p
            .arguments
            .iter()
            .flatten()
            .map(|a| format!("{}:required={:?}", a.name, a.required))
            .collect();
        let spec = format!(
            "prompt {} title={:?} description={:?} arguments={}",
            p.name,
            p.title,
            p.description,
            args.join(",")
        );
        v.push(Item::new(
            "mcp-prompt",
            p.name.clone(),
            p.title.clone().unwrap_or_else(|| p.name.clone()),
            spec,
        ));
    }
    for r in flynnos_mcp::wake::resources() {
        let spec = format!(
            "resource {} uri={} mime={:?} title={:?} description={:?}",
            r.name, r.uri, r.mime_type, r.title, r.description
        );
        v.push(Item::new(
            "mcp-resource",
            r.name.clone(),
            r.title.clone().unwrap_or_else(|| r.name.clone()),
            spec,
        ));
    }
}

fn plan_ops(v: &mut Vec<Item>) {
    for (op, version) in flynnos_items::plan::OPS {
        v.push(Item::new(
            "plan-op",
            *op,
            format!("plan/apply op `{op}`"),
            format!("core op {op} spec_version={version}"),
        ));
    }
    let plugin_ops = flynnos_tickets::ops::specs()
        .into_iter()
        .map(|o| (o, "tickets"))
        .chain(
            flynnos_assets::ops::specs()
                .into_iter()
                .map(|o| (o, "assets")),
        )
        .chain(
            flynnos_codex::ops::specs()
                .into_iter()
                .map(|o| (o, "codex")),
        )
        .chain(
            flynnos_projects::ops::specs()
                .into_iter()
                .map(|o| (o, "projects")),
        )
        .chain(
            flynnos_records::ops::specs()
                .into_iter()
                .map(|o| (o, "records")),
        );
    // One page per op name: an op several plugins register (`confirm` is the
    // assets' and the records') shares its page, and its spec lists each.
    let mut by_name: std::collections::BTreeMap<&str, Vec<(String, &str)>> =
        std::collections::BTreeMap::new();
    for (op, plugin) in plugin_ops {
        let roles: Vec<String> = op.roles.iter().map(|r| r.as_str().to_string()).collect();
        let spec = format!(
            "plugin op {} kinds={} roles={}",
            op.op,
            op.kinds.join(","),
            roles.join(",")
        );
        by_name.entry(op.op).or_default().push((spec, plugin));
    }
    for (op, parts) in by_name {
        let plugins: Vec<&str> = parts.iter().map(|(_, p)| *p).collect();
        let spec: Vec<&str> = parts.iter().map(|(s, _)| s.as_str()).collect();
        let title = match plugins.as_slice() {
            [one] => format!("plan/apply op `{op}` ({one} plugin)"),
            many => format!("plan/apply op `{op}` ({} plugins)", many.join(", ")),
        };
        v.push(Item::new("plan-op", op, title, spec.join("\n")));
    }
}

fn registries(v: &mut Vec<Item>, schema: &dyn Schema) {
    let plugin_names: Vec<&str> = flynnos_tickets::REGISTRIES
        .iter()
        .chain(flynnos_assets::REGISTRIES)
        .chain(flynnos_codex::REGISTRIES)
        .chain(flynnos_projects::REGISTRIES)
        .map(|(n, _)| *n)
        .collect();
    assert_eq!(
        schema.registries(),
        plugin_names,
        "the tickets, assets, codex and projects REGISTRIES lists differ from Schema::registries"
    );
    let all = flynnos_mcp::core::REGISTRIES
        .iter()
        .chain(flynnos_tickets::REGISTRIES)
        .chain(flynnos_assets::REGISTRIES)
        .chain(flynnos_codex::REGISTRIES)
        .chain(flynnos_projects::REGISTRIES);
    for (n, version) in all {
        v.push(Item::new(
            "registry",
            *n,
            format!("`get` registry {n}"),
            format!("registry {n} spec_version={version}"),
        ));
    }
}

fn kinds(v: &mut Vec<Item>, schema: &dyn Schema) {
    for k in schema.kinds() {
        let mut spec = format!(
            "kind={} prefix={} parents={}",
            k.name,
            k.prefix,
            k.parent_kinds.join(",")
        );
        for f in &k.fields {
            spec += &format!(
                "\nfield {} {} required={} {}",
                f.name,
                flynnos_items::schema::type_name(&f.ty),
                f.required,
                f.description
            );
        }
        v.push(
            Item::new(
                "item-kind",
                k.name.clone(),
                format!("item kind `{}`", k.name),
                spec,
            )
            .mentioning(k.fields.iter().map(|f| f.name.clone())),
        );
    }
    for status in flynnos_projects::kinds::PROJECT_STATUSES {
        v.push(Item::new(
            "status",
            format!("project.{status}"),
            format!("status `{status}` of `project`"),
            format!("kind=project status={status} group=stored"),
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
    for (status, group) in flynnos_projects::kinds::STAGE_STATUSES
        .iter()
        .map(|s| (*s, "stored"))
        .chain([(flynnos_projects::kinds::WAITING, "shown")])
    {
        v.push(Item::new(
            "status",
            format!("stage.{status}"),
            format!("status `{status}` of `stage`"),
            format!("kind=stage status={status} group={group}"),
        ));
    }
    for l in schema.link_table().rules() {
        v.push(Item::new(
            "link-type",
            l.name.clone(),
            format!("link type `{}`", l.name),
            format!(
                "name={} acyclic={} description={}",
                l.name, l.acyclic, l.description
            ),
        ));
    }
}

fn cli(v: &mut Vec<Item>) {
    for (name, synopsis, help) in flynnosd::cli::COMMANDS {
        v.push(Item::new(
            "cli",
            format!("flynnosd {name}"),
            format!("flynnosd {synopsis}"),
            format!("flynnosd command: {synopsis} | {help}"),
        ));
    }
    for (f, what) in flynnosd::cli::FLAGS {
        v.push(Item::new(
            "cli",
            format!("flynnosd {f}"),
            format!("flynnosd flag {f}"),
            format!("flynnosd flag {f} {what}"),
        ));
    }
    for (name, synopsis, help) in flynnos_config::gem::COMMANDS {
        v.push(Item::new(
            "cli",
            format!("flynnos {name}"),
            format!("flynnos {synopsis}"),
            format!("flynnos command: {synopsis} | {help}"),
        ));
    }
    for (f, what) in flynnos_config::gem::FLAGS {
        v.push(Item::new(
            "cli",
            format!("flynnos {f}"),
            format!("flynnos flag {f}"),
            format!("flynnos flag {f} {what}"),
        ));
    }
    for (name, synopsis, help) in flynnos_bridge::COMMANDS {
        v.push(Item::new(
            "cli",
            (*name).to_string(),
            (*synopsis).to_string(),
            format!("flynnos-bridge command: {synopsis} | {help}"),
        ));
    }
    for (name, synopsis, help) in flynnos_periscope::COMMANDS {
        v.push(Item::new(
            "cli",
            format!("flynnos-periscope {name}"),
            format!("flynnos-periscope {synopsis}"),
            format!("flynnos-periscope command: {synopsis} | {help}"),
        ));
    }
    for (name, synopsis, help) in flynnos_resolver::COMMANDS {
        v.push(Item::new(
            "cli",
            format!("flynnos-resolver {name}"),
            format!("flynnos-resolver {synopsis}"),
            format!("flynnos-resolver command: {synopsis} | {help}"),
        ));
    }
    for (name, synopsis, help) in flynnos_anchor::COMMANDS {
        v.push(Item::new(
            "cli",
            (*name).to_string(),
            (*synopsis).to_string(),
            format!("flynnos-anchor command: {synopsis} | {help}"),
        ));
    }
    for (name, synopsis, help) in flynnos_exam::COMMANDS {
        v.push(Item::new(
            "cli",
            (*name).to_string(),
            (*synopsis).to_string(),
            format!("flynnos-exam command: {synopsis} | {help}"),
        ));
    }
    for (name, synopsis, help) in flynnos_pin::pin::COMMANDS
        .iter()
        .chain(flynnos_pin::plugin::COMMANDS)
    {
        v.push(Item::new(
            "cli",
            (*name).to_string(),
            (*synopsis).to_string(),
            format!("flynnos-pin command: {synopsis} | {help}"),
        ));
    }
    for (name, synopsis, help) in portal_drift::COMMANDS {
        v.push(Item::new(
            "cli",
            (*name).to_string(),
            (*synopsis).to_string(),
            format!("portal-drift command: {synopsis} | {help}"),
        ));
    }
    for (name, synopsis, help) in skill_check::COMMANDS {
        v.push(Item::new(
            "cli",
            (*name).to_string(),
            (*synopsis).to_string(),
            format!("skill-check command: {synopsis} | {help}"),
        ));
    }
    for (f, value, help) in flynnos_mcp::cli::FLAGS {
        v.push(Item::new(
            "cli",
            format!("flynnos-mcp {f}"),
            format!("flynnos-mcp flag {f} {value}"),
            format!("flynnos-mcp flag {f} {value} | {help}"),
        ));
    }
}

/// The Portal web app's screens (`web/src/lib/router.svelte.ts`, `PATHS`):
/// id, address, one line. A test (`tests/web_screens.rs`) keeps this list true
/// to the router, so a new screen cannot ship without a line here and a page.
pub const WEB_SCREENS: &[(&str, &str, &str)] = &[
    (
        "home",
        "/",
        "Home: greeting, what changed since you last looked, and the health strip",
    ),
    (
        "search",
        "/search",
        "Search: find items from the index kept on this device, with answer cards, and capture what you typed",
    ),
    (
        "capture",
        "/capture",
        "Capture: one box, one press, with an offline queue that sends in order when the server is back",
    ),
    (
        "assets",
        "/assets",
        "Assets: every asset with picture, type, place and state, with search, filters and a sort",
    ),
    (
        "more",
        "/more",
        "All screens: one list of every screen, built from the screen files (Tickets and Codex for Views), then this build and install; no settings",
    ),
    (
        "review",
        "/review",
        "Review: one stack of unconfirmed guesses and proposals, swipe or tap to confirm, reject or ask",
    ),
    (
        "signin",
        "/signin",
        "Sign in with a passkey (Face ID or Touch ID), no name typed",
    ),
    (
        "enrol",
        "/enrol",
        "Make a passkey from a one-time link in the address",
    ),
    (
        "security",
        "/security",
        "Passkeys, signed-in devices, agent tokens and the Chrome extension's tokens; revoke; sign out",
    ),
    (
        "ext-authorize",
        "/ext/authorize",
        "Connect the Chrome extension: one passkey tap approves its listed scopes for 30 minutes",
    ),
    (
        "work",
        "/work",
        "Work: who is working on what, what waits on Flynn, blocked, next, due and overdue, per project (read only)",
    ),
    (
        "now",
        "/now",
        "Now: what waits on you, then who is doing what and why each one is waiting, stuck ones in red (read only)",
    ),
    (
        "devices",
        "/devices",
        "Devices: your own devices, up or off, how to reach them, notes and the last commands run on them; Approve a waiting device with a fresh passkey check",
    ),
    (
        "guides",
        "/guides",
        "Guides: step-by-step setups for a bench instrument (the OWON meter first), the key or jack lit on its panel picture",
    ),
    (
        "kora",
        "/kora",
        "Kora: what is wrong, on which device, what to do and since when; snooze its phone notices",
    ),
    (
        "loops",
        "/loops",
        "Checkpoints and open loops per project: the latest checkpoint and the open loops with their ages, read only",
    ),
    (
        "categories",
        "/categories",
        "Areas and sub-categories for tickets: add, rename, hide",
    ),
    (
        "decisions",
        "/decisions",
        "Decisions: the register, read only, with Flynn's words kept apart from Claude's reading",
    ),
    (
        "changes",
        "/changes",
        "Recent changes: who, when and why, with undo by change set inside the window",
    ),
    (
        "github",
        "/github",
        "GitHub status from PERISCOPE: open pull requests, runs and red main branches, read only",
    ),
    (
        "help",
        "/help",
        "GEM: the manual pages in a list that folds by section, the open page beside it, and its headings to jump to, read only",
    ),
    (
        "item",
        "/i/<id>",
        "Item page: one item at a permanent address, with who made it, its connections and its history",
    ),
    (
        "views",
        "/views",
        "Views: the items of one kind as a list or a table, drawn from the registry and the index kept on this device",
    ),
    (
        "approve",
        "/approve/<id>",
        "Approve a power change: the exact change from the plan, the agent's words beside it, approve or deny with Face ID on the iPhone set up for approvals",
    ),
    (
        "notes",
        "/notes",
        "Notes: a placeholder in the side menu that says notes come in stage 4, with nothing made up on it",
    ),
    (
        "codex",
        "/codex",
        "Codex: the landing, with a big search, the area tree, facets, a needs-a-look strip and every page as a picture card",
    ),
    (
        "settings",
        "/settings",
        "Settings: every setting but Profile's: the list to Profile, menu editing, the Show me switch, Security and All screens, then the start page and Home tiles",
    ),
    (
        "profile",
        "/profile",
        "Profile: Flynn's appearance (theme, text size, motion), how the side menu sits (docked, auto or hidden), and the way to Security, kept on this device",
    ),
    (
        "notifications",
        "/notifications",
        "Notifications: one row per waiting thing; the bell's page on a phone, a centred box on a big screen",
    ),
    (
        "index",
        "/index",
        "The old All screens address: it sends to the one All screens page at /more, adding no history step",
    ),
];

fn web_screens(v: &mut Vec<Item>) {
    for (id, path, what) in WEB_SCREENS {
        v.push(Item::new(
            "web-screen",
            *id,
            *what,
            format!("web-screen {id} path={path} what={what}"),
        ));
    }
}

/// Guides that stand alone, each one a page of its own (the owner's yes for
/// each row is given with its page).
const GUIDES: &[(&str, &str)] = &[
    (
        "add a device",
        "Adding a device: the setup line, saying yes in the Portal or a chat, setting up again, taking one off",
    ),
    (
        "standing yes",
        "A standing yes: the rule that answers one kind of question for the owner, how it is proposed, when it stops, and what it never covers",
    ),
];

fn guides(v: &mut Vec<Item>) {
    for (id, what) in GUIDES {
        v.push(Item::new(
            "guide",
            *id,
            *what,
            format!("guide {id}: {what}"),
        ));
    }
}

/// Command pages of programs that register no commands, each one a page of its
/// own (the owner's yes, 2026-12-30). Id, and what it is.
const PROGRAMS: &[(&str, &str)] = &[
    ("tentacle", "tentacle: Kora's probe on each device"),
    (
        "tentacle-act",
        "tentacle-act: the root helper for signed orders",
    ),
    (
        "tentacle-fleet",
        "tentacle-fleet: updates every device's Tentacle",
    ),
    (
        "flynnos-preview",
        "flynnos-preview: thumbnails and text from stored files",
    ),
    ("eg4-reader", "eg4-reader: EG4 inverters to Home Assistant"),
    ("sok-reader", "sok-reader: a SOK battery to Home Assistant"),
    (
        "eero-reader",
        "eero-reader: the eero network to Home Assistant",
    ),
    (
        "ecoflow-reader",
        "ecoflow-reader: an EcoFlow power station to Home Assistant",
    ),
];

/// The spec keeps the `host:` text the pages were stamped with.
fn programs(v: &mut Vec<Item>) {
    for (id, what) in PROGRAMS {
        v.push(Item::new("command", *id, *what, format!("host: {what}")));
    }
}

fn config(v: &mut Vec<Item>) {
    let mut add = |file: &str, key: String, what: &str| {
        v.push(Item::new(
            "config-key",
            format!("{file}.{key}"),
            format!("{file} config key `{key}`"),
            format!("config {file} {key}: {what}"),
        ));
    };
    for (k, what) in flynnosd::config::KEYS {
        add("flynnosd", (*k).to_string(), what);
    }
    for (k, what) in flynnos_config::gem::KEYS {
        add("flynnos", (*k).to_string(), what);
    }
    // the flynnos-periscope service's own config file (`[webhook]`, FT-181)
    for (k, what) in flynnos_periscope::WEBHOOK_KEYS {
        add("periscope", format!("webhook.{k}"), what);
    }
    // the flynnos-resolver service's own config file (`[resolver]`, FT-242)
    for (k, what) in flynnos_resolver::KEYS {
        add("resolver", (*k).to_string(), what);
    }
}

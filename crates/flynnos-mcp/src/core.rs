//! The server core: tool dispatch over the kernel, independent of the
//! transport so it can be tested without a client. Reads go through an
//! `ItemReader`; every write is a call to `Tron` (the only writer).

use crate::result::{self, error, read_ok};
use crate::tools::{self, ToolDef};
use crate::validate::{self, ArgError};
use flynnos_items::canon::hash_value;
use flynnos_items::model::{Actor, HistEntry, ItemState, View};
use flynnos_items::plan::{fmt_id, parse_id};
use flynnos_items::store::ItemReader;
use flynnos_platform::HomeZone;
pub use flynnos_sextant::Door;
use flynnos_sextant::Sextant;
use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

pub const DEFAULT_MAX_BYTES: usize = 24_000;
pub use flynnos_tron::PLAN_TTL_MS;

#[derive(Clone, Debug)]
pub struct Config {
    pub read_only: bool,
    /// Used when the transport gives no identity (stdio: from flags or env).
    pub default_actor: Option<Actor>,
    /// The default actor is the owner as a person ([`flynnos_auth::client::HUMAN_NAME`]):
    /// its writes carry role `human`. Set only by the server's own
    /// configuration (the forced command's `--human`, or the hub hello of
    /// that client), never from a request, so no caller can claim it.
    pub human: bool,
    /// How times shown to people are rendered (F-013). Stored instants stay
    /// UTC; every `t` stays UTC milliseconds and a `t_local` beside it carries
    /// the home-zone text.
    pub time_zone: HomeZone,
}

/// Who is calling. Self-asserted: from config (stdio) or request headers
/// (HTTP). There is no authentication of the name yet.
#[derive(Clone, Debug)]
pub struct Ident {
    pub actor: Option<Actor>,
    /// How the caller reached the server. Set by the transport, never by an
    /// argument; it is recorded on a session when one is minted.
    pub door: Door,
    /// A remote caller's effective scopes (its grant ∩ its client's config),
    /// checked on every call. `None` for a local client (stdio, the hub
    /// socket, loopback HTTP), which only the server's `read_only` limits.
    pub scopes: Option<flynnos_auth::ScopeSet>,
}

impl Default for Ident {
    fn default() -> Ident {
        Ident {
            actor: None,
            door: Door::Local,
            scopes: None,
        }
    }
}

impl Ident {
    /// A local caller with this actor.
    pub fn local(actor: Option<Actor>) -> Ident {
        Ident {
            actor,
            door: Door::Local,
            scopes: None,
        }
    }

    /// The scope a call to a tool (`write` = the tool's write flag) needs
    /// that this caller lacks, if any.
    pub fn missing_scope(&self, write: bool) -> Option<&'static str> {
        self.scopes.as_ref().and_then(|s| s.missing_for_tool(write))
    }

    /// May this caller see (and call) this tool?
    pub fn may_use(&self, t: &ToolDef) -> bool {
        self.missing_scope(t.write).is_none()
    }

    /// The device scopes this caller holds: all of them for a local client,
    /// a remote caller's grant otherwise (devices.md §4.4).
    pub fn devices_grant(&self) -> flynnos_devices::Grant {
        match &self.scopes {
            None => flynnos_devices::Grant::all(),
            Some(s) => flynnos_devices::Grant::from_scopes(s.iter()),
        }
    }
}

/// What the remote auth layer puts on an HTTP request: the only identity a
/// remote request has (headers are ignored when it is present).
#[derive(Clone, Debug)]
pub struct RemoteIdentity {
    pub agent: String,
    pub session: String,
    pub scopes: flynnos_auth::ScopeSet,
}

/// The built-in `get` registry for this machine's status (RECOGNIZER). The
/// others: [`crate::logs::REGISTRY`] and each plugin's `Schema::registries`.
pub const SYSTEM_REGISTRY: &str = "@system";
pub use crate::gem::REGISTRIES;

pub struct Core<S: disc::Store> {
    /// Reads only.
    pub store: ItemReader<S>,
    /// The kernel: every write goes through it.
    pub tron: Arc<flynnos_tron::Tron<S>>,
    pub cfg: Config,
    pub catalog: Vec<ToolDef>,
    /// RECOGNIZER, read by `get {"ids":["@system"]}`. Read-only telemetry: it never
    /// touches the store and does not go through TRON. Until the MCP server
    /// runs inside GRID (gridd, currently flynnosd) it has its own collector
    /// here, ticked by the calls themselves; inside GRID it will share the
    /// daemon's ([`Core::with_system`]).
    pub system: Arc<recognizer::SystemStatus>,
    /// Whether `system` is GRID's shared collector (reported as `collector`).
    pub system_shared: bool,
    /// LIGHTCYCLE: every call is recorded here (see `activity`).
    pub activity: Arc<lightcycle::Feed>,
    /// The names the server defines, for LIGHTCYCLE's argument pointers
    /// (built on first use).
    pub(crate) known_names: std::sync::OnceLock<std::collections::BTreeSet<String>>,
    /// I/O TOWER, read with `find {view:"logs"}` and `get @logs`. Its own bus
    /// until the server runs inside GRID (gridd, currently flynnosd) and
    /// shares that one ([`Core::with_logs`]).
    pub logs: Arc<iotower::LogBus>,
    /// Tool calls running now, across every client of this kernel: a
    /// service that stops waits for them (see `hub::drain`), so it never
    /// exits in the middle of a write.
    pub calls_in_flight: Arc<std::sync::atomic::AtomicUsize>,
    /// The device hub (devices.md): `get @devices` and `get @device/<id>`,
    /// and `device` ops in `plan`/`apply`. `None`: this box has no devices.
    pub devices: Option<Arc<flynnos_devices::Hub>>,
    /// The "Up" results (docs/design/plugins.md): `get @health`, and the
    /// `up` field of `@system`. `None`: no checker runs here.
    pub up: Option<flynnos_devices::health::Board>,
    /// The blob store and upload roots (`upload`, WP-8a). `None`: this
    /// server has no blob store and `upload` is `not_supported`.
    pub uploads: Option<Arc<crate::blobs::Uploads>>,
    /// The shared viewer's renderer (F-024): set with the blob store,
    /// caching beside it (`previews/`).
    pub viewer: Option<Arc<flynnos_preview::viewer::Viewer>>,
    /// Where attachment previews come from (the host's preview service and
    /// cache). `None`: attachment rows carry no `preview`.
    pub previews: Option<Arc<dyn crate::blobs::PreviewSource>>,
    /// Sessions and the read log (`sessions.rs`). `None`: this server keeps
    /// none, a `session` argument is accepted and ignored, and every call
    /// behaves as it did before sessions existed.
    pub sextant: Option<Arc<Sextant>>,
    /// How this core's stdio-style clients reached it (a hub client's hello,
    /// else the process environment). HTTP and remote callers carry their own.
    pub door: Door,
}

/// Counts one call in flight until dropped.
pub struct InFlight(Arc<std::sync::atomic::AtomicUsize>);

impl InFlight {
    pub fn new(n: &Arc<std::sync::atomic::AtomicUsize>) -> Self {
        n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        InFlight(Arc::clone(n))
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

pub(crate) fn id_str<S: disc::Store>(core: &Core<S>, v: &View, id: u64) -> String
where
    S::Error: std::fmt::Debug,
{
    fmt_id(&**core.store.schema(), v, id)
}

pub(crate) fn vtok(n: u32) -> String {
    flynnos_items::engine::version_token(n)
}

/// An item's one-line name: `title`, or a ticket's `subject`.
pub(crate) fn title_of(it: &ItemState) -> Value {
    it.fields
        .get("title")
        .or_else(|| it.fields.get("subject"))
        .or_else(|| it.fields.get("name"))
        .cloned()
        .unwrap_or(Value::Null)
}

pub(crate) fn parse_marker(s: &str) -> Option<u64> {
    s.strip_prefix("m:")?.parse().ok()
}

fn bytes(v: &Value) -> usize {
    v.to_string().len()
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(tron: Arc<flynnos_tron::Tron<S>>, cfg: Config) -> Self {
        Self::with_activity(tron, cfg, lightcycle::FeedConfig::default())
    }

    /// [`Core::new`] with LIGHTCYCLE settings (ring size, idle gap, ...).
    pub fn with_activity(
        tron: Arc<flynnos_tron::Tron<S>>,
        cfg: Config,
        activity: lightcycle::FeedConfig,
    ) -> Self {
        Core {
            store: tron.reader(),
            tron,
            cfg,
            catalog: tools::catalog(),
            system: Arc::new(recognizer::SystemStatus::platform()),
            system_shared: false,
            activity: Arc::new(lightcycle::Feed::new(activity)),
            known_names: std::sync::OnceLock::new(),
            logs: Arc::new(iotower::LogBus::system()),
            calls_in_flight: Default::default(),
            devices: None,
            up: None,
            uploads: None,
            viewer: None,
            previews: None,
            sextant: None,
            door: Door::Local,
        }
    }

    /// The same kernel, feeds and catalog for another client with its own
    /// configuration (identity, read-only, zone): the shared ledger service
    /// gives each connection one of these.
    pub fn for_client(&self, cfg: Config) -> Self {
        Core {
            store: self.tron.reader(),
            tron: Arc::clone(&self.tron),
            cfg,
            catalog: tools::catalog(),
            system: Arc::clone(&self.system),
            system_shared: self.system_shared,
            activity: Arc::clone(&self.activity),
            known_names: std::sync::OnceLock::new(),
            logs: Arc::clone(&self.logs),
            calls_in_flight: Arc::clone(&self.calls_in_flight),
            devices: self.devices.clone(),
            up: self.up.clone(),
            uploads: self.uploads.clone(),
            viewer: self.viewer.clone(),
            previews: self.previews.clone(),
            sextant: self.sextant.clone(),
            door: self.door,
        }
    }

    /// Read (and report refused calls to) a shared log bus.
    pub fn with_logs(mut self, bus: Arc<iotower::LogBus>) -> Self {
        self.logs = bus;
        self
    }

    /// Use another system status: GRID's shared collector, or the fake
    /// ARCADE twin in tests. `shared` says whether it is GRID's.
    pub fn with_system(mut self, system: Arc<recognizer::SystemStatus>, shared: bool) -> Self {
        self.system = system;
        self.system_shared = shared;
        self
    }

    /// Show previews on attachment rows and ask for them on upload.
    pub fn with_previews(mut self, p: Arc<dyn crate::blobs::PreviewSource>) -> Self {
        self.previews = Some(p);
        self
    }

    /// Store uploads here (the `upload` tool).
    /// The viewer (`get @view/...`, page pictures) comes with it: the
    /// installed preview worker, caching in `previews` beside the store.
    pub fn with_uploads(mut self, up: crate::blobs::Uploads) -> Self {
        if self.viewer.is_none() {
            let cache = up.dir.with_file_name("previews");
            self.viewer = Some(Arc::new(flynnos_preview::viewer::Viewer::discover(cache)));
        }
        self.uploads = Some(Arc::new(up));
        self
    }

    /// Use this viewer (tests: a worker built elsewhere, or none).
    pub fn with_viewer(mut self, v: flynnos_preview::viewer::Viewer) -> Self {
        self.viewer = Some(Arc::new(v));
        self
    }

    /// Serve this device hub (`get @devices`, `get @device/<id>`).
    pub fn with_devices(mut self, hub: Arc<flynnos_devices::Hub>) -> Self {
        self.devices = Some(hub);
        self
    }

    /// Serve the "Up" results (`get @health`, `@system`'s `up`).
    pub fn with_up(mut self, board: flynnos_devices::health::Board) -> Self {
        self.up = Some(board);
        self
    }

    pub fn instructions(&self) -> String {
        server_instructions()
    }

    /// Dispatch one tool call. `args` is the raw arguments object.
    /// Is `name` a tool of this server? An unknown name is a protocol error
    /// (JSON-RPC -32602) at the transport, not a tool result.
    pub fn knows(&self, name: &str) -> bool {
        self.catalog.iter().any(|t| t.name == name)
    }

    /// Every call is recorded on [`Core::activity`]; the transport passes
    /// its turn key and session through [`Core::call_with`].
    pub fn call(
        &self,
        name: &str,
        args: Option<Map<String, Value>>,
        who: &Ident,
    ) -> CallToolResult {
        self.call_with(name, args, who, &crate::activity::CallMeta::default())
    }

    /// One call, and one `mcp` line on the log feed when it is refused
    /// (unknown tool, arguments refused by the schema, or refused by the
    /// handler).
    pub(crate) fn dispatch(
        &self,
        name: &str,
        args: Option<Map<String, Value>>,
        who: &Ident,
    ) -> CallToolResult {
        let r = self.dispatch_inner(name, args, who);
        self.log_refused(name, who, &r);
        r
    }

    fn dispatch_inner(
        &self,
        name: &str,
        args: Option<Map<String, Value>>,
        who: &Ident,
    ) -> CallToolResult {
        let Some(def) = self.catalog.iter().find(|t| t.name == name) else {
            let names: Vec<&str> = self.catalog.iter().map(|t| t.name).collect();
            return error(
                "invalid_argument",
                format!("unknown tool {name}; tools: {}", names.join(", ")),
                json!({}),
                &[],
            );
        };
        if let Some(need) = who.missing_scope(def.write) {
            return error(
                "not_permitted",
                format!("this connection's grant does not include {need}; nothing was done"),
                json!({"needs_scope": need}),
                &[],
            );
        }
        let mut args = Value::Object(args.unwrap_or_default());
        let mut errs = Vec::new();
        validate::check(&def.schema, &args, "", &mut errs);
        if !errs.is_empty() {
            return arg_refused(def, &errs);
        }
        // the device registries need devices:read on top of flynnos:read
        if name == "get"
            && !who.devices_grant().read
            && args["ids"].as_array().is_some_and(|l| {
                l.iter().filter_map(Value::as_str).any(|i| {
                    i == "@devices"
                        || i.starts_with("@device/")
                        || i == "@health"
                        || i.starts_with("@health/")
                })
            })
        {
            return error(
                "not_permitted",
                "this connection's grant does not include devices:read; nothing was done",
                json!({"needs_scope": flynnos_auth::scope::DEVICES_READ}),
                &[],
            );
        }
        // the session argument is the sextant's: handlers never see it
        let handle = crate::sessions::take_handle(&mut args);
        let ctx = self.open_call(def, &args, who, handle);
        let who = &ctx.who;
        let r = match name {
            "brief" => self.brief(&args),
            "find" => self.with_seen(self.find(&args), &args, who, false),
            "get" => self.with_seen(self.get(&args, who), &args, who, true),
            "history" => self.history(&args),
            "plan" => self.plan(&args, who),
            "apply" => self.apply(&args, who),
            "claim" => self.claim(&args, who),
            "release" => self.release(&args, who),
            "comment" => self.comment(&args, who),
            "upload" => self.upload(&args, who),
            _ => error("internal_error", "tool has no handler", json!({}), &[]),
        };
        self.log_reads(name, &ctx, &r);
        r
    }

    /// A refused call goes to the log feed as one `mcp` line: tool, agent and
    /// error code only, never the arguments.
    fn log_refused(&self, name: &str, who: &Ident, r: &CallToolResult) {
        if r.is_error != Some(true) {
            return;
        }
        let code = r
            .structured_content
            .as_ref()
            .and_then(|v| v.pointer("/error/code"))
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        self.note_refused(name, who, code);
    }

    /// Record a refused call on the log feed: tool, agent and code only.
    /// The transport calls this for a tool name it does not know.
    pub fn note_refused(&self, name: &str, who: &Ident, code: &str) {
        // a made-up tool name is shown short and cleaned, never in full
        let shown: String = name
            .chars()
            .take(64)
            .map(|c| if c.is_ascii_graphic() { c } else { '?' })
            .collect();
        let name = shown.as_str();
        let agent = who.actor.as_ref().map_or("-", |a| a.agent.as_str());
        self.logs.log(
            "mcp",
            iotower::Level::Warn,
            "tool call refused",
            &[("tool", name), ("agent", agent), ("code", code)],
        );
    }

    /// The registry `id` (`@system`, ...) as a `get` item, or None when
    /// there is no such registry (F-023: plugins add registries to `get`,
    /// not new tools).
    ///
    /// `@system` is RECOGNIZER's last published snapshot, refreshed first if
    /// no other tick is running (never waiting on one). `view` full or
    /// history, or `history` in `fields`, adds the sparkline history; other
    /// `fields` pick top-level keys.
    pub(crate) fn registry_item(
        &self,
        id: &str,
        view: &str,
        sel: &Option<Vec<String>>,
        who: &Ident,
        max_bytes: usize,
    ) -> Option<Value> {
        match id {
            SYSTEM_REGISTRY => {
                self.system.try_refresh();
                let history = matches!(view, "full" | "history")
                    || sel
                        .as_ref()
                        .is_some_and(|l| l.iter().any(|f| f == "history"));
                let mut snap = self.system.json(history);
                snap["collector"] = json!(if self.system_shared { "gridd" } else { "own" });
                // the device hub's head count (configured devices only: the
                // hub reads configuration and never contacts a device); null
                // when this connection may not read devices
                snap["devices"] = if who.devices_grant().read {
                    json!({"configured": self.devices.as_ref().map_or(0, |h| h.device_ids().count())})
                } else {
                    Value::Null
                };
                // the Up list (the same as `get @health`); null when this
                // connection may not read devices or no checker runs
                snap["up"] = match (&self.up, who.devices_grant().read) {
                    (Some(b), true) => b.read("@health", now_ms()).unwrap_or(Value::Null),
                    _ => Value::Null,
                };
                if let (Some(l), Some(m)) = (sel, snap.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|f| f == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": snap}))
            }
            crate::logs::REGISTRY => Some(self.logs_registry()),
            crate::sessions::REGISTRY => {
                let mut f = self.sessions_registry();
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            "@activity" => {
                let mut f = self.activity_registry(who, max_bytes);
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            // GEM pages, embedded in this binary (read-only, no store)
            crate::gem_pages::INDEX => {
                let mut f = crate::gem_pages::index();
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            _ if id.starts_with(crate::gem_pages::PAGE_PREFIX) => {
                let mut f = crate::gem_pages::page(id)?;
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            // the device hub's registries (devices.md §5.1)
            _ if id == "@devices" || id.starts_with("@device/") => {
                let mut f = self.devices.as_ref()?.read(id)?;
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            // "Up": the health of every target (docs/design/plugins.md)
            _ if id == "@health" || id.starts_with("@health/") => {
                let mut f = match &self.up {
                    Some(b) => b.read(id, now_ms())?,
                    None if id == "@health" => {
                        json!({"targets": [], "worst": null, "checked": 0, "off": 0})
                    }
                    None => return None,
                };
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            // the shared viewer (F-024): `@view/sha256:<hex>[/page/N|/text]`
            _ if id.starts_with("@view/") => self.view_registry(id, max_bytes),
            // the plugins' registries (`@kinds`, `@categories`, `@tags`)
            _ => self
                .store
                .read(|v, now| self.store.schema().registry(v, now, id))
                .map(|mut f| {
                    if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                        m.retain(|k, _| l.iter().any(|x| x == k));
                    }
                    json!({"id": id, "kind": "registry", "fields": f})
                }),
        }
    }

    /// Parse an id argument, reporting its pointer.
    pub(crate) fn id_arg(&self, v: &Value, path: &str) -> Result<u64, ArgError> {
        let s = v.as_str().unwrap_or("");
        parse_id(&**self.store.schema(), s).map_err(|m| ArgError {
            argument: path.into(),
            code: "invalid_argument",
            message: m,
        })
    }

    pub(crate) fn max_bytes(args: &Value) -> usize {
        args.get("max_bytes")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(DEFAULT_MAX_BYTES)
    }

    // ------------------------------------------------------------ items as JSON

    fn want(fields: &Option<Vec<String>>, f: &str) -> bool {
        fields.as_ref().is_none_or(|l| l.iter().any(|x| x == f))
    }

    /// The fields object of an item, limited to `sel` (or the summary fields).
    /// Is a field of this name Sensitive in any kind?
    pub(crate) fn is_sensitive_name(&self, name: &str) -> bool {
        self.store.schema().kinds().iter().any(|k| {
            k.field(name)
                .is_some_and(|f| flynnos_items::schema::is_sensitive(&f.ty))
        })
    }

    /// The value of field `name` as a read may show it: sensitive values are
    /// always masked for now (an owner-only full view comes later).
    pub(crate) fn shown(&self, name: &str, v: Value) -> Value {
        if self.is_sensitive_name(name) {
            json!(flynnos_items::schema::MASK)
        } else {
            v
        }
    }

    fn mask_map(&self, m: &Map<String, Value>) -> Value {
        Value::Object(
            m.iter()
                .map(|(k, v)| (k.clone(), self.shown(k, v.clone())))
                .collect(),
        )
    }

    fn field_obj(&self, it: &ItemState, sel: &Option<Vec<String>>, all_default: bool) -> Value {
        let mut m = Map::new();
        match sel {
            Some(l) => {
                for f in l {
                    if let Some(v) = it.fields.get(f) {
                        m.insert(f.clone(), v.clone());
                    }
                }
            }
            None if all_default => m = it.fields.clone(),
            None => {
                for f in self.store.schema().summary_fields_of(&it.kind) {
                    if let Some(v) = it.fields.get(&f) {
                        m.insert(f, v.clone());
                    }
                }
            }
        }
        self.mask_map(&m)
    }

    fn claim_json(&self, v: &View, id: u64, now: i64) -> Value {
        match v.live_claim(id, now) {
            Some(c) => {
                json!({"id": format!("cl-{}", c.no), "holder": c.holder.agent, "session": c.holder.session,
                "expires_in_s": ((c.expires_ms - now).max(0) / 1000), "generation": v.item_gen.get(&id), "note": c.note})
            }
            None => Value::Null,
        }
    }

    /// An instant (ms since 1970 UTC) as home-zone text with its offset.
    pub(crate) fn local(&self, t: i64) -> String {
        self.cfg.time_zone.format(t)
    }

    fn who_json(&self, m: &flynnos_items::model::Meta) -> Value {
        json!({"agent": m.agent, "session": m.session, "t": m.t, "t_local": self.local(m.t)})
    }

    /// One item in a view. `sel` limits fields.
    pub(crate) fn item_json(
        &self,
        v: &View,
        it: &ItemState,
        view: &str,
        sel: &Option<Vec<String>>,
        now: i64,
    ) -> Value {
        let id = id_str(self, v, it.id);
        let mut o = Map::new();
        o.insert("id".into(), json!(id));
        o.insert("kind".into(), json!(it.kind));
        o.insert("v".into(), json!(vtok(it.version)));
        if it.voided {
            o.insert("voided".into(), json!(true));
        }
        if view == "history" {
            let n = 20;
            let h: Vec<Value> = it
                .history
                .iter()
                .rev()
                .take(n)
                .map(|h| self.hist_json_pub(v, it.id, h))
                .collect();
            o.insert("history".into(), json!(h));
            if it.history.len() > n {
                o.insert("history_omitted".into(), json!(it.history.len() - n));
                o.insert(
                    "history_more".into(),
                    json!({"tool": "history", "arguments": {"id": id}}),
                );
            }
            return Value::Object(o);
        }
        o.insert("fields".into(), self.field_obj(it, sel, view == "full"));
        if view == "summary" {
            if Self::want(sel, "state") || sel.is_none() {
                o.insert(
                    "state".into(),
                    json!(if it.closed.is_some() {
                        "closed"
                    } else {
                        "open"
                    }),
                );
            }
            if let Some(p) = it.parent {
                o.insert("parent".into(), json!(id_str(self, v, p)));
            }
            if let Some(c) = v.live_claim(it.id, now) {
                o.insert("held_by".into(), json!(c.holder.agent));
            }
            return Value::Object(o);
        }
        // work and full: the model's computed fields (never stored)
        let computed = self.store.schema().computed(v, it, now);
        if !computed.is_empty() {
            let c: Map<String, Value> = computed
                .into_iter()
                .filter(|(k, _)| Self::want(sel, k) || sel.is_none())
                .collect();
            if !c.is_empty() {
                o.insert("computed".into(), Value::Object(c));
            }
        }
        o.insert(
            "state".into(),
            json!(if it.closed.is_some() {
                "closed"
            } else {
                "open"
            }),
        );
        if let Some(c) = &it.closed {
            o.insert(
                "closed".into(),
                json!({"resolution": c.resolution, "by": c.agent, "t": c.t, "t_local": self.local(c.t)}),
            );
        }
        o.insert(
            "parent".into(),
            it.parent
                .map(|p| json!(id_str(self, v, p)))
                .unwrap_or(Value::Null),
        );
        let table = self.store.schema().link_table();
        // judged per link, so a read of one item does not scan every link
        let is_gone = |no: u64| v.links.get(no).is_some_and(|r| v.link_dangles(r));
        let out_links: Vec<Value> = v
            .links_out(it.id)
            .into_iter()
            .map(|r| {
                let mut j = json!({"lk": r.display(), "type": r.ty, "to": r.to.to_string()});
                if let Some(rule) = table.get(&r.ty) {
                    j["says"] = json!(rule.phrase(false));
                }
                if let Some(n) = &r.note {
                    j["note"] = json!(n);
                }
                if let Some(a) = &r.anchor {
                    j["anchor"] = a.clone();
                }
                if let Some(m) = &r.meta {
                    j["meta"] = m.clone();
                }
                if r.unverified {
                    j["unverified"] = json!(true);
                }
                if is_gone(r.no) {
                    j["dangling"] = json!(true);
                }
                j
            })
            .collect();
        o.insert("links".into(), json!(out_links));
        // the backlinks are derived from the same records, not a second write
        let inbound: Vec<Value> = v
            .backlinks(it.id)
            .into_iter()
            .map(|r| {
                let mut j = json!({"lk": r.display(), "type": r.ty, "from": r.from.to_string()});
                if let Some(rule) = table.get(&r.ty) {
                    j["says"] = json!(rule.phrase(true));
                }
                if let Some(n) = &r.note {
                    j["note"] = json!(n);
                }
                if is_gone(r.no) {
                    j["dangling"] = json!(true);
                }
                j
            })
            .collect();
        o.insert("linked_from".into(), json!(inbound));
        let att = crate::blobs::attachment_rows(v, it.id, self.previews.as_deref(), view == "full");
        if !att.is_empty() || view == "full" {
            o.insert("attachments".into(), json!(att));
        }
        o.insert("claim".into(), self.claim_json(v, it.id, now));
        let kids: Vec<Value> = v.children.get(&it.id).map(|s| s.iter().filter_map(|c| v.items.get(c)).filter(|c| !c.voided).map(|c| json!({"id": id_str(self, v, c.id), "v": vtok(c.version), "title": title_of(c), "state": if c.closed.is_some() {"closed"} else {"open"}})).collect()).unwrap_or_default();
        if !kids.is_empty() || view == "full" {
            o.insert("children".into(), json!(kids));
        }
        let blockers: Vec<String> = v
            .open_blockers(it.id)
            .into_iter()
            .map(|b| id_str(self, v, b))
            .collect();
        o.insert("blocked_by".into(), json!(blockers));
        let cs = v.comments.get(&it.id);
        o.insert("comments".into(), json!({"count": cs.map(Vec::len).unwrap_or(0),
            "last": cs.and_then(|c| c.last()).map(|c| json!({"no": c.no, "by": c.meta.agent, "t": c.meta.t, "t_local": self.local(c.meta.t), "body": c.body}))}));
        if view == "full" {
            o.insert("created".into(), self.who_json(&it.created));
            o.insert("updated".into(), self.who_json(&it.updated));
        }
        Value::Object(o)
    }

    pub(crate) fn hist_json_pub(&self, v: &View, id: u64, h: &HistEntry) -> Value {
        let mut o = json!({"seq": h.seq, "v": vtok(h.version), "t": h.meta.t, "t_local": self.local(h.meta.t), "agent": h.meta.agent, "session": h.meta.session,
            "op": h.ev.name(), "changed": h.ev.changed(), "receipt": format!("rc-{}", h.meta.rc), "id": id_str(self, v, id)});
        use flynnos_items::model::Event::*;
        match &h.ev {
            Patched { set, unset, before } => {
                o["to"] = self.mask_map(set);
                o["from"] = self.mask_map(before);
                if !unset.is_empty() {
                    o["unset"] = json!(unset);
                }
            }
            KindChanged {
                from,
                to,
                set,
                unset,
                before,
            } => {
                o["kind"] = json!({"from": from, "to": to});
                o["to"] = self.mask_map(set);
                o["from"] = self.mask_map(before);
                if !unset.is_empty() {
                    o["unset"] = json!(unset);
                }
            }
            Tagged { add, remove } => {
                o["add"] = json!(add);
                o["remove"] = json!(remove);
            }
            Moved { from, to } => {
                o["from"] = from
                    .map(|p| json!(id_str(self, v, p)))
                    .unwrap_or(Value::Null);
                o["to"] = to.map(|p| json!(id_str(self, v, p))).unwrap_or(Value::Null);
            }
            Closed { resolution } => o["resolution"] = json!(resolution),
            ClaimReleased {
                claim,
                owner,
                reason,
            } => {
                // the owner ended someone's claim (tickets spec §8.2.2)
                o["claim"] = json!(format!("cl-{claim}"));
                o["by"] = json!(if *owner {
                    "owner"
                } else {
                    h.meta.agent.as_str()
                });
                if let Some(c) = v.claims.get(claim) {
                    o["holder"] = json!({"agent": c.holder.agent, "session": c.holder.session});
                }
                if let Some(r) = reason {
                    o["reason"] = json!(r);
                }
            }
            LinkAdded { link } | LinkRemoved { link } => {
                o["link"] = json!({"type": link.ty, "to": link.to});
                if let Some(r) = v
                    .links
                    .records()
                    .find(|r| r.seq == h.seq || r.removed.as_ref().is_some_and(|x| x.seq == h.seq))
                {
                    o["link"]["lk"] = json!(r.display());
                }
            }
            _ => {}
        }
        // who wrote it and why, from the write's engine record: the role
        // TRON gave the writer, and the reasons its ops gave (F-015 #5)
        if let Some(j) = v.journal.get(&h.meta.rc) {
            if let Some(r) = j.blob.get("role").and_then(Value::as_str) {
                o["role"] = json!(r);
            }
            let mut reasons: Vec<&str> = Vec::new();
            if let Some(m) = j.blob.get("reasons").and_then(Value::as_object) {
                reasons.extend(m.values().filter_map(Value::as_str));
            }
            if let Some(st) = j.blob.pointer("/intent/steps").and_then(Value::as_array) {
                reasons.extend(
                    st.iter()
                        .filter_map(|s| s.pointer("/args/reason")?.as_str()),
                );
            }
            reasons.dedup();
            match reasons.as_slice() {
                [] => {}
                [one] => o["reason"] = json!(one),
                many => o["reasons"] = json!(many),
            }
        }
        o
    }

    // ---------------------------------------------------------------- brief

    fn brief(&self, args: &Value) -> CallToolResult {
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10) as usize;
        let since = match args.get("since").and_then(Value::as_str) {
            None => None,
            Some(s) => match parse_marker(s) {
                Some(n) => Some(n),
                None => {
                    return error(
                        "invalid_argument",
                        format!("{s:?} is not a marker; markers look like \"m:120\""),
                        json!({}),
                        &[ArgError {
                            argument: "/since".into(),
                            code: "invalid_argument",
                            message: "use a marker a brief returned".into(),
                        }],
                    );
                }
            },
        };
        let schema = self.store.schema().clone();
        let out = self.store.read(|v, now| {
            // registry kinds (categories) are read through their registry
            // what a plain read shows: listed kinds, nothing hidden (an
            // unconfirmed import)
            let shown = |it: &ItemState| !it.voided && schema.listed(&it.kind) && schema.hidden_unless(it).is_none();
            let open = |it: &&ItemState| it.closed.is_none() && shown(it);
            let mut by_kind: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
            for it in v.items.values().filter(|i| shown(i)) {
                let e = by_kind.entry(it.kind.as_str()).or_default();
                if it.closed.is_some() { e.1 += 1 } else { e.0 += 1 }
            }
            let counts: Map<String, Value> = by_kind.into_iter().map(|(k, (o, c))| (k.to_owned(), json!({"open": o, "closed": c}))).collect();
            // in progress: live claims
            let mut claims: Vec<Value> = Vec::new();
            for c in v.claims.values().filter(|c| c.live(now)) {
                let items: Vec<Value> = c.items.keys().filter(|i| v.live_claim(**i, now).is_some_and(|x| x.no == c.no)).filter_map(|i| v.items.get(i)).map(|it| json!({"id": id_str(self, v, it.id), "title": title_of(it)})).collect();
                if !items.is_empty() {
                    claims.push(json!({"claim": format!("cl-{}", c.no), "holder": c.holder.agent, "session": c.holder.session, "expires_in_s": (c.expires_ms - now).max(0) / 1000, "items": items}));
                }
            }
            // blocked
            let blocked: Vec<Value> = v.items.values().filter(open).filter_map(|it| {
                let b = v.open_blockers(it.id);
                (!b.is_empty()).then(|| json!({"id": id_str(self, v, it.id), "title": title_of(it), "blocked_by": b.iter().map(|x| id_str(self, v, *x)).collect::<Vec<_>>()}))
            }).collect();
            // links with an end that was voided: stored, hidden, listed here
            // until someone unlinks them or reopens the item
            let dangling: Vec<Value> = v.dangling().into_iter().map(|d| json!({
                "link": format!("LK-{}", d.no), "type": d.ty,
                "from": d.from.to_string(), "to": d.to.to_string(),
                "gone": d.end.to_string(),
                "fix": {"op": "unlink", "link": format!("LK-{}", d.no)}
            })).collect();
            // suggested next: open, unblocked, unclaimed, no open children
            // most urgent first when the model computes urgency, else by id
            let by_urgency = schema.computed_fields().iter().any(|f| f == "urgency");
            let mut cands: Vec<(f64, &ItemState)> = v.items.values().filter(open)
                .filter(|it| v.open_blockers(it.id).is_empty() && v.live_claim(it.id, now).is_none())
                .filter(|it| !v.children.get(&it.id).is_some_and(|c| c.iter().any(|k| v.is_open(*k))))
                // with urgency, only kinds that compute one (tickets): no
                // other kind's computed fields are worked out here
                .filter_map(|it| if !by_urgency { Some((0.0, it)) } else if schema.computes(&it.kind, "urgency") { schema.computed(v, it, now).get("urgency").and_then(Value::as_f64).map(|u| (u, it)) } else { None })
                .collect();
            if by_urgency {
                cands.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
            }
            let next: Vec<Value> = cands.into_iter().take(limit).map(|(u, it)| {
                let mut j = json!({"id": id_str(self, v, it.id), "v": vtok(it.version), "title": title_of(it)});
                if by_urgency {
                    j["urgency"] = json!(u);
                }
                j
            }).collect();
            let sections = schema.brief(v, now, limit, since);
            // changes since the marker
            let marker = v.last_seq;
            // inclusive lower bound: seq 0 is a real event, so a young ledger shows it
            let lo = since.map_or_else(|| marker.saturating_sub(39), |s| s.saturating_add(1));
            let floor = lo.saturating_sub(1);
            let mut ch: Vec<(u64, Value)> = Vec::new();
            for it in v.items.values() {
                for h in it.history.iter().filter(|h| h.seq >= lo) {
                    ch.push((h.seq, self.hist_json_pub(v, it.id, h)));
                }
            }
            for list in v.comments.values() {
                for c in list.iter().filter(|c| c.seq >= lo) {
                    ch.push((c.seq, json!({"seq": c.seq, "op": "comment", "agent": c.meta.agent, "t": c.meta.t, "t_local": self.local(c.meta.t), "id": id_str(self, v, c.item), "body": c.body.chars().take(120).collect::<String>()})));
                }
            }
            ch.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
            let total = ch.len();
            let recent: Vec<Value> = ch.into_iter().take(limit).map(|(_, j)| j).collect();
            // the model adds its own sections (tickets: needs Flynn, overdue, ...)
            let out = json!({
                "marker": format!("m:{marker}"),
                "home_zone": self.cfg.time_zone.name(),
                "now_local": self.local(now),
                "today": self.cfg.time_zone.date(now),
                "model": self.store.schema().describe(),
                "counts": counts,
                "in_progress": claims,
                "blocked": blocked.iter().take(limit).collect::<Vec<_>>(),
                "blocked_total": blocked.len(),
                "dangling": dangling.iter().take(limit).collect::<Vec<_>>(),
                "dangling_total": dangling.len(),
                "changes": {"since": since.map(|s| format!("m:{s}")), "total": total, "shown": recent.len(), "recent": recent,
                    "more": if total > limit {
                        // history's since is exclusive: before seq 0 there is no marker, so omit it
                        if lo == 0 { json!({"tool": "history", "arguments": {"limit": 50}}) }
                        else { json!({"tool": "history", "arguments": {"since": format!("m:{floor}"), "limit": 50}}) }
                    } else { Value::Null }},
                "next": next
            });
            let mut out = out;
            if let Some(o) = out.as_object_mut() {
                for (k, x) in sections {
                    o.entry(k).or_insert(x);
                }
            }
            out
        });
        read_ok(out)
    }
}

pub(crate) fn arg_refused(def: &ToolDef, errs: &[ArgError]) -> CallToolResult {
    let msg = if errs.len() == 1 {
        errs[0].message.clone()
    } else {
        format!(
            "{} problems with the arguments; nothing was done",
            errs.len()
        )
    };
    if def.write {
        result::write_refused(
            def.name,
            "invalid_argument",
            msg,
            json!({}),
            json!({"argument": errs[0].argument, "argument_errors": errs.iter().map(|a| json!({"argument": a.argument, "code": a.code, "message": a.message})).collect::<Vec<_>>()}),
        )
    } else {
        error(
            "invalid_argument",
            msg,
            json!({"example": def.description.split("Example").nth(1).map(|s| format!("Example{}", s.split(". ").next().unwrap_or(""))) }),
            errs,
        )
    }
}

pub(crate) fn qhash(args: &Value, skip: &[&str]) -> String {
    let mut m = args.as_object().cloned().unwrap_or_default();
    for k in skip {
        m.remove(*k);
    }
    hash_value(&Value::Object(m))[..8].to_owned()
}

pub(crate) fn size_of(v: &Value) -> usize {
    bytes(v)
}

/// The server instructions (sent at initialize; counted in the token budget).
pub fn server_instructions() -> String {
    "FlynnOS items. Loop: brief, find/get, plan, apply, wait. Every read returns v; send it back as expected_version. Claim before long work. Every write needs idempotency_key. plan and apply are INTERIM until the shared write engine lands. find: queries is a list of 1-10 (one is fine); text needs all words; count_only returns counts. filters: {field: value} or {field: {op: value}}; fields are item fields plus lane, ready, urgency, kind, parent, closed, claimed, blocked, has_children; ops eq ne in lt lte gt gte exists contains. plan: where {...} selects items (\"all\":true selects all; over 200 is too_many); for_each {values, template} repeats a template per value ({i}, {value}, {prev}); undo takes a receipt (\"rc-12\", within 15 min); max_bytes (default 24000) caps a read response. Errors carry legal_next. Call brief first; pass its session on every call.".into()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

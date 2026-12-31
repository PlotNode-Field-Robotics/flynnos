//! The server core: tool dispatch over the kernel, independent of the
//! transport so it can be tested without a client. Reads go through an
//! `ItemReader`; every write is a call to `Tron` (the only writer).

use crate::result::{self, error};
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
use std::sync::Arc;

mod memory;
/// What the ledger and read model hold, for the memory budget test (FT-1913).
#[doc(hidden)]
pub use memory::holders as memory_holders;

pub const DEFAULT_MAX_BYTES: usize = 24_000;

/// The fields the `get` work view adds to the summary's (FT-889).
const WORK_FIELDS: &[&str] = &["priority", "category", "due", "waiting_on", "why", "body"];

/// The fields only some ticket kinds have (import bookkeeping aside): the
/// work view shows the set ones and names the rest (FT-1663).
const KIND_FIELDS: &[&str] = &[
    "severity",
    "repro",
    "repo",
    "goal",
    "acceptance",
    "prs",
    "parts",
    "cost",
    "vendor",
    "url",
    "qty",
    "choices",
    "recommendation",
    "answer",
];

/// At most this many claims of an article in the work view (FT-1072).
pub const WORK_CLAIMS: usize = 10;

/// How much of a body the `get` work view shows before it cuts (FT-889).
pub const WORK_BODY_CHARS: usize = 1_500;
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
    /// Reaches devices over SSH for the `device` tool (HydraP0id, F-084).
    /// `None` where no service holds the key.
    pub reach: Option<Arc<flynnos_devices::reach::Reach>>,
    /// Sends the commands that waited in the device line (FT-2016); set with
    /// `reach`.
    pub(crate) send_later: Option<crate::reach::SendLater>,
    /// Kora's planned-work folder (FT-1367): a reboot the `device` tool is
    /// asked to make is registered there, so the device's silence while it
    /// is down is planned work and not a fault. `None`: no Kora here.
    pub planned_dir: Option<Arc<std::path::Path>>,
    /// The file with Home Assistant's key, for the `home_assistant` tool
    /// (FT-67). `None` where no service holds it.
    pub ha_key: Option<Arc<std::path::Path>>,
    /// `[devices] inbox`: the host key fingerprints that may receive a text
    /// file (FT-2027). Empty: the feature is off.
    pub(crate) inbox: Arc<[String]>,
    /// The ports the `tv` tool tries Home Assistant on; `None`: its own two.
    /// Tests set one, for a made-up Home Assistant.
    pub ha_ports: Option<Arc<[u16]>>,
    /// Tests only, never in a release build: the `tv` tool's wait for a
    /// pairing pin ([`Core::with_test_pin_wait`]).
    #[cfg(debug_assertions)]
    pub(crate) test_pin_wait: Option<std::time::Duration>,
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
    /// The SSH key a hub client signed in with and what the key check found
    /// (Stage 6). `None`: not an SSH hub client.
    pub key: Option<(Option<String>, crate::keyid::KeyCheck)>,
    /// Owner configuration for `brief` (goal, budget, rules, card key).
    pub brief_cfg: crate::brief::BriefCfg,
    /// The Portal origin to build record links from (FT-284). `None` reads
    /// the owner's `[sextant].portal_origin` (FT-477, from brief.json); `Some(None)`
    /// is fixed as "no origin" (an invalid one was given), never the config.
    pub portal: Option<Option<String>>,
    /// A narrow door's allowlist (FT-452): when set, only these tools and
    /// plan/apply ops pass dispatch on this connection.
    pub door_allow: Option<Arc<crate::hub::allow::DoorAllow>>,
    /// Which procedure digests were loaded, by whom and by which session
    /// (FT-177). In memory unless a file is given
    /// ([`Core::with_procedure_loads`]).
    pub procedure_loads: Arc<crate::loads::Loads>,
    /// "Show me" (FT-283): where `get`'s `show` option leaves its request.
    /// `None`: this server has no Portal beside it and `show` is a no-op.
    pub show: Option<Arc<crate::show::ShowDrop>>,
    /// `recall`'s index (FT-854), rebuilt when the ledger moves; shared by
    /// every client of this kernel.
    pub(crate) recall: crate::recall::Cache,
    /// The last count of what holds memory, for `@system` (FT-1913); shared
    /// like `recall`.
    memory_sample: memory::Sample,
    /// Refused plans kept for `fix_draft` (FT-1643); shared like `recall`.
    pub(crate) drafts: crate::drafts::Drafts,
    /// What each session has been told once ([`Core::first_time`]).
    told: Arc<std::sync::Mutex<std::collections::HashSet<(String, String)>>>,
    /// The day-file journal ([`Core::with_journal`]); keeps nothing unless set.
    pub journal: Arc<dyn crate::journal::Journal>,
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

/// An item id as an agent may type it, made regular (FT-579): surrounding
/// spaces dropped and a letters-only prefix upper-cased (` ft-1` is `FT-1`).
pub(crate) fn norm_id(s: &str) -> String {
    let t = s.trim();
    match t.split_once('-') {
        Some((p, n)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_alphabetic()) => {
            format!("{}-{n}", p.to_ascii_uppercase())
        }
        _ => t.to_owned(),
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

/// The most notes a read of an item lists by name (FT-861).
pub(crate) const NOTES_SHOWN: usize = 20;

/// An item's one-line name: `title`, or a ticket's `subject`.
pub(crate) fn title_of(it: &ItemState) -> Value {
    it.fields
        .get("title")
        .or_else(|| it.fields.get("subject"))
        .or_else(|| it.fields.get("name"))
        // FT-953: a step is named by its text
        .or_else(|| (it.kind == "step").then(|| it.fields.get("text")).flatten())
        .cloned()
        .unwrap_or(Value::Null)
}

/// The marker of a ledger that holds nothing yet: text `m:none`. Seq 0 is a
/// real record, so `m:0` cannot also mean "empty" (FT-387). As a number it is
/// "before seq 0": `first_unseen(BEFORE_FIRST)` is 0.
pub(crate) const BEFORE_FIRST: u64 = u64::MAX;

/// A marker's text, `m:<seq>` or `m:none`.
pub(crate) fn marker_text(m: u64) -> String {
    if m == BEFORE_FIRST {
        "m:none".to_owned()
    } else {
        format!("m:{m}")
    }
}

/// The marker a read at the current head returns.
pub(crate) fn head_marker(v: &flynnos_items::model::View) -> u64 {
    if v.any_entry {
        v.last_seq
    } else {
        BEFORE_FIRST
    }
}

/// The first seq a reader holding marker `m` has not seen.
pub(crate) fn first_unseen(m: u64) -> u64 {
    m.wrapping_add(1)
}

pub(crate) fn parse_marker(s: &str) -> Option<u64> {
    if s == "m:none" {
        return Some(BEFORE_FIRST);
    }
    s.strip_prefix("m:")?.parse().ok()
}

fn bytes(v: &Value) -> usize {
    v.to_string().len()
}

/// The longest body a summary holds whole; a longer one is `body_chars` and
/// the call that reads it (FT-992).
const SUMMARY_BODY_CHARS: usize = 300;

/// The most mentions (links made from text) `linked_from` lists (FT-2023).
const LINKED_FROM_TEXT: usize = 20;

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
        let recall = crate::recall::Cache::default();
        memory::register(&recall);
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
            reach: None,
            send_later: None,
            planned_dir: None,
            ha_key: None,
            inbox: Arc::from(Vec::new()),
            ha_ports: None,
            #[cfg(debug_assertions)]
            test_pin_wait: None,
            uploads: None,
            viewer: None,
            previews: None,
            sextant: None,
            door: Door::Local,
            key: None,
            brief_cfg: Default::default(),
            portal: None,
            door_allow: None,
            procedure_loads: Arc::new(crate::loads::Loads::memory()),
            show: None,
            recall,
            memory_sample: Default::default(),
            drafts: Default::default(),
            told: Default::default(),
            journal: Arc::new(crate::journal::NoJournal),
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
            reach: self.reach.clone(),
            send_later: self.send_later.clone(),
            planned_dir: self.planned_dir.clone(),
            ha_key: self.ha_key.clone(),
            inbox: self.inbox.clone(),
            ha_ports: self.ha_ports.clone(),
            #[cfg(debug_assertions)]
            test_pin_wait: self.test_pin_wait,
            uploads: self.uploads.clone(),
            viewer: self.viewer.clone(),
            previews: self.previews.clone(),
            sextant: self.sextant.clone(),
            door: self.door,
            key: self.key.clone(),
            brief_cfg: self.brief_cfg.clone(),
            portal: self.portal.clone(),
            // a client's own door narrows that client; a fresh client of a
            // narrowed core stays as narrow (its own plan list)
            door_allow: self.door_allow.as_ref().map(|a| Arc::new(a.renewed())),
            procedure_loads: Arc::clone(&self.procedure_loads),
            show: self.show.clone(),
            recall: Arc::clone(&self.recall),
            memory_sample: Arc::clone(&self.memory_sample),
            drafts: Arc::clone(&self.drafts),
            told: Arc::clone(&self.told),
            journal: Arc::clone(&self.journal),
        }
    }

    /// True the first time it is asked for `session` and `about`, false after.
    /// Kept in memory, so a restart tells once more.
    pub fn first_time(&self, session: &str, about: &str) -> bool {
        self.told
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((session.to_owned(), about.to_owned()))
    }

    /// Keep the journal of refusals and advice here.
    pub fn with_journal(mut self, journal: Arc<dyn crate::journal::Journal>) -> Self {
        self.journal = journal;
        self
    }

    /// Let `get` with `show: true` leave "Show me" requests in the service's
    /// data folder `data` (`<data>/show/requests.jsonl`).
    pub fn with_show_dir(mut self, data: &std::path::Path) -> Self {
        self.show = Some(Arc::new(crate::show::ShowDrop::new(data)));
        self
    }

    /// Fix the Portal origin used for record links. One that is not valid
    /// fixes "no origin": it does not fall back to the owner config.
    pub fn with_portal_origin(mut self, origin: &str) -> Self {
        self.portal = Some(
            Some(origin.trim_end_matches('/').to_owned()).filter(|o| crate::apps::valid_origin(o)),
        );
        self
    }

    /// The permanent Portal address of a record, `<origin>/i/<ID>`, or `None`
    /// when no valid Portal origin is configured. Never carries a token.
    pub(crate) fn portal_url(&self, id: &str) -> Option<String> {
        let origin = match &self.portal {
            Some(fixed) => fixed.clone(),
            None => crate::apps::origin_from(self.brief_cfg.portal_origin.as_deref()),
        }?;
        Some(format!("{origin}/i/{id}"))
    }

    /// The tags and creator of a ticket by its id, for a door's limited
    /// `reopen` (FT-1357). `None` when there is no such ticket.
    fn item_facts(&self, id: &str) -> Option<crate::hub::allow::ItemFacts> {
        self.store.read(|v, _| {
            let it = v
                .items
                .values()
                .find(|it| !it.voided && id_str(self, v, it.id).eq_ignore_ascii_case(id))?;
            Some(crate::hub::allow::ItemFacts {
                kind: it.kind.clone(),
                tags: it
                    .fields
                    .get("tags")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|t| t.as_str().map(str::to_string))
                    .collect(),
                created_by: it.created.agent.clone(),
            })
        })
    }

    /// Narrow this core to a door's allowlist (`None` leaves it as it is).
    pub fn with_door_allow(mut self, spec: Option<crate::hub::allow::AllowSpec>) -> Self {
        if let Some(s) = spec {
            self.door_allow = Some(Arc::new(crate::hub::allow::DoorAllow::new(s)));
        }
        self
    }

    /// The scoped profile of the remote door (FT-138, F-061.2): reads,
    /// `comment` and `apply` with capture ops only; everything else answers
    /// `not_on_this_door` and points at the SSH door. `false` leaves the
    /// door as it is.
    pub fn with_remote_scoped(mut self, scoped: bool) -> Self {
        if scoped {
            self.door_allow = Some(Arc::new(crate::hub::allow::DoorAllow::remote_scoped()));
        }
        self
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

    /// Let the `device` tool reach devices.
    pub fn with_reach(mut self, reach: Option<Arc<flynnos_devices::reach::Reach>>) -> Self
    where
        S: Send + 'static,
        flynnos_tron::Tron<S>: Send + Sync,
    {
        self.send_later = reach
            .as_ref()
            .map(|r| crate::reach::send_later(Arc::clone(&self.tron), Arc::clone(r)));
        self.reach = reach;
        self
    }

    /// Register the reboots the `device` tool makes in Kora's planned-work
    /// folder (FT-1367).
    pub fn with_planned_dir(mut self, dir: Option<std::path::PathBuf>) -> Self {
        self.planned_dir = dir.map(Into::into);
        self
    }

    /// The machines `device_copy` may put a text file on, by host key
    /// fingerprint (the server config's `[devices] inbox`).
    pub fn with_inbox(mut self, keys: Vec<String>) -> Self {
        self.inbox = keys.into();
        self
    }

    /// Let the `home_assistant` tool reach Home Assistant with the key in
    /// this file.
    pub fn with_ha_key(mut self, file: std::path::PathBuf) -> Self {
        self.ha_key = Some(file.into());
        self
    }

    /// Home Assistant's key, and the ports it is tried on.
    pub fn with_ha_on(mut self, file: std::path::PathBuf, ports: &[u16]) -> Self {
        self.ha_ports = Some(ports.into());
        self.with_ha_key(file)
    }

    /// Tests only, never in a release build: the `tv` tool's wait for a
    /// pairing pin, in place of its 3 seconds.
    #[cfg(debug_assertions)]
    pub fn with_test_pin_wait(mut self, wait: std::time::Duration) -> Self {
        self.test_pin_wait = Some(wait);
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
    ) -> (CallToolResult, crate::gate::CallNote) {
        let mut note = crate::gate::CallNote {
            handle: args
                .as_ref()
                .and_then(|m| m.get("session"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            ..Default::default()
        };
        // the items the call names, for the refusal's `legal_next`
        let named = args
            .as_ref()
            .map(|m| result::named_ids(m, 5))
            .unwrap_or_default();
        // the plan an apply names, for the journal (its id is not an item's)
        let plan = args
            .as_ref()
            .and_then(|m| m.get("plan_id"))
            .and_then(Value::as_str)
            .filter(|p| p.starts_with("pl-"))
            .map(str::to_owned);
        let started = std::time::Instant::now();
        let r = self.dispatch_inner(name, args, who, &mut note);
        let r = result::refine(name, &named, r);
        let session = note.session.clone().or_else(|| note.handle.clone());
        self.log_refused(name, who, &r, session.as_deref());
        let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        // only ids go to the journal: a named argument may be any text
        let ids: Vec<String> = named
            .into_iter()
            .filter(|s| parse_id(&**self.store.schema(), s).is_ok())
            .chain(plan)
            .collect();
        crate::journal::after_call(self, name, &ids, &r, &note, ms);
        (r, note)
    }

    fn dispatch_inner(
        &self,
        name: &str,
        mut args: Option<Map<String, Value>>,
        who: &Ident,
        note: &mut crate::gate::CallNote,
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
        // FT-1643: a `fix_draft` becomes its full ops here, before any
        // check reads them
        match self.expand_draft(name, &mut args, who) {
            Err(refusal) => return refusal,
            Ok(Some(id)) => {
                note.draft = Some(id);
                note.expanded = args.as_ref().map(crate::activity::planned_ops);
            }
            Ok(None) => {}
        }
        // a narrow door (FT-452): refused here, before any handler or TRON;
        // `dispatch` logs the refusal like any other
        if let Some(a) = &self.door_allow
            && let Err(m) = a.check_with(name, args.as_ref(), &|id| self.item_facts(id))
        {
            if a.ssh_elsewhere() {
                // the scoped remote profile: say it is not on this door and
                // point at the SSH door, where the full tool set lives
                return error(
                    "not_on_this_door",
                    m,
                    json!({
                        "door": "remote",
                        "door_allow": a.spec().to_json(),
                        "legal_next": [{
                            "door": "ssh",
                            "why": "this is on the SSH door (flynnos-mcp over ssh): do it there, or ask the owner; on this door use brief, find, get, history, comment, or apply with capture ops only"
                        }],
                    }),
                    &[],
                );
            }
            return error(
                "not_permitted",
                m,
                json!({"door_allow": a.spec().to_json()}),
                &[],
            );
        }
        if let Some(need) = who.missing_scope(def.write) {
            return error(
                "not_permitted",
                format!("this connection's grant does not include {need}; nothing was done"),
                json!({"needs_scope": need}),
                &[],
            );
        }
        let mut args = Value::Object(args.unwrap_or_default());
        // `limit` is accepted by brief but not advertised: set it aside so the
        // strict schema does not refuse it, and put it back for the handler
        let limit_shim = (name == "brief")
            .then(|| args.as_object_mut().and_then(|m| m.remove("limit")))
            .flatten();
        let mut errs = Vec::new();
        validate::coerce_integers(&def.schema, &mut args);
        validate::coerce_field_lists(&def.schema, &mut args);
        validate::check(&def.schema, &args, "", &mut errs);
        // a key of spaces or hidden characters cannot be told from another
        // one (FT-1080)
        if args
            .get("idempotency_key")
            .and_then(Value::as_str)
            .is_some_and(|k| !flynnos_items::store::has_visible(k))
        {
            errs.push(validate::ArgError {
                argument: "/idempotency_key".into(),
                code: "invalid_argument",
                message: "idempotency_key needs visible characters, not only spaces or hidden ones: use a new key such as k-<8 to 128 characters>".into(),
            });
        }
        if !errs.is_empty() {
            return arg_refused(def, &errs);
        }
        if let (Some(l), Some(m)) = (limit_shim, args.as_object_mut()) {
            m.insert("limit".into(), l);
        }
        // the device registries need devices:read on top of flynnos:read
        if name == "get"
            && !who.devices_grant().read
            && args["ids"].as_array().is_some_and(|l| {
                l.iter().filter_map(Value::as_str).map(str::trim).any(|i| {
                    i == "@devices"
                        || i.starts_with("@device/")
                        || i == "@health"
                        || i.starts_with("@health/")
                        || i == "@kora"
                        || i.starts_with("@kora/")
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
        let ctx = self.open_call(def, &args, who, handle.clone());
        note.session = ctx.session.clone();
        let who = &ctx.who;
        // the freshness gate (`gate.rs`); `plan` gates after its planner
        if let Some(refusal) = self.gate_pre(name, &args, who, note) {
            return refusal;
        }
        let r = match name {
            "brief" => self.brief(&args, who, handle.as_deref()),
            "find" => self.with_seen(
                self.with_device_now(
                    self.find(&self.resolve_unseen(
                        crate::reads::resolve_me(&args, who, note.session.as_deref()),
                        who,
                    )),
                    who,
                ),
                &args,
                who,
                false,
            ),
            "get" => self.with_seen(
                self.with_device_now(self.get(&args, who), who),
                &args,
                who,
                true,
            ),
            "history" => self.history(&args),
            "recall" => self.recall(&args),
            "plan" => self.plan_with(&args, who, note),
            "apply" => self.apply(&args, who),
            "claim" => self.claim(&args, who),
            "release" => self.release(&args, who),
            "comment" => self.comment(&args, who),
            "upload" => self.upload(&args, who),
            "device" => self.device(&args, who),
            "device_copy" => self.device_copy(&args, who),
            "home_assistant" => self.home_assistant(&args, who),
            "screen" => self.screen(&args, who, ctx.session.as_deref()),
            "tv" => self.tv(&args, who),
            _ => error("internal_error", "tool has no handler", json!({}), &[]),
        };
        if let Some(id) = &note.draft
            && r.is_error != Some(true)
        {
            self.drop_draft(id);
        }
        if let Some(a) = &self.door_allow {
            a.note(
                name,
                r.is_error == Some(true),
                r.structured_content.as_ref(),
            );
        }
        self.log_reads(name, &ctx, &r);
        // RL-77: a write by a session that never named its model says so
        let wrote = match name {
            "release" | "upload" => true,
            "apply" | "claim" | "comment" => crate::sessions::gated::<S>(name, &args),
            _ => false,
        };
        // FT-994: a handle that is not the caller's is said, not swallowed;
        // a brief replaces it with a new session and says so itself
        let mut r = r;
        if let (Some(code), Some(h)) = (ctx.bad_handle, handle.as_deref())
            && name != "brief"
        {
            let recorded = ctx.who.actor.as_ref().map(|a| a.session.as_str());
            crate::sessions::warn_bad_handle(&mut r, code, h, recorded);
        }
        if wrote && let Some(s) = ctx.session.as_deref() {
            self.warn_no_model(&mut r, s);
        }
        // FT-1062: a claim with no session says so in the answer
        if name == "claim" && self.sextant.is_some() && handle.is_none() && ctx.session.is_none() {
            let recorded = ctx.who.actor.as_ref().map(|a| a.session.as_str());
            crate::sessions::warn_no_session_claim(&mut r, recorded);
        }
        r
    }

    /// A refused call goes to the log feed as one `mcp` line: tool, agent and
    /// error code only, never the arguments.
    fn log_refused(&self, name: &str, who: &Ident, r: &CallToolResult, session: Option<&str>) {
        let sc = r.structured_content.as_ref();
        if r.is_error != Some(true) {
            // FT-900: find answers a batch; a query of it that failed is
            // logged like a refused call, with the path of its first
            // argument error
            let rows = sc
                .and_then(|v| v.get("results"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten();
            for e in rows.filter_map(|row| row.get("error")).take(8) {
                let code = e.get("code").and_then(Value::as_str).unwrap_or("unknown");
                let path = e
                    .pointer("/argument_errors/0/argument")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let msg = e
                    .pointer("/argument_errors/0/message")
                    .or_else(|| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                self.note_refused_at(name, who, code, path, msg, session);
            }
            return;
        }
        let code = sc
            .and_then(|v| v.pointer("/error/code"))
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        // FT-900: where in the arguments it failed (a JSON pointer: names of
        // fields, never their values)
        let path = sc
            .and_then(|v| v.pointer("/error/problems/0/path"))
            .and_then(Value::as_str)
            .unwrap_or("");
        // FT-900: a short message, the first problem's own text
        let msg = sc
            .and_then(|v| v.pointer("/error/problems/0/message"))
            .or_else(|| sc.and_then(|v| v.pointer("/error/message")))
            .and_then(Value::as_str)
            .unwrap_or("");
        self.note_refused_at(name, who, code, path, msg, session);
    }

    /// May this connection read the resource `uri`? Without a narrow door
    /// always; with one, stored files and page views need `get` and the
    /// card needs `brief` (FT-452). A refusal is logged like a refused call.
    pub fn door_read(&self, uri: &str, who: &Ident) -> Result<(), String> {
        let Some(a) = &self.door_allow else {
            return Ok(());
        };
        a.check_read(crate::wake::is_wake_uri(uri))
            .inspect_err(|_| self.note_refused("resources/read", who, "not_permitted"))
    }

    /// Record a refused call on the log feed: tool, agent and code only.
    /// The transport calls this for a tool name it does not know.
    pub fn note_refused(&self, name: &str, who: &Ident, code: &str) {
        self.note_refused_at(name, who, code, "", "", None);
    }

    fn note_refused_at(
        &self,
        name: &str,
        who: &Ident,
        code: &str,
        path: &str,
        message: &str,
        session: Option<&str>,
    ) {
        // a made-up tool name is shown short and cleaned, never in full
        let shown: String = name
            .chars()
            .take(64)
            .map(|c| if c.is_ascii_graphic() { c } else { '?' })
            .collect();
        let name = shown.as_str();
        let agent = who.actor.as_ref().map_or("-", |a| a.agent.as_str());
        let path: String = path
            .chars()
            .take(80)
            .map(|c| if c.is_ascii_graphic() { c } else { '?' })
            .collect();
        // FT-900: the caller's session, so a refusal can be traced
        let session: String = session
            .unwrap_or("")
            .chars()
            .take(40)
            .map(|c| if c.is_ascii_graphic() { c } else { '?' })
            .collect();
        // FT-900: a short message; anything the caller quoted is blanked, so
        // no argument value reaches the log
        let message = short_message(message);
        let mut fields = vec![("tool", name), ("agent", agent), ("code", code)];
        if !path.is_empty() {
            fields.push(("path", path.as_str()));
        }
        if !message.is_empty() {
            fields.push(("message", message.as_str()));
        }
        if !session.is_empty() {
            fields.push(("session", session.as_str()));
        }
        self.logs
            .log("mcp", iotower::Level::Warn, "tool call refused", &fields);
    }

    /// `get @health` (and `@system`'s `up`): the watched targets, and every
    /// ready device of the list with what the last look said (FT-882). A
    /// target switched off in flynnos.toml is never checked, so it is not
    /// listed as "Off" (RL-16: no fake data); only counted.
    pub(crate) fn health_fields(&self) -> Value {
        let mut f = self
            .up
            .as_ref()
            .and_then(|b| b.read("@health", now_ms()))
            .unwrap_or_else(|| json!({"targets": [], "worst": null, "checked": 0, "off": 0}));
        let off = f["off"].as_u64().unwrap_or(0);
        if let Some(m) = f.as_object_mut() {
            m.remove("off");
            if let Some(Value::Array(t)) = m.get_mut("targets") {
                t.retain(|t| t["state"] != "off");
            }
            m.insert("not_watched".into(), json!(off));
        }
        if self.reach.is_some() {
            let now = self.tron.reader().now_ms();
            f["devices"] = json!(self.store.read(|v, _| self.device_health(v, now)));
            // FT-1798: a down always-on device is the worst there is
            if f["devices"]
                .as_array()
                .is_some_and(|d| d.iter().any(|d| d["state"] == "down"))
            {
                f["worst"] = json!("down");
            }
            f["devices_note"] = json!(
                "devices: the device list's ready devices; Off means the last look found no answer (off or not on the network), Down the same for an always_on device after five minutes; device {\"do\":\"list\"} looks again"
            );
        }
        f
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
        // `@ROADMAP` is `@roadmap`: the name part up to the first `/` reads in
        // lower case (FT-940); what follows it (a hash, a name) is left alone
        let lowered;
        let id = match id.split_once('/') {
            Some((h, t)) if h.chars().any(|c| c.is_ascii_uppercase()) => {
                lowered = format!("{}/{t}", h.to_ascii_lowercase());
                lowered.as_str()
            }
            None if id.chars().any(|c| c.is_ascii_uppercase()) && id.starts_with('@') => {
                lowered = id.to_ascii_lowercase();
                lowered.as_str()
            }
            _ => id,
        };
        match id {
            SYSTEM_REGISTRY => {
                self.system.try_refresh();
                let history = matches!(view, "full" | "history")
                    || sel
                        .as_ref()
                        .is_some_and(|l| l.iter().any(|f| f == "history"));
                let mut snap = self.system.json(history);
                snap["collector"] = json!(if self.system_shared { "gridd" } else { "own" });
                // the process that answers: flynnosd, or an MCP server of its
                // own (`collector` says which). Only when asked for by name: the
                // count walks the ledger while writers wait
                if sel
                    .as_ref()
                    .is_some_and(|l| l.iter().any(|f| f == "memory_breakdown"))
                {
                    snap["memory_breakdown"] = self.memory_breakdown();
                }
                // seconds since each metric was read, against the snapshot's
                // own time, instead of 13 epoch-ms numbers (FT-898); view
                // full keeps the raw stamps
                if view != "full"
                    && let (Some(at), Some(m)) = (
                        snap["at_ms"].as_i64(),
                        snap.get("collected_ms").and_then(Value::as_object),
                    )
                {
                    let ages: Map<String, Value> = m
                        .iter()
                        .filter_map(|(k, v)| {
                            v.as_i64()
                                .map(|t| (k.clone(), json!((at - t).max(0) / 1000)))
                        })
                        .collect();
                    if let Some(o) = snap.as_object_mut() {
                        o.remove("collected_ms");
                        o.insert("collected_age_s".into(), Value::Object(ages));
                    }
                }
                // the ledger's chain head in full: write results show its
                // first 12 characters (write-result/0.2)
                snap["ledger"] = self
                    .store
                    .head()
                    .map_or(Value::Null, |(seq, head)| json!({"seq": seq, "head": head}));
                // the device hub's head count (configured devices only: the
                // hub reads configuration and never contacts a device); null
                // when this connection may not read devices
                // `listed`: the device records (FT-884), the ones `device` reaches
                snap["devices"] = if who.devices_grant().read {
                    json!({"configured": self.devices.as_ref().map_or(0, |h| h.device_ids().count()),
                        "listed": self.device_records().len()})
                } else {
                    Value::Null
                };
                // the blob store against its quota: a sum over the ledger's
                // records (no directory walk) less the forgotten ones; null
                // without a store. Nothing is deleted automatically (F-104)
                snap["blobs"] = self.uploads.as_ref().map_or(Value::Null, |u| {
                    let used: u64 = self.store.read(|v, _| {
                        v.blobs
                            .values()
                            .filter(|b| v.forgotten_at(&b.hash).is_none())
                            .map(|b| b.size)
                            .sum()
                    });
                    json!({"used_bytes": used, "limit_bytes": u.max_total,
                        "pct": (used as f64 / u.max_total.max(1) as f64 * 1000.0).round() / 10.0})
                });
                // the search index's memory against its limit (FT-1913)
                snap["search_index"] = self.search_index_figures();
                // the Up list (the same as `get @health`); null when this
                // connection may not read devices, or nothing is watched
                snap["up"] =
                    if who.devices_grant().read && (self.up.is_some() || self.reach.is_some()) {
                        self.health_fields()
                    } else {
                        Value::Null
                    };
                if let (Some(l), Some(m)) = (sel, snap.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|f| f == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": snap}))
            }
            crate::logs::REGISTRY => Some(self.logs_registry()),
            "@card" => {
                let handle = who.actor.as_ref().map(|a| a.session.clone());
                let mut f = self.card_doc(who, handle.as_deref());
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            crate::sessions::REGISTRY | "@sessions/live" | "@sessions/all" => {
                let mut f = self.sessions_registry(id != "@sessions/all");
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            crate::orientation::REGISTRY => {
                let mut f = self.orientation_registry();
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
            // the query syntax guide, for a client without resources (FT-988)
            crate::wake::GUIDE_ID => {
                let mut f =
                    json!({"text": crate::wake::SYNTAX_GUIDE, "resource": crate::wake::GUIDE_URI});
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
            // every rule, one row each (FT-976): the clu rules a refusal
            // names, then the rule records the owner confirmed
            "@rule" => {
                let clu: Vec<Value> = self
                    .tron
                    .rules()
                    .rules()
                    .iter()
                    .map(|r| json!({"id": r.id, "code": r.code.as_str(), "says": r.says,
                        "mode": if r.mode == flynnos_tron::clu::Mode::Enforce { "enforce" } else { "shadow" },
                        "read": format!("@rule/{}", r.id)}))
                    .collect();
                let records: Vec<Value> = self.store.read(|v, _| {
                    v.items
                        .values()
                        .filter(|it| it.kind == "rule" && !it.voided)
                        .map(|it| {
                            let rid = id_str(self, v, it.id);
                            let text = it
                                .fields
                                .get("text")
                                .and_then(Value::as_str)
                                .map(|t| t.chars().take(120).collect::<String>());
                            json!({"id": rid, "code": it.fields.get("code"), "scope": it.fields.get("scope"),
                                "text": text, "read": format!("@rule/{rid}")})
                        })
                        .collect()
                });
                let mut f = json!({"clu_rules": clu, "rule_records": records,
                    "next": "get @rule/<id> reads one (an RL-n, a RULE code or a refusal's rule id)"});
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            // a rule a refusal names (its `gem` is rules/<id>): the rule
            // itself, and the pages that mention it (FT-976)
            _ if id.starts_with("@rule/") || id.starts_with("@gem/rules/") => {
                let want = id.rsplit('/').next().unwrap_or("");
                let Some(r) = self
                    .tron
                    .rules()
                    .rules()
                    .iter()
                    .find(|r| r.id.eq_ignore_ascii_case(want))
                else {
                    // not a clu rule: a rule record by its id (RL-49) or its
                    // code (RULE-S-08), the ones other rules cite (FT-976)
                    return self.store.read(|v, now| {
                        let it = v.items.values().find(|it| {
                            it.kind == "rule"
                                && !it.voided
                                && (id_str(self, v, it.id).eq_ignore_ascii_case(want)
                                    || it
                                        .fields
                                        .get("code")
                                        .and_then(Value::as_str)
                                        .is_some_and(|c| c.eq_ignore_ascii_case(want)))
                        })?;
                        Some(self.item_json(v, it, "full", sel, now))
                    });
                };
                let pages: Vec<String> = crate::gem_pages::all()
                    .iter()
                    .filter(|p| p.part_of.is_none() && p.body.contains(r.id))
                    .map(|p| format!("{}{}/{}", crate::gem_pages::PAGE_PREFIX, p.kind, p.slug))
                    .collect();
                let mut f = json!({
                    "rule": r.id, "says": r.says, "fix": r.fix, "rev": r.rev,
                    "code": r.code.as_str(),
                    "mode": if r.mode == flynnos_tron::clu::Mode::Enforce { "enforce" } else { "shadow" },
                    "kinds": r.watch.kinds, "fields": r.watch.fields,
                });
                if !pages.is_empty() {
                    f["pages"] = json!(pages);
                }
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            _ if id.starts_with(crate::gem_pages::PAGE_PREFIX) => {
                // search, a kind's listing, or one page (FT-976)
                let mut f = if id.starts_with("@gem/search/") {
                    crate::gem_pages::search(id)?
                } else if !id
                    .trim_start_matches(crate::gem_pages::PAGE_PREFIX)
                    .contains('/')
                {
                    crate::gem_pages::kind_list(id)?
                } else {
                    crate::gem_pages::page(id)?
                };
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            // the device hub's registries (devices.md §5.1)
            _ if id == "@devices" || id.starts_with("@device/") => {
                let mut f = match (&self.devices, id.strip_prefix("@device/")) {
                    (Some(h), None) => {
                        let mut f = h.read(id)?;
                        // the plugin devices, and the list's devices beside them
                        let rows = self.device_records();
                        if !rows.is_empty() {
                            f["listed"] = json!(rows);
                        }
                        f
                    }
                    // a plugin device first, then the list's (FT-884)
                    (h, Some(rest)) => match h.as_ref().and_then(|h| h.read(id)) {
                        Some(f) => f,
                        None => self.device_record(rest)?,
                    },
                    // no device hub on this box: the device list's devices
                    // (FT-884), and why there are no plugin devices; never
                    // "not found" (FT-606)
                    (None, None) => {
                        let rows = self.device_records();
                        // configured/why only when the list is empty too: next
                        // to 13 devices it read as "no devices" (FT-1052)
                        let mut f = if rows.is_empty() {
                            json!({"count": 0, "devices": rows, "configured": false,
                                "why": "this box has no [[device]] section in flynnos.toml, so it has no plugin devices"})
                        } else {
                            json!({"count": rows.len(), "devices": rows,
                                "source": "the device list (DV-n records), not flynnos.toml"})
                        };
                        if self.reach.is_some() {
                            f["next"] = json!(
                                "get @device/DV-n for one; device {\"do\":\"list\"} also looks which answer now; device {\"do\":\"run\",...} works on one"
                            );
                        }
                        f
                    }
                };
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            // "Up": the health of every target (docs/design/plugins.md)
            _ if id == "@health" || id.starts_with("@health/") => {
                let dev_now = self.tron.reader().now_ms();
                let mut f = match id.strip_prefix("@health/") {
                    None => self.health_fields(),
                    // a target by its id, else a device of the list (FT-882)
                    Some(name) => match self.up.as_ref().and_then(|b| b.read(id, now_ms())) {
                        Some(t) if t["state"] != "off" => t,
                        // devices only where the service looks at them
                        _ if self.reach.is_none() => return None,
                        _ => self
                            .store
                            .read(|v, _| self.device_health(v, dev_now))
                            .into_iter()
                            .find(|d| {
                                d["id"]
                                    .as_str()
                                    .is_some_and(|x| x.eq_ignore_ascii_case(name))
                                    || d["name"]
                                        .as_str()
                                        .is_some_and(|x| x.eq_ignore_ascii_case(name))
                            })?,
                    },
                };
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            // Kora's incidents (FT-1002): `@kora`, `@kora/<path>`; devices:read
            _ if id == "@kora" || id.starts_with("@kora/") => {
                let read = self.brief_cfg.kora_read.as_ref()?;
                let mut f = read(id.strip_prefix("@kora/").unwrap_or(""), now_ms())?;
                // a refused query (FT-1439) is kept whole whatever `fields`
                // says; the outside-data label and where a page goes on
                // always come with the rest
                if let (Some(l), Some(m)) = (sel, f.as_object_mut())
                    && !m.contains_key("bad_query")
                {
                    let kept = ["provenance", "next_cursor", "since_read"];
                    m.retain(|k, _| kept.contains(&k.as_str()) || l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            // the shared viewer (F-024): `@view/sha256:<hex>[/page/N|/text]`
            _ if id.starts_with("@view/") => self.view_registry(id, max_bytes),
            // what Flynn said, kept beside comments (FT-1913)
            _ if id == crate::said::REGISTRY || id.starts_with("@said/") => {
                let mut f = self.store.read(|v, _| {
                    crate::said::read(v, id, max_bytes, |i| id_str(self, v, i), |t| self.local(t))
                })?;
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            "@now" => {
                let mut f = crate::now::registry(self, who, max_bytes);
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            _ if id == "@session" || id.starts_with("@session/") => {
                let mut f = crate::session_sheet::registry(self, id, who, max_bytes)?;
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            _ if id == "@status" || id.starts_with("@status/") => {
                let mut f = crate::status_draw::registry(self, id, who, max_bytes)?;
                if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(json!({"id": id, "kind": "registry", "fields": f}))
            }
            // procedures (Stage 4): `@skill`, `@skill/<name>[@sha256:<hex>]`
            _ if id == crate::skills::REGISTRY || id.starts_with("@skill/") => {
                let mut f = self.skill_registry(id, who, max_bytes)?;
                if let (Some(l), Some(m)) = (sel, f["fields"].as_object_mut()) {
                    m.retain(|k, _| l.iter().any(|x| x == k));
                }
                Some(f)
            }
            // the plugins' registries (`@kinds`, `@categories`, `@tags`)
            _ => self
                .store
                .read(|v, now| self.store.schema().registry(v, now, id))
                .map(|mut f| {
                    if let (Some(l), Some(m)) = (sel, f.as_object_mut()) {
                        // fields naming the registry's parts keep those parts;
                        // fields naming what its rows hold (code, label of
                        // @categories) narrow each row (FT-992)
                        if m.keys().any(|k| l.iter().any(|x| x == k)) {
                            m.retain(|k, _| l.iter().any(|x| x == k));
                        } else {
                            for x in m.values_mut() {
                                if let Some(rows) = x.as_array_mut() {
                                    for r in rows.iter_mut().filter_map(Value::as_object_mut) {
                                        r.retain(|k, _| l.iter().any(|x| x == k));
                                    }
                                }
                            }
                        }
                    }
                    json!({"id": id, "kind": "registry", "fields": f})
                }),
        }
    }

    /// Parse an id argument, reporting its pointer.
    pub(crate) fn id_arg(&self, v: &Value, path: &str) -> Result<u64, ArgError> {
        let s = norm_id(v.as_str().unwrap_or(""));
        parse_id(&**self.store.schema(), &s).map_err(|m| {
            // a rule id a refusal named reads as @rule/<id> (FT-976)
            let rule = self
                .tron
                .rules()
                .rules()
                .iter()
                .any(|r| r.id.eq_ignore_ascii_case(&s));
            ArgError {
                argument: path.into(),
                code: "invalid_argument",
                message: if rule {
                    format!("{s} is a rule, not an item: get {{\"ids\":[\"@rule/{s}\"]}} reads it")
                } else {
                    m
                },
            }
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
        let schema = self.store.schema();
        schema.kinds().iter().any(|k| {
            // a create alias (`vin`) is as sensitive as the field it fills
            let field = schema
                .create_alias(&k.name, name)
                .map_or(name, |(into, _)| into);
            k.field(field)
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
                // the summary view of get also shows tags (FT-379); find rows
                // keep the schema's summary fields only
                let mut names = self.store.schema().summary_fields_of(&it.kind);
                if !names.iter().any(|n| n == "tags") {
                    names.push("tags".into());
                }
                for f in names {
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
            // the same entries as the history tool: comments, claims and
            // releases too (FT-896), newest first
            let mut all = self.item_entries(v, it);
            all.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
            let total = all.len();
            let rows = fold_link_runs(all.into_iter().map(|(_, j)| j).collect());
            let h: Vec<Value> = rows.into_iter().take(n).collect();
            let shown: usize = h
                .iter()
                .map(|r| r["count"].as_u64().unwrap_or(1) as usize)
                .sum();
            let folded = h.iter().any(|r| r.get("count").is_some());
            o.insert("history".into(), json!(h));
            if total > shown {
                o.insert("history_omitted".into(), json!(total - shown));
            }
            if total > shown || folded {
                o.insert(
                    "history_more".into(),
                    json!({"tool": "history", "arguments": {"id": id}}),
                );
            }
            return Value::Object(o);
        }
        o.insert("fields".into(), self.field_obj(it, sel, view == "full"));
        if view == "work" && sel.is_none() {
            self.work_fields(it, &id, &mut o);
        }
        if view == "summary" && sel.is_none() {
            // a kind whose summary is empty shows what names it (FT-992)
            if let Some(Value::Object(f)) = o.get_mut("fields")
                && f.is_empty()
            {
                for k in ["code", "label", "name", "title", "health"] {
                    if let Some(x) = it.fields.get(k) {
                        f.insert(k.into(), self.shown(k, x.clone()));
                    }
                }
            }
            // a short body is in the summary of a kind that is mostly text (a
            // status update, a note, an article); a long one says it exists
            // and how to read it (FT-992)
            if !it.fields.contains_key("subject")
                && let Some(b) = it
                    .fields
                    .get("body")
                    .and_then(Value::as_str)
                    .filter(|b| !b.is_empty())
            {
                let n = b.chars().count();
                if n <= SUMMARY_BODY_CHARS {
                    if let Some(Value::Object(f)) = o.get_mut("fields") {
                        f.insert("body".into(), json!(b));
                    }
                } else {
                    o.insert("body_chars".into(), json!(n));
                    o.insert(
                        "body_more".into(),
                        json!({"tool": "get", "arguments": {"ids": [id], "fields": ["body"]}}),
                    );
                }
            }
        }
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
                // FT-1061: a parent that was voided is hidden; say so
                if v.items.get(&p).is_some_and(|x| x.voided) {
                    o.insert("parent_voided".into(), json!(true));
                }
            }
            if let Some(c) = v.live_claim(it.id, now) {
                o.insert("held_by".into(), json!(c.holder.agent));
            }
            self.notes_part(v, it, sel, &mut o);
            return Value::Object(o);
        }
        // work and full: the model's computed fields (never stored)
        let computed = self.store.schema().computed(v, it, now);
        if !computed.is_empty() {
            // false and 0 computed values say "nothing here": left out (FT-1014)
            let c: Map<String, Value> = computed
                .into_iter()
                .filter(|(k, _)| Self::want(sel, k) || sel.is_none())
                .filter(|(_, x)| {
                    sel.is_some()
                        || !(x.as_bool() == Some(false)
                            || x.as_f64() == Some(0.0)
                            || x.as_array().is_some_and(Vec::is_empty))
                })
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
        if it
            .parent
            .and_then(|p| v.items.get(&p))
            .is_some_and(|x| x.voided)
        {
            o.insert("parent_voided".into(), json!(true));
        }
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
                    if rule.symmetric {
                        j["symmetric"] = json!(true);
                    }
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
        // recorded links first; those made from text after them, newest
        // first and only so many, so they never crowd a recorded one out
        let (mut mentions, mut back): (Vec<_>, Vec<_>) =
            v.backlinks(it.id).into_iter().partition(|r| r.from_text());
        let mentioned = mentions.len();
        mentions.reverse();
        mentions.truncate(LINKED_FROM_TEXT);
        back.extend(mentions);
        let inbound: Vec<Value> = back
            .into_iter()
            .map(|r| {
                let mut j = json!({"lk": r.display(), "type": r.ty, "from": r.from.to_string()});
                if let Some(rule) = table.get(&r.ty) {
                    j["says"] = json!(rule.phrase(true));
                    if rule.symmetric {
                        // FT-361: stored once, lower id first; read from either end
                        j["symmetric"] = json!(true);
                    }
                }
                if let Some(n) = &r.note {
                    j["note"] = json!(n);
                }
                if let Some(m) = &r.meta {
                    j["meta"] = m.clone();
                }
                if is_gone(r.no) {
                    j["dangling"] = json!(true);
                }
                j
            })
            .collect();
        o.insert("linked_from".into(), json!(inbound));
        if mentioned > LINKED_FROM_TEXT {
            let to = id_str(self, v, it.id);
            o.insert(
                "linked_from_text".into(),
                json!({"total": mentioned, "listed": LINKED_FROM_TEXT,
                    "all": {"tool": "find", "arguments": {"queries": [{"kinds": ["status_update"],
                        "filter": {"link": {"to": to, "from_text": true}}, "order": "-id"}]}}}),
            );
        }
        let mut att =
            crate::blobs::attachment_rows(v, it.id, self.previews.as_deref(), view == "full");
        // FT-1050: one list of files per item, one row per file name: the
        // newest version. The older versions are its `older`, and the
        // computed `files` list drops what the row now says.
        if view == "work" || view == "full" {
            let num = |r: &Value| {
                r["lk"]
                    .as_str()
                    .and_then(|l| l.rsplit('-').next())
                    .and_then(|n| n.parse::<u64>().ok())
                    .unwrap_or(0)
            };
            let mut rows: Vec<Value> = Vec::new();
            let mut older: Vec<Vec<Value>> = Vec::new();
            for r in att.drain(..) {
                match rows
                    .iter()
                    .position(|x| x["filename"] == r["filename"] && !r["filename"].is_null())
                {
                    Some(i) => {
                        let (keep, drop) = if num(&r) > num(&rows[i]) {
                            (r, std::mem::replace(&mut rows[i], Value::Null))
                        } else {
                            (std::mem::replace(&mut rows[i], Value::Null), r)
                        };
                        older[i].push(drop["lk"].clone());
                        rows[i] = keep;
                    }
                    None => {
                        rows.push(r);
                        older.push(Vec::new());
                    }
                }
            }
            for (row, old) in rows.iter_mut().zip(older) {
                if !old.is_empty() {
                    row["versions"] = json!(old.len() + 1);
                    row["older"] = json!(old);
                }
            }
            if let Some(Value::Array(files)) =
                o.get_mut("computed").and_then(|c| c.get_mut("files"))
            {
                for row in rows.iter_mut() {
                    let name = row["filename"].clone();
                    if let Some(pos) = files.iter().position(|f| f["filename"] == name) {
                        let f = files.remove(pos);
                        for k in ["versions", "older", "prunable"] {
                            if let Some(x) = f.get(k)
                                && (k != "versions" || x.as_u64().unwrap_or(1) > 1)
                            {
                                row[k] = x.clone();
                            }
                        }
                    }
                }
                if files.is_empty()
                    && let Some(Value::Object(c)) = o.get_mut("computed")
                {
                    c.remove("files");
                    if c.is_empty() {
                        o.remove("computed");
                    }
                }
            }
            att = rows;
        }
        if !att.is_empty() || view == "full" {
            o.insert("attachments".into(), json!(att));
        }
        o.insert("claim".into(), self.claim_json(v, it.id, now));
        let kids: Vec<Value> = v.children.get(&it.id).map(|s| s.iter().filter_map(|c| v.items.get(c)).filter(|c| !c.voided).map(|c| json!({"id": id_str(self, v, c.id), "v": vtok(c.version), "title": title_of(c), "status": c.fields.get("status").cloned().unwrap_or(Value::Null), "state": if c.closed.is_some() {"closed"} else {"open"}})).collect()).unwrap_or_default();
        // no children: no key, in work and in full (FT-1014)
        if !kids.is_empty() {
            // how far an epic is: closed children of all (FT-1012)
            let done = kids.iter().filter(|k| k["state"] == "closed").count();
            o.insert(
                "children_progress".into(),
                json!({"done": done, "total": kids.len()}),
            );
            o.insert("children".into(), json!(kids));
        }
        let blockers: Vec<String> = v
            .open_blockers(it.id)
            .into_iter()
            .map(|b| id_str(self, v, b))
            .collect();
        o.insert("blocked_by".into(), json!(blockers));
        // FT-1073: the lane of each blocker, so a new bug that holds up work
        // is not mistaken for an idea; and what an open item blocks
        let blocker_lanes: serde_json::Map<String, Value> = v
            .open_blockers(it.id)
            .into_iter()
            .filter_map(|b| {
                let lane = flynnos_tickets::computed::lane_of(v, v.items.get(&b)?)?;
                Some((id_str(self, v, b), json!(lane)))
            })
            .collect();
        o.insert("blocker_lanes".into(), Value::Object(blocker_lanes));
        let blocks: Vec<String> = if it.closed.is_some() {
            Vec::new()
        } else {
            it.links
                .iter()
                .filter(|l| l.ty == "blocks" && v.is_open(l.to))
                .map(|l| id_str(self, v, l.to))
                .collect()
        };
        o.insert("blocks_open".into(), json!(blocks));
        let cs = v.comments.get(&it.id);
        o.insert("comments".into(), json!({"count": cs.map(Vec::len).unwrap_or(0),
            "last": cs.and_then(|c| c.last()).map(|c| json!({"comment": format!("cm-{}", c.no), "agent": c.meta.agent, "t": c.meta.t, "t_local": self.local(c.meta.t), "body": c.body}))}));
        // only the last one is here: say what reads the others (FT-1187)
        if cs.is_some_and(|c| c.len() > 1) {
            let id = id_str(self, v, it.id);
            if let Some(c) = o.get_mut("comments") {
                c["read_all"] = json!({"tool": "history", "arguments": {"id": id, "full": true}});
            }
        }
        self.notes_part(v, it, sel, &mut o);
        // the work view leaves out what says "nothing here" (FT-1014): no
        // links, backlinks, blockers, claim, parent or comments; the full view
        // leaves the same out and only adds what the work view lacks
        if view == "work" || view == "full" {
            for k in [
                "links",
                "linked_from",
                "blocked_by",
                "blocks_open",
                "attachments",
                "children",
            ] {
                if o.get(k)
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty)
                {
                    o.remove(k);
                }
            }
            if o.get("blocker_lanes")
                .is_some_and(|m| m.as_object().is_some_and(serde_json::Map::is_empty))
            {
                o.remove("blocker_lanes");
            }
            for k in ["claim", "parent"] {
                if o.get(k).is_some_and(Value::is_null) {
                    o.remove(k);
                }
            }
            if o.get("comments").and_then(|c| c["count"].as_u64()) == Some(0) {
                o.remove("comments");
            }
        }
        if view == "full" {
            o.insert("created".into(), self.who_json(&it.created));
            o.insert("updated".into(), self.who_json(&it.updated));
        }
        // fields narrows the blocks too (FT-1050): only the ones it names
        if let Some(l) = sel {
            let named = |k: &str| {
                l.iter().any(|f| {
                    f == k
                        || (k == "linked_from_text" && f == "linked_from")
                        || (k == "attachments" && f == "files")
                        || (k == "children_progress" && f == "children")
                })
            };
            for k in [
                "links",
                "linked_from",
                "linked_from_text",
                "attachments",
                "claim",
                "children",
                "children_progress",
                "blocked_by",
                "comments",
                "created",
                "updated",
            ] {
                if !named(k) {
                    o.remove(k);
                }
            }
        }
        Value::Object(o)
    }

    /// FT-861: every read of an item carries the notes about it: each one's
    /// id, title (or first line) and author, `flynn` for Flynn's own words.
    /// A note itself shows its author too. At most [`NOTES_SHOWN`], then the
    /// find that lists them all.
    fn notes_part(
        &self,
        v: &View,
        it: &ItemState,
        sel: &Option<Vec<String>>,
        o: &mut Map<String, Value>,
    ) {
        if it.kind == flynnos_records::kinds::NOTE && Self::want(sel, "author") {
            o.insert("author".into(), json!(flynnos_records::note_author(v, it)));
        }
        if !Self::want(sel, "notes") {
            return;
        }
        let notes = flynnos_records::notes_about(v, it.id);
        if notes.is_empty() {
            return;
        }
        let rows: Vec<Value> = notes
            .iter()
            .take(NOTES_SHOWN)
            .map(|n| {
                let mut r = json!({"id": id_str(self, v, n.id), "title": flynnos_records::note_title(n, 80),
                    "author": flynnos_records::note_author(v, n)});
                for k in ["for", "archived"] {
                    if let Some(x) = n.fields.get(k).filter(|x| !x.is_null() && **x != json!(false)) {
                        r[k] = x.clone();
                    }
                }
                r
            })
            .collect();
        o.insert("notes".into(), json!(rows));
        if notes.len() > NOTES_SHOWN {
            let id = id_str(self, v, it.id);
            o.insert(
                "notes_more".into(),
                json!({"count": notes.len(), "tool": "find", "arguments": {"queries": [{"kinds": ["note"], "filter": {"about": id}, "state": "any"}]}}),
            );
        }
    }

    /// The work view's extra fields (FT-889): what acting on an item needs
    /// besides the summary (priority, category, due, waiting_on and the
    /// body), so one read is enough. A long body is cut to
    /// [`WORK_BODY_CHARS`] with `body_cut` and the call that reads it whole.
    fn work_fields(&self, it: &ItemState, id: &str, o: &mut Map<String, Value>) {
        let mut cut = false;
        if let Some(Value::Object(f)) = o.get_mut("fields") {
            for name in WORK_FIELDS {
                if f.contains_key(*name) {
                    continue;
                }
                let Some(v) = it.fields.get(*name) else {
                    continue;
                };
                let mut v = self.shown(name, v.clone());
                if *name == "body"
                    && let Some(s) = v.as_str()
                    && s.chars().count() > WORK_BODY_CHARS
                {
                    v = json!(s.chars().take(WORK_BODY_CHARS).collect::<String>());
                    cut = true;
                }
                f.insert((*name).into(), v);
            }
            // an article's claims: what an agent edits with add_claim (FT-1072)
            if !f.contains_key("claims")
                && let Some(Value::Array(all)) = it.fields.get("claims")
                && !all.is_empty()
            {
                let mut by_mark = Map::new();
                for c in all {
                    let m = c["mark"].as_str().unwrap_or("none").to_owned();
                    let n = by_mark.get(&m).and_then(Value::as_u64).unwrap_or(0);
                    by_mark.insert(m, json!(n + 1));
                }
                let shown: Vec<Value> = all.iter().take(WORK_CLAIMS).cloned().collect();
                f.insert("claims".into(), self.shown("claims", json!(shown)));
                o.insert(
                    "claims_count".into(),
                    json!({"total": all.len(), "by_mark": by_mark}),
                );
                if all.len() > WORK_CLAIMS {
                    o.insert(
                        "claims_more".into(),
                        json!({"tool": "get", "arguments": {"ids": [id], "fields": ["claims"]}}),
                    );
                }
            }
        }
        // every field of its own kind, or its name under `empty_fields`
        let spec = flynnos_tickets::kinds::KINDS
            .iter()
            .any(|k| k.name == it.kind)
            .then(|| self.store.schema().kind(&it.kind))
            .flatten();
        if let Some(spec) = spec
            && let Some(Value::Object(f)) = o.get_mut("fields")
        {
            let mut empty = Vec::new();
            for name in KIND_FIELDS.iter().filter(|n| spec.field(n).is_some()) {
                match it.fields.get(*name) {
                    Some(v) if !v.is_null() => {
                        f.insert((*name).into(), self.shown(name, v.clone()));
                    }
                    _ => empty.push(*name),
                }
            }
            if !empty.is_empty() {
                o.insert("empty_fields".into(), json!(empty));
            }
        }
        if cut {
            o.insert("body_cut".into(), json!(true));
            o.insert(
                "body_more".into(),
                json!({"tool": "get", "arguments": {"ids": [id], "fields": ["body"]}}),
            );
        }
    }

    /// A history row as it is shown (FT-989): an edit to a long text gives
    /// what changed (lines added and removed, both lengths), not the whole
    /// text twice. [`Core::hist_json_raw`] is the row with the whole text.
    pub(crate) fn hist_json_pub(&self, v: &View, id: u64, h: &HistEntry) -> Value {
        let mut o = self.hist_json_raw(v, id, h);
        compact_long_text(&mut o);
        o
    }

    /// A history row with every text whole (`history {full:true}`).
    pub(crate) fn hist_json_raw(&self, v: &View, id: u64, h: &HistEntry) -> Value {
        let mut o = json!({"seq": h.seq, "v": vtok(h.version), "t": h.meta.t, "t_local": self.local(h.meta.t), "agent": h.meta.agent, "session": h.meta.session,
            "op": h.ev.name(), "changed": h.ev.changed(), "receipt": format!("rc-{}", h.meta.rc), "id": id_str(self, v, id)});
        // a row an undo wrote names the receipt it undid
        if let Some(u) = v
            .journal
            .get(&h.meta.rc)
            .and_then(|j| match j.blob.get("undoes") {
                Some(Value::Array(a)) if !a.is_empty() => Some(a),
                _ => None,
            })
        {
            o["undoes"] = if u.len() == 1 { u[0].clone() } else { json!(u) };
        }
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
                    o["reasons"] = json!([r]);
                }
            }
            LinkAdded { link } | LinkRemoved { link } => {
                o["link"] = json!({"type": link.ty, "to": link.to});
                // FT-1005: a file's link row says which file it is and what
                // was done: attach, detach, or revise (a new version of the
                // same name: one unlink and one link in the same write)
                if link.ty == flynnos_items::model::ATTACHMENT {
                    let name = link
                        .meta
                        .as_ref()
                        .and_then(|m| m.get("filename"))
                        .and_then(Value::as_str);
                    if let Some(n) = name {
                        o["link"]["filename"] = json!(n);
                    }
                    let added = matches!(h.ev, LinkAdded { .. });
                    let paired = v.items.get(&id).is_some_and(|it| {
                        it.history.iter().any(|x| {
                            x.meta.rc == h.meta.rc
                                && match &x.ev {
                                    LinkAdded { link: l } | LinkRemoved { link: l } => {
                                        l.ty == link.ty
                                            && matches!(x.ev, LinkAdded { .. }) != added
                                            && l.meta
                                                .as_ref()
                                                .and_then(|m| m.get("filename"))
                                                .and_then(Value::as_str)
                                                == name
                                    }
                                    _ => false,
                                }
                        })
                    });
                    // the op names what was done (FT-1005), not link or unlink
                    o["op"] = json!(match (paired, added) {
                        (true, _) => "revise",
                        (false, true) => "attach",
                        (false, false) => "detach",
                    });
                }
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
            if let Some(r) = j.blob.str("role").as_deref() {
                o["role"] = json!(r);
            }
            let mut reasons: Vec<&str> = o["reasons"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            // only the reasons of the ops that touched this item (FT-347)
            // parsed only when it has something to say: a feed builds
            // thousands of rows
            let blob = if j.blob.has("reasons") || j.blob.has("intent") {
                j.blob.parse()
            } else {
                Value::Null
            };
            let mine = flynnos_items::store::reasons_of(&blob, id);
            reasons.extend(mine.iter().map(String::as_str));
            if let Some(st) = blob.pointer("/intent/steps").and_then(Value::as_array) {
                reasons.extend(
                    st.iter()
                        .filter_map(|s| s.pointer("/args/reason")?.as_str()),
                );
            }
            reasons.dedup();
            // one shape everywhere: `reasons`, a list, left out when empty
            if !reasons.is_empty() {
                o["reasons"] = json!(reasons);
            }
        }
        o
    }
}

/// The fewest link rows in a row that `get` view history folds into one.
const LINK_RUN: usize = 3;
/// How many of a folded run's links its row names.
const LINK_RUN_SHOWN: usize = 10;

/// Fold each run of link (or unlink) entries by one writer into one row
/// (FT-1664): its `count`, the newest entry's `seq` and time, and the first
/// links by name. `history` reads every entry whole.
fn fold_link_runs(rows: Vec<Value>) -> Vec<Value> {
    let same = |a: &Value, b: &Value| {
        matches!(a["op"].as_str(), Some("link" | "unlink"))
            && ["op", "agent", "session"].iter().all(|k| a[*k] == b[*k])
    };
    let name = |r: &Value| {
        let l = &r["link"];
        let (way, end) = if r["inbound"] == true {
            ("from", &r["from"])
        } else {
            ("to", &l["to"])
        };
        let s = |x: &Value| x.as_str().unwrap_or_default().to_owned();
        format!("{} {} {way} {}", s(&l["lk"]), s(&l["type"]), s(end))
    };
    let mut out = Vec::new();
    for run in rows.chunk_by(same) {
        if run.len() < LINK_RUN {
            out.extend_from_slice(run);
            continue;
        }
        let first = &run[0];
        let mut o = json!({"count": run.len(), "oldest_seq": run[run.len() - 1]["seq"],
            "links": run.iter().take(LINK_RUN_SHOWN).map(name).collect::<Vec<_>>()});
        for k in ["seq", "op", "t", "t_local", "agent", "session", "id"] {
            o[k] = first[k].clone();
        }
        if run.len() > LINK_RUN_SHOWN {
            o["links_omitted"] = json!(run.len() - LINK_RUN_SHOWN);
        }
        out.push(o);
    }
    out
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

/// A text this long or longer is shown as a diff in history rows (FT-989).
pub const LONG_TEXT_CHARS: usize = 300;

/// At most this many added and removed lines, and characters of them, in
/// one field's diff (FT-989).
const DIFF_LINES: usize = 20;
const DIFF_CHARS: usize = 1_500;

/// Turn a long text's `from` and `to` in a history row into a line diff
/// under `text` (FT-989): `from_chars`, `to_chars`, `added` and `removed`
/// lines (cut with `cut: true`), and `full` names the call with every text.
pub(crate) fn compact_long_text(o: &mut Value) {
    let long = |x: Option<&Value>| {
        x.and_then(Value::as_str)
            .is_some_and(|s| s.chars().count() >= LONG_TEXT_CHARS)
    };
    let keys: Vec<String> = ["from", "to"]
        .iter()
        .filter_map(|side| o.get(*side).and_then(Value::as_object))
        .flat_map(|m| m.keys().cloned())
        .collect();
    let mut text = Map::new();
    for k in keys {
        if text.contains_key(&k) || !(long(o["from"].get(&k)) || long(o["to"].get(&k))) {
            continue;
        }
        let take = |side: &str, o: &mut Value| {
            o.get_mut(side)
                .and_then(Value::as_object_mut)
                .and_then(|m| m.remove(&k))
        };
        let from = take("from", o);
        let to = take("to", o);
        let lines = |x: &Option<Value>| -> Vec<String> {
            x.as_ref()
                .and_then(Value::as_str)
                .map(|s| s.lines().map(str::to_owned).collect())
                .unwrap_or_default()
        };
        let (a, b) = (lines(&from), lines(&to));
        // lines in one side and not the other, counted (a multiset diff)
        let only = |x: &[String], y: &[String]| -> Vec<String> {
            let mut left: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
            for l in y {
                *left.entry(l.as_str()).or_default() += 1;
            }
            x.iter()
                .filter(|l| match left.get_mut(l.as_str()) {
                    Some(n) if *n > 0 => {
                        *n -= 1;
                        false
                    }
                    _ => true,
                })
                .cloned()
                .collect()
        };
        let mut cut = false;
        let mut capped = |v: Vec<String>| -> Vec<String> {
            let mut out = Vec::new();
            let mut used = 0;
            for l in v {
                let n = l.chars().count();
                if out.len() >= DIFF_LINES || used + n > DIFF_CHARS {
                    cut = true;
                    // one long line (a paragraph) still shows, cut short
                    if out.is_empty() {
                        out.push(l.chars().take(DIFF_CHARS).collect());
                    }
                    break;
                }
                used += n;
                out.push(l);
            }
            out
        };
        let added = capped(only(&b, &a));
        let removed = capped(only(&a, &b));
        let chars = |x: &Option<Value>| {
            x.as_ref()
                .and_then(Value::as_str)
                .map(|s| s.chars().count())
        };
        let mut d = json!({"from_chars": chars(&from), "to_chars": chars(&to),
            "added": added, "removed": removed});
        if cut {
            d["cut"] = json!(true);
        }
        // the same lines in another order or spacing: say so, not "no change"
        if d["added"].as_array().is_some_and(Vec::is_empty)
            && d["removed"].as_array().is_some_and(Vec::is_empty)
            && from != to
        {
            d["order_or_spacing"] = json!(true);
        }
        text.insert(k, d);
    }
    if !text.is_empty() {
        let id = o["id"].clone();
        o["text"] = Value::Object(text);
        o["full"] = json!({"tool": "history", "arguments": {"id": id, "full": true}});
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

/// The server instructions: the fixed wake contract (sent at initialize;
/// counted in the token budget). See [`crate::wake`].
pub fn server_instructions() -> String {
    crate::wake::WAKE_CONTRACT.into()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// A refusal's text for the log feed (FT-900): at most 100 characters,
/// control characters cleaned, and every quoted part (`"..."`, `'...'`)
/// replaced by `"..."` since it may hold what the caller sent.
fn short_message(m: &str) -> String {
    let mut out = String::new();
    let mut quote: Option<char> = None;
    for c in m.chars() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                    out.push_str("...");
                    out.push('"');
                }
            }
            None if c == '"' => {
                quote = Some('"');
                out.push('"');
            }
            None if c == '\'' && out.chars().last().is_none_or(|p| !p.is_alphanumeric()) => {
                quote = Some('\'');
                out.push('"');
            }
            None => out.push(if c.is_control() { ' ' } else { c }),
        }
    }
    if quote.is_some() {
        out.push_str("...\"");
    }
    out.chars().take(100).collect()
}

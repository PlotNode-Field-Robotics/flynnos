//! The routes. The rule of this file (RL-57): every route except
//! `GET /api/v1/health`, `GET /api/v1/build` and the four open sign-in routes
//! under `/api/v1/auth` needs a signed-in Portal session, and a request
//! without one is refused with 401 before it looks at the request body or any
//! path detail. Agent tokens are not a way in here: the gate refuses them.

use crate::auth::PortalAuth;
use crate::commands::{Commands, NoCommands};
use crate::envelope::CommandEnvelope;
use crate::gate::{Access, Gate, with_cookie};
use crate::guard::HostPolicy;
use crate::hub::{Entry, Hub, Notice, Shown};
use crate::{API_VERSION, EnvelopeError};
use axum::Router;
use axum::extract::{RawQuery, Request, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use flynnos_auth::portal_session::{Principal, Stamp};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::convert::Infallible;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Semaphore, broadcast, mpsc};
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;

/// The header a client sends with its own build id.
pub const BUILD_HEADER: &str = "x-flynn-build";
/// The largest command body.
pub const MAX_COMMAND_BYTES: usize = 64 * 1024;
/// At most this many `/events` streams at once, in all.
pub const MAX_STREAMS: usize = 32;
/// At most this many `/events` streams per session: one signed-in session
/// (a runaway tab, a stolen cookie) must not use them all and lock the
/// others out.
pub const MAX_STREAMS_PER_SESSION: usize = 4;
/// A stream asks the gate again this often and ends when its session is gone
/// (signed out, revoked, expired), so a sign-out ends what it opened.
pub const STREAM_RECHECK: Duration = Duration::from_secs(60);
/// An `/events` stream ends after this long; the client reconnects with its
/// last event id and loses nothing.
pub const STREAM_MAX_LIFE: Duration = Duration::from_secs(30 * 60);
/// The SSE heartbeat comment (inside the 15 to 30 s the design asks for).
pub const HEARTBEAT: Duration = Duration::from_secs(20);
/// A client that cannot take an event for this long is dropped.
const SEND_STALL: Duration = Duration::from_secs(10);
/// `build.json` in the web dir is read up to this size.
const BUILD_FILE_MAX: u64 = 4096;

/// The peer address of the TCP connection a request came in on. The accept
/// loop sets it; a request that arrives any other way has none, and is then
/// treated as coming from a non-proxy address (so no header can pick the
/// rate-limit key).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerAddr(pub IpAddr);

/// Open `/events` streams per session.
#[derive(Default)]
struct SessionStreams {
    counts: Mutex<HashMap<String, usize>>,
}

/// One session's place among its streams; gives it back when dropped.
struct StreamSlot {
    reg: Arc<SessionStreams>,
    session: String,
}

impl SessionStreams {
    fn take(self: &Arc<Self>, session: &str, cap: usize) -> Option<StreamSlot> {
        let mut m = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        let n = m.entry(session.to_string()).or_insert(0);
        if *n >= cap {
            return None;
        }
        *n += 1;
        Some(StreamSlot {
            reg: Arc::clone(self),
            session: session.to_string(),
        })
    }
}

impl Drop for StreamSlot {
    fn drop(&mut self) {
        let mut m = self.reg.counts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = m.get_mut(&self.session) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                m.remove(&self.session);
            }
        }
    }
}

/// What `GET /api/v1/build` reports.
#[derive(Clone, Debug)]
pub struct BuildInfo {
    /// This daemon's own version string.
    pub server: String,
    /// The directory of the web build in use (the updater's `current` link);
    /// its `build.json` holds `{"build_id": "..."}`. Read on every request, so
    /// a flipped link shows at once. `None`: no web build is served from here.
    pub web_dir: Option<PathBuf>,
}

impl BuildInfo {
    /// The build id of the web build now in place.
    pub fn web_build(&self) -> Option<String> {
        use std::io::Read;
        let dir = self.web_dir.as_ref()?;
        let f = std::fs::File::open(dir.join("build.json")).ok()?;
        let mut buf = Vec::new();
        f.take(BUILD_FILE_MAX).read_to_end(&mut buf).ok()?;
        let v: Value = serde_json::from_slice(&buf).ok()?;
        let id = v.get("build_id")?.as_str()?;
        let ok = !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_');
        ok.then(|| id.to_string())
    }
}

/// Everything the routes share.
#[derive(Clone)]
pub struct ApiState {
    pub(crate) gate: Arc<dyn Gate>,
    /// The sign-in service behind the gate, when there is one.
    pub(crate) auth: Option<Arc<PortalAuth>>,
    pub(crate) commands: Arc<dyn Commands>,
    /// The item index behind `GET /api/v1/index` (`None`: 501 after the gate).
    pub(crate) index: Option<Arc<dyn crate::find::ItemIndex>>,
    /// The Home tiles behind `GET /api/v1/tiles` (`None`: 501 after the gate).
    pub(crate) tiles: Option<Arc<dyn crate::tiles::TileSource>>,
    /// The registry behind `GET /api/v1/registry` (`None`: 501 after the gate).
    pub(crate) registry: Option<Arc<dyn crate::registry::RegistrySource>>,
    /// The smart filters behind `GET /api/v1/smart` (`None`: 501 after the gate).
    pub(crate) smart: Option<Arc<dyn crate::smart::SmartSource>>,
    /// Where Home's digest and health strip come from (`None`: 501 after the gate).
    pub(crate) home: Option<Arc<dyn crate::home::HomeSource>>,
    /// The recent change sets behind `/api/v1/changes` (`None`: 501 after the gate).
    pub(crate) changes: Option<Arc<dyn crate::changes::ChangeSource>>,
    /// The status updates behind `GET /api/v1/status-updates` (`None`: 501 after the gate).
    pub(crate) status_updates: Option<Arc<dyn crate::status_updates::StatusSource>>,
    /// The ticket categories behind `GET /api/v1/categories` (`None`: 501 after the gate).
    pub(crate) categories: Option<Arc<dyn crate::categories::CategorySource>>,
    /// Flynn's marks behind `GET /api/v1/marks` (`None`: 501 after the gate).
    pub(crate) marks: Option<Arc<dyn crate::marks::MarkSource>>,
    /// Notes behind `GET /api/v1/notes` (`None`: 501 after the gate).
    pub(crate) notes: Option<Arc<dyn crate::notes::NoteSource>>,
    /// The Codex landing behind `GET /api/v1/codex` (`None`: 501 after the gate).
    pub(crate) codex: Option<Arc<dyn crate::codex::CodexSource>>,
    /// The asset list behind `GET /api/v1/assets` (`None`: 501 after the gate).
    pub(crate) assets: Option<Arc<dyn crate::assets::AssetsSource>>,
    /// The work overview behind `GET /api/v1/work` (`None`: 501 after the gate).
    pub(crate) work: Option<Arc<dyn crate::work::WorkSource>>,
    /// The board behind `GET /api/v1/now` (`None`: 501 after the gate).
    pub(crate) now: Option<Arc<dyn crate::now::NowSource>>,
    /// Checkpoints and open loops behind `GET /api/v1/loops` (`None`: 501 after the gate).
    pub(crate) loops: Option<Arc<dyn crate::loops::LoopsSource>>,
    /// The day's answers behind `GET /api/v1/said` (`None`: 501 after the gate).
    pub(crate) said: Option<Arc<dyn crate::said::SaidSource>>,
    /// Flynn's devices behind `GET /api/v1/devices` (`None`: 501 after the gate).
    pub(crate) devices: Option<Arc<dyn crate::devices::DeviceSource>>,
    /// The decision register behind `GET /api/v1/decisions` (`None`: 501 after the gate).
    pub(crate) decisions: Option<Arc<dyn crate::decisions::DecisionSource>>,
    /// GitHub status from PERISCOPE behind `GET /api/v1/github` (`None`: 501).
    pub(crate) github: Option<Arc<dyn crate::github::GithubSource>>,
    /// Kora's views and scorecard behind `/api/v1/kora/*` (`None`: 501 after the gate).
    pub(crate) kora: Option<Arc<dyn crate::kora::KoraSource>>,
    /// The help pages behind `GET /api/v1/gem` (`None`: 501 after the gate).
    pub(crate) gem: Option<Arc<dyn crate::gem::GemSource>>,
    /// The search behind `GET /api/v1/search` (`None`: 501 after the gate).
    pub(crate) search: Option<Arc<dyn crate::search::SearchSource>>,
    /// The setup line of a new device (`None`: 404).
    pub(crate) setup: Option<Arc<dyn crate::setup::SetupDesk>>,
    /// One item for `GET /api/v1/items/{id}` (`None`: 501 after the gate).
    pub(crate) items: Option<Arc<dyn crate::item::ItemSource>>,
    /// Attached files for `GET /api/v1/blob/{hash}` (`None`: 501 after the gate).
    pub(crate) blobs: Option<Arc<dyn crate::blob::BlobSource>>,
    /// Slots for downloads in flight (a download holds one until it ends).
    pub(crate) blob_slots: Arc<Semaphore>,
    /// Places in the short line for a download slot.
    pub(crate) blob_waiters: Arc<Semaphore>,
    /// Where `POST /api/v1/upload` stores a file (`None`: 501 after the gate).
    pub(crate) uploads: Option<Arc<dyn crate::upload::UploadSink>>,
    /// Slots for uploads in flight (one is held until the file is stored).
    pub(crate) upload_slots: Arc<Semaphore>,
    /// The Review stack behind `GET /api/v1/review` (`None`: 501 after the gate).
    pub(crate) review: Option<Arc<dyn crate::review::ReviewSource>>,
    hub: Arc<Hub>,
    build: BuildInfo,
    /// The home time zone's IANA name, sent with the signed-in security list.
    pub(crate) time_zone: Option<String>,
    streams: Arc<Semaphore>,
    session_streams: Arc<SessionStreams>,
    per_session: usize,
    stop: CancellationToken,
    stream_life: Duration,
    heartbeat: Duration,
    recheck: Duration,
    hosts: Arc<HostPolicy>,
}

impl ApiState {
    pub fn new(
        gate: Arc<dyn Gate>,
        hub: Arc<Hub>,
        build: BuildInfo,
        stop: CancellationToken,
    ) -> ApiState {
        ApiState {
            gate,
            auth: None,
            commands: Arc::new(NoCommands),
            index: None,
            tiles: None,
            registry: None,
            smart: None,
            home: None,
            changes: None,
            status_updates: None,
            marks: None,
            notes: None,
            codex: None,
            categories: None,
            assets: None,
            work: None,
            now: None,
            loops: None,
            said: None,
            devices: None,
            decisions: None,
            github: None,
            kora: None,
            gem: None,
            search: None,
            setup: None,
            items: None,
            blobs: None,
            blob_slots: Arc::new(Semaphore::new(crate::blob::MAX_BLOB_STREAMS)),
            blob_waiters: Arc::new(Semaphore::new(crate::blob::MAX_BLOB_WAITERS)),
            uploads: None,
            upload_slots: Arc::new(Semaphore::new(crate::upload::MAX_UPLOADS)),
            review: None,
            hub,
            build,
            time_zone: None,
            streams: Arc::new(Semaphore::new(MAX_STREAMS)),
            session_streams: Arc::new(SessionStreams::default()),
            per_session: MAX_STREAMS_PER_SESSION,
            stop,
            stream_life: STREAM_MAX_LIFE,
            heartbeat: HEARTBEAT,
            recheck: STREAM_RECHECK,
            hosts: Arc::new(HostPolicy::new(&[], 0)),
        }
    }

    /// Real sign-in: `auth` becomes the gate (a valid session cookie, and
    /// nothing else) and serves the `/api/v1/auth` routes.
    pub fn with_auth(mut self, auth: Arc<PortalAuth>) -> ApiState {
        self.gate = auth.clone();
        self.auth = Some(auth);
        self
    }

    /// What runs a signed-in person's command envelope. Without this the
    /// command route answers 501 after the gate and the shape check.
    pub fn with_commands(mut self, commands: Arc<dyn Commands>) -> ApiState {
        self.commands = commands;
        self
    }

    /// Where `GET /api/v1/index` reads the compact item index from.
    pub fn with_index(mut self, index: Arc<dyn crate::find::ItemIndex>) -> ApiState {
        self.index = Some(index);
        self
    }

    /// Where `GET /api/v1/tiles` reads the Home tiles from.
    pub fn with_tiles(mut self, tiles: Arc<dyn crate::tiles::TileSource>) -> ApiState {
        self.tiles = Some(tiles);
        self
    }

    /// Where `GET /api/v1/registry` reads the registry from.
    pub fn with_registry(mut self, registry: Arc<dyn crate::registry::RegistrySource>) -> ApiState {
        self.registry = Some(registry);
        self
    }

    /// Where `GET /api/v1/smart` reads the smart filters from.
    pub fn with_smart(mut self, smart: Arc<dyn crate::smart::SmartSource>) -> ApiState {
        self.smart = Some(smart);
        self
    }

    /// Where the `/api/v1/kora/*` routes read Kora's views and record marks.
    pub fn with_kora(mut self, kora: Arc<dyn crate::kora::KoraSource>) -> ApiState {
        self.kora = Some(kora);
        self
    }

    /// Where `GET /api/v1/github` reads PERISCOPE's GitHub status from.
    pub fn with_github(mut self, github: Arc<dyn crate::github::GithubSource>) -> ApiState {
        self.github = Some(github);
        self
    }

    /// What answers `GET /api/v1/search`.
    pub fn with_search(mut self, search: Arc<dyn crate::search::SearchSource>) -> ApiState {
        self.search = Some(search);
        self
    }

    /// Where `GET /api/v1/gem*` reads the help pages from.
    pub fn with_gem(mut self, gem: Arc<dyn crate::gem::GemSource>) -> ApiState {
        self.gem = Some(gem);
        self
    }

    /// Who answers the setup line of a new device.
    pub fn with_setup(mut self, desk: Arc<dyn crate::setup::SetupDesk>) -> ApiState {
        self.setup = Some(desk);
        self
    }

    /// Where `GET /api/v1/home/*` reads Home's data from.
    pub fn with_home(mut self, home: Arc<dyn crate::home::HomeSource>) -> ApiState {
        self.home = Some(home);
        self
    }

    /// Where `/api/v1/changes` reads the recent change sets from.
    pub fn with_changes(mut self, changes: Arc<dyn crate::changes::ChangeSource>) -> ApiState {
        self.changes = Some(changes);
        self
    }

    /// Where `GET /api/v1/status-updates` reads the status updates from.
    pub fn with_status_updates(
        mut self,
        s: Arc<dyn crate::status_updates::StatusSource>,
    ) -> ApiState {
        self.status_updates = Some(s);
        self
    }

    /// The home time zone, for the web app's day maths (FT-1781).
    pub fn with_time_zone(mut self, name: &str) -> ApiState {
        self.time_zone = Some(name.to_string());
        self
    }

    /// Where `GET /api/v1/categories` reads the ticket categories from.
    pub fn with_categories(mut self, c: Arc<dyn crate::categories::CategorySource>) -> ApiState {
        self.categories = Some(c);
        self
    }

    /// Where `GET /api/v1/marks` reads Flynn's marks from.
    pub fn with_marks(mut self, s: Arc<dyn crate::marks::MarkSource>) -> ApiState {
        self.marks = Some(s);
        self
    }

    /// Where `GET /api/v1/notes` reads the notes from.
    pub fn with_notes(mut self, s: Arc<dyn crate::notes::NoteSource>) -> ApiState {
        self.notes = Some(s);
        self
    }

    /// Where `GET /api/v1/codex` reads the Codex landing from.
    pub fn with_codex(mut self, s: Arc<dyn crate::codex::CodexSource>) -> ApiState {
        self.codex = Some(s);
        self
    }

    /// Where `GET /api/v1/assets` reads the asset list from.
    pub fn with_assets(mut self, assets: Arc<dyn crate::assets::AssetsSource>) -> ApiState {
        self.assets = Some(assets);
        self
    }

    /// Where `GET /api/v1/now` reads the board from.
    pub fn with_now(mut self, now: Arc<dyn crate::now::NowSource>) -> ApiState {
        self.now = Some(now);
        self
    }

    /// Where `GET /api/v1/work` reads the work overview from.
    pub fn with_work(mut self, work: Arc<dyn crate::work::WorkSource>) -> ApiState {
        self.work = Some(work);
        self
    }

    /// Where `GET /api/v1/devices` reads Flynn's devices from.
    pub fn with_devices(mut self, d: Arc<dyn crate::devices::DeviceSource>) -> ApiState {
        self.devices = Some(d);
        self
    }

    /// Where `GET /api/v1/loops` reads checkpoints and open loops from.
    pub fn with_loops(mut self, loops: Arc<dyn crate::loops::LoopsSource>) -> ApiState {
        self.loops = Some(loops);
        self
    }

    /// Where `GET /api/v1/said` reads the day's answers from.
    pub fn with_said(mut self, said: Arc<dyn crate::said::SaidSource>) -> ApiState {
        self.said = Some(said);
        self
    }

    /// Where `GET /api/v1/decisions` reads the decision register from.
    pub fn with_decisions(
        mut self,
        decisions: Arc<dyn crate::decisions::DecisionSource>,
    ) -> ApiState {
        self.decisions = Some(decisions);
        self
    }

    /// Where `GET /api/v1/items/{id}` reads one item from.
    pub fn with_items(mut self, items: Arc<dyn crate::item::ItemSource>) -> ApiState {
        self.items = Some(items);
        self
    }

    /// Where `GET /api/v1/blob/{hash}` reads an attached file from.
    pub fn with_blobs(mut self, blobs: Arc<dyn crate::blob::BlobSource>) -> ApiState {
        self.blobs = Some(blobs);
        self
    }

    /// How many downloads may stream at once (default 8); the next gets 503.
    pub fn with_blob_slots(mut self, n: usize) -> ApiState {
        self.blob_slots = Arc::new(Semaphore::new(n));
        self
    }

    /// What stores the files `POST /api/v1/upload` takes.
    pub fn with_uploads(mut self, uploads: Arc<dyn crate::upload::UploadSink>) -> ApiState {
        self.uploads = Some(uploads);
        self
    }

    /// How many uploads may run at once (default 2); the next gets 503.
    pub fn with_upload_slots(mut self, n: usize) -> ApiState {
        self.upload_slots = Arc::new(Semaphore::new(n));
        self
    }

    /// Where `GET /api/v1/review` reads the Review stack from. The decisions
    /// themselves run through the command runner ([`Self::with_commands`]).
    pub fn with_review(mut self, review: Arc<dyn crate::review::ReviewSource>) -> ApiState {
        self.review = Some(review);
        self
    }

    /// Streams one session may hold at once (default 4).
    pub fn with_session_stream_cap(mut self, cap: usize) -> ApiState {
        self.per_session = cap;
        self
    }

    /// How often an open stream asks the gate whether its session lives.
    pub fn with_stream_recheck(mut self, every: Duration) -> ApiState {
        self.recheck = every;
        self
    }

    /// The public host names the listener answers to besides the loopback
    /// names (`[portal] hosts`), and the port it listens on. Any other `Host`
    /// is refused with 421; a write must name exactly these origins.
    pub fn with_hosts(mut self, hosts: &[String], listen_port: u16) -> ApiState {
        self.hosts = Arc::new(HostPolicy::new(hosts, listen_port));
        self
    }

    /// Other stream limits (tests use short ones).
    pub fn with_stream_limits(
        mut self,
        max_streams: usize,
        life: Duration,
        heartbeat: Duration,
    ) -> ApiState {
        self.streams = Arc::new(Semaphore::new(max_streams));
        self.stream_life = life;
        self.heartbeat = heartbeat;
        self
    }
}

pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/build", get(build))
        // other methods on this route are the same 401 as any unknown route,
        // not a 405 with an `Allow` header that would name it: the handler
        // itself tells the methods apart (a method router adds `Allow`)
        .route("/api/v1/command", any(command))
        // find and capture (stage 4): same gate, same page rules
        .route("/api/v1/index", any(crate::find::index))
        .route("/api/v1/capture", any(crate::find::capture))
        // Hand to Claude (stage 7): a capture about an item, same rights
        .route("/api/v1/handoff", any(crate::find::handoff))
        // the Home tiles (stage 3): same gate, read only
        .route("/api/v1/tiles", any(crate::tiles::tiles))
        // the registry (stage 5): kinds, fields and views as data
        .route("/api/v1/registry", any(crate::registry::registry))
        // the smart filters of the Views screen (stage 5)
        .route("/api/v1/smart", any(crate::smart::smart))
        .route("/api/v1/smart/{id}", any(crate::smart::smart))
        // Home (stage 3): digest, caught-up mark, health strip
        .route("/api/v1/home/digest", any(crate::home::digest))
        .route("/api/v1/home/caught-up", any(crate::home::caught_up))
        .route("/api/v1/home/health", any(crate::home::health))
        // recent changes and undo by change set (stage 5)
        .route("/api/v1/changes", any(crate::changes::list))
        .route("/api/v1/changes/undo", any(crate::changes::undo))
        // the status updates above it (FT-677): read only, the whole log
        .route("/api/v1/status-updates", any(crate::status_updates::list))
        // the ticket categories (FT-685): same gate, read only
        .route("/api/v1/categories", any(crate::categories::list))
        // Flynn's marks on GEM pages (FT-715): read only; writes use /command
        .route("/api/v1/marks", any(crate::marks::list))
        // notes (FT-862): read only; writes use /command
        .route("/api/v1/notes", any(crate::notes::list))
        .route("/api/v1/notes/{id}", any(crate::notes::note))
        // the Codex landing (FT-1030): read only; writes use /command
        .route("/api/v1/codex", any(crate::codex::landing))
        // the asset list (FT-2012): same gate, read only
        .route("/api/v1/assets", any(crate::assets::assets))
        // the work overview (stage 6): same gate, read only
        .route("/api/v1/work", any(crate::work::work))
        // the "Now" board: who is doing what and what waits, read only
        .route("/api/v1/now", any(crate::now::now))
        // checkpoints and open loops per project (stage 6): read only
        .route("/api/v1/loops", any(crate::loops::loops))
        // "Said today" (FT-1913): read only; yes and wrong use /command
        .route("/api/v1/said", any(crate::said::said))
        // Flynn's devices (FT-745): read only
        .route("/api/v1/devices", any(crate::devices::devices))
        // the decision register (stage 6): read only
        .route("/api/v1/decisions", any(crate::decisions::list))
        .route("/api/v1/decisions/{id}", any(crate::decisions::detail))
        // GitHub status (stage 6): same gate, read only
        .route("/api/v1/github", any(crate::github::github))
        // Kora (FT-793): device health, incidents, would-haves, scorecard
        .route("/api/v1/kora/score", any(crate::kora::score))
        .route("/api/v1/kora/snooze", any(crate::kora::snooze))
        .route("/api/v1/kora/alert", any(crate::kora::alert))
        .route("/api/v1/kora/{view}", any(crate::kora::view))
        // the help pages: same gate, read only, compiled in
        .route("/api/v1/gem", any(crate::gem::list))
        .route("/api/v1/gem/search", any(crate::gem::search))
        .route("/api/v1/gem/{kind}/{name}", any(crate::gem::page))
        // one search over everything written (FT-2011): same gate, read only
        .route("/api/v1/search", any(crate::search::search))
        // the item page (stage 5): one item, same gate, read only
        .route("/api/v1/items/{id}", any(crate::item::item))
        // an attached file (stage 8): same gate, only what the item page may show
        .route("/api/v1/blob/{hash}", any(crate::blob::blob))
        // a file from a signed-in person (FT-676): stored, attached to nothing yet
        .route(crate::upload::UPLOAD_PATH, any(crate::upload::upload))
        // the Review stack (stage 5): read it, decide on a card
        .route("/api/v1/review", any(crate::review::stack))
        .route("/api/v1/review/act", any(crate::review::act))
        // the physical OK page (stage 11): only the approval device opens,
        // approves or denies, each with a fresh passkey answer
        .route("/api/v1/approvals", any(crate::approvals::list))
        .route("/api/v1/approvals/{id}/{what}", any(crate::approvals::act))
        // the owner step-up (FT-466): a fresh passkey for one planned action
        .route("/api/v1/owner/begin", any(crate::owner::begin))
        .route("/api/v1/owner/finish", any(crate::owner::finish))
        .route(
            "/api/v1/owner/reveal/begin",
            any(crate::owner_reveal::begin),
        )
        .route(
            "/api/v1/owner/reveal/finish",
            any(crate::owner_reveal::finish),
        )
        .route("/api/v1/owner/file", any(crate::owner::file))
        .route("/api/v1/owner/files", any(crate::owner::files))
        // the bytes of one of those files, a download only
        .route("/api/v1/owner/files/{hash}", any(crate::blob::blob))
        // photo to fact (stage 8): mark an item's photo or PDF for Claude
        .route("/api/v1/items/{id}/read-me", any(crate::read_me::read_me))
        // "I've read it" on a Codex article (FT-1031)
        .route(
            "/api/v1/items/{id}/reviewed",
            any(crate::codex_review::reviewed),
        )
        // a new device's setup line (FT-730): no sign-in, see setup.rs
        .route("/api/v1/setup", any(crate::setup::setup))
        .route("/api/v1/setup/{step}", any(crate::setup::setup))
        .route("/api/v1", any(gated_unknown))
        .route("/api/v1/{*rest}", any(api_rest))
        // the browser extension's door (F-064.5): bearer token only
        .route("/api/ext/v1/token", any(crate::ext_routes::token))
        .route("/api/ext/v1/{*rest}", any(crate::ext_routes::api))
        .route("/events", get(events))
        .fallback(not_found)
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&state.hosts),
            crate::guard::guard,
        ))
        .with_state(state)
}

pub(crate) fn reply(status: StatusCode, body: Value) -> Response {
    let mut r = (status, body.to_string()).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    r
}

/// Everything else under `/api/v1`: the `auth` routes, or an unknown path
/// (one catch-all, so no route can shadow another).
async fn api_rest(State(s): State<ApiState>, req: Request) -> Response {
    if req.uri().path().starts_with("/api/v1/auth/") {
        return crate::auth_routes::dispatch(s, req).await;
    }
    gated_unknown(State(s), req).await
}

/// The gate's answer for a request: the person, or the refusal to send.
pub(crate) async fn admit(s: &ApiState, headers: &HeaderMap) -> Result<Access, Response> {
    crate::gate::check_blocking(&s.gate, headers, true)
        .await
        .map_err(|d| d.into_response())
}

async fn health() -> Response {
    reply(StatusCode::OK, json!({"ok": true, "api": API_VERSION}))
}

async fn build(State(s): State<ApiState>, headers: HeaderMap) -> Response {
    let web = s.build.web_build();
    let client = headers
        .get(BUILD_HEADER)
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.len() <= 64);
    // stale only when both ids are known and differ
    let stale = match (&web, client) {
        (Some(w), Some(c)) => json!(w != c),
        _ => Value::Null,
    };
    reply(
        StatusCode::OK,
        json!({
            "api": API_VERSION,
            "server": s.build.server,
            "web": web,
            "client_stale": stale,
        }),
    )
}

/// Any other `/api/v1` path or method. Signed out it is 401 whether or not
/// the route exists, so the answer teaches nothing.
pub(crate) async fn gated_unknown(State(s): State<ApiState>, req: Request) -> Response {
    match admit(&s, req.headers()).await {
        Err(r) => r,
        Ok(a) => with_cookie(
            reply(StatusCode::NOT_FOUND, json!({"error": "not_found"})),
            &a,
        ),
    }
}

async fn not_found() -> Response {
    reply(StatusCode::NOT_FOUND, json!({"error": "not_found"}))
}

/// `POST /api/v1/command`: the envelope over `plan`/`apply`.
async fn command(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != http::Method::POST {
        return gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller's body is never read
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let body = match axum::body::to_bytes(req.into_body(), MAX_COMMAND_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return reply(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({"error": "too_large", "max_bytes": MAX_COMMAND_BYTES}),
            );
        }
    };
    let r = match CommandEnvelope::parse(&body) {
        Err(e) => reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_envelope", "message": e.to_string(), "kind": kind_of(&e)}),
        ),
        Ok(env) => {
            // The writer is decided here, from the session alone: the stamp
            // is made from the checked principal and nothing in the request
            // (no field, no header) can name another identity (M5, FT-254).
            let stamp = Stamp::new(Principal::Portal(access.principal.clone()), None);
            let commands = Arc::clone(&s.commands);
            match tokio::task::spawn_blocking(move || commands.run(&stamp, env)).await {
                Ok(done) => reply(done.status, done.body),
                Err(_) => reply(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({"error": "internal"}),
                ),
            }
        }
    };
    with_cookie(r, &access)
}

fn kind_of(e: &EnvelopeError) -> &'static str {
    match e {
        EnvelopeError::Json(_) => "json",
        EnvelopeError::Version(_) => "version",
        EnvelopeError::Key => "key",
        EnvelopeError::Ops => "ops",
        EnvelopeError::Plan => "plan",
    }
}

fn changed(n: &Notice) -> Event {
    Event::default()
        .id(n.seq.to_string())
        .event("changed")
        .data(json!({"kind": n.kind, "id": n.id, "seq": n.seq}).to_string())
}

fn resync(head: u64) -> Event {
    Event::default()
        .id(head.to_string())
        .event("resync")
        .data(json!({"seq": head}).to_string())
}

/// A show (FT-283) has no event id: the id a client resumes from stays the
/// ledger seq of the last change it saw.
fn show_event(s: &Shown) -> Event {
    Event::default()
        .event("show")
        .data(json!({"path": s.path, "label": s.label, "seq": s.seq}).to_string())
}

/// `GET /events`: the change stream, and shows (FT-283).
async fn events(
    State(s): State<ApiState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    let access = match admit(&s, &headers).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    // this session's own cap first: one session cannot use up the rest
    let Some(slot) = s
        .session_streams
        .take(access.principal.session_id(), s.per_session)
    else {
        return reply(
            StatusCode::TOO_MANY_REQUESTS,
            json!({"error": "too_many_streams_for_session"}),
        );
    };
    let Ok(permit) = Arc::clone(&s.streams).try_acquire_owned() else {
        return reply(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": "too_many_streams"}),
        );
    };
    // a Last-Event-ID that is not a number (or not even ASCII) is from
    // nowhere we know: resync. `?after=` is the same id from a client that
    // made a new EventSource, which cannot set the header; the header is
    // newer (the browser's own reconnect keeps the old address), so it wins.
    let parse = |v: Option<&str>| {
        v.and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(u64::MAX)
    };
    let last = match headers.get("last-event-id") {
        Some(v) => Some(parse(v.to_str().ok())),
        None => query
            .as_deref()
            .and_then(|q| q.split('&').find_map(|p| p.strip_prefix("after=")))
            .map(|v| parse(Some(v))),
    };
    let (backlog, rx, skip) = s.hub.subscribe(last);
    let shows = s.hub.subscribe_show();
    let (tx, out) = mpsc::channel::<Result<Event, Infallible>>(16);
    let hub = Arc::clone(&s.hub);
    let (stop, life) = (s.stop.clone(), s.stream_life);
    let recheck = Recheck {
        gate: Arc::clone(&s.gate),
        headers: headers.clone(),
        every: s.recheck,
    };
    tokio::spawn(async move {
        let _permit = permit;
        let _slot = slot;
        pump(hub, backlog, rx, skip, shows, tx, stop, life, recheck).await;
    });
    let sse = Sse::new(ReceiverStream::new(out))
        .keep_alive(KeepAlive::new().interval(s.heartbeat).text("heartbeat"));
    let mut r = sse.into_response();
    let h = r.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // belt and braces for any proxy that buffers by default
    h.insert("x-accel-buffering", HeaderValue::from_static("no"));
    with_cookie(r, &access)
}

/// What a stream needs to ask "is my session still alive".
struct Recheck {
    gate: Arc<dyn Gate>,
    headers: HeaderMap,
    every: Duration,
}

async fn send(tx: &mpsc::Sender<Result<Event, Infallible>>, e: Event) -> bool {
    matches!(
        tokio::time::timeout(SEND_STALL, tx.send(Ok(e))).await,
        Ok(Ok(()))
    )
}

#[allow(clippy::too_many_arguments)] // one flat call from the one place that spawns it
async fn pump(
    hub: Arc<Hub>,
    backlog: crate::hub::Backlog,
    mut rx: broadcast::Receiver<Entry>,
    skip: u64,
    (replay, mut show_rx): (Option<Shown>, broadcast::Receiver<Shown>),
    tx: mpsc::Sender<Result<Event, Infallible>>,
    stop: CancellationToken,
    life: Duration,
    recheck: Recheck,
) {
    if let Some(head) = backlog.resync {
        if !send(&tx, resync(head)).await {
            return;
        }
    } else {
        for n in &backlog.notices {
            if !send(&tx, changed(n)).await {
                return;
            }
        }
    }
    // the last show, when it is fresh: a tab that opens (or reconnects) just
    // after Claude showed something still gets it; the browser acts on one
    // seq once
    if let Some(s) = replay
        && !send(&tx, show_event(&s)).await
    {
        return;
    }
    let end = tokio::time::sleep(life);
    tokio::pin!(end);
    let every = recheck.every.max(Duration::from_millis(1));
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let ok = tokio::select! {
            _ = stop.cancelled() => return,
            _ = &mut end => return,
            _ = tx.closed() => return,
            // the session may have ended (signed out, revoked, idle): stop
            _ = tick.tick() => crate::gate::check_blocking(&recheck.gate, &recheck.headers, false).await.is_ok(),
            r = rx.recv() => match r {
                Ok(e) if e.ord <= skip => true,
                Ok(e) => send(&tx, changed(&e.notice)).await,
                // fell behind the live buffer: the client refetches everything
                Err(broadcast::error::RecvError::Lagged(_)) => send(&tx, resync(hub.head())).await,
                Err(broadcast::error::RecvError::Closed) => return,
            },
            r = show_rx.recv() => match r {
                Ok(s) => send(&tx, show_event(&s)).await,
                // a missed show is just missed: nothing to refetch
                Err(broadcast::error::RecvError::Lagged(_)) => true,
                Err(broadcast::error::RecvError::Closed) => return,
            },
        };
        if !ok {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::DenyAll;
    use crate::test_support::{Rig, get, phone, rq as srq, send};
    use axum::body::Body;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn app(gate: Arc<dyn Gate>, hub: Arc<Hub>, web_dir: Option<PathBuf>) -> Router {
        router(
            ApiState::new(
                gate,
                hub,
                BuildInfo {
                    server: "test-1".into(),
                    web_dir,
                },
                CancellationToken::new(),
            )
            .with_hosts(&[], 8791),
        )
    }

    async fn call(app: &Router, req: http::Request<Body>) -> (StatusCode, HeaderMap, String) {
        let r = app.clone().oneshot(req).await.unwrap();
        let (p, b) = r.into_parts();
        let bytes = b.collect().await.unwrap().to_bytes();
        (
            p.status,
            p.headers,
            String::from_utf8_lossy(&bytes).into_owned(),
        )
    }

    /// A request as the proxy would pass it: the Host header is set.
    fn rq(method: &str, path: &str) -> http::request::Builder {
        http::Request::builder()
            .method(method)
            .uri(path)
            .header("host", "localhost")
    }

    /// A write as the Portal page sends it.
    fn rq_write(method: &str, path: &str) -> http::request::Builder {
        rq(method, path)
            .header("sec-fetch-site", "same-origin")
            .header("origin", "http://localhost:8791")
    }

    fn get_req(path: &str) -> http::Request<Body> {
        rq("GET", path).body(Body::empty()).unwrap()
    }

    #[tokio::test]
    async fn signed_out_everything_but_health_and_build_is_401() {
        let app = app(Arc::new(DenyAll), Arc::new(Hub::new(0)), None);
        for p in ["/api/v1/health", "/api/v1/build"] {
            assert_eq!(call(&app, get_req(p)).await.0, StatusCode::OK, "{p}");
        }
        for p in [
            "/api/v1",
            "/api/v1/items",
            "/api/v1/items/FT-1",
            "/api/v1/brief",
            "/api/v1/no/such/thing",
            "/events",
        ] {
            let (st, h, body) = call(&app, get_req(p)).await;
            assert_eq!(st, StatusCode::UNAUTHORIZED, "{p}");
            assert_eq!(h["cache-control"], "no-store");
            assert!(body.contains("sign_in_required"));
        }
        // any method, and the command route, with or without a body
        for m in ["POST", "PUT", "DELETE", "PATCH"] {
            let req = rq_write(m, "/api/v1/items").body(Body::empty()).unwrap();
            assert_eq!(call(&app, req).await.0, StatusCode::UNAUTHORIZED, "{m}");
        }
        // the command route says nothing about itself to other methods: the
        // same 401 as an unknown route, no 405 and no Allow header
        for m in ["GET", "PUT", "DELETE", "PATCH", "OPTIONS"] {
            let req = rq_write(m, "/api/v1/command").body(Body::empty()).unwrap();
            let (st, h, _) = call(&app, req).await;
            assert_eq!(st, StatusCode::UNAUTHORIZED, "{m}");
            assert!(h.get("allow").is_none(), "{m}");
        }
        let req = rq_write("POST", "/api/v1/command")
            .body(Body::from(
                r#"{"v":1,"mode":"plan","ops":[{}],"idempotency_key":"k-12345678"}"#,
            ))
            .unwrap();
        assert_eq!(call(&app, req).await.0, StatusCode::UNAUTHORIZED);
        // not under /api/v1 and not a route: plain 404
        assert_eq!(call(&app, get_req("/nope")).await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn build_reports_the_web_build_and_whether_the_client_is_stale() {
        let dir = std::env::temp_dir().join(format!("portal-api-build-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("build.json"), r#"{"build_id":"abc123"}"#).unwrap();
        let app = app(Arc::new(DenyAll), Arc::new(Hub::new(0)), Some(dir.clone()));
        let req = rq("GET", "/api/v1/build")
            .header(BUILD_HEADER, "old999")
            .body(Body::empty())
            .unwrap();
        let (_, _, body) = call(&app, req).await;
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["web"], "abc123");
        assert_eq!(v["client_stale"], true);
        let req = rq("GET", "/api/v1/build")
            .header(BUILD_HEADER, "abc123")
            .body(Body::empty())
            .unwrap();
        let (_, _, body) = call(&app, req).await;
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["client_stale"],
            false
        );
        // no header: unknown, not a guess
        let (_, _, body) = call(&app, get_req("/api/v1/build")).await;
        assert!(serde_json::from_str::<Value>(&body).unwrap()["client_stale"].is_null());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_signed_in_session_reaches_the_envelope_check() {
        let rig = Rig::new();
        let app = rig.app();
        let c = rig.first_session(&app, &phone()).await;
        let cmd = |body: String| {
            srq("POST", "/api/v1/command")
                .header("cookie", &c)
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap()
        };
        assert_eq!(
            send(&app, cmd("{}".into())).await.status,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            send(&app, cmd(" ".repeat(MAX_COMMAND_BYTES + 1)))
                .await
                .status,
            StatusCode::PAYLOAD_TOO_LARGE
        );
        // no runner wired: the gate and the shape pass, then 501
        let ok = r#"{"v":1,"mode":"plan","ops":[{"op":"capture"}],"idempotency_key":"k-12345678"}"#;
        assert_eq!(
            send(&app, cmd(ok.into())).await.status,
            StatusCode::NOT_IMPLEMENTED
        );
        assert_eq!(
            send(&app, get("/api/v1/nothing", Some(&c))).await.status,
            StatusCode::NOT_FOUND
        );
        // signed out, the same paths are 401
        assert_eq!(
            send(&app, get("/api/v1/nothing", None)).await.status,
            StatusCode::UNAUTHORIZED
        );
    }

    use crate::test_support::read_until;

    #[tokio::test]
    async fn the_stream_replays_then_goes_live_with_ledger_seq_ids() {
        let rig = Rig::new();
        let hub = Arc::new(Hub::new(10));
        hub.publish("FT", "FT-1", 11);
        hub.publish("ledger", "", 12);
        let app = router(rig.state_with_hub(Arc::clone(&hub)));
        let c = rig.first_session(&app, &phone()).await;
        let req = srq("GET", "/events")
            .header("cookie", &c)
            .header("last-event-id", "11")
            .body(Body::empty())
            .unwrap();
        let r = app.clone().oneshot(req).await.unwrap();
        assert_eq!(r.headers()["content-type"], "text/event-stream");
        assert_eq!(r.headers()["x-accel-buffering"], "no");
        let mut body = r.into_body();
        let got = read_until(&mut body, "id: 12").await;
        assert!(got.contains("event: changed"), "{got}");
        assert!(!got.contains("id: 11"), "{got}");
        assert!(
            got.contains(r#"{"id":"","kind":"ledger","seq":12}"#),
            "{got}"
        );
        hub.publish("FT", "FT-2", 13);
        let got = read_until(&mut body, "id: 13").await;
        assert!(got.contains("FT-2"), "{got}");
    }

    #[tokio::test]
    async fn a_new_stream_resumes_from_after_and_the_header_wins() {
        let rig = Rig::new();
        let hub = Arc::new(Hub::new(10));
        hub.publish("FT", "FT-1", 11);
        hub.publish("FT", "FT-2", 12);
        hub.publish("FT", "FT-3", 13);
        let app = router(rig.state_with_hub(Arc::clone(&hub)));
        let c = rig.first_session(&app, &phone()).await;
        for (header, first, gone) in [(None, "id: 12", "id: 11"), (Some("12"), "id: 13", "id: 12")]
        {
            let mut req = srq("GET", "/events?after=11").header("cookie", &c);
            if let Some(h) = header {
                req = req.header("last-event-id", h);
            }
            let r = app
                .clone()
                .oneshot(req.body(Body::empty()).unwrap())
                .await
                .unwrap();
            let mut body = r.into_body();
            let got = read_until(&mut body, "id: 13").await;
            assert!(got.contains(first), "{got}");
            assert!(!got.contains(gone), "{got}");
        }
        // a first stream has no id: 0 is older than the hub remembers
        let req = srq("GET", "/events?after=0").header("cookie", &c);
        let r = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
        let got = read_until(&mut r.into_body(), "id: 13").await;
        assert!(got.contains("event: resync"), "{got}");
    }

    #[tokio::test]
    async fn a_show_is_its_own_event_with_no_id_and_a_new_stream_gets_it_once() {
        use crate::show::ShowRequest;
        let rig = Rig::new();
        let hub = Arc::new(Hub::new(10));
        let app = router(rig.state_with_hub(Arc::clone(&hub)));
        let c = rig.first_session(&app, &phone()).await;
        let r = app.clone().oneshot(get_events(&c)).await.unwrap();
        let mut body = r.into_body();
        hub.publish("FT", "FT-1", 11);
        let got = read_until(&mut body, "id: 11").await;
        assert!(!got.contains("event: show"), "{got}");
        let req = ShowRequest::new("/i/FT-1", "Pump \"A\"\n<b>").unwrap();
        hub.show(&req, 5_000);
        let got = read_until(&mut body, "\"seq\":5000").await;
        assert!(got.contains("event: show"), "{got}");
        assert!(
            got.contains(r#"{"label":"Pump \"A\" <b>","path":"/i/FT-1","seq":5000}"#),
            "{got}"
        );
        // no id: the id a client resumes from stays the ledger seq
        assert!(!got.contains("id:"), "{got}");
        assert!(!got.contains("event: changed"), "{got}");
        assert_eq!(hub.head(), 11);
        // a stream that starts now (up to date with the ledger) still gets
        // the fresh last show, after its backlog
        let req = srq("GET", "/events")
            .header("cookie", &c)
            .header("last-event-id", "11")
            .body(Body::empty())
            .unwrap();
        let mut body = app.clone().oneshot(req).await.unwrap().into_body();
        let got = read_until(&mut body, "\"seq\":5000").await;
        assert!(got.contains("event: show"), "{got}");
        assert!(!got.contains("event: changed"), "{got}");
        // and only once: the next thing on it is the next change
        hub.publish("FT", "FT-2", 12);
        let got = read_until(&mut body, "id: 12").await;
        assert!(!got.contains("event: show"), "{got}");
    }

    #[tokio::test]
    async fn a_client_too_far_behind_gets_resync() {
        let rig = Rig::new();
        let rig_hub = Arc::new(Hub::new(1000));
        let app = router(rig.state_with_hub(Arc::clone(&rig_hub)));
        let c = rig.first_session(&app, &phone()).await;
        for bad in [
            http::HeaderValue::from_static("3"),
            http::HeaderValue::from_static("not-a-number"),
            // not ASCII
            http::HeaderValue::from_bytes(&[0xe9, 0x31]).unwrap(),
        ] {
            let req = srq("GET", "/events")
                .header("cookie", &c)
                .header("last-event-id", bad)
                .body(Body::empty())
                .unwrap();
            let r = app.clone().oneshot(req).await.unwrap();
            let mut body = r.into_body();
            let got = read_until(&mut body, "resync").await;
            assert!(got.contains("id: 1000"), "{got}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_stream_sends_a_heartbeat_and_ends_at_its_lifetime() {
        let rig = Rig::new();
        let app = router(rig.state().with_stream_limits(
            2,
            Duration::from_secs(50),
            Duration::from_secs(20),
        ));
        let c = rig.first_session(&app, &phone()).await;
        let r = app.clone().oneshot(get_events(&c)).await.unwrap();
        let mut body = r.into_body();
        let got = read_until(&mut body, "heartbeat").await;
        assert!(got.starts_with(':'), "{got}");
        // the lifetime ends the stream
        let t = tokio::time::timeout(Duration::from_secs(120), async {
            while body.frame().await.is_some() {}
        })
        .await;
        assert!(t.is_ok());
    }

    fn get_events(cookie: &str) -> http::Request<Body> {
        srq("GET", "/events")
            .header("cookie", cookie)
            .body(Body::empty())
            .unwrap()
    }

    #[tokio::test]
    async fn streams_are_capped_in_all() {
        let rig = Rig::new();
        let app = router(rig.state().with_stream_limits(
            1,
            Duration::from_secs(60),
            Duration::from_secs(20),
        ));
        let c = rig.first_session(&app, &phone()).await;
        let first = app.clone().oneshot(get_events(&c)).await.unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        let r = send(&app, get_events(&c)).await;
        assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
        drop(first);
    }

    #[tokio::test]
    async fn only_allowed_host_names_are_answered() {
        let state = ApiState::new(
            Arc::new(DenyAll),
            Arc::new(Hub::new(0)),
            BuildInfo {
                server: "t".into(),
                web_dir: None,
            },
            CancellationToken::new(),
        )
        .with_hosts(&["portal.example.invalid".to_string()], 8791);
        let app = router(state);
        let with_host = |h: &str, path: &str| {
            http::Request::get(path)
                .header("host", h)
                .body(Body::empty())
                .unwrap()
        };
        for ok in ["portal.example.invalid", "localhost:8791", "127.0.0.1"] {
            let (st, _, _) = call(&app, with_host(ok, "/api/v1/health")).await;
            assert_eq!(st, StatusCode::OK, "{ok}");
        }
        for bad in ["evil.example", "portal.example.invalid.evil.example", ""] {
            for path in ["/api/v1/health", "/api/v1/items", "/events", "/nope"] {
                let (st, _, body) = call(&app, with_host(bad, path)).await;
                assert_eq!(st, StatusCode::MISDIRECTED_REQUEST, "{bad:?} {path}");
                assert!(body.contains("wrong_host"));
            }
        }
        // no Host header at all
        let req = http::Request::get("/api/v1/health")
            .body(Body::empty())
            .unwrap();
        assert_eq!(call(&app, req).await.0, StatusCode::MISDIRECTED_REQUEST);
        // X-Forwarded-Host is never trusted
        let req = http::Request::get("/api/v1/health")
            .header("host", "evil.example")
            .header("x-forwarded-host", "portal.example.invalid")
            .body(Body::empty())
            .unwrap();
        assert_eq!(call(&app, req).await.0, StatusCode::MISDIRECTED_REQUEST);
    }

    #[tokio::test]
    async fn writes_from_other_pages_are_refused_before_sign_in_is_asked() {
        let app = app(Arc::new(DenyAll), Arc::new(Hub::new(0)), None);
        let body = r#"{"v":1,"mode":"plan","ops":[{}],"idempotency_key":"k-12345678"}"#;
        let post = |extra: &[(&str, &str)]| {
            let mut b = rq("POST", "/api/v1/command");
            for (k, v) in extra {
                b = b.header(*k, *v);
            }
            b.body(Body::from(body)).unwrap()
        };
        for (extra, code) in [
            (vec![], "no_origin"),
            (vec![("sec-fetch-site", "cross-site")], "cross_site"),
            (vec![("sec-fetch-site", "same-site")], "cross_site"),
            (
                vec![
                    ("sec-fetch-site", "same-origin"),
                    ("origin", "https://evil.example"),
                ],
                "bad_origin",
            ),
            (vec![("origin", "null")], "bad_origin"),
        ] {
            let (st, _, b) = call(&app, post(&extra)).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{extra:?}");
            assert!(b.contains(code), "{extra:?} {b}");
        }
        // a same-origin page gets the sign-in answer
        let (st, _, _) = call(
            &app,
            post(&[
                ("sec-fetch-site", "same-origin"),
                ("origin", "http://localhost:8791"),
            ]),
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        // reads are not subject to the origin check
        assert_eq!(
            call(&app, get_req("/api/v1/health")).await.0,
            StatusCode::OK
        );
    }
}

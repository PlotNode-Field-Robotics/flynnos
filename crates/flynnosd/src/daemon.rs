//! `flynnosd run`: the long-running service.

use crate::commands::Ctx;
use crate::config::Config;
use crate::health::{self, Status};
use crate::journal_files;
use crate::logging;
use crate::portal::forget::{PURGE_RETRIES, log_purge};
use crate::store;
use disc_store_file::FileStore;
use flynnos_items::store::{OsRng, SystemClock};
use flynnos_platform::{DataLock, Dirs, Shutdown, signals};
use flynnos_tron::{Exporter, Tron, TronConfig};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// Everything a component of the service can use. Components run on their own
/// threads, stop when `shutdown` is requested, and are joined at exit.
pub struct Runtime {
    /// The kernel: it owns the store's one writer. Components read through
    /// `tron.reader()` and write only by calling it.
    pub tron: Arc<Tron<FileStore>>,
    pub status: Arc<Status>,
    pub shutdown: Shutdown,
    pub config: Arc<Config>,
    pub dirs: Dirs,
    /// I/O TOWER, the one log feed every component writes to and the Logs
    /// lens and MCP (`logs.tail`, `logs.summary`) read.
    pub logs: Arc<iotower::LogBus>,
    /// The config file, re-read for `[[remote.client]]` changes.
    pub config_file: PathBuf,
    /// The device hub, if any `[[device]]` is configured.
    pub devices: Option<Arc<flynnos_devices::Hub>>,
    /// The latest "Up" results (`get @health`, PORTAL's System panel).
    pub up: flynnos_devices::health::Board,
    /// Reaches devices over SSH (the `device` tool, HydraP0id).
    pub reach: Option<Arc<flynnos_devices::reach::Reach>>,
    /// The interim owner proof: local root on the owner socket.
    pub local_root: Arc<crate::owner::LocalRoot>,
    /// Orientation: the operational store and the anchor card, if the store
    /// opened (the service runs on without it).
    pub sextant: Option<Arc<crate::sextant::Service>>,
    /// Portal sign-in, when `[portal] hosts` names a sign-in host. Shared by
    /// the Portal listener and the owner socket (which mints enrol links).
    pub portal_auth: Option<Arc<flynnos_portal_api::PortalAuth>>,
    /// The Home tiles: the latest allowlisted Home Assistant values (empty
    /// and "not configured" unless `[ha_read]` lists entities).
    pub tiles: Arc<flynnos_ha_read::Tiles>,
    /// Kora, the device-watch brain (FT-793), when `[kora] enabled`.
    pub kora: Option<Arc<kora::Kora>>,
    /// Where the MCP cores note refusals and advice, unless
    /// `[sextant].journal` is false.
    pub journal: Option<Arc<dyn flynnos_mcp::journal::Journal>>,
    /// The search index, one for every MCP core and the Portal (FT-2011).
    pub recall: flynnos_mcp::recall::Cache,
}

/// How often the remote listener checks the config file for client changes.
const CONFIG_POLL: Duration = Duration::from_secs(5);

/// Start every component. This is the one place components are added.
///
/// MCP: the MCP server lands here as one more component (a thread started
/// below, given a clone of `rt`, polling `rt.shutdown`), with its own
/// `[mcp]` table in `config.rs`. Nothing else in the daemon needs to change.
fn start_components(rt: &Runtime) -> Result<Vec<JoinHandle<()>>, String> {
    let mut handles = Vec::new();
    // RECOGNIZER: read-only system telemetry, polled on its own thread on a
    // staggered schedule and served at /system. It writes nothing, so it
    // does not go through TRON.
    let system = Arc::new(recognizer::SystemStatus::platform());
    rt.status.attach_system(Arc::clone(&system));
    handles.push(poll_system(Arc::clone(&system), rt.shutdown.clone()));
    // Home Assistant status export: off unless `[ha_export] enabled = true`.
    // The service runs on without it if it cannot start (the reason is logged).
    match crate::ha_export::start(rt, Arc::clone(&system)) {
        Ok(h) => handles.extend(h),
        Err(e) => logging::error("home assistant export off", &[("error", &e)]),
    }
    // Live CI to Home Assistant (FT-184): off unless `[ci_mqtt] enabled = true`.
    match crate::ci_mqtt::start(rt) {
        Ok(h) => handles.extend(h),
        Err(e) => logging::error("ci mqtt off", &[("error", &e)]),
    }
    // Home Assistant read path for the Portal tiles: off unless `[ha_read]`
    // is enabled with entities listed. The service runs on without it.
    match crate::ha_read::start(rt) {
        Ok(h) => handles.extend(h),
        Err(e) => logging::error("home assistant read off", &[("error", &e)]),
    }
    // Home Assistant registries: asset suggestions and the one-time places
    // import. Off unless `[ha_registry] enabled = true`.
    match crate::ha_registry::start(rt) {
        Ok(h) => handles.extend(h),
        Err(e) => logging::error("home assistant registry off", &[("error", &e)]),
    }
    match serve_mcp_socket(rt, Arc::clone(&system)) {
        Ok(h) => handles.push(h),
        // the service runs on without it; stdio clients then say why
        Err(e) => logging::warn("mcp socket off", &[("error", &e)]),
    }
    // Kora (FT-793): off unless `[kora] enabled = true`; warn mode only
    match crate::kora_svc::start(rt) {
        Ok(h) => handles.extend(h),
        Err(e) => logging::error("kora listener off", &[("error", &e)]),
    }
    match crate::owner::serve(
        Arc::clone(&rt.tron),
        Arc::clone(&rt.local_root),
        rt.portal_auth.clone(),
        rt.kora.clone(),
        &rt.dirs.data,
        rt.shutdown.clone(),
    ) {
        Ok(h) => handles.push(h),
        Err(e) => logging::warn("owner socket off", &[("error", &e)]),
    }
    // the Portal API listener: off unless `[portal]` is set; loopback only
    match crate::portal::start(rt, Arc::clone(&system)) {
        Ok(h) => handles.extend(h),
        Err(e) => logging::error("portal api off", &[("error", &e)]),
    }
    if let Some(remote) = rt.config.remote.as_ref().filter(|r| r.enabled) {
        match serve_remote(rt, remote, system) {
            Ok(h) => handles.push(h),
            // the rest of the service runs on; the reason is in the log
            Err(e) => logging::error("remote MCP off", &[("error", &e)]),
        }
    }
    // "Up": the health of every enabled [[target]] (docs/design/plugins.md)
    {
        let mut monitor = flynnos_devices::health::Monitor::new(
            rt.config.up.clone(),
            rt.config.targets.clone(),
            crate::up::now_ms(),
        );
        // a silent target that is a listed, silent device is Off (FT-1798)
        if let Some(reach) = rt.reach.clone() {
            monitor = monitor.with_silent_off(crate::up::switched_off(Arc::clone(&rt.tron), reach));
        }
        let sink = crate::up::LedgerSink::new(
            Arc::clone(&rt.tron),
            &format!("up-{}", crate::up::now_ms()),
        );
        let enabled = rt.config.targets.iter().filter(|t| t.enabled).count();
        handles.extend(crate::up::spawn(
            monitor,
            rt.devices.clone(),
            Arc::new(flynnos_devices::health::TcpReach),
            Box::new(sink),
            rt.up.clone(),
            rt.shutdown.clone(),
        ));
        logging::info("up checker", &[("enabled_targets", &enabled.to_string())]);
    }
    // which devices of the list answer, for every new chat's brief
    if let Some(reach) = rt.reach.clone() {
        let (tron, stop) = (Arc::clone(&rt.tron), rt.shutdown.clone());
        let board = rt.up.clone();
        let targets = rt.config.targets.clone();
        let mut sink = crate::up::LedgerSink::new(
            Arc::clone(&rt.tron),
            &format!("dv-{}", crate::up::now_ms()),
        );
        let h = std::thread::Builder::new()
            .name("device-look".into())
            .spawn(move || {
                let mut judge = crate::up::DeviceJudge::default();
                let mut one_by_one = false;
                loop {
                    let list = tron
                        .reader()
                        .read(|v, _| flynnos_mcp::reach::ready_machines(v));
                    // FT-2016: a command left waiting because no thread could
                    // start goes without the next device call
                    reach.line.pump();
                    let short = reach.look(&list, crate::up::now_ms());
                    if short != one_by_one {
                        one_by_one = short;
                        if short {
                            logging::warn(
                                "device look: cannot start a thread, looking one device at a time",
                                &[],
                            );
                        } else {
                            logging::info("device look: all devices at once again", &[]);
                        }
                    }
                    let listed = tron
                        .reader()
                        .read(|v, _| crate::up::Listed::read(v, &targets));
                    judge.judge(&listed, &reach, &mut sink, &board, crate::up::now_ms());
                    if stop.sleep(Duration::from_secs(crate::devices::LOOK_EVERY_S)) {
                        break;
                    }
                }
            })
            .map_err(|e| format!("cannot start the device look: {e}"))?;
        handles.push(h);
    }
    if rt.config.health_enabled {
        let addr = rt.config.health_listen;
        let listener = health::bind(addr).map_err(|e| format!("cannot listen on {addr}: {e}"))?;
        if !addr.ip().is_loopback() {
            logging::warn(
                "the health endpoint is not on a loopback address; anyone who can reach it can read it",
                &[("listen", &addr.to_string())],
            );
        }
        // the address really bound: with port 0 in the config the system
        // picks one, and this line is how a caller (the tests) learns it
        let bound = listener.local_addr().unwrap_or(addr);
        logging::info("health endpoint up", &[("listen", &bound.to_string())]);
        handles.push(health::serve(
            listener,
            Arc::clone(&rt.status),
            rt.shutdown.clone(),
        ));
    }
    handles.extend(start_log_sources(rt));
    // Standing checks: acceptance lines that name a check are ticked from
    // what PERISCOPE saved. Off without `[sextant].periscope_state`.
    if let Some(state) = &rt.config.sextant.periscope_state {
        match crate::standing_svc::spawn(Arc::clone(&rt.tron), state.clone(), rt.shutdown.clone()) {
            Ok(h) => handles.push(h),
            Err(e) => logging::warn(
                "standing check thread did not start",
                &[("error", &e.to_string())],
            ),
        }
    }
    if let Some(svc) = &rt.sextant {
        let reader = rt.tron.reader();
        let head = Box::new(move || reader.read(|v, _| (v.last_seq, crate::sextant::rules_now(v))));
        match crate::sextant::spawn(Arc::clone(svc), head, rt.shutdown.clone()) {
            Ok(h) => handles.push(h),
            Err(e) => logging::warn(
                "sextant card thread did not start",
                &[("error", &e.to_string())],
            ),
        }
        start_custody(rt, svc, &mut handles);
        match crate::checkpoint::spawn(
            Arc::clone(&rt.tron),
            Arc::clone(&svc.sextant),
            rt.config.records.quiet_ms(),
            rt.shutdown.clone(),
        ) {
            Ok(h) => handles.push(h),
            Err(e) => logging::warn(
                "checkpoint task did not start",
                &[("error", &e.to_string())],
            ),
        }
    }
    Ok(handles)
}

/// The signed custody checkpoints (FT-201), signed with the card key. Off,
/// with a warning, when there is no card key; the service runs on.
fn start_custody(rt: &Runtime, svc: &crate::sextant::Service, handles: &mut Vec<JoinHandle<()>>) {
    let Some(key) = svc.key() else {
        logging::warn(
            "custody checkpoints off: no card key; run `flynnosd sextant keygen`",
            &[],
        );
        return;
    };
    let c = &rt.config.custody;
    // checkpoints signed before a key rotation still bind this one
    let card_key = &rt.config.sextant.card_key;
    let retired = crate::custody::pinned_keys(&rt.dirs.data, card_key).unwrap_or_else(|e| {
        logging::warn("the retired card keys cannot be read", &[("error", &e)]);
        Vec::new()
    });
    let every = c.checkpoint_every;
    let started = crate::custody::Writer::open(&rt.dirs.data, &c.origin, every, key, &retired)
        .and_then(|w| {
            crate::custody::spawn(rt.tron.reader(), w, rt.shutdown.clone())
                .map_err(|e| e.to_string())
        });
    match started {
        Ok(h) => handles.push(h),
        Err(e) => logging::warn("custody checkpoints did not start", &[("error", &e)]),
    }
}

/// MCP for local clients: the ledger's Unix socket (`flynnos_mcp::hub`),
/// mode 0600 in a 0700 directory beside the store, peers checked to be this
/// user. Every `flynnos-mcp --data <data dir>/disc.seg` an app starts is a
/// client of it, with its own identity; all are MCP agents (never the owner).
fn serve_mcp_socket(
    rt: &Runtime,
    system: Arc<recognizer::SystemStatus>,
) -> Result<JoinHandle<()>, String> {
    use flynnos_mcp::hub::{self, HubOptions};
    let ledger = rt.dirs.data.join(crate::store::STORE_FILE);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("mcp")
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the MCP runtime: {e}"))?;
    let listener = {
        let _in = runtime.enter();
        hub::bind(&ledger).map_err(|e| {
            format!(
                "cannot serve MCP on {}: {e}",
                hub::socket_path(&ledger).display()
            )
        })?
    };
    let core = flynnos_mcp::Core::new(
        Arc::clone(&rt.tron),
        flynnos_mcp::Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: rt.config.time_zone.clone(),
        },
    )
    .with_recall_cache(Arc::clone(&rt.recall))
    .with_logs(Arc::clone(&rt.logs))
    .with_show_dir(&rt.dirs.data)
    .with_system(system, true);
    let core = match &rt.sextant {
        Some(x) => core
            .with_sextant(Arc::clone(&x.sextant))
            .with_procedure_loads(Arc::clone(&x.loads))
            .with_brief_cfg(crate::kora_svc::brief_cfg(x.brief_cfg(), rt.kora.as_ref())),
        None => core,
    };
    let core = with_journal(core, rt);
    let core = with_blob_store(core, &ledger);
    // previews come from the preview service, when this box runs one
    let core = match ledger.parent() {
        Some(d) if std::path::Path::new(flynnos_preview::client::DEFAULT_SOCKET).exists() => {
            match crate::previews::PreviewJobs::start(
                d,
                flynnos_preview::client::PreviewClient::system(),
            ) {
                Ok(p) => core.with_previews(p),
                Err(e) => {
                    crate::logging::warn("previews are off", &[("reason", &e)]);
                    core
                }
            }
        }
        _ => core,
    };
    let core = Arc::new(
        match &rt.devices {
            Some(h) => core.with_devices(Arc::clone(h)).with_up(rt.up.clone()),
            None => core.with_up(rt.up.clone()),
        }
        .with_reach(rt.reach.clone())
        .with_planned_dir(
            rt.kora
                .as_ref()
                .map(|_| rt.dirs.data.join("kora").join(kora::windows::DIR_NAME)),
        )
        .with_ha_key(crate::devices::ha_key(&rt.dirs.data))
        .with_inbox(rt.config.inbox.keys.clone()),
    );

    logging::info(
        "mcp socket up",
        &[("socket", &hub::socket_path(&ledger).display().to_string())],
    );
    let shutdown = rt.shutdown.clone();
    std::thread::Builder::new()
        .name("mcp-socket".into())
        .spawn(move || {
            let stop = tokio_util::sync::CancellationToken::new();
            let drained = Arc::clone(&core);
            let (_tx, rx) = tokio::sync::watch::channel(Some(core));
            let watcher = {
                let stop = stop.clone();
                let shutdown = shutdown.clone();
                runtime.spawn_blocking(move || {
                    while !shutdown.sleep(Duration::from_secs(3600)) {}
                    stop.cancel();
                })
            };
            let opts = HubOptions {
                idle: None,
                read_only: false,
            };
            runtime.block_on(hub::serve(listener, rx, opts, stop.clone()));
            stop.cancel();
            // a server that only failed leaves the device line open
            if shutdown.is_requested() {
                runtime.block_on(hub::close_line(&drained));
            }
            // calls in flight (a write) finish before the final sync
            if !runtime.block_on(hub::drain(&drained, hub::DRAIN_CAP)) {
                logging::warn("mcp calls still running after the drain time", &[]);
            }
            hub::unbind(&ledger);
            drop(watcher);
            runtime.shutdown_timeout(Duration::from_secs(2));
        })
        .map_err(|e| format!("cannot start the MCP socket thread: {e}"))
}

/// Finish deleting every forgotten file (F-103): a crash or a failed delete
/// left the ledger saying it is gone. A failure is logged and `verify` shows
/// it; the service starts all the same.
fn purge_forgotten(tron: &Tron<FileStore>, data: &std::path::Path) {
    let hashes: Vec<String> = tron
        .reader()
        .read(|v, _| v.forgotten.keys().cloned().collect());
    let blobs = data.join("blobs");
    let failed = flynnos_mcp::blobs::purge_forgotten(&blobs, &hashes);
    failed.iter().for_each(|why| log_purge(why));
    if !failed.is_empty() {
        flynnos_mcp::blobs::retry_purge(blobs, hashes, &PURGE_RETRIES, log_purge);
    }
}

/// The journal of refusals and advice, shared by both Cores.
fn with_journal(core: flynnos_mcp::Core<FileStore>, rt: &Runtime) -> flynnos_mcp::Core<FileStore> {
    match &rt.journal {
        Some(j) => core.with_journal(Arc::clone(j)),
        None => core,
    }
}

/// The blob store beside the ledger, for `upload` and every reader of
/// stored files (`resources/read`, `get @view`, `tv` with a file); base64
/// uploads only (no path roots are configured on the service yet). The
/// local socket and the remote connector share it (FT-756).
fn with_blob_store(
    core: flynnos_mcp::Core<FileStore>,
    ledger: &std::path::Path,
) -> flynnos_mcp::Core<FileStore> {
    let Some(d) = ledger.parent() else {
        return core;
    };
    match flynnos_mcp::blobs::Uploads::new(
        d.join("blobs"),
        &[],
        Some(d),
        flynnos_mcp::blobs::DEFAULT_QUOTA,
    ) {
        Ok(u) => core.with_uploads(u),
        Err(e) => {
            logging::warn(
                "uploads are off: the blob store cannot be opened",
                &[("reason", &e)],
            );
            core
        }
    }
}

/// Remote MCP with OAuth (`[remote]`, docs/design/remote-mcp.md): the
/// `flynnos_mcp::remote` router on a loopback address for the tunnel, over
/// the same kernel, log feed and system monitor as the local socket. Every
/// remote caller is an agent with its grant's scopes, never the owner.
fn serve_remote(
    rt: &Runtime,
    cfg: &crate::config::Remote,
    system: Arc<recognizer::SystemStatus>,
) -> Result<JoinHandle<()>, String> {
    use flynnos_mcp::remote;
    if !cfg.listen.ip().is_loopback() {
        return Err("remote.listen must be a loopback address".into());
    }
    let engine = cfg.engine()?;
    let dir = flynnos_auth::AuthDir::open(rt.dirs.data.join(crate::store::AUTH_DIR))
        .map_err(|e| e.to_string())?;
    if dir.pin().map_err(|e| e.to_string())?.is_none() {
        logging::warn(
            "no owner PIN is set; consent pages will refuse until `flynnosd grants set-pin`",
            &[],
        );
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("remote")
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the remote runtime: {e}"))?;
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind(cfg.listen))
        .map_err(|e| format!("cannot listen on {}: {e}", cfg.listen))?;
    let core = flynnos_mcp::Core::new(
        Arc::clone(&rt.tron),
        flynnos_mcp::Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: rt.config.time_zone.clone(),
        },
    )
    .with_recall_cache(Arc::clone(&rt.recall))
    .with_logs(Arc::clone(&rt.logs))
    .with_remote_scoped(cfg.profile == crate::config::RemoteProfile::Scoped)
    .with_show_dir(&rt.dirs.data)
    .with_system(system, true);
    let core = match &rt.sextant {
        Some(x) => core
            .with_sextant(Arc::clone(&x.sextant))
            .with_procedure_loads(Arc::clone(&x.loads))
            .with_brief_cfg(crate::kora_svc::brief_cfg(x.brief_cfg(), rt.kora.as_ref())),
        None => core,
    };
    // the same blob store as the local socket: upload and the readers of
    // stored files (tv with a file, resources/read) work here too (FT-756)
    let core = with_journal(core, rt);
    let core = with_blob_store(core, &rt.dirs.data.join(crate::store::STORE_FILE));
    let core = Arc::new(
        match &rt.devices {
            Some(h) => core.with_devices(Arc::clone(h)).with_up(rt.up.clone()),
            None => core.with_up(rt.up.clone()),
        }
        .with_reach(rt.reach.clone())
        .with_planned_dir(
            rt.kora
                .as_ref()
                .map(|_| rt.dirs.data.join("kora").join(kora::windows::DIR_NAME)),
        )
        .with_ha_key(crate::devices::ha_key(&rt.dirs.data))
        .with_inbox(rt.config.inbox.keys.clone()),
    );

    let state = Arc::new(remote::Remote::new(
        engine,
        dir,
        Arc::clone(&rt.logs),
        remote::system_wall(),
        rt.config.time_zone.clone(),
    ));
    // [[remote.client]] changes (and grant_max_days) apply without a restart:
    // the config file is checked every few seconds; a bad edit is logged and
    // the running allowlist stays
    let reloader = {
        let state = Arc::clone(&state);
        let path = rt.config_file.clone();
        let stop = rt.shutdown.clone();
        let mut seen = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let started_profile = cfg.profile;
        move || {
            while !stop.sleep(CONFIG_POLL) {
                let now = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                if now == seen {
                    continue;
                }
                seen = now;
                let fresh = crate::config::Config::load(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|c| {
                        c.remote
                            .ok_or_else(|| "[remote] is gone; restart to turn it off".to_string())
                    })
                    .and_then(|r| {
                        // the profile is fixed at start; say so when it moved
                        if r.profile != started_profile {
                            logging::warn("remote.profile changed; restart to apply", &[]);
                        }
                        r.engine()
                    });
                match fresh.and_then(|e| state.set_engine(e)) {
                    Ok(()) => logging::info("remote clients reloaded", &[]),
                    Err(e) => logging::error("remote clients not reloaded", &[("error", &e)]),
                }
            }
        }
    };
    let app = remote::router(
        flynnos_mcp::FlynnServer {
            core: Arc::clone(&core),
        },
        state,
    );
    logging::info(
        "remote mcp up",
        &[
            ("listen", &cfg.listen.to_string()),
            ("public_url", &cfg.public_url),
            (
                "clients",
                &cfg.clients.iter().filter(|c| c.enabled).count().to_string(),
            ),
        ],
    );
    let shutdown = rt.shutdown.clone();
    let stopping = rt.shutdown.clone();
    std::thread::Builder::new()
        .name("remote-mcp".into())
        .spawn(move || {
            let stop = tokio_util::sync::CancellationToken::new();
            let watcher = {
                let stop = stop.clone();
                runtime.spawn_blocking(move || {
                    while !shutdown.sleep(Duration::from_secs(3600)) {}
                    stop.cancel();
                })
            };
            let reload = runtime.spawn_blocking(reloader);
            // stopping keeps the port open while the calls in flight drain:
            // new requests get a retryable "restarting" answer instead of the
            // tunnel's 502 for a closed port (FT-774); the port closes after
            let closed = tokio_util::sync::CancellationToken::new();
            let drained = {
                let (stop, closed, core) = (stop.clone(), closed.clone(), Arc::clone(&core));
                async move {
                    stop.cancelled().await;
                    // a server error must not close the line the local
                    // socket still uses
                    if stopping.is_requested() {
                        flynnos_mcp::hub::close_line(&core).await;
                    }
                    if !flynnos_mcp::hub::drain(&core, flynnos_mcp::hub::DRAIN_CAP).await {
                        logging::warn("remote mcp calls still running after the drain time", &[]);
                    }
                    closed.cancel();
                }
            };
            // the server ending for any reason (an error included) cancels
            // `stop` too, so the drain above always starts, stays bounded by
            // DRAIN_CAP and the join below cannot wait forever (FT-775)
            let serving = {
                let stop = stop.clone();
                let closed = closed.clone();
                async move {
                    let served = remote::serve(listener, app, stop.clone(), closed).await;
                    if let Err(e) = &served {
                        logging::error("remote mcp stopped", &[("error", &e.to_string())]);
                    }
                    stop.cancel();
                    served
                }
            };
            runtime.block_on(async {
                let (_served, ()) = tokio::join!(serving, drained);
            });
            drop(watcher);
            drop(reload);
            runtime.shutdown_timeout(Duration::from_secs(2));
        })
        .map_err(|e| format!("cannot start the remote MCP thread: {e}"))
}

/// The machine's own log sources for I/O TOWER, each only where the machine
/// has it: the systemd journal (journalctl) and USB hot-plug (sysfs).
fn start_log_sources(rt: &Runtime) -> Vec<JoinHandle<()>> {
    let mut handles = Vec::new();
    match iotower::journald::spawn(
        Arc::clone(&rt.logs),
        &iotower::journald::ProcessRunner,
        // this service logs to the bus directly; its journal copy is skipped
        &[env!("CARGO_PKG_NAME")],
    ) {
        Ok(journal) => {
            // a journal that cannot be read (no permission, no journal) exits
            // at once: then the source is off, not up
            let _ = rt.shutdown.sleep(Duration::from_millis(200));
            if journal.is_finished() {
                journal.stop();
                logging::info(
                    "log source off",
                    &[("source", "journald"), ("reason", "exited at start")],
                );
            } else {
                // the stop thread owns the journal; if it cannot start, the
                // journal is taken back and stopped here
                let slot = Arc::new(std::sync::Mutex::new(Some(journal)));
                let mine = Arc::clone(&slot);
                let stop = rt.shutdown.clone();
                let h = std::thread::Builder::new()
                    .name("iotower-journald-stop".into())
                    .spawn(move || {
                        while !stop.sleep(Duration::from_secs(3600)) {}
                        let j = mine.lock().unwrap_or_else(|e| e.into_inner()).take();
                        if let Some(j) = j {
                            j.stop();
                        }
                    });
                match h {
                    Ok(h) => {
                        handles.push(h);
                        logging::info("log source up", &[("source", "journald")]);
                    }
                    Err(e) => {
                        let j = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
                        if let Some(j) = j {
                            j.stop();
                        }
                        logging::warn(
                            "journald source stopped: no stop thread",
                            &[("error", &e.to_string())],
                        );
                    }
                }
            }
        }
        Err(e) => logging::debug(
            "log source off",
            &[("source", "journald"), ("reason", &e.kind().to_string())],
        ),
    }
    if std::path::Path::new(iotower::usb::SYSFS).is_dir() {
        let bus = Arc::clone(&rt.logs);
        let stop = rt.shutdown.clone();
        let h = std::thread::Builder::new()
            .name("iotower-usb".into())
            .spawn(move || {
                iotower::usb::Watch::new(iotower::usb::SysfsLister::default()).run(
                    &bus,
                    Duration::from_secs(2),
                    |d| stop.sleep(d),
                )
            });
        match h {
            Ok(h) => {
                handles.push(h);
                logging::info("log source up", &[("source", "usb")]);
            }
            Err(e) => logging::warn("usb source did not start", &[("error", &e.to_string())]),
        }
    }
    handles
}

/// Tick RECOGNIZER once a second until shutdown; the schedule decides what
/// is actually read on each tick, and each tick publishes the snapshot that
/// `/system` serves. A panic in a collector is logged and the thread goes
/// on with the next tick.
fn poll_system(system: Arc<recognizer::SystemStatus>, shutdown: Shutdown) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut warned = false;
        loop {
            let tick = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| system.refresh()));
            if tick.is_err() && !warned {
                // Once: a source that panics every tick must not flood the log.
                logging::warn(
                    "system monitor tick panicked; continuing",
                    &[("component", recognizer::COMPONENT)],
                );
                warned = true;
            }
            if shutdown.sleep(Duration::from_secs(1)) {
                break;
            }
        }
    })
}

/// How long flynnosd waits for a `flynnos-mcp --hub` to hand the data dir
/// over.
pub const HANDOFF_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

pub fn run(ctx: &Ctx) -> Result<(), String> {
    // who may bring in a newer import of a record (RC-009, RC-014)
    flynnos_records::rules::set_import_agents(ctx.config.records.import_agents.clone());
    let logs = Arc::new(logging::service_bus(Arc::new(iotower::SystemClock)));
    logging::attach(Arc::clone(&logs));
    logging::init(
        ctx.config.log_level,
        ctx.config.log_format,
        ctx.config.time_zone.clone(),
    );
    let shutdown =
        Shutdown::on_signals().map_err(|e| format!("cannot install signal handlers: {e}"))?;
    let data = &ctx.dirs.data;
    logging::info(
        "starting",
        &[
            ("version", env!("CARGO_PKG_VERSION")),
            ("data_dir", &data.display().to_string()),
            ("config", &ctx.config_file.display().to_string()),
        ],
    );
    let lock = DataLock::acquire_taking_over(
        data,
        HANDOFF_WAIT,
        |pid, signalled| match signalled {
            Ok(()) => logging::info(
                "taking the data dir over from a flynnos-mcp ledger service",
                &[("pid", &pid.to_string())],
            ),
            Err(e) => logging::warn(
                "cannot ask the flynnos-mcp ledger service holding the data dir to stop; waiting for it",
                &[("pid", &pid.to_string()), ("reason", &e.to_string())],
            ),
        },
    )?;
    // The ledger's own lock, the one flynnos-mcp takes: while this service
    // starts, a client's `flynnos-mcp --hub` finds it held and waits for
    // the socket instead of failing.
    let _ledger_lock = lock_ledger(data);
    let _ = std::fs::remove_file(data.join(flynnos_platform::lock::STARTING_FILE));
    let _ledger_lock = _ledger_lock?;
    if crate::archive::import_unfinished(data) {
        return Err(format!(
            "{} holds an unfinished import (IMPORT-INCOMPLETE); empty the directory and import again",
            data.display()
        ));
    }
    let opened = store::open(data, &ctx.config).map_err(|e| e.to_string())?;
    // The plugins register here, once, at start (kernel spec §2.4): tickets
    // and assets by default, with today's date in the home zone (F-013).
    let plugins = flynnos_mcp::default_plugins(&ctx.config.time_zone)?;
    // made before the device hub: `arcade.deploy.status` reads this health
    let status = Status::new();
    let health: flynnos_devices::arcade::HealthFn = {
        let st = Arc::clone(&status);
        Arc::new(move || serde_json::from_str(&st.json()).unwrap_or(serde_json::Value::Null))
    };
    if !ctx.config.retired_keys.is_empty() {
        logging::warn(
            "settings that no longer do anything are ignored: remove them",
            &[("keys", &ctx.config.retired_keys.join(", "))],
        );
    }
    for why in &ctx.config.inbox.ignored {
        logging::warn("devices.inbox entry ignored", &[("why", why)]);
    }
    let devices = crate::devices::build_with(&ctx.config, data, &health)?;
    let local_root = crate::owner::LocalRoot::new();
    let read_only = opened.read_only;
    let tron = Tron::boot_loaded(
        opened.store,
        plugins,
        TronConfig {
            owner_verifier: Some(local_root.clone()),
            exporter: Some(Arc::new(DirExporter(data.clone()))),
            devices: devices.clone(),
        },
        Arc::new(SystemClock),
        Arc::new(OsRng),
    )
    .map_err(|e| format!("the kernel did not start: {e}"))?;
    flynnos_mcp::check_ledger(&tron).map_err(|e| format!("the ledger is not usable: {e}"))?;
    purge_forgotten(&tron, data);
    logging::info(
        "store open",
        &[
            ("records", &opened.summary.records.to_string()),
            ("verified", &opened.summary.verified.to_string()),
        ],
    );

    // Orientation: sessions' operational store and the signed card. A store
    // that cannot open turns it off; the rest of the service runs on.
    let sextant = match crate::sextant::Service::open(data, &ctx.config) {
        Ok(s) => Some(Arc::new(s)),
        Err(e) => {
            logging::error("sextant off", &[("error", &e)]);
            None
        }
    };
    status.set_card(
        sextant
            .as_ref()
            .map_or(crate::sextant::CardState::Off, |s| s.card_state()),
    );
    status.set_store(opened.summary.records, opened.summary.head_seq);
    status.attach_ledger(tron.reader().ledger_health());
    if let Some(why) = &read_only {
        status.set_read_only(why);
    }
    if let Some(p) = ctx.config.portal.as_ref()
        && let Some(dir) = p.cert_dir.clone()
    {
        status.watch_cert(health::CertWatch {
            dir,
            hosts: p.hosts.clone(),
            warn_days: p.cert_warn_days,
        });
    }
    let portal_auth = crate::portal::open_auth(&ctx.config, data);
    let tron = Arc::new(tron);
    let kora = crate::kora_svc::open(&ctx.config.kora, &ctx.config.time_zone, data, &tron);
    let sx = &ctx.config.sextant;
    let (journal, journal_writer) = sx
        .journal
        .then(|| journal_files::open(data, sx.retention_days, sx.archive, Arc::new(SystemClock)))
        .unzip();
    let rt = Runtime {
        tron,
        status,
        shutdown: shutdown.clone(),
        config: Arc::new(ctx.config.clone()),
        dirs: ctx.dirs.clone(),
        logs,
        config_file: ctx.config_file.clone(),
        devices,
        up: flynnos_devices::health::Board::new(),
        reach: crate::devices::open_reach(data, ctx.config.ssh.at_once()),
        local_root,
        sextant,
        portal_auth,
        tiles: Arc::new(flynnos_ha_read::Tiles::new(&ctx.config.ha_read)),
        kora,
        journal: journal.map(|j| j as Arc<dyn flynnos_mcp::journal::Journal>),
        recall: Default::default(),
    };
    let mut handles = start_components(&rt)?;
    // a store opened read-only takes no hash; the service writes nothing
    if let Some(w) = journal_writer.filter(|_| read_only.is_none()) {
        match journal_files::spawn(w, Arc::clone(&rt.tron), rt.shutdown.clone()) {
            Ok(h) => handles.push(h),
            Err(e) => logging::warn("journal is off", &[("error", &e.to_string())]),
        }
    }
    rt.status.set_ready(true);
    signals::notify_ready();
    logging::info("ready", &[]);

    log_cert(&rt.status);
    while !shutdown.sleep(Duration::from_secs(3600)) {
        log_cert(&rt.status);
    }

    signals::notify_stopping();
    logging::info("stopping", &[]);
    rt.status.set_ready(false);
    for h in handles {
        let _ = h.join();
    }
    // a store opened read-only wrote nothing and refuses to sync
    if read_only.is_none() {
        rt.tron
            .sync()
            .map_err(|e| format!("final sync failed: {e}"))?;
    }
    drop(lock);
    logging::info("stopped", &[]);
    Ok(())
}

/// Hold `<data>/disc.seg.lock` (flynnos-mcp's lock for this ledger).
fn lock_ledger(data: &std::path::Path) -> Result<std::fs::File, String> {
    let path = data.join(crate::store::LEDGER_LOCK);
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(std::fs::TryLockError::WouldBlock) => Err(format!(
            "{} is held by a flynnos-mcp that owns this ledger; stop it first",
            path.display()
        )),
        Err(e) => Err(format!("cannot lock {}: {e}", path.display())),
    }
}

/// The online export path (K-1 stub): the existing archive writer over the
/// data dir. K-3 replaces it with an export from the last sealed batch.
struct DirExporter(PathBuf);

impl Exporter for DirExporter {
    fn export(&self, out: &mut dyn std::io::Write) -> Result<String, String> {
        crate::archive::export_to(&self.0, out)
            .map(|s| crate::archive::summary_json(&s))
            .map_err(|e| e.to_string())
    }
}

/// Put the Portal certificate's state in the service log when it is not fine
/// (at start and then hourly), so a failing renewal is seen before it bites.
fn log_cert(status: &Status) {
    if let Some(c) = status.cert_health()
        && c.state.is_bad()
    {
        let days = c.days_left.map_or("unknown".to_string(), |d| d.to_string());
        logging::warn(
            "the Portal certificate needs attention",
            &[("state", c.state.as_str()), ("days_left", &days)],
        );
    }
}

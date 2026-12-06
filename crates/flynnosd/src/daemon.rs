//! `flynnosd run`: the long-running service.

use crate::commands::Ctx;
use crate::config::Config;
use crate::health::{self, Status};
use crate::logging;
use crate::store;
use disc_store_file::FileStore;
use flynnos_items::TestSchema;
use flynnos_items::store::{OsRng, SystemClock};
use flynnos_platform::{DataLock, Dirs, Shutdown, signals};
use flynnos_tron::{Exporter, Plugins, Tron, TronConfig};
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
}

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
    handles.push(poll_system(system, rt.shutdown.clone()));
    if rt.config.health_enabled {
        let addr = rt.config.health_listen;
        let listener = health::bind(addr).map_err(|e| format!("cannot listen on {addr}: {e}"))?;
        if !addr.ip().is_loopback() {
            logging::warn(
                "the health endpoint is not on a loopback address; anyone who can reach it can read it",
                &[("listen", &addr.to_string())],
            );
        }
        logging::info("health endpoint up", &[("listen", &addr.to_string())]);
        handles.push(health::serve(
            listener,
            Arc::clone(&rt.status),
            rt.shutdown.clone(),
        ));
    }
    Ok(handles)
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

pub fn run(ctx: &Ctx) -> Result<(), String> {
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
    let lock = DataLock::acquire(data).map_err(|e| e.to_string())?;
    if crate::archive::import_unfinished(data) {
        return Err(format!(
            "{} holds an unfinished import (IMPORT-INCOMPLETE); empty the directory and import again",
            data.display()
        ));
    }
    let opened = store::open(data, &ctx.config).map_err(|e| e.to_string())?;
    // The plugins register here, once, at start (kernel spec §2.4). Until the
    // ticket and asset plugins land (Wave C), the test schema stands in, as
    // in flynnos-mcp.
    let plugins = Plugins::schema_only(Arc::new(TestSchema::default()));
    let tron = Tron::boot(
        opened.store,
        plugins,
        TronConfig {
            owner_verifier: None,
            exporter: Some(Arc::new(DirExporter(data.clone()))),
        },
        Arc::new(SystemClock),
        Arc::new(OsRng),
    )
    .map_err(|e| format!("the kernel did not start: {e}"))?;
    logging::info(
        "store open",
        &[
            ("records", &opened.summary.records.to_string()),
            ("verified", &opened.summary.verified.to_string()),
        ],
    );

    let status = Status::new();
    status.set_store(opened.summary.records, opened.summary.head_seq);
    let rt = Runtime {
        tron: Arc::new(tron),
        status,
        shutdown: shutdown.clone(),
        config: Arc::new(ctx.config.clone()),
        dirs: ctx.dirs.clone(),
    };
    let handles = start_components(&rt)?;
    rt.status.set_ready(true);
    signals::notify_ready();
    logging::info("ready", &[]);

    while !shutdown.sleep(Duration::from_secs(3600)) {}

    signals::notify_stopping();
    logging::info("stopping", &[]);
    rt.status.set_ready(false);
    for h in handles {
        let _ = h.join();
    }
    rt.tron
        .sync()
        .map_err(|e| format!("final sync failed: {e}"))?;
    drop(lock);
    logging::info("stopped", &[]);
    Ok(())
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

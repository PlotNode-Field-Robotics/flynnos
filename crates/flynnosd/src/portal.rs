//! The Portal's API listener: `[portal] listen = "127.0.0.1:PORT"`, off when
//! the section is absent. The router, the command envelope and the `/events`
//! stream live in `flynnos-portal-api`; this file starts it and feeds the
//! stream.
//!
//! Until sign-in lands (Stage 2) the gate refuses everyone, so every route
//! except `GET /api/v1/health` and `GET /api/v1/build` answers 401 (RL-57).

use crate::daemon::Runtime;
use crate::logging;
use flynnos_portal_api::{ApiState, BuildInfo, DenyAll, Hub, Limits};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// How often the ledger head is looked at for the change stream.
const WATCH_EVERY: Duration = Duration::from_millis(500);

/// Start the listener and the change watcher, if `[portal]` is configured.
pub fn start(rt: &Runtime) -> Result<Vec<JoinHandle<()>>, String> {
    let Some(cfg) = rt.config.portal.as_ref() else {
        return Ok(Vec::new());
    };
    if !cfg.listen.ip().is_loopback() {
        return Err("portal.listen must be a loopback address".into());
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("portal")
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the portal runtime: {e}"))?;
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind(cfg.listen))
        .map_err(|e| format!("cannot listen on {}: {e}", cfg.listen))?;
    let reader = rt.tron.reader();
    let start_seq = reader.head().map_or(0, |(seq, _)| seq);
    let hub = Arc::new(Hub::new(start_seq));
    let stop = tokio_util::sync::CancellationToken::new();
    let app = flynnos_portal_api::router(
        ApiState::new(
            Arc::new(DenyAll),
            Arc::clone(&hub),
            BuildInfo {
                server: format!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")),
                web_dir: cfg.web_dir.clone(),
            },
            stop.clone(),
        )
        .with_hosts(&cfg.hosts, cfg.listen.port()),
    );
    logging::info("portal api up", &[("listen", &cfg.listen.to_string())]);

    let mut handles = Vec::new();
    // The change watcher: the stream carries `changed("ledger", "", seq)`
    // whenever the head moves. It knows only that the ledger moved, so the
    // kind is "ledger"; the client refetches what it shows. Per-item kind and
    // id come when the ledger events are decoded here.
    {
        let hub = Arc::clone(&hub);
        let shutdown = rt.shutdown.clone();
        let handle = std::thread::Builder::new()
            .name("portal-watch".into())
            .spawn(move || {
                let mut seen = start_seq;
                while !shutdown.sleep(WATCH_EVERY) {
                    if let Some((seq, _)) = reader.head()
                        && seq > seen
                    {
                        seen = seq;
                        hub.publish("ledger", "", seq);
                    }
                }
            })
            .map_err(|e| format!("cannot start the portal watcher: {e}"))?;
        handles.push(handle);
    }
    let shutdown = rt.shutdown.clone();
    let server = std::thread::Builder::new()
        .name("portal-api".into())
        .spawn(move || {
            let watcher = {
                let stop = stop.clone();
                runtime.spawn_blocking(move || {
                    while !shutdown.sleep(Duration::from_secs(3600)) {}
                    stop.cancel();
                })
            };
            if let Err(e) = runtime.block_on(flynnos_portal_api::serve(
                listener,
                app,
                stop.clone(),
                Limits::default(),
            )) {
                logging::error("portal api stopped", &[("error", &e.to_string())]);
            }
            stop.cancel();
            drop(watcher);
            runtime.shutdown_timeout(Duration::from_secs(2));
        })
        .map_err(|e| format!("cannot start the portal thread: {e}"))?;
    handles.push(server);
    Ok(handles)
}

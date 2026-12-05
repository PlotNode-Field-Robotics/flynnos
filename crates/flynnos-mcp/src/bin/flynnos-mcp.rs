//! flynnos-mcp: the FlynnOS MCP server.
//!
//! ```text
//! flynnos-mcp [--data FILE] [--http ADDR] [--agent NAME] [--session LABEL]
//!             [--read-only true|false] [--http-token-env VAR]
//!             [--allowed-host HOST]... [--allowed-origin ORIGIN]...
//! ```
//!
//! stdio by default; `--http 127.0.0.1:8787` serves Streamable HTTP at /mcp.
//! Without `--data` the ledger is in memory. Configuration fails closed: an
//! unknown flag or a bad value stops the server before it listens.

use disc::Store;
use disc_store_file::{FileStore, MemStore, Recovery, SyncPolicy};
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{OsRng, SystemClock};
use flynnos_mcp::cli::{
    self, EnvSeed, Opts, Parsed, USAGE, bearer_ok, http_config, ok_name, parse_args,
};
use flynnos_mcp::{Config, Core, FlynnServer};
use flynnos_tron::{Plugins, Tron, TronConfig};
use rmcp::ServiceExt;
use std::sync::Arc;

fn die(msg: &str) -> ! {
    eprintln!("flynnos-mcp: {msg}");
    std::process::exit(2);
}

fn opts() -> Opts {
    let env = EnvSeed {
        agent: std::env::var("FLYNNOS_AGENT").ok(),
        session: std::env::var("FLYNNOS_SESSION").ok(),
        read_only: std::env::var("FLYNNOS_READ_ONLY").ok(),
        time_zone: std::env::var("FLYNNOS_TIME_ZONE").ok(),
    };
    match parse_args(std::env::args().skip(1), env) {
        Ok(Parsed::Run(o)) => *o,
        Ok(Parsed::Help) => {
            println!("{USAGE}");
            std::process::exit(0);
        }
        Err(e) => die(&e),
    }
}

/// The lock file for a ledger: the full file name with `.lock` appended, so a
/// ledger that is itself called `x.lock` gets `x.lock.lock`, never itself.
fn lock_path(path: &std::path::Path) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    std::path::PathBuf::from(name)
}

/// Take an advisory OS lock (`flock`) beside the ledger. The kernel drops it
/// when the process ends however it ends, so a crash leaves nothing stale.
fn lock_ledger(path: &std::path::Path) -> std::fs::File {
    let lock = lock_path(path);
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock)
        .unwrap_or_else(|e| die(&format!("cannot open {}: {e}", lock.display())));
    match f.try_lock() {
        Ok(()) => f,
        Err(std::fs::TryLockError::WouldBlock) => die(&format!(
            "{} is locked: another flynnos-mcp is using this ledger",
            lock.display()
        )),
        Err(e) => die(&format!("cannot lock {}: {e}", lock.display())),
    }
}

/// When the ledger is a flynnosd store (named `disc.seg`, or in a directory
/// that holds `flynnosd.lock`), take flynnosd's own data-dir lock as well, so
/// this server and a running flynnosd can never both start a kernel on one
/// ledger. Refused while flynnosd (or another server) holds it.
fn lock_data_dir(path: &std::path::Path) -> Option<flynnos_platform::DataLock> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty())?;
    let is_flynnosd = path.file_name().is_some_and(|n| n == "disc.seg")
        || dir.join(flynnos_platform::lock::LOCK_FILE).exists();
    if !is_flynnosd {
        return None;
    }
    match flynnos_platform::DataLock::acquire(dir) {
        Ok(l) => Some(l),
        Err(e) => die(&format!(
            "{} is a flynnosd data dir and is in use ({e}); stop flynnosd first",
            dir.display()
        )),
    }
}

/// The bearer token from the environment, checked against the bind address.
/// Called before anything is opened or locked.
fn http_token(o: &Opts) -> Option<String> {
    cli::http_token(o, |v| std::env::var(v).ok()).unwrap_or_else(|e| die(&e))
}

async fn serve<S>(store: S, o: &Opts) -> Result<(), Box<dyn std::error::Error>>
where
    S: Store + Send + 'static,
    S::Error: std::fmt::Debug,
{
    // The kernel opens the store and keeps its one writer; the server only
    // reads and calls the kernel to write.
    let tron = Arc::new(Tron::boot(
        store,
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig::default(),
        Arc::new(SystemClock),
        Arc::new(OsRng),
    )?);
    let default_actor = o.agent.as_ref().map(|a| Actor {
        agent: a.clone(),
        session: o.session.clone(),
    });
    let core = Arc::new(Core::new(
        tron,
        Config {
            read_only: o.read_only,
            default_actor,
            time_zone: o.time_zone.clone(),
        },
    ));
    let server = FlynnServer { core };
    match o.http {
        None => {
            eprintln!("flynnos-mcp: stdio, read_only={}", o.read_only);
            let running = server.serve(rmcp::transport::stdio()).await?;
            running.waiting().await?;
        }
        Some(addr) => {
            use rmcp::transport::streamable_http_server::{
                StreamableHttpService, session::local::LocalSessionManager,
            };
            let token = http_token(o);
            let ct = tokio_util::sync::CancellationToken::new();
            let svc: StreamableHttpService<FlynnServer<S>, LocalSessionManager> =
                StreamableHttpService::new(
                    move || Ok(server.clone()),
                    Default::default(),
                    http_config(o).with_cancellation_token(ct.child_token()),
                );
            let mut app = axum::Router::new().route_service("/mcp", svc);
            if let Some(t) = token {
                let want = Arc::new(t);
                app = app.layer(axum::middleware::from_fn(
                    move |req: axum::extract::Request, next: axum::middleware::Next| {
                        let ok = bearer_ok(
                            req.headers()
                                .get("authorization")
                                .and_then(|v| v.to_str().ok()),
                            &want,
                        );
                        async move {
                            if ok {
                                next.run(req).await
                            } else {
                                axum::response::Response::builder()
                                    .status(401)
                                    .body(axum::body::Body::empty())
                                    .unwrap()
                            }
                        }
                    },
                ));
            }
            let listener = tokio::net::TcpListener::bind(addr).await?;
            let local = listener.local_addr()?;
            println!(
                "{}",
                serde_json::json!({"mcp": format!("http://{local}/mcp"), "read_only": o.read_only})
            );
            eprintln!(
                "flynnos-mcp: listening on http://{local}/mcp (loopback={}, token={})",
                local.ip().is_loopback(),
                o.token_env.is_some()
            );
            axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = tokio::signal::ctrl_c().await;
                    ct.cancel();
                })
                .await?;
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    let o = opts();
    if let Some(a) = &o.agent
        && !ok_name(a)
    {
        die("--agent must be 1-48 characters of letters, digits, . _ -");
    }
    if !ok_name(&o.session) {
        die("--session must be 1-48 characters of letters, digits, . _ -");
    }
    // Everything that can be refused is refused before a lock is taken.
    let _ = http_token(&o);
    let r = match &o.data {
        None => serve(MemStore::new(), &o).await,
        Some(p) => {
            let path = std::path::PathBuf::from(p);
            let _lock = lock_ledger(&path);
            let _data_lock = lock_data_dir(&path);
            let fs = FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse)
                .unwrap_or_else(|e| die(&format!("ledger does not open: {e}")));
            serve(fs, &o).await
        }
    };
    if let Err(e) = r {
        die(&format!("{e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::lock_path;
    use std::path::Path;

    #[test]
    fn lock_path_appends_to_the_full_file_name() {
        assert_eq!(lock_path(Path::new("items.db")), Path::new("items.db.lock"));
        assert_eq!(lock_path(Path::new("d/items")), Path::new("d/items.lock"));
        // A ledger that ends in .lock must not get its own file as the lock.
        assert_eq!(lock_path(Path::new("x.lock")), Path::new("x.lock.lock"));
        assert_ne!(lock_path(Path::new("x.lock")), Path::new("x.lock"));
    }
}

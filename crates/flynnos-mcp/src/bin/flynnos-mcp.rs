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
use flynnos_items::store::{ItemStore, OsRng, SystemClock};
use flynnos_mcp::{Config, Core, FlynnServer};
use rmcp::ServiceExt;
use std::net::SocketAddr;
use std::sync::Arc;

struct Opts {
    data: Option<String>,
    http: Option<SocketAddr>,
    agent: Option<String>,
    session: String,
    read_only: bool,
    token_env: Option<String>,
    allowed_hosts: Vec<String>,
    allowed_origins: Vec<String>,
}

fn die(msg: &str) -> ! {
    eprintln!("flynnos-mcp: {msg}");
    std::process::exit(2);
}

fn parse_bool(name: &str, v: &str) -> bool {
    match v {
        "true" | "1" | "yes" | "on" => true,
        "false" | "0" | "no" | "off" => false,
        _ => die(&format!("{name} must be true or false, got {v:?}")),
    }
}

fn opts() -> Opts {
    let mut o = Opts {
        data: None,
        http: None,
        agent: std::env::var("FLYNNOS_AGENT").ok(),
        session: std::env::var("FLYNNOS_SESSION").unwrap_or_else(|_| "stdio".into()),
        read_only: false,
        token_env: None,
        allowed_hosts: Vec::new(),
        allowed_origins: Vec::new(),
    };
    if let Ok(v) = std::env::var("FLYNNOS_READ_ONLY") {
        o.read_only = parse_bool("FLYNNOS_READ_ONLY", &v);
    }
    let mut a = std::env::args().skip(1);
    while let Some(f) = a.next() {
        let mut val = |n: &str| {
            a.next()
                .unwrap_or_else(|| die(&format!("{n} needs a value")))
        };
        match f.as_str() {
            "--data" => o.data = Some(val("--data")),
            "--http" => {
                o.http = Some(
                    val("--http")
                        .parse()
                        .unwrap_or_else(|_| die("--http needs an address like 127.0.0.1:8787")),
                )
            }
            "--agent" => o.agent = Some(val("--agent")),
            "--session" => o.session = val("--session"),
            "--read-only" => o.read_only = parse_bool("--read-only", &val("--read-only")),
            "--http-token-env" => o.token_env = Some(val("--http-token-env")),
            "--allowed-host" => o.allowed_hosts.push(val("--allowed-host")),
            "--allowed-origin" => o.allowed_origins.push(val("--allowed-origin")),
            "-h" | "--help" => {
                println!(
                    "flynnos-mcp [--data FILE] [--http ADDR] [--agent NAME] [--session LABEL] [--read-only true|false] [--http-token-env VAR] [--allowed-host HOST]... [--allowed-origin ORIGIN]..."
                );
                std::process::exit(0);
            }
            other => die(&format!("unknown argument {other}; try --help")),
        }
    }
    o
}

fn ok_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// Equal bytes, in time that does not depend on where they first differ.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let mut d = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        d |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    d == 0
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

/// The bearer token from the environment, checked against the bind address.
/// Called before anything is opened or locked.
fn http_token(o: &Opts) -> Option<String> {
    let addr = o.http?;
    let token = o
        .token_env
        .as_ref()
        .map(|v| std::env::var(v).unwrap_or_else(|_| die(&format!("{v} is not set"))));
    if !addr.ip().is_loopback() {
        if token.is_none() {
            die("refusing to listen on a non-loopback address without --http-token-env");
        }
        if o.allowed_hosts.is_empty() {
            die("a non-loopback --http address needs --allowed-host (the Host names clients use)");
        }
    }
    token
}

/// Stateless (spec 2026-07-28 section 2.1), Host and Origin checked.
fn http_config(o: &Opts) -> rmcp::transport::streamable_http_server::StreamableHttpServerConfig {
    // A request that carries an Origin must match this list; with none given,
    // only loopback pages may call a loopback server.
    let mut origins = o.allowed_origins.clone();
    if origins.is_empty() {
        origins = ["http://localhost:*", "http://127.0.0.1:*", "http://[::1]:*"]
            .map(String::from)
            .to_vec();
    }
    let mut c = rmcp::transport::streamable_http_server::StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_allowed_origins(origins)
        .enforce_origin_validation();
    if !o.allowed_hosts.is_empty() {
        c = c.with_allowed_hosts(o.allowed_hosts.clone());
    }
    c
}

async fn serve<S>(store: S, o: &Opts) -> Result<(), Box<dyn std::error::Error>>
where
    S: Store + Send + 'static,
    S::Error: std::fmt::Debug,
{
    let items = ItemStore::open(
        store,
        Arc::new(TestSchema::default()),
        Arc::new(SystemClock),
        Arc::new(OsRng),
    )?;
    let default_actor = o.agent.as_ref().map(|a| Actor {
        agent: a.clone(),
        session: o.session.clone(),
    });
    let core = Arc::new(Core::new(
        items,
        Config {
            read_only: o.read_only,
            default_actor,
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
                let want = Arc::new(format!("Bearer {t}"));
                app = app.layer(axum::middleware::from_fn(
                    move |req: axum::extract::Request, next: axum::middleware::Next| {
                        let ok = req
                            .headers()
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .is_some_and(|v| ct_eq(v.as_bytes(), want.as_bytes()));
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

//! flynnos-mcp: the FlynnOS MCP server.
//!
//! ```text
//! flynnos-mcp [--data FILE] [--http ADDR] [--agent NAME] [--session LABEL]
//!             [--read-only true|false] [--http-token-env VAR]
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
            "-h" | "--help" => {
                println!(
                    "flynnos-mcp [--data FILE] [--http ADDR] [--agent NAME] [--session LABEL] [--read-only true|false] [--http-token-env VAR]"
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

struct LockGuard(std::path::PathBuf);
impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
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
                StreamableHttpServerConfig, StreamableHttpService,
                session::local::LocalSessionManager,
            };
            let token = o
                .token_env
                .as_ref()
                .map(|v| std::env::var(v).unwrap_or_else(|_| die(&format!("{v} is not set"))));
            if token.is_none() && !addr.ip().is_loopback() {
                die("refusing to listen on a non-loopback address without --http-token-env");
            }
            let ct = tokio_util::sync::CancellationToken::new();
            let svc: StreamableHttpService<FlynnServer<S>, LocalSessionManager> =
                StreamableHttpService::new(
                    move || Ok(server.clone()),
                    Default::default(),
                    StreamableHttpServerConfig::default().with_cancellation_token(ct.child_token()),
                );
            let mut app = axum::Router::new().route_service("/mcp", svc);
            if let Some(t) = token {
                let want = format!("Bearer {t}");
                app = app.layer(axum::middleware::from_fn(
                    move |req: axum::extract::Request, next: axum::middleware::Next| {
                        let ok = req
                            .headers()
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .is_some_and(|v| v == want);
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
    let r = match &o.data {
        None => serve(MemStore::new(), &o).await,
        Some(p) => {
            let path = std::path::PathBuf::from(p);
            let lock = path.with_extension("lock");
            if std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock)
                .is_err()
            {
                die(&format!(
                    "{} exists: another server is using this ledger, or it crashed. Check, then remove it.",
                    lock.display()
                ));
            }
            let _guard = LockGuard(lock);
            let fs = FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse)
                .unwrap_or_else(|e| die(&format!("ledger does not open: {e}")));
            serve(fs, &o).await
        }
    };
    if let Err(e) = r {
        die(&format!("{e}"));
    }
}

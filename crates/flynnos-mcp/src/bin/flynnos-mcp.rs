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
//!
//! stdio with `--data` never opens the ledger itself: any number of these run
//! at once, each a client of the one shared ledger service for that file
//! (see `flynnos_mcp::hub`), which it starts as `flynnos-mcp --hub` when none
//! is running. `--http` with `--data` still owns the ledger directly.

use disc::Store;
use disc_store_file::{FileStore, MemStore, Recovery, SyncPolicy};
use flynnos_items::model::Actor;
use flynnos_items::store::{OsRng, SystemClock};
use flynnos_mcp::cli::{
    self, EnvSeed, Opts, Parsed, USAGE, bearer_ok, http_config, ok_name, parse_args,
};
use flynnos_mcp::{Config, Core, FlynnServer};
use flynnos_tron::{Tron, TronConfig};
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
    try_lock_ledger(path).unwrap_or_else(|| {
        die(&format!(
            "{} is locked: another flynnos-mcp is using this ledger",
            lock_path(path).display()
        ))
    })
}

/// [`lock_ledger`], or `None` when another process holds the lock.
fn try_lock_ledger(path: &std::path::Path) -> Option<std::fs::File> {
    let lock = lock_path(path);
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock)
        .unwrap_or_else(|e| die(&format!("cannot open {}: {e}", lock.display())));
    match f.try_lock() {
        Ok(()) => Some(f),
        Err(std::fs::TryLockError::WouldBlock) => None,
        Err(e) => die(&format!("cannot lock {}: {e}", lock.display())),
    }
}

/// When the ledger is a flynnosd store (named `disc.seg`, or in a directory
/// that holds `flynnosd.lock`), take flynnosd's own data-dir lock as well, so
/// this server and a running flynnosd can never both start a kernel on one
/// ledger. Refused while flynnosd (or another server) holds it.
fn lock_data_dir(path: &std::path::Path) -> Option<flynnos_platform::DataLock> {
    let dir = flynnosd_dir(path)?;
    match flynnos_platform::DataLock::acquire(dir) {
        Ok(l) => Some(l),
        Err(e) => die(&format!(
            "{} is a flynnosd data dir and is in use ({e}); stop flynnosd first",
            dir.display()
        )),
    }
}

/// The flynnosd data dir `path` lives in, if it is a flynnosd store. A bare
/// file name (`--data disc.seg`) has an empty parent: that is the current
/// directory, so the lock is still taken there.
fn flynnosd_dir(path: &std::path::Path) -> Option<&std::path::Path> {
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => std::path::Path::new("."),
    };
    let is_flynnosd = path.file_name().is_some_and(|n| n == "disc.seg")
        || dir.join(flynnos_platform::lock::LOCK_FILE).exists();
    is_flynnosd.then_some(dir)
}

/// The bearer token from the environment, checked against the bind address.
/// Called before anything is opened or locked.
fn http_token(o: &Opts) -> Option<String> {
    cli::http_token(o, |v| std::env::var(v).ok()).unwrap_or_else(|e| die(&e))
}

/// Boot the kernel over `store` and build the tool core for `o`.
fn build_core<S>(
    store: S,
    o: &Opts,
    sextant: Option<Arc<flynnos_sextant::Sextant>>,
    brief: Option<flynnos_mcp::brief::BriefCfg>,
    loads: Option<Arc<flynnos_mcp::loads::Loads>>,
) -> Result<Arc<Core<S>>, Box<dyn std::error::Error>>
where
    S: Store + Send + 'static,
    S::Error: std::fmt::Debug,
{
    // The kernel opens the store and keeps its one writer; the server only
    // reads and calls the kernel to write.
    // The tickets and assets plugins by default, with today's date in the
    // home zone.
    let plugins = flynnos_mcp::default_plugins(&o.time_zone)?;
    let tron = Arc::new(Tron::boot(
        store,
        plugins,
        TronConfig::default(),
        Arc::new(SystemClock),
        Arc::new(OsRng),
    )?);
    flynnos_mcp::check_ledger(&tron)?;
    let default_actor = o.agent.as_ref().map(|a| Actor {
        agent: a.clone(),
        session: o.session.clone(),
    });
    let core = Core::new(
        tron,
        Config {
            read_only: o.read_only,
            human: o.human,
            default_actor,
            time_zone: o.time_zone.clone(),
        },
    )
    .with_door(flynnos_mcp::hub::door_from_env())
    .with_door_allow(o.allow.clone());
    // the blob store: --blobs, else `blobs` beside the ledger; none for an
    // in-memory ledger without --blobs
    let dir = o.blobs.as_ref().map(std::path::PathBuf::from).or_else(|| {
        o.data.as_ref().map(|d| {
            match std::path::Path::new(d).parent() {
                Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
                _ => std::path::PathBuf::from("."),
            }
            .join("blobs")
        })
    });
    let roots: Vec<std::path::PathBuf> = o.upload_roots.iter().map(Into::into).collect();
    let data_dir = o.data.as_ref().and_then(|d| {
        std::path::absolute(d)
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
    });
    let quota = o.blob_quota.unwrap_or(flynnos_mcp::blobs::DEFAULT_QUOTA);
    let core = match dir {
        Some(d) => core.with_uploads(flynnos_mcp::blobs::Uploads::new(
            d,
            &roots,
            data_dir.as_deref(),
            quota,
        )?),
        None => core,
    };
    let core = match sextant {
        Some(x) => core.with_sextant(x),
        None => core,
    };
    let core = match loads {
        Some(l) => core.with_procedure_loads(l),
        None => core,
    };
    let core = match brief {
        Some(b) => core.with_brief_cfg(b),
        None => core,
    };
    let core = match &data_dir {
        Some(d) => core.with_show_dir(d),
        None => core,
    };
    Ok(Arc::new(core))
}

async fn serve<S>(store: S, o: &Opts) -> Result<(), Box<dyn std::error::Error>>
where
    S: Store + Send + 'static,
    S::Error: std::fmt::Debug,
{
    // FT-1486 (MCPBR-11): over a real ledger the brief needs the rules and
    // sessions the hub gives it
    let (sextant, brief) = match &o.data {
        Some(p) => {
            let ledger = std::path::absolute(p)?;
            (
                open_sextant(&ledger),
                Some(flynnos_mcp::brief_cfg::for_hub(&data_dir_of(&ledger))),
            )
        }
        None => (None, None),
    };
    let core = build_core(store, o, sextant, brief, None)?;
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
        && !o.human
        && !cli::ok_local_agent(a)
    {
        die("--agent must be 1-48 characters of letters, digits, . _ -");
    }
    if !ok_name(&o.session) {
        die("--session must be 1-48 characters of letters, digits, . _ -");
    }
    // Everything that can be refused is refused before a lock is taken.
    let _ = http_token(&o);
    if o.hub {
        run_hub(&o).await;
    }
    if let Some(verb) = o.shortcut {
        run_shortcut(o, verb).await;
    }
    let r = match &o.data {
        None => serve(MemStore::new(), &o).await,
        Some(p) if o.http.is_none() => {
            let ledger =
                std::path::absolute(p).unwrap_or_else(|e| die(&format!("--data {p}: {e}")));
            run_client(&o, ledger).await;
        }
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

/// How long a started hub stays up with no client, unless `--hub-idle`.
const DEFAULT_HUB_IDLE_SECS: u64 = 60;

/// The hello this client sends its ledger service.
fn client_hello(o: &Opts) -> flynnos_mcp::hub::Hello {
    use flynnos_mcp::hub::Hello;
    // one window, one session: the same --agent in many windows stays apart
    let session = if o.session_set {
        o.session.clone()
    } else {
        format!("stdio-{}", std::process::id())
    };
    // Stage 6: the key this SSH session signed in with, when sshd exposes it
    let door = flynnos_mcp::hub::door_from_env();
    let key_fp = match (door, flynnos_mcp::keyid::key_fp_from_env()) {
        (flynnos_mcp::core::Door::Ssh, Some(Ok(fp))) => Some(fp),
        (flynnos_mcp::core::Door::Ssh, Some(Err(e))) => {
            eprintln!("flynnos-mcp: the SSH key is not known ({e}); sending none");
            None
        }
        _ => None,
    };
    Hello {
        agent: o.agent.clone(),
        human: o.human,
        session,
        read_only: o.read_only,
        time_zone: o.time_zone.clone(),
        door,
        key_fp,
        allow: o.allow.clone(),
    }
}

/// How a client of the ledger's shared service connects: its hello and how to
/// start the service when none is running.
fn client_options(o: &Opts, ledger: std::path::PathBuf) -> flynnos_mcp::hub::ClientOptions {
    use flynnos_mcp::hub::ClientOptions;
    let hello = client_hello(o);
    // `--join`: only a running service, never a started one, a short wait
    if o.join {
        return ClientOptions {
            ledger,
            hello,
            start: None,
            patience: std::time::Duration::from_millis(300),
            join_only: true,
            join_wait: o.join_wait.map(std::time::Duration::from_secs),
        };
    }
    let exe = std::env::current_exe().unwrap_or_else(|e| {
        die(&format!(
            "cannot find this program to start the ledger service: {e}"
        ))
    });
    let idle = o.hub_idle.unwrap_or(DEFAULT_HUB_IDLE_SECS);
    let args = vec![
        "--hub".to_string(),
        "--data".to_string(),
        ledger.display().to_string(),
        "--time-zone".to_string(),
        o.time_zone.name().to_string(),
        "--hub-idle".to_string(),
        idle.to_string(),
        // explicit: the hub is shared, so it is never read-only because one
        // client is (each client's read-only flag travels in its hello)
        "--read-only".to_string(),
        "false".to_string(),
    ];
    // the service that starts first takes this client's blob store and
    // upload roots (they belong to the ledger's box, not to one window)
    // the service that starts first takes this client's blob store (made
    // absolute and canonical here, so the service's working directory does
    // not matter); upload roots are never forwarded (path uploads are for a
    // plain stdio server only)
    let mut args = args;
    if let Some(b) = &o.blobs {
        let _ = std::fs::create_dir_all(b);
        let c = std::fs::canonicalize(b).unwrap_or_else(|e| die(&format!("--blobs {b}: {e}")));
        args.extend(["--blobs".to_string(), c.display().to_string()]);
    }
    if let Some(q) = o.blob_quota {
        args.extend(["--blob-quota".to_string(), q.to_string()]);
    }
    ClientOptions {
        ledger,
        hello,
        start: Some((exe, args)),
        patience: std::time::Duration::from_secs(30),
        join_only: false,
        join_wait: None,
    }
}

/// stdio with `--data`: forward to the ledger's shared service, starting it
/// when none is running. Never returns.
async fn run_client(o: &Opts, ledger: std::path::PathBuf) -> ! {
    use flynnos_mcp::hub;
    let opts = client_options(o, ledger);
    // a joining client starts nothing, so it has nothing to prepare
    if !o.join
        && let Err(e) = hub::preflight(&opts.ledger)
    {
        die(&e);
    }
    eprintln!(
        "flynnos-mcp: stdio, read_only={}, via the shared ledger service",
        o.read_only
    );
    match hub::proxy(opts).await {
        Ok(()) => std::process::exit(0),
        Err(e) => die(&e),
    }
}

/// `--shortcut card|capture` (FT-208): one fixed verb for an iPhone Shortcut.
/// Prints the card or the new id on stdout and nothing else; a refusal is one
/// line on stderr and exit code 2 (bad input or a verb this key does not run)
/// or 1 (the service could not do it). Never returns.
async fn run_shortcut(mut o: Opts, verb: flynnos_mcp::shortcut::Verb) -> ! {
    use flynnos_mcp::{hub, shortcut};
    use std::time::Duration;
    // The only thing read from the SSH command is a check that it names this
    // key's verb (or nothing); it is never an argument.
    if let Err(e) =
        shortcut::check_original(verb, std::env::var_os("SSH_ORIGINAL_COMMAND").as_deref())
    {
        eprintln!("{e}");
        std::process::exit(2);
    }
    // capture: the one line, checked before anything is connected
    let line = match verb {
        shortcut::Verb::Card => None,
        shortcut::Verb::Capture => {
            let raw = shortcut::read_bounded(tokio::io::stdin())
                .await
                .unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(2)
                });
            match shortcut::check_line(&raw) {
                Ok(l) => Some(l),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(2)
                }
            }
        }
    };
    let ledger = match o.data.as_deref().map(std::path::absolute) {
        Some(Ok(p)) => p,
        _ => die("--data is not a usable path"),
    };
    // the door is the verb's, whatever else was asked
    o.allow = Some(verb.allow());
    o.read_only = verb.read_only() || o.read_only;
    o.human = false;
    o.session = format!("shortcut-{}-{}", verb.as_str(), std::process::id());
    o.session_set = true;
    let opts = client_options(&o, ledger);
    // stdout is the answer and stderr is shown only on failure: no chatter
    hub::quiet();
    if let Err(e) = hub::preflight(&opts.ledger) {
        eprintln!("{e}");
        std::process::exit(1);
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let key = line
        .as_deref()
        .map(|l| shortcut::capture_key(l, now))
        .unwrap_or_default();
    let run = async {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let conn = hub::connect(&opts).await?;
        let (rd, mut wr) = conn.stream.into_split();
        let mut rd = BufReader::new(rd).lines();
        shortcut::exchange(verb, line.as_deref(), &key, &mut rd, &mut wr).await
    };
    match tokio::time::timeout(Duration::from_secs(shortcut::TIMEOUT_SECS), run).await {
        Ok(Ok(out)) => {
            use std::io::Write;
            let mut so = std::io::stdout().lock();
            let _ = writeln!(so, "{out}");
            let _ = so.flush();
            std::process::exit(0)
        }
        Ok(Err(e)) => {
            eprintln!("{e}");
            std::process::exit(1)
        }
        Err(_) => {
            eprintln!(
                "the ledger service did not answer in time; nothing is known to have been filed"
            );
            std::process::exit(1)
        }
    }
}

/// The data dir of a ledger file: its parent.
fn data_dir_of(ledger: &std::path::Path) -> std::path::PathBuf {
    match ledger.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => std::path::PathBuf::from("."),
    }
}

/// Open the procedure-load record in the sextant directory beside the
/// ledger (FT-177), the file the service uses. One that cannot open is
/// reported and the hub keeps the record in memory.
fn open_loads(ledger: &std::path::Path) -> Option<Arc<flynnos_mcp::loads::Loads>> {
    let dir = data_dir_of(ledger).join("sextant");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    match flynnos_mcp::loads::Loads::open(&dir.join(flynnos_mcp::loads::FILE), now) {
        Ok(l) => Some(Arc::new(l)),
        Err(e) => {
            eprintln!(
                "flynnos-mcp: hub: procedure loads in {} not opened: {e}",
                dir.display()
            );
            None
        }
    }
}

/// Open the sextant store beside the ledger (`<data dir>/sextant`) with the
/// default config: `[sextant]` `retention_days` and `archive` are flynnosd's
/// alone, so the hub always keeps 90 days live and archives older day files.
/// A store that cannot open is reported and the hub runs on without
/// orientation.
fn open_sextant(ledger: &std::path::Path) -> Option<Arc<flynnos_sextant::Sextant>> {
    use flynnos_items::store::{Clock, OsRng, SystemClock};
    let dir = data_dir_of(ledger).join("sextant");
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let opened = flynnos_sextant::FileStore::open(&dir, Arc::clone(&clock)).and_then(|s| {
        flynnos_sextant::Sextant::open(
            Box::new(s),
            clock,
            Arc::new(OsRng),
            flynnos_sextant::SextantConfig::default(),
        )
    });
    match opened {
        Ok(s) => Some(Arc::new(s)),
        Err(e) => {
            eprintln!(
                "flynnos-mcp: hub: sextant store {} not opened: {e}",
                dir.display()
            );
            None
        }
    }
}

/// `--hub`: own the ledger and serve its clients on the socket beside it.
/// Exits [`flynnos_mcp::hub::EXIT_BUSY`] when another process holds the
/// ledger, 2 when it cannot start, 0 when idle or stopped. Never returns.
async fn run_hub(o: &Opts) -> ! {
    use flynnos_mcp::hub::{self, HubOptions};
    let p = o
        .data
        .as_deref()
        .unwrap_or_else(|| die("--hub needs --data"));
    let path = std::path::absolute(p).unwrap_or_else(|e| die(&format!("--data {p}: {e}")));
    hub::ensure_run_dir(&hub::run_dir(&path)).unwrap_or_else(|e| die(&e.to_string()));
    // flynnosd owns this data dir (its system service, or one starting and
    // taking it over): stay off it; the client waits for flynnosd's socket
    if let Some(dir) = flynnosd_dir(&path)
        && flynnos_platform::lock::hub_must_wait(dir)
    {
        {
            use std::io::Write;
            let _ = std::io::stderr().lock().write_all(
                b"flynnos-mcp: hub: flynnosd serves this data dir; waiting for it instead\n",
            );
        }
        std::process::exit(hub::EXIT_FLYNNOSD);
    }
    let Some(_lock) = try_lock_ledger(&path) else {
        {
            use std::io::Write;
            let _ = std::io::stderr()
                .lock()
                .write_all(b"flynnos-mcp: hub: the ledger is already held by another process\n");
        }
        std::process::exit(hub::EXIT_BUSY);
    };
    // flynnosd owns this data dir (it may be starting): its socket will
    // answer, so the client waits as for any held ledger
    let _data_lock = match flynnosd_dir(&path) {
        None => None,
        Some(dir) => match flynnos_platform::DataLock::acquire(dir) {
            Ok(l) => Some(l),
            Err(e) => {
                eprintln!(
                    "flynnos-mcp: hub: {} is a flynnosd data dir in use ({e})",
                    dir.display()
                );
                std::process::exit(hub::EXIT_BUSY);
            }
        },
    };
    let listener = hub::bind(&path).unwrap_or_else(|e| {
        die(&format!(
            "cannot serve {}: {e}",
            hub::socket_path(&path).display()
        ))
    });
    // One write, so the line stays whole in the log that every start attempt
    // shares (eprintln! writes in pieces, and a losing start's words would
    // land in the middle of this one).
    {
        use std::io::Write;
        let line = format!(
            "flynnos-mcp: hub: pid {} serving {}\n",
            std::process::id(),
            hub::socket_path(&path).display()
        );
        let _ = std::io::stderr().lock().write_all(line.as_bytes());
    }
    let stop = tokio_util::sync::CancellationToken::new();
    {
        let stop = stop.clone();
        tokio::spawn(async move {
            use tokio::signal::unix::{SignalKind, signal};
            let (Ok(mut term), Ok(mut int)) = (
                signal(SignalKind::terminate()),
                signal(SignalKind::interrupt()),
            ) else {
                return;
            };
            tokio::select! {
                _ = term.recv() => {}
                _ = int.recv() => {}
            }
            stop.cancel();
        });
    }
    let (tx, rx) = tokio::sync::watch::channel(None);
    let opts = HubOptions {
        idle: Some(std::time::Duration::from_secs(
            o.hub_idle.unwrap_or(DEFAULT_HUB_IDLE_SECS),
        )),
        read_only: o.read_only,
    };
    let served = tokio::spawn(hub::serve(listener, rx, opts, stop.clone()));
    // The hub has no identity of its own: each client brings its own.
    let mut ho = o.clone();
    ho.agent = None;
    ho.human = false;
    // Orientation: the forked hub (no flynnosd) uses the same day-file store
    // under its data dir.
    let sextant = open_sextant(&path);
    let loads = open_loads(&path);
    // The service's `[sextant]` settings (its brief.json) and card key.
    let brief = flynnos_mcp::brief_cfg::for_hub(&data_dir_of(&path));
    let booted = tokio::task::spawn_blocking(move || {
        let fs = FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse)
            .map_err(|e| format!("ledger does not open: {e}"))?;
        build_core(fs, &ho, sextant, Some(brief), loads).map_err(|e| e.to_string())
    })
    .await;
    let path = std::path::absolute(p).unwrap_or_default();
    let core = match booted {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => {
            hub::unbind(&path);
            die(&e)
        }
        Err(e) => {
            hub::unbind(&path);
            die(&format!("the kernel did not start: {e}"))
        }
    };
    let _ = tx.send(Some(Arc::clone(&core)));
    let why = served.await.unwrap_or("failed");
    stop.cancel();
    // no new calls start now: write down what still waits for a device, and
    // let the running ones (a write) finish
    hub::close_line(&core).await;
    if !hub::drain(&core, hub::DRAIN_CAP).await {
        eprintln!("flynnos-mcp: hub: calls still running after the drain time");
    }
    hub::unbind(&path);
    if let Err(e) = core.tron.sync() {
        eprintln!("flynnos-mcp: hub: final sync failed: {e}");
    }
    if let Some(s) = &core.sextant
        && let Err(e) = s.sync()
    {
        eprintln!("flynnos-mcp: hub: sextant sync failed: {e}");
    }
    eprintln!("flynnos-mcp: hub: {why}, exiting");
    std::process::exit(0)
}

#[cfg(test)]
mod tests {
    use super::{flynnosd_dir, lock_path};
    use std::path::Path;

    #[test]
    fn lock_path_appends_to_the_full_file_name() {
        assert_eq!(lock_path(Path::new("items.db")), Path::new("items.db.lock"));
        assert_eq!(lock_path(Path::new("d/items")), Path::new("d/items.lock"));
        // A ledger that ends in .lock must not get its own file as the lock.
        assert_eq!(lock_path(Path::new("x.lock")), Path::new("x.lock.lock"));
        assert_ne!(lock_path(Path::new("x.lock")), Path::new("x.lock"));
    }

    #[test]
    fn a_bare_disc_seg_takes_the_lock_in_the_current_dir() {
        assert_eq!(flynnosd_dir(Path::new("disc.seg")), Some(Path::new(".")));
        assert_eq!(flynnosd_dir(Path::new("d/disc.seg")), Some(Path::new("d")));
        assert_eq!(
            flynnosd_dir(Path::new("/d/disc.seg")),
            Some(Path::new("/d"))
        );
    }

    #[test]
    fn any_ledger_in_a_flynnosd_dir_takes_the_lock() {
        let dir = std::env::temp_dir().join(format!("flynnos-mcp-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let other = dir.join("items.db");
        assert_eq!(flynnosd_dir(&other), None);
        std::fs::write(dir.join(flynnos_platform::lock::LOCK_FILE), b"").unwrap();
        assert_eq!(flynnosd_dir(&other), Some(dir.as_path()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

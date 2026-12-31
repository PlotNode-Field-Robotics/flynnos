//! The shared ledger service: one process owns a ledger's writer and serves
//! any number of local MCP clients on a Unix socket beside the ledger.
//!
//! An app may start `flynnos-mcp --data FILE` several times at once (one per
//! window or session), but TRON is the single writer and a ledger has exactly
//! one owner process. So a stdio `flynnos-mcp --data FILE` does not open the
//! ledger itself: it is a thin client ([`proxy`]) that connects to the hub
//! that owns the ledger, and starts one (detached, so it outlives the app
//! session that started it) when none is running. The hub is either
//! `flynnos-mcp --hub --data FILE` or GRID (`gridd`, currently `flynnosd`),
//! which serves the same socket for its own ledger.
//!
//! Layout, for a ledger `L`:
//!
//! ```text
//! L.mcp/        directory, mode 0700, owned by the user
//! L.mcp/sock    the Unix socket, mode 0600
//! L.mcp/hub.log the started hub's stderr
//! ```
//!
//! The socket is never on the network. The hub refuses a peer whose uid is
//! not its own; the client checks the directory's owner and mode and the
//! hub's uid before it sends anything.
//!
//! Protocol: the client sends one JSON line, the hello, with its identity
//! (`agent`, `session`, `read_only`, `time_zone`); the hub answers one JSON
//! line (`{"ok":true,..}` or `{"ok":false,"error":..}`); then the connection
//! carries plain MCP JSON-RPC, one message per line, exactly as on stdio.
//! Identity stays per client: each connection gets its own [`Config`] over the
//! hub's one kernel. Every connection is an MCP principal (role `Agent`); the
//! hello has no way to ask for more, and owner proof is never over MCP. A
//! hello may ask for *less*: a narrow door's `allow` list ([`allow`]), which
//! the hub enforces on that connection and acknowledges (`"allow": true` and
//! the number of its `limits`);
//! a client that sent one refuses a hub that does not acknowledge it.

pub mod allow;
mod join_wait;

use crate::cli::ok_name;
use crate::core::{Config, Core, Door};
use crate::server::FlynnServer;
use flynnos_items::model::Actor;
use flynnos_platform::HomeZone;
use rmcp::ServiceExt;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio_util::sync::CancellationToken;

/// Version of the hello line.
pub const HELLO_VERSION: u64 = 1;
/// The longest hello line the hub reads.
const MAX_HELLO: usize = 4096;
/// How long the hub waits for a client's hello.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest socket path the OS takes (`sun_path` is 104 bytes on macOS,
/// 108 on Linux; one is the terminating NUL).
const MAX_SOCKET_PATH: usize = 103;
/// How long a client waits on a ledger that is locked with nobody serving it.
const BUSY_PATIENCE: Duration = Duration::from_secs(5);

/// [`BUSY_PATIENCE`]; a debug build lets a test shorten it, a release build
/// reads nothing.
fn busy_patience() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("FLYNNOS_TEST_BUSY_PATIENCE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return Duration::from_millis(ms);
    }
    BUSY_PATIENCE
}
/// How often a client starts another hub while the ledger is held.
const RESPAWN: Duration = Duration::from_secs(1);
/// How long a client waits for the hub's answer to its hello (the hub
/// answers once its kernel has replayed the ledger).
const REPLY_TIMEOUT: Duration = Duration::from_secs(300);
/// The hub's exit code when another process already holds the ledger lock.
pub const EXIT_BUSY: i32 = 3;
/// The hub's exit code when flynnosd serves (or is taking over) this data
/// dir: the client waits for flynnosd's socket, up to [`FLYNNOSD_PATIENCE`].
pub const EXIT_FLYNNOSD: i32 = 4;
/// How long a client waits for flynnosd (a restart replays the ledger).
pub const FLYNNOSD_PATIENCE: Duration = Duration::from_secs(120);
/// How often a client checks again by starting a hub while it waits for flynnosd.
const FLYNNOSD_RESPAWN: Duration = Duration::from_secs(5);

/// The run directory of a ledger: the full file name with `.mcp` appended.
pub fn run_dir(ledger: &Path) -> PathBuf {
    let mut name = ledger.as_os_str().to_owned();
    name.push(".mcp");
    PathBuf::from(name)
}

/// The run directory's name for a ledger file name (`disc.seg` ->
/// `disc.seg.mcp`), for callers that skip it (the archive).
pub fn run_dir_name(ledger_file_name: &str) -> String {
    format!("{ledger_file_name}.mcp")
}

/// The socket of a ledger's hub.
pub fn socket_path(ledger: &Path) -> PathBuf {
    run_dir(ledger).join("sock")
}

/// The started hub's log.
pub fn log_path(ledger: &Path) -> PathBuf {
    run_dir(ledger).join("hub.log")
}

/// This process's effective uid.
pub fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// The uid of the process on the other end of a connected Unix socket, as the
/// kernel reports it (`SO_PEERCRED` on Linux, `getpeereid` elsewhere).
pub fn peer_uid(stream: &std::os::unix::net::UnixStream) -> Option<u32> {
    use std::os::unix::io::AsRawFd;
    let fd = stream.as_raw_fd();
    #[cfg(target_os = "linux")]
    {
        let mut cred = libc::ucred {
            pid: 0,
            uid: u32::MAX,
            gid: 0,
        };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: `cred` and `len` are valid for the call; fd is open.
        let rc = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut cred).cast(),
                &mut len,
            )
        };
        (rc == 0).then_some(cred.uid)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let (mut uid, mut gid): (libc::uid_t, libc::gid_t) = (u32::MAX, 0);
        // SAFETY: both out-pointers are valid; fd is open.
        let rc = unsafe { libc::getpeereid(fd, &mut uid, &mut gid) };
        (rc == 0).then_some(uid)
    }
}

/// The refusal a client prints when this user cannot reach the ledger's data
/// dir (or the run directory in it): names the data dir and says what to do,
/// because an MCP client only shows "Connection closed" and hides stderr.
fn no_access(ledger: &Path, why: &str) -> String {
    let data_dir = ledger.parent().unwrap_or(Path::new("."));
    format!(
        "this user (uid {}) cannot use the data dir {}: {why}. Run flynnos-mcp as the service user \
         that owns the data dir, or connect with the dedicated key (the remote/HTTP endpoint) \
         instead of opening the ledger files directly",
        euid(),
        data_dir.display()
    )
}

/// Check, before any hub is started, that this user can reach the ledger's
/// data dir and its run directory, so a permission problem is a clear refusal
/// naming the data dir and not an unexplained exit (R7: the 12-06 Stage 0
/// bridge "Connection closed").
pub fn preflight(ledger: &Path) -> Result<(), String> {
    let run = run_dir(ledger);
    match std::fs::symlink_metadata(&run) {
        Ok(m) if m.uid() != euid() => Err(no_access(
            ledger,
            &format!("{} belongs to another user", run.display()),
        )),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // the run directory is made on first start: the data dir must be writable
            let dir = ledger.parent().unwrap_or(Path::new("."));
            let c = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes())
                .map_err(|e| e.to_string())?;
            // SAFETY: `c` is a valid NUL-terminated path for the call.
            let ok = unsafe { libc::access(c.as_ptr(), libc::W_OK | libc::X_OK) } == 0;
            if ok {
                Ok(())
            } else {
                Err(no_access(
                    ledger,
                    &format!(
                        "cannot create {} ({})",
                        run.display(),
                        io::Error::last_os_error()
                    ),
                ))
            }
        }
        Err(e) => Err(no_access(ledger, &format!("{}: {e}", run.display()))),
    }
}

/// Create the run directory (mode 0700) or check an existing one: a real
/// directory (not a link), owned by this user, with no group or other access.
/// An existing directory with looser bits is tightened, since only its owner
/// can get here.
pub fn ensure_run_dir(dir: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            use std::os::unix::fs::DirBuilderExt;
            match std::fs::DirBuilder::new().mode(0o700).create(dir) {
                Ok(()) => {}
                // another process made it first: check it as below
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(e) => return Err(e),
        Ok(_) => {}
    }
    let m = std::fs::symlink_metadata(dir)?;
    if !m.file_type().is_dir() {
        return Err(io::Error::other(format!(
            "{} is not a directory",
            dir.display()
        )));
    }
    if m.uid() != euid() {
        return Err(io::Error::other(format!(
            "{} belongs to another user",
            dir.display()
        )));
    }
    if m.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// The client's check of a run directory it did not make: it must already be
/// private to this user, or the socket in it could be someone else's.
fn check_run_dir(dir: &Path) -> io::Result<()> {
    let m = std::fs::symlink_metadata(dir)?;
    if !m.file_type().is_dir() || m.uid() != euid() || m.mode() & 0o077 != 0 {
        return Err(io::Error::other(format!(
            "{} must be a directory owned by this user with mode 0700",
            dir.display()
        )));
    }
    Ok(())
}

fn path_fits(sock: &Path) -> io::Result<()> {
    let n = sock.as_os_str().len();
    if n > MAX_SOCKET_PATH {
        return Err(io::Error::other(format!(
            "the socket path {} is {n} bytes; the OS allows {MAX_SOCKET_PATH}. Use a shorter --data path",
            sock.display()
        )));
    }
    Ok(())
}

/// Bind the hub socket for `ledger`. The caller must hold the ledger's lock:
/// then no other hub can be serving, so a socket file left by a crash is
/// removed. The socket is mode 0600 in a 0700 directory.
pub fn bind(ledger: &Path) -> io::Result<UnixListener> {
    let dir = run_dir(ledger);
    ensure_run_dir(&dir)?;
    let sock = socket_path(ledger);
    path_fits(&sock)?;
    match std::fs::remove_file(&sock) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let l = UnixListener::bind(&sock)?;
    std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600))?;
    Ok(l)
}

/// Remove the socket at exit, so the next client starts a hub at once
/// instead of first meeting a dead socket.
pub fn unbind(ledger: &Path) {
    let _ = std::fs::remove_file(socket_path(ledger));
}

/// Who a client says it is: the hello line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    pub agent: Option<String>,
    /// The owner as a person (`--human flynn`). Then `agent` is the reserved
    /// human name. Self-asserted like the agent name, over a socket only the
    /// service's own user can open, and never an owner.
    pub human: bool,
    pub session: String,
    pub read_only: bool,
    pub time_zone: HomeZone,
    /// How the client was reached: `ssh` when its environment has
    /// `SSH_CONNECTION`, else `local`. A hello without it means `local`, and
    /// so does any value but `ssh` (a socket client cannot claim `remote` or
    /// `http`).
    pub door: Door,
    /// The SSH key the client signed in with (`SSH_USER_AUTH`, Stage 6):
    /// `SHA256:…`. Read only on the SSH door; anything not shaped like a
    /// fingerprint is dropped.
    pub key_fp: Option<String>,
    /// A narrow door's allowlist (`--allow-tools`, `--allow-ops`): only
    /// these tools and plan/apply ops for this connection.
    pub allow: Option<allow::AllowSpec>,
}

/// The door of this process: `ssh` when `SSH_CONNECTION` is set and not empty.
pub fn door_from_env() -> Door {
    match std::env::var_os("SSH_CONNECTION") {
        Some(v) if !v.is_empty() => Door::Ssh,
        _ => Door::Local,
    }
}

impl Hello {
    pub fn to_line(&self) -> String {
        let mut s = json!({
            "flynnos_hub": HELLO_VERSION,
            "agent": self.agent,
            "human": self.human,
            "session": self.session,
            "read_only": self.read_only,
            "time_zone": self.time_zone.name(),
            "door": self.door.as_str(),
            "key_fp": self.key_fp,
            "allow": self.allow.as_ref().map(allow::AllowSpec::to_json),
        })
        .to_string();
        s.push('\n');
        s
    }

    /// Parse and check a hello line. Only these fields are read; anything
    /// else in the line is ignored, so nothing in it can raise a role.
    pub fn parse(line: &str) -> Result<Hello, String> {
        let v: Value = serde_json::from_str(line).map_err(|_| "the hello is not JSON")?;
        if v.get("flynnos_hub").and_then(Value::as_u64) != Some(HELLO_VERSION) {
            return Err(format!("this hub speaks hello version {HELLO_VERSION}"));
        }
        let human = match v.get("human") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("human must be true or false".into()),
        };
        let agent = match v.get("agent") {
            None | Some(Value::Null) if human => {
                return Err("human needs the agent name flynn".into());
            }
            None | Some(Value::Null) => None,
            Some(Value::String(a)) if human && a == crate::cli::HUMAN_NAME => Some(a.clone()),
            Some(Value::String(_)) if human => {
                return Err("human needs the agent name flynn".into());
            }
            Some(Value::String(a)) if crate::cli::ok_local_agent(a) => Some(a.clone()),
            Some(_) => {
                return Err(
                    "agent must be 1-48 characters of letters, digits, . _ - and not start with remote-"
                        .into(),
                );
            }
        };
        let session = match v.get("session").and_then(Value::as_str) {
            Some(s) if ok_name(s) => s.to_owned(),
            _ => return Err("session must be 1-48 characters of letters, digits, . _ -".into()),
        };
        let read_only = match v.get("read_only") {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("read_only must be true or false".into()),
        };
        let time_zone = match v.get("time_zone").and_then(Value::as_str) {
            None => HomeZone::default(),
            Some(z) => HomeZone::parse(z).map_err(|e| format!("time_zone: {e}"))?,
        };
        let door = match v.get("door").and_then(Value::as_str) {
            Some("ssh") => Door::Ssh,
            _ => Door::Local,
        };
        let key_fp = match door {
            Door::Ssh => v
                .get("key_fp")
                .and_then(Value::as_str)
                .filter(|f| crate::keyid::valid_fp(f))
                .map(str::to_string),
            _ => None,
        };
        let allow = match v.get("allow") {
            None | Some(Value::Null) => None,
            Some(a) => Some(allow::AllowSpec::from_json(a)?),
        };
        Ok(Hello {
            agent,
            human,
            session,
            read_only,
            time_zone,
            door,
            key_fp,
            allow,
        })
    }

    /// The per-client configuration: the client's identity, its read-only
    /// flag (or the hub's, when the hub is read-only), and its zone.
    pub fn config(&self, hub_read_only: bool) -> Config {
        Config {
            read_only: hub_read_only || self.read_only,
            human: self.human,
            default_actor: self.agent.as_ref().map(|a| Actor {
                agent: a.clone(),
                session: self.session.clone(),
            }),
            time_zone: self.time_zone.clone(),
        }
    }
}

/// Read one line of at most `MAX_HELLO` bytes, a byte at a time, so nothing
/// after the line is consumed before rmcp takes the stream.
async fn read_hello_line(s: &mut UnixStream) -> io::Result<String> {
    let mut buf = Vec::new();
    loop {
        let mut b = [0u8; 1];
        if s.read(&mut b).await? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if b[0] == b'\n' {
            break;
        }
        buf.push(b[0]);
        if buf.len() > MAX_HELLO {
            return Err(io::Error::other("hello too long"));
        }
    }
    String::from_utf8(buf).map_err(|_| io::Error::other("hello is not UTF-8"))
}

async fn send_line<W: AsyncWrite + Unpin>(w: &mut W, v: Value) -> io::Result<()> {
    let mut s = v.to_string();
    s.push('\n');
    w.write_all(s.as_bytes()).await?;
    w.flush().await
}

/// How a hub runs.
#[derive(Debug, Clone)]
pub struct HubOptions {
    /// Exit after this long with no client connected (`None`: never; GRID).
    pub idle: Option<Duration>,
    /// Every client is read-only.
    pub read_only: bool,
}

/// Serve clients on `listener` until `stop` is cancelled or, with
/// `opts.idle`, until no client has been connected for that long. Clients
/// that connect before `core` is ready (the kernel still replaying the
/// ledger) wait for it. Returns why it stopped.
pub async fn serve<S>(
    listener: UnixListener,
    core: tokio::sync::watch::Receiver<Option<Arc<Core<S>>>>,
    opts: HubOptions,
    stop: CancellationToken,
) -> &'static str
where
    S: disc::Store + Send + Sync + 'static,
    S::Error: std::fmt::Debug,
{
    let me = euid();
    let active = Arc::new(AtomicUsize::new(0));
    let mut last_busy = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    loop {
        tokio::select! {
            _ = stop.cancelled() => return "stopped",
            _ = tick.tick() => {
                if active.load(Ordering::SeqCst) > 0 {
                    last_busy = Instant::now();
                } else if let Some(idle) = opts.idle
                    && last_busy.elapsed() >= idle
                {
                    return "idle";
                }
            }
            acc = listener.accept() => {
                let Ok((stream, _)) = acc else {
                    // out of descriptors and the like: do not spin
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                };
                // Only this user: the directory is 0700 and the socket 0600
                // already, and the kernel tells us who is on the other end.
                match stream.peer_cred() {
                    Ok(c) if c.uid() == me => {}
                    _ => continue,
                }
                active.fetch_add(1, Ordering::SeqCst);
                last_busy = Instant::now();
                let done = Arc::clone(&active);
                let core = core.clone();
                let opts = opts.clone();
                let stop = stop.clone();
                tokio::spawn(async move {
                    let _ = client(stream, core, &opts, stop).await;
                    done.fetch_sub(1, Ordering::SeqCst);
                });
            }
        }
    }
}

/// One client: hello, then MCP until either side goes away.
async fn client<S>(
    mut stream: UnixStream,
    mut core: tokio::sync::watch::Receiver<Option<Arc<Core<S>>>>,
    opts: &HubOptions,
    stop: CancellationToken,
) -> io::Result<()>
where
    S: disc::Store + Send + Sync + 'static,
    S::Error: std::fmt::Debug,
{
    let line = tokio::time::timeout(HELLO_TIMEOUT, read_hello_line(&mut stream))
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    let hello = match Hello::parse(&line) {
        Ok(h) => h,
        Err(e) => {
            return send_line(&mut stream, json!({"ok": false, "error": e})).await;
        }
    };
    // Wait for the kernel (it may still be replaying the ledger).
    let base = loop {
        if let Some(c) = core.borrow_and_update().clone() {
            break c;
        }
        tokio::select! {
            _ = stop.cancelled() => return Ok(()),
            ch = core.changed() => if ch.is_err() { return Ok(()) },
        }
    };
    // Stage 6: on the SSH door the key decides who the client is
    // ([sextant].ssh_keys and ssh_identity).
    let mut hello = hello;
    let mut key = None;
    if hello.door == Door::Ssh {
        match base.brief_cfg.keys.decide(
            hello.agent.as_deref(),
            hello.key_fp.as_deref(),
            hello.human,
        ) {
            Ok(d) => {
                // quiet until keys are listed: then every unlisted SSH
                // client is worth a line
                if d.check != crate::keyid::KeyCheck::Match
                    && d.check != crate::keyid::KeyCheck::Unchecked
                    && !base.brief_cfg.keys.keys.is_empty()
                {
                    let line = format!(
                        "flynnos-mcp: hub: key check {} for --agent {} (key {})\n",
                        d.check.as_str(),
                        hello.agent.as_deref().unwrap_or("-"),
                        hello
                            .key_fp
                            .as_deref()
                            .map(crate::keyid::short_fp)
                            .unwrap_or_else(|| "none".into()),
                    );
                    use std::io::Write;
                    let _ = std::io::stderr().lock().write_all(line.as_bytes());
                }
                if !hello.human {
                    // a table name still passes the hello's own rule
                    hello.agent = d.agent.filter(|a| crate::cli::ok_local_agent(a));
                }
                key = Some((hello.key_fp.clone(), d.check));
            }
            Err(e) => {
                return send_line(&mut stream, json!({"ok": false, "error": e})).await;
            }
        }
    }
    let mine = Arc::new(
        base.for_client(hello.config(opts.read_only))
            .with_door(hello.door)
            .with_key(key)
            .with_door_allow(hello.allow.clone()),
    );
    let limits = hello.allow.as_ref().map_or(0, |a| a.limits.0.len());
    send_line(
        &mut stream,
        json!({"ok": true, "pid": std::process::id(), "read_only": mine.cfg.read_only,
               "allow": mine.door_allow.is_some(), "limits": limits}),
    )
    .await?;
    let server = FlynnServer { core: mine };
    let running = server
        .serve_with_ct(stream, stop.child_token())
        .await
        .map_err(io::Error::other)?;
    let _ = running.waiting().await;
    Ok(())
}

/// Close the device line for good: every command still in it is written down
/// as never sent (FT-2016). Only for a service that is shutting down, never
/// for one server of several that ended. Call it before [`drain`].
pub async fn close_line<S: disc::Store>(core: &Core<S>) {
    // it writes the ledger, so not on an async worker
    if let Some(reach) = core.reach.clone() {
        let _ = tokio::task::spawn_blocking(move || reach.line.close()).await;
    }
}

/// Wait (up to `cap`) for the tool calls in flight to finish, so a service
/// that is stopping never exits in the middle of a write. Call it after
/// [`serve`] returned (no new calls start then). Whether all finished.
pub async fn drain<S: disc::Store>(core: &Core<S>, cap: Duration) -> bool {
    let end = Instant::now() + cap;
    // a command the line has picked is counted as a call only once its
    // thread runs, so the line is asked too (FT-2016)
    let sending = || core.reach.as_ref().is_some_and(|r| r.line.busy());
    while core.calls_in_flight.load(Ordering::SeqCst) > 0 || sending() {
        if Instant::now() >= end {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    true
}

/// How long a stopping service waits for calls in flight.
pub const DRAIN_CAP: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------------------
// The client: a stdio MCP server that forwards to the hub.

/// How long a joining client (`--join`) waits for a running service to greet it.
const JOIN_REPLY: Duration = Duration::from_secs(1);

/// How a client finds or starts its hub.
#[derive(Debug, Clone)]
pub struct ClientOptions {
    pub ledger: PathBuf,
    pub hello: Hello,
    /// The program and arguments that start a hub for this ledger; `None`
    /// never starts one (wait for GRID).
    pub start: Option<(PathBuf, Vec<String>)>,
    /// How long to keep trying to reach a hub before giving up.
    pub patience: Duration,
    /// Only join a service that runs (`--join`): the greeting is waited for
    /// at most [`JOIN_REPLY`], and nothing is ever created.
    pub join_only: bool,
    /// `--join-wait`: a service that is away is waited for this long, at the
    /// start and in the middle; `None` is plain `--join` (or no `--join`).
    pub join_wait: Option<Duration>,
}

/// The hub's last words, for a clear error when it would not start.
fn hub_log_tail(ledger: &Path) -> Option<String> {
    let text = std::fs::read_to_string(log_path(ledger)).ok()?;
    let last = text.rsplit(LOG_MARK).next().unwrap_or(&text);
    last.lines()
        .skip(1) // the rest of the marker line
        .filter(|l| !l.trim().is_empty())
        .last()
        .map(|l| l.trim().trim_start_matches("flynnos-mcp: ").to_owned())
}

/// A started hub's exit, reported by the thread that waits for it (so a hub
/// this client started never lingers as a zombie, whenever it exits).
type Started = std::sync::mpsc::Receiver<std::process::ExitStatus>;

/// The line a client writes to the hub log before it starts a hub.
const LOG_MARK: &str = "--- hub start";

/// In the forked hub, before exec: a session of its own (no controlling
/// terminal, and no signal sent to the app's process group reaches it), and
/// every inherited descriptor above stderr marked close-on-exec, so the hub
/// holds none of the app's pipes or files open after the client is gone.
/// (Close-on-exec rather than close: std's own exec-error pipe must stay
/// open until exec.)
fn detach() -> io::Result<()> {
    // SAFETY: setsid, getrlimit and fcntl are async-signal-safe and touch
    // only this process.
    unsafe {
        if libc::setsid() == -1 {
            return Err(io::Error::last_os_error());
        }
        let mut lim = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        let max = if libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) == 0 {
            lim.rlim_cur.min(65_536) as libc::c_int
        } else {
            1024
        };
        for fd in 3..max {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags != -1 && flags & libc::FD_CLOEXEC == 0 {
                libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
    }
    Ok(())
}

fn start_hub(opts: &ClientOptions) -> io::Result<Option<Started>> {
    use std::os::unix::process::CommandExt;
    let Some((prog, args)) = &opts.start else {
        return Ok(None);
    };
    ensure_run_dir(&run_dir(&opts.ledger))?;
    let log_file = log_path(&opts.ledger);
    // keep the log small: it only needs the last start's words
    if std::fs::metadata(&log_file).is_ok_and(|m| m.len() > 256 * 1024) {
        let _ = std::fs::remove_file(&log_file);
    }
    let mut log = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&log_file)?
    };
    // a boundary, so an error is read from this start and not an old one
    {
        use std::io::Write;
        // one write: starts race, and the log is shared (O_APPEND)
        let line = format!("{LOG_MARK} by client pid {}\n", std::process::id());
        log.write_all(line.as_bytes())?;
    }
    let mut cmd = std::process::Command::new(prog);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(log)
        // nothing of this client's directory is held open
        .current_dir("/");
    // The hub is configured by its arguments only: none of this client's
    // FLYNNOS_* settings (read-only, agent, session, zone) may leak into the
    // one service every client shares.
    for (k, _) in std::env::vars_os() {
        // That includes the Portal origin (FT-477): the cockpit's links come
        // from `[sextant].portal_origin` in brief.json, never this env.
        if k.to_string_lossy().starts_with("FLYNNOS_") {
            cmd.env_remove(k);
        }
    }
    // SAFETY: the closure runs in the forked child before exec and calls
    // only async-signal-safe functions (setsid, getrlimit, fcntl).
    unsafe {
        cmd.pre_exec(detach);
    }
    let child = cmd.spawn()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut child = child;
        if let Ok(st) = child.wait() {
            let _ = tx.send(st);
        }
    });
    Ok(Some(rx))
}

/// A connected, greeted hub.
pub struct Connected {
    pub stream: UnixStream,
    pub hub_pid: u64,
    read_only: bool,
}

/// The "connected" line on stderr, unless [`quiet`].
fn say_connected(c: &Connected) {
    if !QUIET.load(Ordering::Relaxed) {
        eprintln!(
            "flynnos-mcp: connected to the ledger service (pid {}, read_only={})",
            c.hub_pid, c.read_only
        );
    }
}

/// Connect to the ledger's hub, starting one if none answers, until
/// `opts.patience` runs out. Errors are final and meant for people.
pub async fn connect(opts: &ClientOptions) -> Result<Connected, String> {
    let sock = socket_path(&opts.ledger);
    path_fits(&sock).map_err(|e| e.to_string())?;
    let mut deadline = Instant::now() + opts.patience;
    let mut child: Option<Started> = None;
    // a hub said flynnosd serves this data dir: wait for its socket
    let mut for_flynnosd = false;
    let mut last_start: Option<Instant> = None;
    // Since when a started hub has found the ledger held with nobody
    // answering. A hub on its way up binds its socket at once, so a lock
    // held for long with no answer belongs to a process that does not share
    // the ledger (or GRID still starting).
    let mut busy: Option<Instant> = None;
    let mut busy_why: Option<String> = None;
    loop {
        // A hub this client started that has already exited: busy means
        // another process holds the lock; a stop or an idle exit is a reason
        // to try again; anything else is final.
        let exited = match child.as_ref().map(|c| c.try_recv()) {
            Some(Ok(st)) => Some(Some(st)),
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => Some(None),
            _ => None,
        };
        if let Some(st) = exited {
            child = None;
            match st.and_then(|st| st.code()) {
                Some(EXIT_BUSY) => {
                    busy.get_or_insert_with(Instant::now);
                    // read now: this hub's words are complete, and a later
                    // start may have begun a new section of the log
                    busy_why = hub_log_tail(&opts.ledger).or(busy_why);
                }
                Some(EXIT_FLYNNOSD) => {
                    if !for_flynnosd {
                        for_flynnosd = true;
                        deadline = deadline.max(Instant::now() + FLYNNOSD_PATIENCE);
                    }
                }
                None | Some(0) => {}
                Some(code) => {
                    let why = hub_log_tail(&opts.ledger).unwrap_or_else(|| format!("exit {code}"));
                    return Err(format!("the ledger service did not start: {why}"));
                }
            }
        }
        let reply = if opts.join_only {
            JOIN_REPLY
        } else {
            REPLY_TIMEOUT
        };
        match try_connect(&sock, &opts.hello, reply).await? {
            Attempt::Ready(c) => {
                say_connected(&c);
                return Ok(c);
            }
            // a hub was there and went away: progress, not a stuck lock
            Attempt::Lost => busy = None,
            Attempt::Nobody => {
                // after a busy exit, start again at most once a second
                let every = if for_flynnosd {
                    FLYNNOSD_RESPAWN
                } else {
                    RESPAWN
                };
                let due = (busy.is_none() && !for_flynnosd)
                    || last_start.is_none_or(|t| t.elapsed() >= every);
                if child.is_none() && due && Instant::now() < deadline {
                    child = start_hub(opts)
                        .map_err(|e| format!("cannot start the ledger service: {e}"))?;
                    last_start = Some(Instant::now());
                }
            }
        }
        let held = busy.is_some_and(|t| t.elapsed() >= busy_patience());
        if Instant::now() >= deadline && for_flynnosd {
            return Err(format!(
                "flynnosd did not answer on {} (it serves this data dir); check `systemctl status flynnosd`",
                sock.display()
            ));
        }
        if held || Instant::now() >= deadline {
            let base = format!("no ledger service answered on {}", sock.display());
            let said = if busy.is_some() {
                busy_why.clone()
            } else {
                hub_log_tail(&opts.ledger)
            }
            .map(|w| format!(" (the service said: {w})"))
            .unwrap_or_default();
            return Err(if busy.is_some() {
                format!(
                    "{base}; the ledger is locked by a process that does not share it (another flynnos-mcp with --http, an older flynnos-mcp, or a flynnosd without the MCP socket){said}; stop it and try again"
                )
            } else {
                format!("{base}{said}")
            });
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// What the credential check of a hub's socket says.
#[derive(Debug, PartialEq, Eq)]
enum PeerCheck {
    Mine,
    /// The lookup failed: the peer is already gone, not a foreign user.
    Gone,
    Stranger,
}

fn peer_check(uid: io::Result<u32>, me: u32) -> PeerCheck {
    match uid {
        Ok(u) if u == me => PeerCheck::Mine,
        Ok(_) => PeerCheck::Stranger,
        Err(_) => PeerCheck::Gone,
    }
}

/// One attempt to reach a hub.
enum Attempt {
    Ready(Connected),
    /// No socket, or a dead one left by a crash.
    Nobody,
    /// A hub took the connection and then went away (it is stopping).
    Lost,
}

async fn try_connect(sock: &Path, hello: &Hello, reply: Duration) -> Result<Attempt, String> {
    let dir = sock.parent().unwrap_or(Path::new("."));
    match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Attempt::Nobody),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
        Ok(_) => check_run_dir(dir).map_err(|e| e.to_string())?,
    }
    let mut stream = match UnixStream::connect(sock).await {
        Ok(s) => s,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(Attempt::Nobody);
        }
        // A hub that is dying, or a socket being replaced, can reset or
        // abort a connect (seen on Linux when the owner was killed): that is
        // a hub going away, not a final error. Try again until patience ends.
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::BrokenPipe
                    | io::ErrorKind::Interrupted
                    | io::ErrorKind::WouldBlock
                    | io::ErrorKind::TimedOut
            ) =>
        {
            return Ok(Attempt::Lost);
        }
        Err(e) => return Err(format!("cannot connect to {}: {e}", sock.display())),
    };
    match peer_check(stream.peer_cred().map(|c| c.uid()), euid()) {
        PeerCheck::Mine => {}
        // the peer went away between accept and the credential check (a hub
        // killed as we connect): macOS then fails the lookup. A hub going
        // away, not a stranger: try again.
        PeerCheck::Gone => return Ok(Attempt::Lost),
        PeerCheck::Stranger => {
            return Err(format!(
                "{} is served by another user; refusing it",
                sock.display()
            ));
        }
    }
    if stream.write_all(hello.to_line().as_bytes()).await.is_err() {
        return Ok(Attempt::Lost);
    }
    // The hub answers once its kernel is up; replaying a big ledger takes a
    // while, but not forever.
    let line = match tokio::time::timeout(reply, read_hello_line(&mut stream)).await {
        Ok(Ok(l)) => l,
        Ok(Err(_)) => return Ok(Attempt::Lost),
        Err(_) => {
            return Err(format!(
                "the ledger service on {} did not answer in time ({:?})",
                sock.display(),
                reply
            ));
        }
    };
    let v: Value = serde_json::from_str(&line).map_err(|_| "the hub's answer is not JSON")?;
    if v.get("ok") == Some(&Value::Bool(true)) {
        let hub_pid = v.get("pid").and_then(Value::as_u64).unwrap_or(0);
        let read_only = v.get("read_only") == Some(&Value::Bool(true));
        // a narrow door never runs wide: a hub that does not say it enforces
        // the allowlist (one older than this program) is refused
        if hello.allow.is_some() && v.get("allow") != Some(&Value::Bool(true)) {
            return Err(
                "the ledger service does not enforce this door's --allow-tools (it is older than this program); restart it and try again"
                    .into(),
            );
        }
        // and a limited door never runs unlimited: the hub says how many
        // limits it took (FT-1394); one older than this says nothing
        if let Some(a) = &hello.allow
            && !a.limits.is_empty()
            && v.get("limits").and_then(Value::as_u64) != Some(a.limits.0.len() as u64)
        {
            return Err(
                "the ledger service does not enforce this door's --limit (it is older than this program); restart it and try again"
                    .into(),
            );
        }
        Ok(Attempt::Ready(Connected {
            stream,
            hub_pid,
            read_only,
        }))
    } else {
        let e = v.get("error").and_then(Value::as_str).unwrap_or("refused");
        Err(format!("the ledger service refused this client: {e}"))
    }
}

/// Set by an iPhone Shortcut door (FT-208), whose stderr is shown to Flynn
/// only when something goes wrong: the "connected" line stays off.
static QUIET: AtomicBool = AtomicBool::new(false);

/// Stop the "connected to the ledger service" line on stderr.
pub fn quiet() {
    QUIET.store(true, Ordering::Relaxed);
}

/// The JSON-RPC id of a request (a message with a method and an id).
fn request_id(v: &Value) -> Option<String> {
    v.get("method")?;
    v.get("id").map(Value::to_string)
}

/// The JSON-RPC id of a response (an id and no method).
fn response_id(v: &Value) -> Option<String> {
    if v.get("method").is_some() {
        return None;
    }
    v.get("id").map(Value::to_string)
}

/// How [`lost_call`]'s message begins.
pub const LOST_CALL: &str = "the FlynnOS ledger service restarted while this call was in flight";

/// The error a client gets for a call that was in flight when the hub went
/// away: it may or may not have been applied.
pub fn lost_call(id: &str) -> String {
    rpc_error(
        id,
        &format!(
            "{LOST_CALL}; a write may or may not have been applied, so check with get or find before retrying"
        ),
    )
}

/// One JSON-RPC error line for the request `id`.
fn rpc_error(id: &str, message: &str) -> String {
    let id: Value = serde_json::from_str(id).unwrap_or(Value::Null);
    let mut s = json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": -32603,
            "message": message
        }
    })
    .to_string();
    s.push('\n');
    s
}

/// Forward MCP between stdio and the hub until stdin closes. When the hub
/// goes away the client reconnects (starting a new hub if needed), replays
/// the `initialize` handshake the app already did, and answers every call
/// that was in flight with [`lost_call`].
pub async fn proxy(opts: ClientOptions) -> Result<(), String> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    proxy_io(opts, BufReader::new(stdin).lines(), &mut stdout).await
}

/// [`proxy`] over any line source and sink (tests).
pub async fn proxy_io<R, W>(
    opts: ClientOptions,
    mut input: tokio::io::Lines<R>,
    out: &mut W,
) -> Result<(), String>
where
    R: tokio::io::AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    if let Some(limit) = opts.join_wait {
        return join_wait::proxy(&opts, limit, input, out).await;
    }
    let mut init: Option<(String, String)> = None; // (line, id)
    let mut initialized: Option<String> = None;
    let mut pending: HashSet<String> = HashSet::new();
    let mut first = true;
    loop {
        let conn = connect(&opts).await?;
        let (rd, mut wr) = conn.stream.into_split();
        let mut hub_lines = BufReader::new(rd).lines();
        if !first {
            eprintln!(
                "flynnos-mcp: reconnected to the ledger service (pid {})",
                conn.hub_pid
            );
            if let Some((line, id)) = &init
                && replay(&mut wr, &mut hub_lines, line, id, initialized.as_deref())
                    .await
                    .is_err()
            {
                continue;
            }
            for id in pending.drain() {
                out.write_all(lost_call(&id).as_bytes())
                    .await
                    .map_err(|e| e.to_string())?;
            }
            out.flush().await.map_err(|e| e.to_string())?;
        }
        first = false;
        loop {
            tokio::select! {
                l = input.next_line() => {
                    let Ok(Some(mut l)) = l else {
                        // the app closed stdin: done
                        let _ = wr.shutdown().await;
                        return Ok(());
                    };
                    if let Ok(v) = serde_json::from_str::<Value>(&l) {
                        if let Some(id) = request_id(&v) {
                            if v.get("method").and_then(Value::as_str) == Some("initialize") {
                                init = Some((l.clone(), id.clone()));
                            }
                            pending.insert(id);
                        } else if v.get("method").and_then(Value::as_str)
                            == Some("notifications/initialized")
                        {
                            initialized = Some(l.clone());
                        }
                    }
                    l.push('\n');
                    if wr.write_all(l.as_bytes()).await.is_err() {
                        break; // reconnect; the call is pending and is answered then
                    }
                }
                l = hub_lines.next_line() => {
                    let Ok(Some(mut l)) = l else { break };
                    if let Ok(v) = serde_json::from_str::<Value>(&l)
                        && let Some(id) = response_id(&v)
                    {
                        pending.remove(&id);
                    }
                    l.push('\n');
                    out.write_all(l.as_bytes()).await.map_err(|e| e.to_string())?;
                    out.flush().await.map_err(|e| e.to_string())?;
                }
            }
        }
        eprintln!("flynnos-mcp: the ledger service went away; reconnecting");
    }
}

/// Replay the app's `initialize` (and `initialized`) on a new hub. The hub's
/// answer is returned, not sent on: the app already has one.
async fn replay<R, W>(
    wr: &mut W,
    hub: &mut tokio::io::Lines<R>,
    init: &str,
    id: &str,
    initialized: Option<&str>,
) -> io::Result<Value>
where
    R: tokio::io::AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    wr.write_all(format!("{init}\n").as_bytes()).await?;
    let answer = loop {
        let Some(l) = hub.next_line().await? else {
            return Err(io::ErrorKind::UnexpectedEof.into());
        };
        if let Ok(v) = serde_json::from_str::<Value>(&l)
            && response_id(&v).as_deref() == Some(id)
        {
            break v;
        }
    };
    if let Some(n) = initialized {
        wr.write_all(format!("{n}\n").as_bytes()).await?;
    }
    wr.flush().await?;
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_append_to_the_full_file_name() {
        assert_eq!(
            run_dir(Path::new("d/disc.seg")),
            Path::new("d/disc.seg.mcp")
        );
        assert_eq!(socket_path(Path::new("x")), Path::new("x.mcp/sock"));
        assert_eq!(log_path(Path::new("x")), Path::new("x.mcp/hub.log"));
        assert_eq!(run_dir_name("disc.seg"), "disc.seg.mcp");
    }

    #[test]
    fn hello_round_trips_and_ignores_extra_fields() {
        let h = Hello {
            agent: Some("claude".into()),
            human: false,
            session: "s1".into(),
            read_only: true,
            time_zone: HomeZone::parse("Europe/Berlin").unwrap(),
            door: Door::Ssh,
            key_fp: Some("SHA256:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0".into()),
            allow: None,
        };
        assert_eq!(Hello::parse(h.to_line().trim_end()).unwrap(), h);
        // a narrow door's list travels too, and is checked again
        let narrow = Hello {
            allow: Some(allow::AllowSpec::parse("get,comment,plan,apply", Some("link")).unwrap()),
            ..h.clone()
        };
        assert_eq!(Hello::parse(narrow.to_line().trim_end()).unwrap(), narrow);
        let bad =
            r#"{"flynnos_hub":1,"agent":"a","session":"s","allow":{"tools":["plan"],"ops":[]}}"#;
        assert!(Hello::parse(bad).unwrap_err().contains("allow"));
        let bad =
            r#"{"flynnos_hub":1,"agent":"a","session":"s","allow":{"tools":["sudo"],"ops":[]}}"#;
        assert!(Hello::parse(bad).is_err());
        // a key is read only on the SSH door, and only a fingerprint's shape
        let local = r#"{"flynnos_hub":1,"agent":"a","session":"s","key_fp":"SHA256:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0"}"#;
        assert_eq!(Hello::parse(local).unwrap().key_fp, None);
        let junk = r#"{"flynnos_hub":1,"agent":"a","session":"s","door":"ssh","key_fp":"ssh-ed25519 AAAA"}"#;
        assert_eq!(Hello::parse(junk).unwrap().key_fp, None);
        // without a door the client is local; a socket cannot claim remote
        let l = r#"{"flynnos_hub":1,"agent":"a","session":"s"}"#;
        assert_eq!(Hello::parse(l).unwrap().door, Door::Local);
        let l = r#"{"flynnos_hub":1,"agent":"a","session":"s","door":"remote"}"#;
        assert_eq!(Hello::parse(l).unwrap().door, Door::Local);
        let l = r#"{"flynnos_hub":1,"agent":"a","session":"s","door":"ssh"}"#;
        assert_eq!(Hello::parse(l).unwrap().door, Door::Ssh);
        // a field asking for more is never read
        let l = r#"{"flynnos_hub":1,"agent":"a","session":"s","role":"owner","channel":"cli"}"#;
        let p = Hello::parse(l).unwrap();
        assert_eq!(p.agent.as_deref(), Some("a"));
        assert!(!p.read_only);
        assert_eq!(p.time_zone.name(), HomeZone::default().name());
    }

    #[test]
    fn bad_hellos_are_refused() {
        for (l, want) in [
            ("nope", "not JSON"),
            (r#"{"agent":"a","session":"s"}"#, "hello version"),
            (r#"{"flynnos_hub":2,"session":"s"}"#, "hello version"),
            (r#"{"flynnos_hub":1,"agent":"a b","session":"s"}"#, "agent"),
            (r#"{"flynnos_hub":1,"agent":5,"session":"s"}"#, "agent"),
            (r#"{"flynnos_hub":1,"session":""}"#, "session"),
            (r#"{"flynnos_hub":1}"#, "session"),
            (
                r#"{"flynnos_hub":1,"session":"s","read_only":"yes"}"#,
                "read_only",
            ),
            (
                r#"{"flynnos_hub":1,"session":"s","time_zone":"Mars/Olympus"}"#,
                "time_zone",
            ),
        ] {
            let e = Hello::parse(l).unwrap_err();
            assert!(e.contains(want), "{l}: {e}");
        }
    }

    #[test]
    fn config_is_per_client_and_the_hub_can_force_read_only() {
        let h = Hello::parse(r#"{"flynnos_hub":1,"agent":"a","session":"s"}"#).unwrap();
        let c = h.config(false);
        assert!(!c.read_only);
        let a = c.default_actor.unwrap();
        assert_eq!((a.agent.as_str(), a.session.as_str()), ("a", "s"));
        assert!(h.config(true).read_only);
        let anon = Hello::parse(r#"{"flynnos_hub":1,"session":"s"}"#).unwrap();
        assert!(anon.config(false).default_actor.is_none());
    }

    #[test]
    fn the_human_hello_needs_the_reserved_name_and_the_name_needs_the_hello() {
        let ok = Hello::parse(r#"{"flynnos_hub":1,"agent":"flynn","human":true,"session":"s"}"#)
            .unwrap();
        assert!(ok.human);
        let c = ok.config(false);
        assert!(c.human && c.default_actor.unwrap().agent == "flynn");
        assert_eq!(Hello::parse(ok.to_line().trim_end()).unwrap(), ok);
        // a plain client cannot use the name, in any case
        for a in ["flynn", "Flynn", "FLYNN"] {
            let l = format!(r#"{{"flynnos_hub":1,"agent":"{a}","session":"s"}}"#);
            assert!(Hello::parse(&l).is_err(), "{a}");
        }
        // and a human hello is for that name only
        for l in [
            r#"{"flynnos_hub":1,"agent":"bob","human":true,"session":"s"}"#,
            r#"{"flynnos_hub":1,"human":true,"session":"s"}"#,
            r#"{"flynnos_hub":1,"agent":"flynn","human":"yes","session":"s"}"#,
        ] {
            assert!(Hello::parse(l).is_err(), "{l}");
        }
        // the hub's own default config is never human
        assert!(
            !Hello::parse(r#"{"flynnos_hub":1,"session":"s"}"#)
                .unwrap()
                .config(false)
                .human
        );
    }

    #[test]
    fn a_failed_credential_lookup_is_a_hub_going_away_not_a_stranger() {
        assert_eq!(peer_check(Ok(7), 7), PeerCheck::Mine);
        assert_eq!(peer_check(Ok(8), 7), PeerCheck::Stranger);
        let gone = io::Error::from(io::ErrorKind::NotConnected);
        assert_eq!(peer_check(Err(gone), 7), PeerCheck::Gone);
    }

    #[test]
    fn ids_of_requests_and_responses() {
        let req = json!({"jsonrpc":"2.0","id":7,"method":"tools/call"});
        let note = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        let resp = json!({"jsonrpc":"2.0","id":"x","result":{}});
        assert_eq!(request_id(&req).as_deref(), Some("7"));
        assert_eq!(request_id(&note), None);
        assert_eq!(response_id(&req), None);
        assert_eq!(response_id(&resp).as_deref(), Some("\"x\""));
        let lost: Value = serde_json::from_str(&lost_call("\"x\"")).unwrap();
        assert_eq!(lost["id"], json!("x"));
        assert_eq!(lost["error"]["code"], json!(-32603));
    }

    #[test]
    fn long_socket_paths_are_refused_clearly() {
        let long = PathBuf::from(format!("/{}", "a".repeat(120)));
        let e = path_fits(&socket_path(&long)).unwrap_err().to_string();
        assert!(e.contains("shorter --data path"), "{e}");
        assert!(path_fits(Path::new("/tmp/x.mcp/sock")).is_ok());
    }

    #[test]
    fn run_dir_is_made_private_and_a_file_is_refused() {
        let base = std::env::temp_dir().join(format!("fm-rd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let d = base.join("l.mcp");
        ensure_run_dir(&d).unwrap();
        assert_eq!(std::fs::metadata(&d).unwrap().mode() & 0o777, 0o700);
        check_run_dir(&d).unwrap();
        // loosened by someone: tightened again by the hub, refused by a client
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(check_run_dir(&d).is_err());
        ensure_run_dir(&d).unwrap();
        assert_eq!(std::fs::metadata(&d).unwrap().mode() & 0o777, 0o700);
        let f = base.join("f.mcp");
        std::fs::write(&f, b"").unwrap();
        assert!(ensure_run_dir(&f).is_err());
        assert!(check_run_dir(&f).is_err());
        std::fs::remove_dir_all(&base).unwrap();
    }
}

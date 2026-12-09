//! The preview service (`flynnos-previewd`, #223): the only place previews
//! are made on a box. On ARCADE it runs as its own transient user
//! (systemd `DynamicUser=yes`) with no network, a read-only system, no home
//! and a private /tmp, started by a socket unit; flynnosd and the viewer talk
//! to it through [`crate::client`]. Each request is one connection: the blob
//! arrives as a descriptor ([`crate::wire`]) and goes, as stdin, to a fresh
//! jailed `flynnos-preview` worker ([`crate::Worker`]); the answer is
//! validated before it is sent back. The service keeps no state and no
//! cache: the caller owns the cache.

use crate::{Worker, wire};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// How the service runs.
#[derive(Debug, Clone)]
pub struct Config {
    pub worker: Worker,
    /// What identifies the worker's pdfium build ([`check_pdfium`]).
    pub pdfium_id: Option<String>,
    /// Connections served at once; more are answered "busy" at once (the
    /// worker gate inside limits the jobs themselves).
    pub max_connections: usize,
}

/// The libpdfium builds a preview service may load: bblanchon/pdfium-binaries
/// `chromium/8193`, `lib/libpdfium.so` of the linux-arm64 (ARCADE) and
/// linux-x64 archives. The arm64 one is also `PDFIUM_SHA256` in
/// flynnos-platform (checked by `flynnosd install`).
pub const PDFIUM_PINNED_SHA256: &[&str] = &[
    "4ced453aed02683e722630a75d1d71d8cf41da509b6bfbf4c328526132016e74",
    "1142a56ba73b59095b561a3e77748a7be9bf07fdf4b33cc1038b58e2f0c30120",
];

/// Check `lib` before the service hands it to workers, and give its id
/// (`pdfium-sha256:<first 16 hex>`). The file is opened once, without
/// following a link, and checked through that descriptor: a regular file,
/// not group- or other-writable, owned by root (or by this service's own
/// user, as in tests), in a directory with the same owner rule, and its full
/// SHA-256 one of [`PDFIUM_PINNED_SHA256`].
#[allow(unsafe_code)]
pub fn check_pdfium(lib: &Path) -> Result<String, String> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    // SAFETY: geteuid has no arguments and cannot fail.
    let me = unsafe { libc::geteuid() };
    let owner_ok = |uid: u32, mode: u32| (uid == 0 || uid == me) && mode & 0o022 == 0;
    let dir = lib.parent().ok_or("no directory")?;
    let dm = std::fs::symlink_metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if !dm.is_dir() || !owner_ok(dm.uid(), dm.mode()) {
        return Err(format!(
            "{} must be a directory owned by root and not group/other writable",
            dir.display()
        ));
    }
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(lib)
        .map_err(|e| format!("{}: {e} (a link is refused)", lib.display()))?;
    let m = f.metadata().map_err(|e| e.to_string())?;
    if !m.is_file() {
        return Err("not a regular file".into());
    }
    if !owner_ok(m.uid(), m.mode()) {
        return Err("must be owned by root and not group/other writable".into());
    }
    let mut b = Vec::new();
    f.read_to_end(&mut b).map_err(|e| e.to_string())?;
    let hex = flynnos_blobs::BlobId::of(&b).hex();
    if !PDFIUM_PINNED_SHA256.contains(&hex.as_str()) {
        return Err(format!("sha256 {hex} is not a pinned libpdfium build"));
    }
    Ok(format!("pdfium-sha256:{}", &hex[..16]))
}

/// The listening socket: the one systemd passed (socket activation,
/// `LISTEN_FDS`), else a new one bound at `path` (mode 0660).
#[allow(unsafe_code)]
pub fn listener(path: Option<&Path>) -> std::io::Result<UnixListener> {
    let activated = std::env::var("LISTEN_PID")
        .ok()
        .and_then(|p| p.parse::<u32>().ok())
        == Some(std::process::id())
        && std::env::var("LISTEN_FDS")
            .ok()
            .and_then(|n| n.parse::<u32>().ok())
            >= Some(1);
    if activated {
        use std::os::fd::FromRawFd;
        // SAFETY: systemd hands over fd 3 as the listening socket when
        // LISTEN_PID is this process; nothing else in the service owns it.
        // Close-on-exec so no worker inherits it.
        unsafe {
            let fl = libc::fcntl(3, libc::F_GETFD);
            if fl >= 0 {
                libc::fcntl(3, libc::F_SETFD, fl | libc::FD_CLOEXEC);
            }
            return Ok(UnixListener::from_raw_fd(3));
        }
    }
    let p = path.ok_or_else(|| {
        std::io::Error::other("no socket: not socket-activated and no --socket PATH")
    })?;
    let _ = std::fs::remove_file(p);
    let l = UnixListener::bind(p)?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o660))?;
    Ok(l)
}

/// Serve forever (each connection on its own thread).
pub fn serve(l: UnixListener, cfg: Arc<Config>) -> std::io::Result<()> {
    let busy = Arc::new(AtomicUsize::new(0));
    for s in l.incoming() {
        let Ok(s) = s else { continue };
        let n = busy.fetch_add(1, Ordering::SeqCst);
        if n >= cfg.max_connections.max(1) {
            busy.fetch_sub(1, Ordering::SeqCst);
            answer(&s, &busy_answer());
            continue;
        }
        let (cfg, b2) = (cfg.clone(), busy.clone());
        let s2 = match s.try_clone() {
            Ok(x) => x,
            Err(_) => {
                busy.fetch_sub(1, Ordering::SeqCst);
                answer(&s, &busy_answer());
                continue;
            }
        };
        let spawned = std::thread::Builder::new()
            .name("preview-conn".into())
            .spawn(move || {
                handle(&s2, &cfg);
                b2.fetch_sub(1, Ordering::SeqCst);
            });
        if spawned.is_err() {
            busy.fetch_sub(1, Ordering::SeqCst);
            answer(&s, &busy_answer());
        }
    }
    Ok(())
}

fn busy_answer() -> Value {
    json!({"v": wire::V, "result": {"kind": "failed", "reason": "the preview service is busy; try again"}})
}

fn answer(s: &UnixStream, v: &Value) {
    let mut line = v.to_string().into_bytes();
    line.push(b'\n');
    let _ = (&*s).write_all(&line);
}

fn refuse(reason: &str) -> Value {
    json!({"v": wire::V, "result": {"kind": "failed", "reason": reason}})
}

/// The longest a client may take to send its request.
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(5);

/// Open for reading only, and a real open file (not `O_PATH`).
#[allow(unsafe_code)]
fn read_only_fd(fd: &std::os::fd::OwnedFd) -> bool {
    use std::os::fd::AsRawFd;
    // SAFETY: F_GETFL on a descriptor this function borrows.
    let fl = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
    if fl < 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    if fl & libc::O_PATH != 0 {
        return false;
    }
    fl & libc::O_ACCMODE == libc::O_RDONLY
}

/// A media type as the blob record has it: `type/subtype`, short, printable.
fn media_ok(m: &str) -> bool {
    !m.is_empty() && m.len() <= 100 && m.contains('/') && m.bytes().all(|b| b.is_ascii_graphic())
}

/// One connection: one request, one answer.
pub fn handle(s: &UnixStream, cfg: &Config) {
    // one deadline for reading the whole request
    let deadline = std::time::Instant::now() + REQUEST_DEADLINE;
    s.set_write_timeout(Some(Duration::from_secs(5))).ok();
    let req = match wire::recv(s, deadline) {
        Ok(x) => x,
        Err(_) => return answer(s, &refuse("bad request")),
    };
    if req.extra_fds {
        return answer(s, &refuse("a request carries one descriptor at most"));
    }
    let (line, fd) = (req.line, req.fd);
    let Ok(req) = serde_json::from_slice::<Value>(&line) else {
        return answer(s, &refuse("the request is not JSON"));
    };
    if req["v"] != wire::V {
        return answer(s, &refuse("unknown wire version"));
    }
    match req["op"].as_str() {
        Some("hello") => answer(
            s,
            &json!({"v": wire::V, "pdfium_id": cfg.pdfium_id,
                "deriver_version": crate::DERIVER_VERSION}),
        ),
        Some(op @ ("preview" | "job")) => {
            let job = if op == "preview" {
                crate::Job::Preview
            } else {
                match crate::Job::from_json(&req["job"]) {
                    Some(j) => j,
                    None => return answer(s, &refuse("unknown or bad job")),
                }
            };
            let media = req["media"].as_str().unwrap_or("");
            if !media_ok(media) {
                return answer(s, &refuse("media is not a media type"));
            }
            let Some(fd) = fd else {
                return answer(
                    s,
                    &refuse("a preview request carries the blob's descriptor"),
                );
            };
            if !read_only_fd(&fd) {
                return answer(s, &refuse("the descriptor must be open read-only"));
            }
            let f = std::fs::File::from(fd);
            if !f.metadata().is_ok_and(|m| m.is_file()) {
                return answer(s, &refuse("the descriptor is not a regular file"));
            }
            let o = cfg.worker.run_job(f, media, &job);
            let mut v = o.to_json();
            v["v"] = json!(wire::V);
            answer(s, &v);
        }
        _ => answer(s, &refuse("unknown op")),
    }
}

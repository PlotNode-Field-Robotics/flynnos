//! FlynnOS preview worker (WP-8b; tickets-spec §6, viewer design F-024).
//!
//! Every decoder runs in a **separate, short-lived, jailed process**
//! (`flynnos-preview`), never in the store, the MCP server or the UI:
//!
//! - the blob is handed over as the worker's stdin (an open, read-only file:
//!   the worker never gets a path), and one JSON answer comes back on
//!   stdout, capped at [`Limits::max_output`];
//! - before it reads a byte, the worker closes every other descriptor and
//!   jails itself ([`jail`]): a seccomp allow list (no open, no socket, no
//!   fork, no exec, no signal to anyone else), landlock where the kernel has
//!   it, rlimits. It fails closed: no allow list, no preview;
//! - the caller ([`Worker::run`]) clears the environment, runs at most
//!   [`Limits::max_concurrent`] workers at once, reads the answer against
//!   the wall-clock deadline, kills the worker's whole process group when it
//!   is done or late, refuses any answer whose jail report falls short, and
//!   checks the answer against what that media type may produce
//!   ([`validate`]): thumbnails must decode and be at most 256 px, text and
//!   listings are capped, names are cleaned, unknown fields are dropped.
//!
//! What it makes: image thumbnails (EXIF dropped; GPS reported, never kept
//! here), zip / tar / tar.gz listings (the caps and refusals of
//! `flynnos_blobs::archive`), and PDF page count, first-page thumbnail and
//! first-pages text through pdfium when a libpdfium is configured (else
//! `deferred`).
//!
//! Final results are cached ([`Cache`]) by (blob hash, media type, deriver
//! version, pdfium id). A worker that could not finish (spawn error,
//! timeout, killed, bad jail) is not cached: it may work next time.

pub mod b64;
pub mod client;
pub mod html;
pub mod jail;
pub mod job;
pub mod pages;
#[cfg(feature = "worker")]
pub mod pdf;
#[cfg(feature = "worker")]
pub mod service;
pub mod validate;
#[cfg(unix)]
pub mod wire;
#[cfg(feature = "worker")]
pub mod worker;

/// A media type no blob ever has (sniffing never returns it): the worker
/// then tries what the jail must stop and reports each attempt. The tests
/// use it to prove the jail holds, with and without landlock, in the worker
/// and through the service.
pub const JAIL_PROBE: &str = "application/x-flynnos-jail-probe";
pub mod viewer;

pub use job::Job;

use serde_json::{Value, json};
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// What a job that found no free worker slot in time answers.
pub const BUSY: &str = "busy: too many previews are being made right now; ask again";

/// The deriver id and version that key the cache.
pub const DERIVER: &str = "flynnos-preview";
/// Version 3: a JPEG thumbnail is turned upright from its EXIF orientation.
pub const DERIVER_VERSION: u32 = 3;
/// The viewer's jobs (pages, text) key their cache entries with this.
pub const VIEW_DERIVER: &str = "flynnos-view";
/// Version 2: HTML escaped to inert Markdown, page numbers checked first.
/// Version 3: a PDF's text has plain newlines (pdfium's CR LF made LF).
/// Version 4: an image page is turned upright from its EXIF orientation.
pub const VIEW_DERIVER_VERSION: u32 = 4;
/// The largest answer a viewer job may send (a page PNG in base64).
pub const VIEW_MAX_OUTPUT: usize = 16 * 1024 * 1024;
/// Wire format version of the worker's answer.
pub const WIRE_VERSION: u64 = 1;

/// Per-job budget, enforced by the caller (timeout, output, concurrency)
/// and by the worker on itself (memory, CPU).
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub jail: jail::Limits,
    /// Wall-clock time before the worker is killed.
    pub timeout: Duration,
    /// Largest answer read back; more is a failure.
    pub max_output: usize,
    /// Workers running at once (each is memory-hungry; 1 on a CM4).
    pub max_concurrent: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            jail: jail::Limits::default(),
            timeout: Duration::from_secs(15),
            max_output: 1024 * 1024,
            max_concurrent: flynnos_blobs::StoreConfig::default().max_concurrent_previews,
        }
    }
}

/// A counting semaphore shared by every clone of a [`Worker`].
#[derive(Debug, Default)]
struct Gate {
    busy: Mutex<usize>,
    cv: Condvar,
}

struct Permit<'a>(&'a Gate);

impl Gate {
    /// A slot, waiting at most until `deadline`; `None` when none came free.
    fn acquire(&self, max: usize, deadline: Instant) -> Option<Permit<'_>> {
        let mut b = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        while *b >= max.max(1) {
            let left = deadline.checked_duration_since(Instant::now())?;
            b = self
                .cv
                .wait_timeout(b, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        *b += 1;
        Some(Permit(self))
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *self.0.busy.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.0.cv.notify_one();
    }
}

/// How to start a worker. Clones share one concurrency gate.
#[derive(Debug, Clone)]
pub struct Worker {
    /// The `flynnos-preview` binary.
    pub exe: PathBuf,
    /// libpdfium (`libpdfium.so`), if this box has one.
    pub pdfium: Option<PathBuf>,
    /// What identifies that pdfium build in the cache key (its version).
    pub pdfium_id: Option<String>,
    pub limits: Limits,
    /// Test hook (debug builds of the worker only): run without landlock,
    /// as on a kernel that has none.
    #[doc(hidden)]
    pub test_no_landlock: bool,
    gate: Arc<Gate>,
}

/// What one job came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The worker answered and the answer passed [`validate`]. `result.kind`
    /// is one of `image`, `image_refused`, `archive`, `archive_refused`,
    /// `pdf`, `pdf_refused`, `deferred`, `none`, `error`; `jail` says which
    /// layers were in force.
    Done { result: Value, jail: Value },
    /// The worker did not answer properly. Not cached.
    Failed { reason: String },
}

impl Outcome {
    pub fn kind(&self) -> &str {
        match self {
            Outcome::Done { result, .. } => result["kind"].as_str().unwrap_or("error"),
            Outcome::Failed { .. } => "failed",
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            Outcome::Done { result, jail } => json!({"result": result, "jail": jail}),
            Outcome::Failed { reason } => json!({"result": {"kind": "failed", "reason": reason}}),
        }
    }

    /// The small, stable form shown on an attachment row (`get`): what it
    /// is and its size. `full` adds the thumbnail (base64 PNG, at most 256
    /// px) and, for archives, the first 20 entry paths. Text is never
    /// included beyond a 300-character excerpt.
    pub fn summary(&self, full: bool) -> Value {
        let r = match self {
            Outcome::Failed { reason } => {
                return json!({"state": "failed", "reason": validate::clean(reason, validate::MAX_REASON)});
            }
            Outcome::Done { result, .. } => result,
        };
        let kind = r["kind"].as_str().unwrap_or("none");
        let mut o = json!({"state": "ready", "kind": kind});
        let mut copy = |k: &str| {
            if !r[k].is_null() {
                o[k] = r[k].clone();
            }
        };
        match kind {
            "image" => {
                for k in ["width", "height", "orig_width", "orig_height"] {
                    copy(k);
                }
            }
            "pdf" => {
                for k in ["pages", "width", "height"] {
                    copy(k);
                }
            }
            "archive" => {
                for k in ["archive", "total_uncompressed"] {
                    copy(k);
                }
            }
            _ => copy("reason"),
        }
        if kind == "archive" {
            let e = r["entries"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            o["entries"] = json!(e.len());
            if full {
                o["first_paths"] = json!(
                    e.iter()
                        .take(20)
                        .map(|x| x["path"].clone())
                        .collect::<Vec<_>>()
                );
            }
        }
        if let Some(t) = r["text"].as_str() {
            o["text_chars"] = json!(t.chars().count());
            o["text_excerpt"] = json!(t.chars().take(300).collect::<String>());
        }
        if full && r["png"].is_string() {
            o["png"] = r["png"].clone();
        }
        o
    }

    /// The PNG thumbnail or page, if the result has one.
    pub fn thumbnail_png(&self) -> Option<Vec<u8>> {
        match self {
            Outcome::Done { result, .. } => b64::decode(result["png"].as_str()?),
            Outcome::Failed { .. } => None,
        }
    }
}

/// How many times a spawn is tried when the executable is momentarily busy.
const SPAWN_TRIES: u32 = 5;
/// The pause between those tries.
const SPAWN_BACKOFF: Duration = Duration::from_millis(20);

/// Start the worker. ETXTBSY ("text file busy", errno 26) is transient: some
/// thread still holds a write handle to the executable (a concurrent fork
/// inherited it, or a deploy is replacing the binary). Retry a few times with
/// a short pause; any other error, or the last one, goes to the caller.
fn spawn_retrying(cmd: &mut Command) -> std::io::Result<std::process::Child> {
    let mut tries = 1;
    loop {
        match cmd.spawn() {
            Err(e) if is_text_busy(&e) && tries < SPAWN_TRIES => {
                tries += 1;
                std::thread::sleep(SPAWN_BACKOFF);
            }
            r => return r,
        }
    }
}

fn is_text_busy(e: &std::io::Error) -> bool {
    #[cfg(unix)]
    {
        e.raw_os_error() == Some(26)
    }
    #[cfg(not(unix))]
    {
        let _ = e;
        false
    }
}

fn failed(reason: impl Into<String>) -> Outcome {
    Outcome::Failed {
        reason: reason.into(),
    }
}

impl Worker {
    pub fn new(exe: PathBuf, limits: Limits) -> Worker {
        Worker {
            exe,
            pdfium: None,
            pdfium_id: None,
            limits,
            test_no_landlock: false,
            gate: Arc::default(),
        }
    }

    /// The worker binary next to the running program (how flynnosd and the
    /// MCP server find it once installed side by side).
    pub fn beside_current_exe() -> Option<Worker> {
        let exe = std::env::current_exe()
            .ok()?
            .with_file_name(format!("flynnos-preview{}", std::env::consts::EXE_SUFFIX));
        exe.is_file().then(|| Worker::new(exe, Limits::default()))
    }

    /// Run one job: `blob` (an open stored blob) of `media` type. Waits for
    /// a free slot first.
    pub fn run(&self, blob: File, media: &str) -> Outcome {
        self.run_job(blob, media, &Job::Preview)
    }

    /// Run one job (the preview, or a viewer page or text) on `blob`.
    pub fn run_job(&self, blob: File, media: &str, job: &Job) -> Outcome {
        // a job waits for a slot no longer than it may run; then it is
        // refused as busy (not cached: it may work next time)
        let Some(_permit) = self.gate.acquire(
            self.limits.max_concurrent,
            Instant::now() + self.limits.timeout,
        ) else {
            return failed(BUSY);
        };
        let (raw, jail) = match self.spawn_and_read(blob, media, job) {
            Ok(x) => x,
            Err(o) => return o,
        };
        if !jail::Applied::meets_policy(&jail) {
            return failed(format!("the worker's jail falls short of policy: {jail}"));
        }
        match validate::job_result(media, job, &raw) {
            Ok(result) => Outcome::Done { result, jail },
            Err(m) => failed(format!("the worker's answer is not valid: {m}")),
        }
    }

    fn spawn_and_read(
        &self,
        blob: File,
        media: &str,
        job: &Job,
    ) -> Result<(Value, Value), Outcome> {
        let mut cmd = Command::new(&self.exe);
        cmd.env_clear()
            .current_dir("/")
            .arg("--media")
            .arg(media)
            .arg("--mem")
            .arg(self.limits.jail.mem_bytes.to_string())
            .arg("--cpu")
            .arg(self.limits.jail.cpu_secs.to_string())
            .args(job.args())
            .stdin(Stdio::from(blob))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // its own process group, so anything it might start dies with it
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        if let Some(p) = &self.pdfium {
            cmd.arg("--pdfium").arg(p);
        }
        if self.test_no_landlock {
            cmd.arg("--test-no-landlock");
        }
        let mut child = spawn_retrying(&mut cmd)
            .map_err(|e| failed(format!("cannot start the worker: {e}")))?;
        let deadline = Instant::now() + self.limits.timeout;
        let max = match job {
            Job::Preview => self.limits.max_output,
            _ => self.limits.max_output.max(VIEW_MAX_OUTPUT),
        };
        let (tx, rx) = mpsc::channel();
        if let Some(o) = child.stdout.take() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = o.take(max as u64 + 1).read_to_end(&mut buf);
                let _ = tx.send((true, buf));
            });
        }
        if let Some(e) = child.stderr.take() {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = e.take(4096).read_to_end(&mut buf);
                let _ = tx.send((false, buf));
            });
        }
        // the answer, read against the deadline (never an unbounded wait)
        let mut out = None;
        let mut err = Vec::new();
        let mut late = false;
        while out.is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok((true, b)) => out = Some(b),
                Ok((false, b)) => err = b,
                Err(_) => {
                    late = true;
                    break;
                }
            }
        }
        // then the exit, against the same deadline, without reaping it: an
        // exited but unreaped leader keeps its pid and process group, so the
        // group kill below can never hit a reused group
        let pid = child.id();
        loop {
            match exited_unreaped(pid) {
                Ok(true) => break,
                Ok(false) if Instant::now() >= deadline => {
                    late = true;
                    break;
                }
                Ok(false) => std::thread::sleep(Duration::from_millis(2)),
                Err(_) => break,
            }
        }
        // always, before reaping: nothing the worker started outlives the job
        kill_group(pid);
        let _ = child.kill();
        let status = child.wait().ok();
        if err.is_empty()
            && let Ok((false, b)) = rx.recv_timeout(Duration::from_millis(20))
        {
            err = b;
        }
        if late {
            return Err(failed(format!(
                "timed out after {} ms",
                self.limits.timeout.as_millis()
            )));
        }
        let buf = out.unwrap_or_default();
        // checked first: a worker cut off at the cap dies of SIGPIPE
        if buf.len() > max {
            return Err(failed(format!("answer over {max} bytes")));
        }
        let status = status.ok_or_else(|| failed("lost the worker"))?;
        if !status.success() {
            let tail = String::from_utf8_lossy(&err);
            let tail = validate::clean(tail.trim(), 300);
            return Err(failed(match status.code() {
                Some(c) => format!("worker exited with {c}: {tail}"),
                None => format!("worker was killed ({}): {tail}", signal_of(&status)),
            }));
        }
        match serde_json::from_slice::<Value>(&buf) {
            Ok(v) if v["v"] == WIRE_VERSION && v["result"].is_object() => {
                Ok((v["result"].clone(), v["jail"].clone()))
            }
            _ => Err(failed(
                "the worker's answer is not valid JSON of this version",
            )),
        }
    }
}

/// Has `pid` (our child) exited? Checked with `waitid(WEXITED | WNOWAIT |
/// WNOHANG)`, which leaves it unreaped.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn exited_unreaped(pid: u32) -> std::io::Result<bool> {
    let p = libc::id_t::from(pid);
    // SAFETY: waitid writes one siginfo_t into a zeroed local; with WNOWAIT
    // the child stays a zombie for the reaping wait() below.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let r = unsafe {
        libc::waitid(
            libc::P_PID,
            p,
            &mut info,
            libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
        )
    };
    if r != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: si_pid is valid to read after a successful waitid.
    Ok(unsafe { info.si_pid() } != 0)
}

#[cfg(all(unix, not(target_os = "linux")))]
#[allow(unsafe_code)]
fn exited_unreaped(pid: u32) -> std::io::Result<bool> {
    let p = libc::id_t::from(pid);
    // SAFETY: as on Linux; macOS has waitid with WNOWAIT too.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let r = unsafe {
        libc::waitid(
            libc::P_PID,
            p,
            &mut info,
            libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
        )
    };
    if r != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(info.si_pid != 0)
}

#[cfg(not(unix))]
fn exited_unreaped(_: u32) -> std::io::Result<bool> {
    Ok(true)
}

/// SIGKILL the worker's whole process group (it is the group leader, not
/// yet reaped).
#[cfg(unix)]
#[allow(unsafe_code)]
fn kill_group(pid: u32) {
    if let Ok(p) = libc::pid_t::try_from(pid)
        && p > 0
    {
        // SAFETY: kill(2) with a negative pid signals that process group;
        // the group is the worker's own (process_group(0) at spawn).
        unsafe {
            libc::kill(-p, libc::SIGKILL);
        }
    }
}

#[cfg(not(unix))]
fn kill_group(_: u32) {}

#[cfg(unix)]
fn signal_of(s: &std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    s.signal()
        .map(|n| format!("signal {n}"))
        .unwrap_or_else(|| "no code".into())
}

#[cfg(not(unix))]
fn signal_of(_: &std::process::ExitStatus) -> String {
    "no code".into()
}

/// The cache's folder of marks for forgotten files ([`Cache::mark_forgotten`]).
const FORGOTTEN_DIR: &str = "forgotten";

/// The lock file among the marks: a write of a result holds it shared from
/// its look at the mark to its rename, a new mark takes it alone. A file
/// lock, so it holds between processes that share the cache too.
const FORGET_LOCK: &str = "LOCK";

/// Put a folder's added and removed names on stable storage.
fn sync_dir(dir: &std::path::Path) -> std::io::Result<()> {
    File::open(dir)?.sync_all()
}

/// What a job on a forgotten file is answered.
const FORGOTTEN_REASON: &str = "the file was forgotten";

/// Final results on disk, one file per (blob hash, media type, deriver
/// version, pdfium id): `<dir>/<deriver>-v<version>/ab/<key>.json`. The
/// directories are 0700; a write goes to a fresh randomly named file
/// (`O_EXCL`) and is renamed into place; reads never follow a link, and
/// what is read is validated again.
#[derive(Debug, Clone)]
pub struct Cache {
    pub dir: PathBuf,
    /// The most bytes the viewer's entries (pages, texts) may take; past it
    /// the least recently used are removed. Previews are small and kept.
    pub max_view_bytes: u64,
}

/// The default cap of the viewer's cache entries.
pub const MAX_VIEW_CACHE: u64 = 512 * 1024 * 1024;

/// The most a stored entry may be on disk: a full answer, with room for
/// JSON escaping of its text.
const MAX_ENTRY_BYTES: u64 = 4 * VIEW_MAX_OUTPUT as u64;

impl Cache {
    pub fn new(dir: impl Into<PathBuf>) -> Cache {
        Cache {
            dir: dir.into(),
            max_view_bytes: MAX_VIEW_CACHE,
        }
    }

    /// The mark that says `blob` was forgotten: nothing made from it is kept.
    fn forgotten_mark(&self, blob: &flynnos_blobs::BlobId) -> PathBuf {
        self.dir.join(FORGOTTEN_DIR).join(blob.hex())
    }

    fn is_forgotten(&self, blob: &flynnos_blobs::BlobId) -> bool {
        std::fs::symlink_metadata(self.forgotten_mark(blob)).is_ok()
    }

    /// The record beside the mark that the purge of `blob` finished.
    fn purged_record(&self, blob: &flynnos_blobs::BlobId) -> PathBuf {
        self.forgotten_mark(blob).with_extension("done")
    }

    /// Did a purge of `blob` finish since it was last marked?
    pub fn is_purged(&self, blob: &flynnos_blobs::BlobId) -> bool {
        std::fs::symlink_metadata(self.purged_record(blob)).is_ok()
    }

    /// Record, on stable storage, that the purge of `blob` finished.
    pub fn mark_purged(&self, blob: &flynnos_blobs::BlobId) -> std::io::Result<()> {
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.purged_record(blob))?
            .sync_all()?;
        sync_dir(&self.dir.join(FORGOTTEN_DIR))
    }

    /// The open lock file, not yet locked; unlocked when dropped.
    fn forget_lock(&self) -> std::io::Result<File> {
        let dir = self.dir.join(FORGOTTEN_DIR);
        make_private_dirs(&dir)?;
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(FORGET_LOCK))
    }

    /// Mark `blob` as forgotten, before [`Cache::wipe`]: a result being
    /// written is in place first, so the wipe removes it, and a later one
    /// sees the mark and is not written. A record of an earlier finished
    /// purge goes: this one has not finished.
    pub fn mark_forgotten(&self, blob: &flynnos_blobs::BlobId) -> std::io::Result<()> {
        let lock = self.forget_lock()?;
        lock.lock()?;
        match std::fs::remove_file(self.purged_record(blob)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.forgotten_mark(blob))?;
        f.sync_all()?;
        sync_dir(&self.dir.join(FORGOTTEN_DIR))
    }

    /// Remove every cached result; the marks stay. The whole cache, because a
    /// key is a hash of several inputs and does not say which file it is of.
    pub fn wipe(&self) -> std::io::Result<()> {
        fn files(dir: &std::path::Path) -> std::io::Result<()> {
            let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
            let list = match std::fs::read_dir(dir) {
                Ok(l) => l,
                Err(e) if gone(&e) => return Ok(()),
                Err(e) => return Err(e),
            };
            for e in list {
                let e = e?;
                let done = match e.file_type() {
                    Ok(t) if t.is_dir() => files(&e.path()),
                    Ok(_) => std::fs::remove_file(e.path()),
                    Err(x) => Err(x),
                };
                match done {
                    Err(x) if !gone(&x) => return Err(x),
                    _ => {}
                }
            }
            // also when nothing was left: an earlier wipe may not have synced
            match sync_dir(dir) {
                Err(x) if !gone(&x) => Err(x),
                _ => Ok(()),
            }
        }
        let list = match std::fs::read_dir(&self.dir) {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        for e in list {
            let e = e?;
            if e.file_name() == FORGOTTEN_DIR {
                continue;
            }
            if e.file_type()?.is_dir() {
                files(&e.path())?;
            } else {
                std::fs::remove_file(e.path())?;
            }
        }
        sync_dir(&self.dir)
    }

    /// The output of a job that ran while its file was forgotten is dropped.
    fn unless_forgotten(&self, blob: &flynnos_blobs::BlobId, o: Outcome) -> Outcome {
        if self.is_forgotten(blob) {
            return failed(FORGOTTEN_REASON);
        }
        o
    }

    /// Remove the least recently used viewer entries until they fit
    /// [`Cache::max_view_bytes`]. Returns how many were removed.
    pub fn trim_views(&self) -> usize {
        let root = self
            .dir
            .join(format!("{VIEW_DERIVER}-v{VIEW_DERIVER_VERSION}"));
        let mut files = Vec::new();
        let mut total = 0u64;
        for sub in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            for f in std::fs::read_dir(sub.path())
                .into_iter()
                .flatten()
                .flatten()
            {
                let Ok(m) = f.metadata() else { continue };
                if !m.is_file() {
                    continue;
                }
                total += m.len();
                let t = m.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                files.push((t, m.len(), f.path()));
            }
        }
        if total <= self.max_view_bytes {
            return 0;
        }
        files.sort();
        let mut n = 0;
        for (_, len, p) in files {
            if total <= self.max_view_bytes {
                break;
            }
            if std::fs::remove_file(&p).is_ok() {
                total = total.saturating_sub(len);
                n += 1;
            }
        }
        n
    }

    /// The preview's key is what it was before the viewer jobs (a cache made
    /// by an older build stays valid); a viewer job adds its page, width or
    /// format and is kept under the viewer's own deriver version.
    fn key(blob: &flynnos_blobs::BlobId, media: &str, pdfium: Option<&str>, job: &Job) -> String {
        let k = match job {
            Job::Preview => json!([blob.hex(), media, DERIVER, DERIVER_VERSION, pdfium]),
            j => json!([
                blob.hex(),
                media,
                VIEW_DERIVER,
                VIEW_DERIVER_VERSION,
                pdfium,
                j.key()
            ]),
        }
        .to_string();
        flynnos_blobs::BlobId::of(k.as_bytes()).hex()
    }

    fn path(&self, key: &str, job: &Job) -> PathBuf {
        let dir = match job {
            Job::Preview => format!("{DERIVER}-v{DERIVER_VERSION}"),
            _ => format!("{VIEW_DERIVER}-v{VIEW_DERIVER_VERSION}"),
        };
        self.dir
            .join(dir)
            .join(&key[..2])
            .join(format!("{key}.json"))
    }

    pub fn get(
        &self,
        blob: &flynnos_blobs::BlobId,
        media: &str,
        pdfium: Option<&str>,
    ) -> Option<Outcome> {
        self.get_job(blob, media, pdfium, &Job::Preview)
    }

    /// The cached final result of `job`, validated again.
    pub fn get_job(
        &self,
        blob: &flynnos_blobs::BlobId,
        media: &str,
        pdfium: Option<&str>,
        job: &Job,
    ) -> Option<Outcome> {
        let f = open_nofollow(&self.path(&Self::key(blob, media, pdfium, job), job)).ok()?;
        let mut b = Vec::new();
        // a hit counts as a use for the least-recently-used trim
        if !matches!(job, Job::Preview) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
        f.take(MAX_ENTRY_BYTES).read_to_end(&mut b).ok()?;
        let v: Value = serde_json::from_slice(&b).ok()?;
        // a stored answer must still meet today's jail policy
        if !jail::Applied::meets_policy(&v["jail"]) {
            return None;
        }
        let result = validate::job_result(media, job, &v["result"]).ok()?;
        Some(Outcome::Done {
            result,
            jail: v["jail"].clone(),
        })
    }

    /// Store a final result. A failure is not stored, nor is `deferred`
    /// (it means "not possible here yet": a later box may have pdfium) or
    /// `error`.
    pub fn put(
        &self,
        blob: &flynnos_blobs::BlobId,
        media: &str,
        pdfium: Option<&str>,
        o: &Outcome,
    ) -> std::io::Result<()> {
        self.put_job(blob, media, pdfium, &Job::Preview, o)
    }

    /// Store a final result of `job`; a failure is not stored.
    pub fn put_job(
        &self,
        blob: &flynnos_blobs::BlobId,
        media: &str,
        pdfium: Option<&str>,
        job: &Job,
        o: &Outcome,
    ) -> std::io::Result<()> {
        // only final answers: not a failure, not `deferred` (a later box may
        // have pdfium), not `error` (may be a passing fault, or a page that
        // is not there)
        if matches!(o, Outcome::Failed { .. }) || matches!(o.kind(), "deferred" | "error") {
            return Ok(());
        }
        // a page that is not there (or any other viewer error) is answered,
        // not kept: the file's page count is checked before the worker runs
        if !matches!(job, Job::Preview) && o.kind() == "error" {
            return Ok(());
        }
        // nothing of a forgotten file is written at all. Held to the rename;
        // the job itself ran without it
        let lock = self.forget_lock()?;
        lock.lock_shared()?;
        if self.is_forgotten(blob) {
            return Ok(());
        }
        let p = self.path(&Self::key(blob, media, pdfium, job), job);
        let dir = p.parent().unwrap_or(&self.dir).to_path_buf();
        make_private_dirs(&dir)?;
        let mut rnd = [0u8; 8];
        File::open("/dev/urandom")?.read_exact(&mut rnd)?;
        let tmp = dir.join(format!(
            ".tmp-{}",
            rnd.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ));
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        std::io::Write::write_all(&mut f, o.to_json().to_string().as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &p)?;
        drop(lock);
        if !matches!(job, Job::Preview) {
            self.trim_views();
        }
        Ok(())
    }

    /// The cached result, or run the worker once and cache a final result.
    pub fn get_or_run(
        &self,
        w: &Worker,
        store: &flynnos_blobs::BlobStore,
        blob: &flynnos_blobs::BlobId,
        media: &str,
    ) -> Outcome {
        match store.open_blob(blob) {
            Ok(f) => self.job_or_run(w, f, blob, media, &Job::Preview),
            Err(e) => failed(format!("blob unreadable: {e}")),
        }
    }

    /// The cached result of `job`, or `make` it (once) and cache a final
    /// result; `pdfium` is the build that makes it (part of the key).
    pub fn job_or_with(
        &self,
        blob: &flynnos_blobs::BlobId,
        media: &str,
        pdfium: Option<&str>,
        job: &Job,
        make: impl FnOnce() -> Outcome,
    ) -> Outcome {
        if let Some(o) = self.get_job(blob, media, pdfium, job) {
            return o;
        }
        let o = make();
        let _ = self.put_job(blob, media, pdfium, job, &o);
        self.unless_forgotten(blob, o)
    }

    /// The cached result of `job`, or run the worker once on `file` (the
    /// open blob) and cache a final result.
    pub fn job_or_run(
        &self,
        w: &Worker,
        file: File,
        blob: &flynnos_blobs::BlobId,
        media: &str,
        job: &Job,
    ) -> Outcome {
        // the pdfium build is part of the key: a worker with pdfium must say
        // which one, or its PDF results would be mixed with another's
        if w.pdfium.is_some() && w.pdfium_id.is_none() {
            return failed("a worker with pdfium needs a pdfium_id to use the cache");
        }
        let pid = w.pdfium_id.as_deref();
        if let Some(o) = self.get_job(blob, media, pid, job) {
            return o;
        }
        let o = w.run_job(file, media, job);
        let _ = self.put_job(blob, media, pid, job, &o);
        self.unless_forgotten(blob, o)
    }
}

#[cfg(unix)]
fn open_nofollow(p: &std::path::Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(p)
}

#[cfg(not(unix))]
fn open_nofollow(p: &std::path::Path) -> std::io::Result<File> {
    File::open(p)
}

#[cfg(unix)]
fn make_private_dirs(d: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(d)
}

#[cfg(not(unix))]
fn make_private_dirs(d: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(d)
}

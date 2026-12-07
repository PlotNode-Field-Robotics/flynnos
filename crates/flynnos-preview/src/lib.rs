//! FlynnOS preview worker (WP-8b; tickets-spec §6, viewer design F-024).
//!
//! Every decoder runs in a **separate, short-lived, jailed process**
//! (`flynnos-preview`), never in the store, the MCP server or the UI:
//!
//! - the blob is handed over as the worker's stdin (an open, read-only file:
//!   the worker never gets a path), and one JSON answer comes back on
//!   stdout, capped at [`Limits::max_output`];
//! - before it reads a byte, the worker jails itself ([`jail`]): no network
//!   (seccomp: no sockets; landlock TCP rules where the kernel has them), no
//!   file-system access at all (landlock), no exec, rlimits on memory, CPU
//!   time, file size and open files;
//! - the caller ([`Worker::run`]) clears the environment, kills the worker
//!   at the wall-clock timeout, and turns any crash, kill, oversize or
//!   garbage answer into a [`Outcome::Failed`] with a reason, which is
//!   cached like a success so a bad file is not retried in a loop.
//!
//! What it makes now: image thumbnails (EXIF dropped; GPS reported, never
//! kept here), zip / tar / tar.gz listings (central directory or headers
//! only; the caps and refusals of `flynnos_blobs::archive`), and PDF page
//! count, first-page thumbnail and first-pages text through pdfium when a
//! libpdfium is configured (else `deferred`).
//!
//! Results are cached by `(blob hash, deriver, version)` ([`Cache`]): the
//! blob is content-addressed, so an entry never goes stale; bump
//! [`DERIVER_VERSION`] to invalidate all of them.

pub mod b64;
pub mod jail;
pub mod pdf;
pub mod worker;

use serde_json::{Value, json};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The deriver id and version that key the cache.
pub const DERIVER: &str = "flynnos-preview";
pub const DERIVER_VERSION: u32 = 1;
/// Wire format version of the worker's answer.
pub const WIRE_VERSION: u64 = 1;

/// Per-job budget, enforced by the caller (timeout, output) and by the
/// worker on itself (memory, CPU).
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub jail: jail::Limits,
    /// Wall-clock time before the worker is killed.
    pub timeout: Duration,
    /// Largest answer read back; more is a failure.
    pub max_output: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            jail: jail::Limits::default(),
            timeout: Duration::from_secs(15),
            max_output: 8 * 1024 * 1024,
        }
    }
}

/// How to start a worker.
#[derive(Debug, Clone)]
pub struct Worker {
    /// The `flynnos-preview` binary.
    pub exe: PathBuf,
    /// libpdfium (`libpdfium.so` / `libpdfium.dylib`), if this box has one.
    pub pdfium: Option<PathBuf>,
    pub limits: Limits,
}

/// What one job came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The worker answered. `result.kind` is one of `image`, `image_refused`,
    /// `archive`, `archive_refused`, `pdf`, `pdf_refused`, `deferred`, `none`,
    /// `error`; `jail` says which layers were in force.
    Done { result: Value, jail: Value },
    /// The worker did not answer properly. Cache it, do not retry.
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

    pub fn from_json(v: &Value) -> Option<Outcome> {
        match v["result"]["kind"].as_str()? {
            "failed" => Some(Outcome::Failed {
                reason: v["result"]["reason"].as_str().unwrap_or("").to_owned(),
            }),
            _ => Some(Outcome::Done {
                result: v["result"].clone(),
                jail: v["jail"].clone(),
            }),
        }
    }

    /// The PNG thumbnail, if the result has one.
    pub fn thumbnail_png(&self) -> Option<Vec<u8>> {
        match self {
            Outcome::Done { result, .. } => b64::decode(result["png"].as_str()?),
            Outcome::Failed { .. } => None,
        }
    }
}

fn failed(reason: impl Into<String>) -> Outcome {
    Outcome::Failed {
        reason: reason.into(),
    }
}

impl Worker {
    /// The worker binary next to the running program (how flynnosd and the
    /// MCP server find it once installed side by side).
    pub fn beside_current_exe() -> Option<Worker> {
        let exe = std::env::current_exe()
            .ok()?
            .with_file_name(format!("flynnos-preview{}", std::env::consts::EXE_SUFFIX));
        exe.is_file().then(|| Worker {
            exe,
            pdfium: None,
            limits: Limits::default(),
        })
    }

    /// Run one job: `blob` (an open stored blob) of `media` type.
    pub fn run(&self, blob: File, media: &str) -> Outcome {
        let mut cmd = Command::new(&self.exe);
        cmd.env_clear()
            .current_dir("/")
            .arg("--media")
            .arg(media)
            .arg("--mem")
            .arg(self.limits.jail.mem_bytes.to_string())
            .arg("--cpu")
            .arg(self.limits.jail.cpu_secs.to_string())
            .stdin(Stdio::from(blob))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // its own process group, so a timeout kills anything it started too
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        if let Some(p) = &self.pdfium {
            cmd.arg("--pdfium").arg(p);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return failed(format!("cannot start the worker: {e}")),
        };
        let max = self.limits.max_output;
        let out = child.stdout.take();
        let reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(o) = out {
                let _ = o.take(max as u64 + 1).read_to_end(&mut buf);
            }
            buf
        });
        let err = child.stderr.take();
        let err_reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(e) = err {
                let _ = e.take(4096).read_to_end(&mut buf);
            }
            buf
        });
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) if start.elapsed() >= self.limits.timeout => {
                    kill_group(child.id());
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => return failed(format!("lost the worker: {e}")),
            }
        };
        let buf = reader.join().unwrap_or_default();
        let ebuf = err_reader.join().unwrap_or_default();
        let Some(status) = status else {
            return failed(format!(
                "timed out after {} ms",
                self.limits.timeout.as_millis()
            ));
        };
        // checked first: a worker cut off at the cap dies of SIGPIPE
        if buf.len() > max {
            return failed(format!("answer over {max} bytes"));
        }
        if !status.success() {
            let tail = String::from_utf8_lossy(&ebuf);
            let tail = tail.trim();
            return failed(match status.code() {
                Some(c) => format!("worker exited with {c}: {tail}"),
                None => format!("worker was killed ({}): {tail}", signal_of(&status)),
            });
        }
        match serde_json::from_slice::<Value>(&buf) {
            Ok(v) if v["v"] == WIRE_VERSION && v["result"]["kind"].is_string() => Outcome::Done {
                result: v["result"].clone(),
                jail: v["jail"].clone(),
            },
            _ => failed("the worker's answer is not valid"),
        }
    }
}

/// SIGKILL the worker's whole process group (it is the group leader).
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

/// Cached outcomes on disk, keyed by `(blob hash, deriver, version)`:
/// `<dir>/<deriver>-v<version>/<hex[0..2]>/<hex>.json`, written once
/// (temp file, then rename).
#[derive(Debug, Clone)]
pub struct Cache {
    pub dir: PathBuf,
}

impl Cache {
    pub fn new(dir: impl Into<PathBuf>) -> Cache {
        Cache { dir: dir.into() }
    }

    fn path(&self, blob: &flynnos_blobs::BlobId) -> PathBuf {
        let h = blob.hex();
        self.dir
            .join(format!("{DERIVER}-v{DERIVER_VERSION}"))
            .join(&h[..2])
            .join(format!("{h}.json"))
    }

    pub fn get(&self, blob: &flynnos_blobs::BlobId) -> Option<Outcome> {
        let b = std::fs::read(self.path(blob)).ok()?;
        Outcome::from_json(&serde_json::from_slice(&b).ok()?)
    }

    pub fn put(&self, blob: &flynnos_blobs::BlobId, o: &Outcome) -> std::io::Result<()> {
        let p = self.path(blob);
        let dir = p.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!(".{}.{}.tmp", blob.hex(), std::process::id()));
        std::fs::write(&tmp, o.to_json().to_string())?;
        std::fs::rename(&tmp, &p)
    }

    /// The cached outcome, or run the worker once and cache what it says
    /// (a failure too).
    pub fn get_or_run(
        &self,
        w: &Worker,
        store: &flynnos_blobs::BlobStore,
        blob: &flynnos_blobs::BlobId,
        media: &str,
    ) -> Outcome {
        if let Some(o) = self.get(blob) {
            return o;
        }
        let o = match store.open_blob(blob) {
            Ok(f) => w.run(f, media),
            Err(e) => return failed(format!("blob unreadable: {e}")),
        };
        let _ = self.put(blob, &o);
        o
    }
}

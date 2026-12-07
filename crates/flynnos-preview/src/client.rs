//! The one way anything gets a preview: ingest (flynnosd, on upload and on
//! attach) and the shared viewer service both call this. Nothing decodes in
//! the caller: the [`PreviewClient`] asks the preview service
//! (`flynnos-previewd`, its own user, see `crate::service`), which runs the
//! jailed worker; the caller keeps the [`Cache`](crate::Cache).
//!
//! Stable shape (other crates build on it):
//!
//! - [`PreviewClient::system`] / [`PreviewClient::new`], then
//!   [`PreviewClient::hello`] (what the service runs: its pdfium build) and
//!   [`PreviewClient::preview`] (one blob, by open file and media type).
//! - [`Previews`]: client + cache + blob store root, by blob hash:
//!   [`Previews::cached`] (never blocks on a worker) and
//!   [`Previews::get_or_make`].
//! - Answers are [`Outcome`]s, checked again here ([`crate::validate`] and
//!   the jail policy), because the service is another, untrusted, process.
//!
//! On any OS but Linux there is no service: every call answers
//! `Failed("previews are made on Linux only for now")`.

use crate::{Cache, Outcome, validate, wire};
use serde_json::{Value, json};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where the service listens on ARCADE (systemd socket unit
/// `flynnos-preview.socket`).
pub const DEFAULT_SOCKET: &str = "/run/flynnos-preview/preview.sock";

/// Room for what the service adds around a worker's answer (the jail
/// report, the wire version, JSON escaping of rebuilt fields).
pub const ANSWER_HEADROOM: usize = 64 * 1024;
/// The largest preview answer read from the service: the worker's cap plus
/// headroom.
pub const MAX_ANSWER: usize = 1024 * 1024 + ANSWER_HEADROOM;

/// What the service says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceInfo {
    /// The pdfium build the service's workers bind (part of the cache key),
    /// or `None` when it has no pdfium (PDFs come back `deferred`).
    pub pdfium_id: Option<String>,
    pub deriver_version: u64,
}

/// A connection factory for the preview service.
#[derive(Debug, Clone)]
pub struct PreviewClient {
    pub socket: PathBuf,
    /// How long one request may take, end to end (the worker's own timeout
    /// is shorter).
    pub timeout: Duration,
}

fn failed(reason: impl Into<String>) -> Outcome {
    Outcome::Failed {
        reason: reason.into(),
    }
}

impl PreviewClient {
    pub fn new(socket: impl Into<PathBuf>) -> PreviewClient {
        PreviewClient {
            socket: socket.into(),
            timeout: Duration::from_secs(30),
        }
    }

    /// The service at [`DEFAULT_SOCKET`].
    pub fn system() -> PreviewClient {
        PreviewClient::new(DEFAULT_SOCKET)
    }

    #[cfg(target_os = "linux")]
    fn ask(&self, req: &Value, fd: Option<&File>) -> Result<Value, String> {
        self.ask_max(req, fd, MAX_ANSWER)
    }

    #[cfg(target_os = "linux")]
    fn ask_max(&self, req: &Value, fd: Option<&File>, max: usize) -> Result<Value, String> {
        use std::os::fd::AsRawFd;
        let s = std::os::unix::net::UnixStream::connect(&self.socket)
            .map_err(|e| format!("the preview service is not reachable: {e}"))?;
        // one deadline for the whole request and answer
        let deadline = std::time::Instant::now() + self.timeout;
        s.set_write_timeout(Some(self.timeout)).ok();
        let mut line = req.to_string().into_bytes();
        line.push(b'\n');
        wire::send(
            &s,
            &line,
            &fd.map(|f| f.as_raw_fd()).into_iter().collect::<Vec<_>>(),
        )
        .map_err(|e| format!("send to the preview service: {e}"))?;
        let _ = s.shutdown(std::net::Shutdown::Write);
        let b = wire::read_answer(&s, max, deadline)
            .map_err(|e| format!("answer from the preview service: {e}"))?;
        let v: Value =
            serde_json::from_slice(&b).map_err(|_| "the preview service's answer is not JSON")?;
        if v["v"] != wire::V {
            return Err("the preview service speaks another wire version".into());
        }
        Ok(v)
    }

    #[cfg(not(target_os = "linux"))]
    fn ask(&self, r: &Value, f: Option<&File>) -> Result<Value, String> {
        self.ask_max(r, f, MAX_ANSWER)
    }

    #[cfg(not(target_os = "linux"))]
    fn ask_max(&self, _: &Value, _: Option<&File>, _: usize) -> Result<Value, String> {
        Err("previews are made on Linux only for now".into())
    }

    /// What the service runs.
    pub fn hello(&self) -> Result<ServiceInfo, String> {
        let v = self.ask(&json!({"v": wire::V, "op": "hello"}), None)?;
        Ok(ServiceInfo {
            pdfium_id: v["pdfium_id"].as_str().map(|s| validate::clean(s, 80)),
            deriver_version: v["deriver_version"].as_u64().unwrap_or(0),
        })
    }

    /// One preview: `blob` is an open stored blob, `media` its sniffed type.
    /// The descriptor is passed to the service; nothing is decoded here.
    pub fn preview(&self, blob: &File, media: &str) -> Outcome {
        self.job(blob, media, &crate::Job::Preview)
    }

    /// One job of the viewer (a page at a width, or the text) or the
    /// preview, made by the service, checked here like the preview.
    pub fn job(&self, blob: &File, media: &str, job: &crate::Job) -> Outcome {
        let (req, max) = match job {
            crate::Job::Preview => (
                json!({"v": wire::V, "op": "preview", "media": media}),
                MAX_ANSWER,
            ),
            _ => (
                json!({"v": wire::V, "op": "job", "media": media, "job": job.to_json()}),
                crate::VIEW_MAX_OUTPUT + ANSWER_HEADROOM,
            ),
        };
        let v = match self.ask_max(&req, Some(blob), max) {
            Ok(v) => v,
            Err(m) => return failed(m),
        };
        if v["result"]["kind"] == "failed" {
            return failed(validate::clean(
                v["result"]["reason"].as_str().unwrap_or("failed"),
                validate::MAX_REASON,
            ));
        }
        if !validate::jail_ok(&v["jail"]) {
            return failed("the preview service's jail report falls short of policy");
        }
        match validate::job_result(media, job, &v["result"]) {
            Ok(result) => Outcome::Done {
                result,
                jail: validate::jail_report(&v["jail"]),
            },
            Err(m) => failed(format!("the preview service's answer is not valid: {m}")),
        }
    }
}

/// Client, cache and blob store, by blob hash: what ingest and the viewer
/// hold.
#[derive(Debug, Clone)]
pub struct Previews {
    pub client: PreviewClient,
    pub cache: Cache,
    /// The blob store root (`<data>/blobs`).
    pub blobs: PathBuf,
    /// The service's pdfium build, learned from [`PreviewClient::hello`].
    pub pdfium_id: Option<String>,
}

impl Previews {
    /// Ask the service what it runs (for the cache key). Fails when the
    /// service is not there (and always off Linux).
    pub fn connect(
        client: PreviewClient,
        cache: Cache,
        blobs: PathBuf,
    ) -> Result<Previews, String> {
        let info = client.hello()?;
        Ok(Previews {
            client,
            cache,
            blobs,
            pdfium_id: info.pdfium_id,
        })
    }

    fn id(hash: &str) -> Option<flynnos_blobs::BlobId> {
        format!("sha256:{hash}").parse().ok()
    }

    /// The cached preview of blob `hash` (64 hex), if there is one. Never
    /// starts a job.
    pub fn cached(&self, hash: &str, media: &str) -> Option<Outcome> {
        self.cache
            .get(&Self::id(hash)?, media, self.pdfium_id.as_deref())
    }

    /// The cached preview, or ask the service for one and cache a final
    /// answer.
    pub fn get_or_make(&self, hash: &str, media: &str) -> Outcome {
        let Some(id) = Self::id(hash) else {
            return failed("not a blob hash");
        };
        let pid = self.pdfium_id.as_deref();
        if let Some(o) = self.cache.get(&id, media, pid) {
            return o;
        }
        let f = match open_blob(&flynnos_blobs::BlobStore::path_in(&self.blobs, &id)) {
            Ok(f) => f,
            Err(e) => return failed(format!("blob unreadable: {e}")),
        };
        let o = self.client.preview(&f, media);
        let _ = self.cache.put(&id, media, pid, &o);
        o
    }
}

/// Open a stored blob read-only, not following links, regular files only.
#[cfg(unix)]
fn open_blob(p: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(p)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(f)
}

#[cfg(not(unix))]
fn open_blob(p: &Path) -> std::io::Result<File> {
    File::open(p)
}

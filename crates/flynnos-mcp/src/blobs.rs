//! Attachments on the MCP surface (tickets-spec §6 and §8.1, WP-8a).
//!
//! - `upload` stores files in the content-addressed blob store
//!   (`flynnos-blobs`) and records each new hash in the ledger through TRON
//!   (`BlobRecorded`, one batch, one idempotency key). Sources: a local path
//!   under a configured root (stdio agents); on the service, a path under
//!   ARCADE's files folder, read on ARCADE by `files.py` (FT-790); UTF-8
//!   text or base64, up to 1 MiB inline. `POST /blobs` on the HTTP
//!   transport comes later.
//! - `attach` / `detach` are plan ops (an `attachment` link to the blob);
//!   this module only renders them on `get`.
//! - Reads: `get` (view work or full) lists each item's attachments with a
//!   `resource_link` to `flynn://blob/sha256:<hex>`, and the result carries
//!   one MCP `resource_link` content block per attachment.

use crate::core::{Core, Ident, arg_refused};
use crate::result::{write_done, write_refused};
use crate::validate::ArgError;
use flynnos_devices::files;
use flynnos_devices::plugin::Scope;
use flynnos_devices::reach::Machine;
use flynnos_items::model::View;
use flynnos_items::store::{BlobIn, Committed, Failure};
use flynnos_tron::{Done, Principal};
use rmcp::model::{CallToolResult, ContentBlock, Resource};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Largest inline base64 file (decoded), tickets-spec §6.
pub const MAX_INLINE: usize = 1024 * 1024;
/// Files per `upload` call.
pub const MAX_FILES: usize = 20;
/// How long a path upload waits for ARCADE to read the file.
const ARCADE_WAIT: Duration = Duration::from_secs(60);
/// How long an upload waits for another process that has the blob store open.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// The URI a blob is read at.
pub fn blob_uri(hash: &str) -> String {
    format!("flynn://blob/sha256:{hash}")
}

/// Where uploads go and which local paths may be read.
#[derive(Clone, Debug)]
pub struct Uploads {
    /// The blob store root (`<data_dir>/blobs`), canonical.
    pub dir: PathBuf,
    /// Directories a `{path}` upload may read from: (as given, canonical).
    /// Empty: path uploads are refused. Only a local stdio server without
    /// the shared service has any (the binary refuses them elsewhere).
    pub roots: Vec<(PathBuf, PathBuf)>,
    pub max_file: u64,
    /// The store quota (`--blob-quota`).
    pub max_total: u64,
}

/// The default store quota: small enough for a CM4's disk.
pub const DEFAULT_QUOTA: u64 = 8 * 1024 * 1024 * 1024;

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// The one answer for a path that may not be uploaded, whatever the reason
/// (outside the roots, missing, a link, not a regular file): it says
/// nothing about what is at the path and does not repeat it.
const NOT_UPLOADABLE: &str = "that path is not a regular file this server may upload (it must be under an upload root, with no links or .. in the way); or send a document as {\"text\":\"...\",\"filename\":\"notes.md\"}";

impl Uploads {
    /// The blob store at `dir` (created if missing). Each root must exist
    /// and is made canonical; a root that is `/` or that overlaps the blob
    /// store or `data_dir` is refused.
    pub fn new(
        dir: PathBuf,
        roots: &[PathBuf],
        data_dir: Option<&Path>,
        max_total: u64,
    ) -> Result<Uploads, String> {
        std::fs::create_dir_all(&dir).map_err(|e| format!("blob store {}: {e}", dir.display()))?;
        let dir = std::fs::canonicalize(&dir)
            .map_err(|e| format!("blob store {}: {e}", dir.display()))?;
        let data = match data_dir {
            Some(d) => Some(
                std::fs::canonicalize(d).map_err(|e| format!("data dir {}: {e}", d.display()))?,
            ),
            None => None,
        };
        let mut out = Vec::new();
        for r in roots {
            if !r.is_absolute() {
                return Err(format!("upload root {} must be absolute", r.display()));
            }
            let c = std::fs::canonicalize(r)
                .map_err(|e| format!("upload root {}: {e}", r.display()))?;
            if !c.is_dir() {
                return Err(format!("upload root {} is not a directory", r.display()));
            }
            if c.parent().is_none() {
                return Err("an upload root cannot be /".into());
            }
            if overlaps(&c, &dir) || data.as_ref().is_some_and(|d| overlaps(&c, d)) {
                return Err(format!(
                    "upload root {} overlaps the data or blob directory",
                    r.display()
                ));
            }
            out.push((r.clone(), c));
        }
        Ok(Uploads {
            dir,
            roots: out,
            max_file: flynnos_blobs::StoreConfig::default().max_file_bytes,
            max_total,
        })
    }

    /// Is `p` (as written) under one of the local upload roots?
    fn covers(&self, p: &str) -> bool {
        let path = Path::new(p);
        self.roots
            .iter()
            .any(|(given, canon)| path.starts_with(given) || path.starts_with(canon))
    }

    /// Open the file `p` names for upload: checked against the roots as
    /// written (no `.` or `..`), opened without following a final link and
    /// without blocking (a FIFO cannot hang the call), required to be a
    /// regular file, and its real path, read back from the open file,
    /// checked against the roots again (a linked parent directory). Returns
    /// the open file and the caller's own file name.
    fn open_path(&self, p: &str) -> Result<(File, String), (&'static str, String)> {
        let path = Path::new(p);
        // name the real cause: a NUL or other control character (FT-1078)
        if let Some(m) = control_char_message(p) {
            return Err(("invalid_argument", m));
        }
        if !path.is_absolute() {
            return Err(("invalid_argument", "path must be absolute".into()));
        }
        if self.roots.is_empty() {
            return Err((
                "not_permitted",
                format!(
                    "path uploads are off on this server; send the file as base64, or {BRIDGE_HINT}"
                ),
            ));
        }
        let deny = || ("not_permitted", NOT_UPLOADABLE.to_owned());
        use std::path::Component::{Normal, RootDir};
        if !path.components().all(|c| matches!(c, RootDir | Normal(_))) {
            return Err(deny());
        }
        if !self
            .roots
            .iter()
            .any(|(given, canon)| path.starts_with(given) || path.starts_with(canon))
        {
            return Err(deny());
        }
        let f = open_nofollow(path).map_err(|_| deny())?;
        let real = real_path(&f).ok_or_else(deny)?;
        if !f.metadata().is_ok_and(|m| m.is_file()) {
            return Err(deny());
        }
        if !self.roots.iter().any(|(_, canon)| real.starts_with(canon)) {
            return Err(deny());
        }
        blocking(&f).map_err(|_| deny())?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok((f, name))
    }

    /// Open the blob store, waiting a little for another process using it.
    fn open(&self) -> Result<flynnos_blobs::BlobStore, flynnos_blobs::Error> {
        let start = Instant::now();
        loop {
            match flynnos_blobs::BlobStore::open(&self.dir, self.max_file, self.max_total) {
                Err(flynnos_blobs::Error::Locked) if start.elapsed() < LOCK_WAIT => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                r => return r,
            }
        }
    }
}

#[cfg(unix)]
pub fn open_nofollow(p: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(p)
}

#[cfg(not(unix))]
pub fn open_nofollow(_: &Path) -> std::io::Result<File> {
    Err(std::io::Error::other("path uploads need Unix"))
}

/// Where an open file really is.
#[cfg(target_os = "linux")]
fn real_path(f: &File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).ok()
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn real_path(f: &File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    let mut buf = vec![0u8; libc::PATH_MAX as usize + 1];
    // SAFETY: F_GETPATH writes at most MAXPATHLEN (PATH_MAX) bytes plus a
    // NUL into the buffer, which is larger than that.
    let r = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) };
    if r == -1 {
        return None;
    }
    let n = buf.iter().position(|b| *b == 0)?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..n])))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn real_path(_: &File) -> Option<PathBuf> {
    None
}

/// Clear O_NONBLOCK again once the file is known to be a regular file.
#[cfg(unix)]
#[allow(unsafe_code)]
fn blocking(f: &File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let fd = f.as_raw_fd();
    // SAFETY: F_GETFL/F_SETFL on a descriptor this function borrows; only
    // the O_NONBLOCK status flag changes.
    let fl = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if fl == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, fl & !libc::O_NONBLOCK) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(unix))]
fn blocking(_: &File) -> std::io::Result<()> {
    Ok(())
}

/// SHA-256, size and first bytes of `r`, read up to `max + 1` bytes.
pub(crate) fn digest(mut r: impl Read, max: u64) -> std::io::Result<(String, u64, Vec<u8>)> {
    let mut h = disc_sha256::Sha256::new();
    let mut head = Vec::new();
    let mut size = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if head.len() < 512 {
            let k = (512 - head.len()).min(n);
            head.extend_from_slice(&buf[..k]);
        }
        h.update(&buf[..n]);
        size += n as u64;
        if size > max {
            break;
        }
    }
    Ok((flynnos_blobs::BlobId(h.finalize()).hex(), size, head))
}

/// Standard base64 with padding.
pub fn base64_encode(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            s.push(if i <= c.len() {
                A[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    s
}

/// Decode standard base64 (with or without padding; whitespace ignored).
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    }
    let clean: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let body = clean
        .strip_suffix(b"==")
        .or_else(|| clean.strip_suffix(b"="))
        .unwrap_or(&clean);
    if body.len() % 4 == 1 || body.contains(&b'=') {
        return None;
    }
    let mut out = Vec::with_capacity(body.len() * 3 / 4);
    for chunk in body.chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= val(*c)? << (18 - 6 * i);
        }
        let bytes = n.to_be_bytes();
        out.extend_from_slice(&bytes[1..chunk.len()]);
    }
    Some(out)
}

/// One file of an `upload` call, checked and ready to store.
enum Src {
    File(File, String),
    Bytes(Vec<u8>, String),
}

/// What recording stored files in the ledger answered: per file, whether it
/// was recorded before, and the commit.
pub type Recorded = Result<Done<(Vec<bool>, Committed)>, Failure>;

/// Why files were not stored. Nothing was recorded.
#[derive(Debug)]
pub enum StoreErr {
    /// The blob store said no (too large, over its quota, busy) or failed.
    Blob(flynnos_blobs::Error),
    /// A file's bytes changed between the hash and the copy.
    Changed,
    /// The owner had this file forgotten; the message says when.
    Forgotten(String),
}

/// Why a given filename cannot be used (FT-600): it names the filename sent,
/// says the rule it broke and, for a path, suggests its last part.
fn bad_filename(name: &str, rule: &str) -> String {
    let shown: String = name.chars().take(80).collect();
    let last = name
        .rsplit(['/', '\\'])
        .next()
        .filter(|l| *l != name && flynnos_links::filename_ok(l).is_ok());
    match last {
        Some(l) => format!("filename {shown:?} is not a plain name: {rule} (send just {l:?})"),
        None => format!("filename {shown:?} is not usable: {rule}"),
    }
}

/// How to send a local file without its bytes passing through the model
/// (FT-485): the app's bridge reads it and sends it as base64 itself.
pub const BRIDGE_HINT: &str = "to send a local file without passing its bytes through the model, start the app's flynnos-bridge with --upload-root DIR and upload {\"path\":\"/abs/file\"} again";

/// The refusal for a 0-byte file (FT-601).
const EMPTY: &str =
    "the file is empty (0 bytes); nothing was stored. Check that it was read before it was sent";

fn err(argument: String, code: &'static str, message: String) -> ArgError {
    ArgError {
        argument,
        code,
        message,
    }
}

/// Where previews come from. The MCP server never decodes a file and does
/// not link the preview worker: the host (flynnosd) plugs in a source that
/// reads its cache and asks the preview service (`flynnos_preview::client`)
/// for missing ones in the background.
pub trait PreviewSource: Send + Sync {
    /// The ready preview of blob `hash` (64 hex) as shown on an attachment
    /// row, if one is cached; `full` adds more detail. A thumbnail (`png`)
    /// in it is dropped from `get` answers (FT-649). Never waits for a
    /// worker.
    fn cached(&self, hash: &str, mime: &str, full: bool) -> Option<Value>;
    /// Ask for a preview to be made in the background (deduplicated by the
    /// source; returns at once).
    fn request(&self, hash: &str, mime: &str);
}

/// The attachment rows of item `id` (live `attachment` links, link order).
/// With a preview source, each row has `preview`: the cached one, or
/// `{"state":"pending"}` after asking for it.
pub fn attachment_rows(
    v: &View,
    id: u64,
    previews: Option<&dyn PreviewSource>,
    full: bool,
) -> Vec<Value> {
    v.attachments_of(id)
        .into_iter()
        .filter_map(|r| {
            let flynnos_links::Ref::Blob(h) = &r.to else {
                return None;
            };
            let meta = r.meta.as_ref();
            let b = v.blobs.get(h);
            let mut j = json!({
                "lk": r.display(),
                "blob": r.to.to_string(),
                "filename": meta.and_then(|m| m.get("filename")).cloned().unwrap_or(Value::Null),
                "mime": b.map(|b| b.mime.clone()),
                "size": b.map(|b| b.size),
                // FT-1050: the hash is named once, in `blob`. The resource
                // link (flynn://blob/sha256:<hex>) and the viewer id
                // (@view/<blob>) are built from it, and the result still
                // carries one resource_link content block per file.
            });
            if let Some(c) = meta.and_then(|m| m.get("caption")) {
                j["caption"] = c.clone();
            }
            if let Some(t) = v.forgotten_at(h) {
                // F-103: the row stays; there is nothing to open or preview
                j["forgotten"] = json!({"at": t});
            } else if let (Some(p), Some(b)) = (previews, b) {
                let mut pv = p.cached(h, &b.mime, full).unwrap_or_else(|| {
                    p.request(h, &b.mime);
                    json!({"state": "pending"})
                });
                // FT-649: a base64 thumbnail inside JSON text is no picture
                // to a model and only fills its context; the row already
                // names the file (blob), which is also its viewer id after @view/
                if let Some(o) = pv.as_object_mut() {
                    o.remove("png");
                }
                j["preview"] = pv;
            }
            Some(j)
        })
        .collect()
}

/// Add one MCP `resource_link` content block per attachment row found in a
/// `get` result (each blob once).
pub fn add_resource_links(r: &mut CallToolResult) {
    let Some(sc) = r.structured_content.as_ref() else {
        return;
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut links = Vec::new();
    for it in sc["items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        for a in it["attachments"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            if a.get("forgotten").is_some() {
                continue;
            }
            let Some(hex) = a["blob"]
                .as_str()
                .and_then(|b| b.strip_prefix("blob:sha256:"))
            else {
                continue;
            };
            let uri = blob_uri(hex);
            if !seen.insert(uri.clone()) {
                continue;
            }
            let mut res = Resource::new(uri.as_str(), a["filename"].as_str().unwrap_or("blob"));
            res.mime_type = a["mime"].as_str().map(str::to_owned);
            res.size = a["size"].as_u64();
            res.description = a["caption"].as_str().map(str::to_owned);
            links.push(ContentBlock::resource_link(res));
        }
    }
    r.content.extend(links);
}

/// A test's stand-in for what another thread does while an upload writes.
#[cfg(test)]
type Hook = Box<dyn FnOnce()>;
#[cfg(test)]
thread_local! {
    static AFTER_WRITE: std::cell::Cell<Option<Hook>> = const { std::cell::Cell::new(None) };
}

/// Largest blob `resources/read` returns (base64 in one JSON answer).
pub const MAX_READ: u64 = 8 * 1024 * 1024;
/// `resources/read` calls served at once (each can hold about 8 MiB of
/// bytes plus their base64); the rest wait, up to [`READ_WAIT`].
pub const MAX_CONCURRENT_READS: usize = 2;
/// How long a read waits for a slot before it is refused as busy.
pub const READ_WAIT: Duration = Duration::from_secs(10);

/// The process-wide count of reads in progress.
static READS: (std::sync::Mutex<usize>, std::sync::Condvar) =
    (std::sync::Mutex::new(0), std::sync::Condvar::new());

/// One read slot, given back on drop.
pub struct ReadSlot(());

impl ReadSlot {
    /// Wait up to `wait` for a free slot.
    pub fn acquire(wait: Duration) -> Option<ReadSlot> {
        let (m, cv) = &READS;
        let deadline = Instant::now() + wait;
        let mut n = m.lock().unwrap_or_else(|e| e.into_inner());
        while *n >= MAX_CONCURRENT_READS {
            let left = deadline.checked_duration_since(Instant::now())?;
            n = cv
                .wait_timeout(n, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        *n += 1;
        Some(ReadSlot(()))
    }
}

impl Drop for ReadSlot {
    fn drop(&mut self) {
        let (m, cv) = &READS;
        *m.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        cv.notify_one();
    }
}

/// Delete what is left of forgotten files (F-103): each mark in the preview
/// cache first, then the stored bytes, then the whole preview cache. Run
/// after every forget and at every start; the ledger is the record of what
/// must be gone, so a crash or a failure anywhere is finished by the next
/// run. A hash whose purge finished is recorded beside its mark and costs
/// only a look that its bytes are absent. Returns one line per thing that
/// could not be done.
pub fn purge_forgotten(blobs_dir: &Path, hashes: &[String]) -> Vec<String> {
    let mut failed = Vec::new();
    let cache = flynnos_preview::Cache::new(blobs_dir.with_file_name("previews"));
    let ids: Vec<flynnos_blobs::BlobId> = hashes
        .iter()
        .filter_map(|h| format!("sha256:{h}").parse().ok())
        .filter(|id| {
            let at = flynnos_blobs::BlobStore::path_in(blobs_dir, id);
            let absent = std::fs::symlink_metadata(at)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
            !(absent && cache.is_purged(id))
        })
        .collect();
    if ids.is_empty() {
        return failed;
    }
    let mut marked = Vec::with_capacity(ids.len());
    for id in &ids {
        match cache.mark_forgotten(id) {
            Ok(()) => marked.push(*id),
            Err(e) => failed.push(format!("{id}: cannot mark it in the preview cache: {e}")),
        }
    }
    let up = Uploads {
        dir: blobs_dir.to_path_buf(),
        roots: Vec::new(),
        max_file: flynnos_blobs::StoreConfig::default().max_file_bytes,
        max_total: DEFAULT_QUOTA,
    };
    match up.open() {
        Ok(store) => marked.retain(|id| match store.forget(id) {
            Ok(()) => true,
            Err(e) => {
                failed.push(format!("{id}: the bytes are still there: {e}"));
                false
            }
        }),
        Err(e) => {
            marked.clear();
            failed.push(format!(
                "the bytes are still there, the blob store cannot be opened: {e}"
            ));
        }
    }
    if let Err(e) = cache.wipe() {
        failed.push(format!("the preview cache was not cleared: {e}"));
        return failed;
    }
    for id in &marked {
        if let Err(e) = cache.mark_purged(id) {
            failed.push(format!("{id}: cannot record that its purge finished: {e}"));
        }
    }
    failed
}

/// [`purge_forgotten`] in the background, after each of `waits`, until it
/// does everything.
pub fn retry_purge(
    blobs_dir: PathBuf,
    hashes: Vec<String>,
    waits: &[Duration],
    log: fn(&str),
) -> Option<JoinHandle<()>> {
    let waits = waits.to_vec();
    std::thread::Builder::new()
        .name("purge-retry".into())
        .spawn(move || {
            for wait in waits {
                std::thread::sleep(wait);
                let failed = purge_forgotten(&blobs_dir, &hashes);
                if failed.is_empty() {
                    return;
                }
                failed.iter().for_each(|why| log(why));
            }
        })
        .map_err(|e| log(&format!("no thread to try again in: {e}")))
        .ok()
}

/// The stored bytes of blob `hex` in the store at `dir`, at most `max`,
/// checked against the hash (the owner's `show`, which runs in the service
/// beside the store, not through a connection).
pub fn read_stored(dir: &Path, hex: &str, max: u64) -> Result<Vec<u8>, String> {
    let id: flynnos_blobs::BlobId = format!("sha256:{hex}")
        .parse()
        .map_err(|_| "not a sha256".to_owned())?;
    let p = flynnos_blobs::BlobStore::path_in(dir, &id);
    let f = open_nofollow(&p).map_err(|_| "the stored bytes are missing".to_owned())?;
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return Err("the stored bytes are missing".into());
    }
    let mut bytes = Vec::new();
    f.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("read failed: {e}"))?;
    if bytes.len() as u64 > max {
        return Err(format!("the file is over {max} bytes"));
    }
    if flynnos_blobs::BlobId::of(&bytes) != id {
        return Err("the stored bytes do not match their hash".into());
    }
    Ok(bytes)
}

/// Why a blob read was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadErr {
    /// Not a blob this ledger recorded (or not a blob URI at all).
    NotFound,
    /// The caller's grant lacks the read scope.
    NotPermitted,
    /// Over [`MAX_READ`].
    TooLarge(u64),
    /// No blob store on this server, or the bytes are missing or damaged.
    Unavailable(String),
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// `resources/read` of `flynn://blob/sha256:<hex>`: the stored bytes of
    /// a blob this ledger recorded, checked against the hash, with its
    /// sniffed type. Needs the read scope; at most [`MAX_READ`] bytes; at
    /// most [`MAX_CONCURRENT_READS`] at once in this process.
    pub fn read_blob(&self, uri: &str, who: &Ident) -> Result<(String, Vec<u8>), ReadErr> {
        if who.missing_scope(false).is_some() {
            return Err(ReadErr::NotPermitted);
        }
        let hex = uri
            .strip_prefix("flynn://blob/sha256:")
            .filter(|h| {
                h.len() == 64
                    && h.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            .ok_or(ReadErr::NotFound)?;
        self.stored_bytes(hex, MAX_READ)
    }

    fn forgotten_hashes(&self) -> Vec<String> {
        self.store
            .read(|v, _| v.forgotten.keys().cloned().collect())
    }

    /// Run the purge again in the background, after each of `waits`, until it
    /// does everything; `log` gets each thing that still could not be done.
    pub fn retry_purge(&self, waits: &[Duration], log: fn(&str)) -> Option<JoinHandle<()>> {
        let dir = self.uploads.as_ref()?.dir.clone();
        retry_purge(dir, self.forgotten_hashes(), waits, log)
    }

    /// [`purge_forgotten`] for every file this ledger says is forgotten.
    pub fn purge_forgotten(&self) -> Vec<String> {
        let hashes = self.forgotten_hashes();
        match &self.uploads {
            Some(up) => purge_forgotten(&up.dir, &hashes),
            None if hashes.is_empty() => Vec::new(),
            None => vec!["this server has no blob store; nothing was deleted".into()],
        }
    }

    /// "forgotten by Flynn on <date>" for a forgotten file, the date in the
    /// server's time zone; None for every other hash.
    pub(crate) fn forgotten_note(&self, hex: &str) -> Option<String> {
        let t = self.store.read(|v, _| v.forgotten_at(hex))?;
        let date: String = self.local(t).chars().take(10).collect();
        Some(format!("forgotten by Flynn on {date}"))
    }

    /// The stored bytes of blob `hex` (64 lower-case hex) and its sniffed
    /// type, checked against the hash; at most `cap` bytes. The caller has
    /// checked the reader's scope.
    pub(crate) fn stored_bytes(&self, hex: &str, cap: u64) -> Result<(String, Vec<u8>), ReadErr> {
        let rec = self
            .store
            .read(|v, _| v.blobs.get(hex).map(|b| (b.size, b.mime.clone())));
        let (size, mime) = rec.ok_or(ReadErr::NotFound)?;
        if let Some(note) = self.forgotten_note(hex) {
            return Err(ReadErr::Unavailable(note));
        }
        if size > cap {
            return Err(ReadErr::TooLarge(size));
        }
        let up = self
            .uploads
            .as_ref()
            .ok_or_else(|| ReadErr::Unavailable("this server has no blob store".into()))?;
        let _slot = ReadSlot::acquire(READ_WAIT).ok_or_else(|| {
            ReadErr::Unavailable("too many files are being read right now; try again".into())
        })?;
        let id: flynnos_blobs::BlobId = format!("sha256:{hex}")
            .parse()
            .map_err(|_| ReadErr::NotFound)?;
        let p = flynnos_blobs::BlobStore::path_in(&up.dir, &id);
        let f = open_nofollow(&p)
            .map_err(|_| ReadErr::Unavailable("the stored bytes are missing".into()))?;
        if !f.metadata().is_ok_and(|m| m.is_file()) {
            return Err(ReadErr::Unavailable("the stored bytes are missing".into()));
        }
        let mut bytes = Vec::with_capacity(size as usize);
        f.take(cap + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| ReadErr::Unavailable(format!("read failed: {e}")))?;
        if bytes.len() as u64 != size || flynnos_blobs::BlobId::of(&bytes) != id {
            return Err(ReadErr::Unavailable(
                "the stored bytes do not match their hash".into(),
            ));
        }
        Ok((mime, bytes))
    }

    /// `upload {files:[{path} | {base64, filename}], idempotency_key}`.
    pub(crate) fn upload(&self, args: &Value, who: &Ident) -> CallToolResult {
        let op = "upload";
        let actor = match self.writer(op, who, true) {
            Ok(a) => a,
            Err(r) => return r,
        };
        let Some(up) = self.uploads.clone() else {
            return write_refused(
                op,
                "not_supported",
                "this server has no blob store (start flynnos-mcp with --data or --blobs DIR)"
                    .into(),
                json!({}),
                json!({}),
            );
        };
        let files = args["files"].as_array().cloned().unwrap_or_default();
        // a remote caller never reads this machine's files: only ARCADE's
        // files folder, through files.py (FT-790)
        let local = who.scopes.is_none() && !up.roots.is_empty();
        let mut srcs = Vec::new();
        let mut errs = Vec::new();
        for (i, f) in files.iter().enumerate() {
            let at = format!("/files/{i}");
            // a name given with a path or text, checked once
            let named = match f.get("filename") {
                None => None,
                Some(Value::String(n)) => match flynnos_links::filename_ok(n) {
                    Ok(()) => Some(n.clone()),
                    Err(m) => {
                        errs.push(err(
                            format!("{at}/filename"),
                            "invalid_argument",
                            bad_filename(n, &m),
                        ));
                        continue;
                    }
                },
                Some(_) => {
                    errs.push(err(
                        format!("{at}/filename"),
                        "invalid_argument",
                        "filename is a string, like notes.md".into(),
                    ));
                    continue;
                }
            };
            match (f.get("path"), f.get("base64"), f.get("text")) {
                (Some(Value::String(p)), None, None) if local && up.covers(p) => match up.open_path(p) {
                    Ok((file, _)) if file.metadata().is_ok_and(|m| m.len() == 0) => {
                        errs.push(err(format!("{at}/path"), "invalid_argument", EMPTY.into()));
                    }
                    Ok((file, name)) => match named.map_or_else(|| flynnos_links::filename_ok(&name).map(|()| name), Ok) {
                        Ok(n) => srcs.push(Src::File(file, n)),
                        Err(m) => errs.push(err(format!("{at}/path"), "invalid_argument", format!("the file's name cannot be shown: {m}; send filename"))),
                    },
                    Err((code, m)) => errs.push(err(format!("{at}/path"), code, m)),
                },
                (Some(Value::String(p)), None, None) => {
                    if let Some(m) = control_char_message(p) {
                        errs.push(err(format!("{at}/path"), "invalid_argument", m));
                        continue;
                    }
                    if !p.starts_with('/') {
                        errs.push(err(format!("{at}/path"), "invalid_argument", "path must be absolute, like /home/claude/files/DV-7/notes.md".into()));
                        continue;
                    }
                    match self.arcade_file(p, who, up.max_file) {
                        Ok(b) if b.is_empty() => errs.push(err(format!("{at}/path"), "invalid_argument", EMPTY.into())),
                        Ok(b) => {
                            let last = p.rsplit('/').next().unwrap_or_default().to_owned();
                            match named.map_or_else(|| flynnos_links::filename_ok(&last).map(|()| last), Ok) {
                                Ok(n) => srcs.push(Src::Bytes(b, n)),
                                Err(m) => errs.push(err(format!("{at}/path"), "invalid_argument", format!("the file's name cannot be shown: {m}; send filename"))),
                            }
                        }
                        Err((code, m)) => errs.push(err(format!("{at}/path"), code, m)),
                    }
                }
                // FT-790: a document as it is, no base64 doubling
                (None, None, Some(Value::String(t))) => {
                    let Some(name) = named else {
                        errs.push(err(format!("{at}/filename"), "invalid_argument", "filename is required with text: the name the file is shown under, like notes.md".into()));
                        continue;
                    };
                    if t.is_empty() {
                        errs.push(err(format!("{at}/text"), "invalid_argument", EMPTY.into()));
                    } else if t.len() > MAX_INLINE {
                        errs.push(err(format!("{at}/text"), "payload_too_large", format!("inline files are at most {MAX_INLINE} bytes (this text is {} bytes in UTF-8); {}", t.len(), self.upload_routes(who))));
                    } else {
                        srcs.push(Src::Bytes(t.clone().into_bytes(), name));
                    }
                }
                (None, Some(Value::String(b)), None) => {
                    let Some(name) = named else {
                        errs.push(err(
                            format!("{at}/filename"),
                            "invalid_argument",
                            "filename is required with base64 (a string): the name the file is shown under, like notes.md".into(),
                        ));
                        continue;
                    };
                    // 4 characters carry 3 bytes: refuse before decoding
                    if b.len() / 4 * 3 > MAX_INLINE + 3 {
                        errs.push(err(format!("{at}/base64"), "payload_too_large", format!("inline files are at most {MAX_INLINE} bytes; {}", self.upload_routes(who))));
                        continue;
                    }
                    match base64_decode(b) {
                        // FT-601: an empty upload is almost always a failed read
                        Some(d) if d.is_empty() => errs.push(err(format!("{at}/base64"), "invalid_argument", EMPTY.into())),
                        Some(d) if d.len() <= MAX_INLINE => srcs.push(Src::Bytes(d, name)),
                        Some(_) => errs.push(err(format!("{at}/base64"), "payload_too_large", format!("inline files are at most {MAX_INLINE} bytes; {}", self.upload_routes(who)))),
                        None => errs.push(err(format!("{at}/base64"), "invalid_argument", "base64 does not decode (standard alphabet, + and /)".into())),
                    }
                }
                _ => errs.push(err(
                    at,
                    "invalid_argument",
                    "each file is one of {\"path\":\"/abs/file\"}, {\"text\":\"...\",\"filename\":\"notes.md\"} or {\"base64\":\"...\",\"filename\":\"a.png\"}"
                        .into(),
                )),
            }
        }
        if let Some(e) = errs.iter().find(|e| e.code != "invalid_argument") {
            let code = e.code;
            // a long help text is printed once per answer: the first problem
            // carries it, later ones point back at it
            let mut first: std::collections::BTreeMap<&str, &str> = Default::default();
            let problems: Vec<Value> = errs
                .iter()
                .map(|e| {
                    let message = match first.get(e.message.as_str()) {
                        Some(at) => format!("same as {at}"),
                        None => {
                            first.insert(e.message.as_str(), e.argument.as_str());
                            e.message.clone()
                        }
                    };
                    json!({"path": e.argument, "code": e.code, "message": message})
                })
                .collect();
            let top = if errs.len() > 1 {
                format!("{} files refused; see problems", errs.len())
            } else {
                e.message.clone()
            };
            return write_refused(op, code, top, json!({"problems": problems}), json!({}));
        }
        if !errs.is_empty() {
            return arg_refused(self.def(op), &errs);
        }
        let key = args["idempotency_key"].as_str().unwrap_or("").to_owned();
        let principal = self.principal(&actor);
        let names: Vec<String> = srcs
            .iter()
            .map(|s| match s {
                Src::File(_, n) | Src::Bytes(_, n) => n.clone(),
            })
            .collect();
        let (recs, done) = match self.store_files(&up, &principal, srcs, &key) {
            Ok(x) => x,
            Err(StoreErr::Blob(e)) => return self.blob_error(op, e),
            Err(StoreErr::Changed) => {
                return write_refused(op, "conflict", "a file changed while it was being uploaded; nothing was recorded, send it again".into(), json!({}), json!({}));
            }
            Err(StoreErr::Forgotten(m)) => {
                return write_refused(op, "not_permitted", m, json!({}), json!({}));
            }
        };
        let rows = |existed: &[bool]| -> Vec<Value> {
            recs.iter()
                .zip(&names)
                .zip(existed)
                .map(|((r, name), ex)| {
                    json!({"blob": format!("blob:sha256:{}", r.hash), "size": r.size, "mime": r.mime,
                        "filename": name, "existed": ex, "resource_link": blob_uri(&r.hash)})
                })
                .collect()
        };
        match done {
            Ok(Done::Applied((existed, c))) => {
                let blobs = rows(&existed);
                let mws = json!({"shape": "write-result/0.2", "outcome": "applied", "repeat": "same_key", "operation": op,
                    "applied_count": blobs.len(), "changed": ["/blobs"],
                    "items": blobs.iter().map(|b| json!({"id": b["blob"], "outcome": "applied"})).collect::<Vec<_>>()});
                write_done(
                    mws,
                    json!({"ledger": {"receipt": format!("rc-{}", c.no), "first_seq": c.first_seq, "records": c.count, "head": crate::result::short_head(&c.head)}, "receipt": flynnos_items::receipt::WriteReceipt::new(c.first_seq, c.count, &c.head).to_json(), "blobs": blobs}),
                    &format!(
                        "Stored {} file(s). Attach one with plan: {{\"op\":\"attach\",\"id\":\"FT-1\",\"blob\":\"<blob>\",\"filename\":\"<name>\"}}.\nSend the call again only with the same idempotency_key {key:?}.",
                        recs.len()
                    ),
                    false,
                )
            }
            Ok(Done::Replay { rc, .. }) => {
                let blobs = rows(&vec![true; recs.len()]);
                let mws = json!({"shape": "write-result/0.2", "outcome": "applied", "repeat": "same_key", "operation": op, "replayed": true,
                    "first_receipt": format!("rc-{rc}")});
                write_done(
                    mws,
                    json!({"receipt": self.store.receipt_for(rc).map_or(Value::Null, |r| r.to_json()), "blobs": blobs}),
                    &format!(
                        "Already done under this key (receipt rc-{rc}); nothing new was written."
                    ),
                    false,
                )
            }
            Ok(Done::Reused { rc }) => self.reused(op, &key, rc),
            Err(f) => write_refused(
                op,
                if crate::result::CODES.contains(&f.code) {
                    f.code
                } else {
                    "internal_error"
                },
                f.message,
                json!({"problems": f.problems.iter().map(|p| p.to_json()).collect::<Vec<_>>()}),
                json!({}),
            ),
        }
    }

    /// Store checked files and record them under `who`: the one path every
    /// upload takes (the MCP `upload` tool and the Portal's upload route), so
    /// the store, its quota and the ledger record are the same for both.
    fn store_files(
        &self,
        up: &Uploads,
        who: &Principal,
        mut srcs: Vec<Src>,
        key: &str,
    ) -> Result<(Vec<BlobIn>, Recorded), StoreErr> {
        // hash first, so a replayed or reused key stores nothing
        let mut recs = Vec::with_capacity(srcs.len());
        for s in &mut srcs {
            let (hash, size, head) = match s {
                Src::File(f, _) => digest(&mut *f, up.max_file).and_then(|d| {
                    f.rewind()?;
                    Ok(d)
                }),
                Src::Bytes(b, _) => digest(b.as_slice(), up.max_file),
            }
            .map_err(|e| StoreErr::Blob(e.into()))?;
            if size > up.max_file {
                return Err(StoreErr::Blob(flynnos_blobs::Error::FileTooLarge {
                    limit: up.max_file,
                }));
            }
            recs.push(BlobIn {
                hash,
                size,
                mime: flynnos_blobs::sniff_media_type(&head).to_owned(),
            });
        }
        // before a replay is answered and before any byte is written
        self.refuse_forgotten(&recs)?;
        if let Some(d) = self.tron.upload_seen(who, &recs, key) {
            return Ok((recs, Ok(d)));
        }
        // the name each file came with, kept with its record (FT-603)
        let names: Vec<String> = srcs
            .iter()
            .map(|s| match s {
                Src::File(_, n) | Src::Bytes(_, n) => n.clone(),
            })
            .collect();
        // then the bytes (content-addressed: a retry stores nothing new),
        // then one ledger batch for the hashes not yet recorded
        let store = up.open().map_err(StoreErr::Blob)?;
        // F-103: the blob lock is ours now. A forget committed before this is
        // seen here; one committed after waits for the lock to delete
        self.refuse_forgotten(&recs)?;
        let mut written = Vec::with_capacity(srcs.len());
        let done = (|| {
            for (s, r) in srcs.into_iter().zip(&recs) {
                let put = match s {
                    Src::File(f, _) => store.put(f.take(up.max_file + 1)),
                    Src::Bytes(b, _) => store.put_bytes(&b),
                }
                .map_err(StoreErr::Blob)?;
                written.push(put.id);
                if put.id.hex() != r.hash {
                    return Err(StoreErr::Changed);
                }
            }
            #[cfg(test)]
            if let Some(f) = AFTER_WRITE.take() {
                f();
            }
            Ok(self.tron.record_blobs_named(who, &recs, &names, key))
        })();
        // and no byte of a forgotten hash stays, whichever way this ended. A
        // failure here shows in `verify`, and every start tries again
        for id in written {
            if self.forgotten_note(&id.hex()).is_some() {
                let _ = store.forget(&id);
            }
        }
        let done = done?;
        // never a success for a file that was forgotten while it was stored
        if let Some(note) = recs.iter().find_map(|r| self.forgotten_note(&r.hash)) {
            return Err(StoreErr::Forgotten(format!(
                "that file was {note}; its bytes were not kept"
            )));
        }
        // ingest: previews are made in the background, by the host
        if let (Ok(Done::Applied(_)), Some(p)) = (&done, &self.previews) {
            for r in &recs {
                p.request(&r.hash, &r.mime);
            }
        }
        Ok((recs, done))
    }

    fn refuse_forgotten(&self, recs: &[BlobIn]) -> Result<(), StoreErr> {
        match recs.iter().find_map(|r| self.forgotten_note(&r.hash)) {
            Some(note) => Err(StoreErr::Forgotten(format!(
                "that file was {note}; nothing was stored"
            ))),
            None => Ok(()),
        }
    }

    /// Store one file the host already holds in memory (the Portal's upload
    /// route) and record it under `who`. The host has decided who that is and
    /// checked the name; `key` is the request's idempotency key. `None`: this
    /// core has no blob store.
    pub fn upload_bytes(
        &self,
        who: &Principal,
        bytes: Vec<u8>,
        key: &str,
    ) -> Option<Result<(BlobIn, Recorded), StoreErr>> {
        let up = self.uploads.as_ref()?;
        let one = vec![Src::Bytes(bytes, String::new())];
        Some(
            self.store_files(up, who, one, key)
                .map(|(mut recs, done)| (recs.remove(0), done)),
        )
    }

    /// ARCADE itself: the ready device with the address `localhost`.
    pub(crate) fn arcade_home(&self) -> Option<Machine> {
        self.store.read(|v, _| {
            crate::reach::ready_machines(v)
                .into_iter()
                .find(|m| m.addresses.iter().any(|a| a == "localhost"))
        })
    }

    /// The ways a file reaches `upload` on this connection, for refusals
    /// (FT-790): each names the route that works here.
    pub(crate) fn upload_routes(&self, who: &Ident) -> String {
        let text = "a document as {\"text\":\"...\",\"filename\":\"notes.md\"}, other bytes as base64 (both at most 1 MiB)";
        if self.reach.is_some() {
            let root = self.arcade_home().map_or_else(
                || "ARCADE's files folder".to_owned(),
                |m| files::root_shown(&m.login),
            );
            return if who.devices_grant().has(Scope::Shell) {
                format!(
                    "send a file on ARCADE as {{\"path\":\"{root}/...\"}}; copy a file from a device with device_copy and store_blob (it is stored in the same call); or send {text}"
                )
            } else {
                format!(
                    "send {text}. Paths under {root} and device_copy need the devices:shell permission: Flynn disconnects FlynnOS in Claude's connector settings, connects it again and ticks the device permissions"
                )
            };
        }
        let roots: Vec<String> = self.uploads.as_ref().map_or_else(Vec::new, |u| {
            u.roots
                .iter()
                .map(|(g, _)| g.display().to_string())
                .collect()
        });
        if who.scopes.is_none() && !roots.is_empty() {
            return format!(
                "send a path under an upload root ({}), with no links or .. in the way; or send {text}",
                roots.join(", ")
            );
        }
        if who.scopes.is_none() && self.uploads.is_some() {
            return format!(
                "path uploads are off on this server: start flynnos-mcp with --upload-root DIR (a stdio server), or the app's flynnos-bridge with --upload-root DIR; or send {text}"
            );
        }
        format!("send {text}; or {BRIDGE_HINT}")
    }

    /// The bytes of `path` in ARCADE's files folder, read on ARCADE as root
    /// by `files.py` (FT-790): only regular files under that one folder,
    /// with no link, `.` or `..` on the way, at most `cap` bytes. The
    /// service never reads /home itself. Needs the devices:shell permission,
    /// as `device run` could read the same file. A local caller's path
    /// outside its upload roots comes here too; files.py's answer for a path
    /// outside the files folder never depends on what is there.
    pub(crate) fn arcade_file(
        &self,
        path: &str,
        who: &Ident,
        cap: u64,
    ) -> Result<Vec<u8>, (&'static str, String)> {
        let no = |m: String| ("not_permitted", m);
        let Some(reach) = self.reach.as_ref() else {
            // a local caller with roots gets the one answer it gets for any
            // path it may not upload, so a refusal never tells what is there
            if who.scopes.is_none() && self.uploads.as_ref().is_some_and(|u| !u.roots.is_empty()) {
                return Err(no(NOT_UPLOADABLE.to_owned()));
            }
            return Err(no(format!(
                "this server cannot read a file by path for this connection; {}",
                self.upload_routes(who)
            )));
        };
        if !who.devices_grant().has(Scope::Shell) {
            return Err(no(format!(
                "reading a path on ARCADE needs the devices:shell permission; {}",
                self.upload_routes(who)
            )));
        }
        let Some(home) = self.arcade_home() else {
            return Err((
                "illegal_state",
                "ARCADE itself is not on the device list (a ready device with the address localhost), and path uploads read there".into(),
            ));
        };
        let cap = cap.min(files::MAX_BYTES);
        let raw = reach
            .ask(
                &home,
                self.tron.reader().now_ms(),
                files::PROGRAM,
                &files::request(&home.login, path, cap),
                ARCADE_WAIT,
            )
            .map_err(|f| {
                (
                    "unavailable",
                    format!("ARCADE did not answer: {}", f.message),
                )
            })?;
        // FT-804: what is wrong with a file in the folder is said as it is;
        // anything else (outside the folder, a link) is one not_permitted
        let code = |k: files::Kind| match k {
            files::Kind::Missing => "not_found",
            files::Kind::NotFile => "invalid_argument",
            files::Kind::TooLarge => "payload_too_large",
            files::Kind::Refused => "not_permitted",
        };
        match files::read(&raw) {
            Some(Ok(b)) => Ok(b),
            Some(Err(r)) if r.kind == files::Kind::TooLarge => Err((
                code(r.kind),
                format!(
                    "{}. Larger files cannot be uploaded by path yet; split it, or attach a smaller part",
                    r.why
                ),
            )),
            Some(Err(r)) => Err((
                code(r.kind),
                format!("{}. Otherwise {}", r.why, self.upload_routes(who)),
            )),
            None => Err((
                "unavailable",
                "the reader on ARCADE gave no answer that could be read".into(),
            )),
        }
    }

    /// Store `bytes` as `name` and record it under `who` with `key`: one
    /// blob row as `upload` shows it, or the refusal's code and message.
    pub(crate) fn store_one(
        &self,
        who: &Principal,
        bytes: Vec<u8>,
        name: &str,
        key: &str,
    ) -> Result<Value, (&'static str, String)> {
        let Some(up) = self.uploads.as_ref() else {
            return Err(("not_supported", "this server has no blob store".into()));
        };
        let one = vec![Src::Bytes(bytes, name.to_owned())];
        let (recs, done) = self.store_files(up, who, one, key).map_err(|e| match e {
            StoreErr::Blob(e) => blob_fail(&e),
            StoreErr::Changed => (
                "conflict",
                "the bytes changed while they were stored".into(),
            ),
            StoreErr::Forgotten(m) => ("not_permitted", m),
        })?;
        let existed = match done {
            Ok(Done::Applied((ex, _))) => ex.first().copied().unwrap_or(false),
            Ok(Done::Replay { .. }) => true,
            Ok(Done::Reused { rc }) => {
                return Err((
                    "idempotency_key_reused",
                    format!("the key {key:?} was used for something else (receipt rc-{rc})"),
                ));
            }
            Err(f) => return Err(("internal_error", f.message)),
        };
        let r = &recs[0];
        Ok(
            json!({"blob": format!("blob:sha256:{}", r.hash), "size": r.size, "mime": r.mime,
            "filename": name, "existed": existed, "resource_link": blob_uri(&r.hash)}),
        )
    }

    fn blob_error(&self, op: &str, e: flynnos_blobs::Error) -> CallToolResult {
        let (code, msg) = blob_fail(&e);
        write_refused(op, code, msg, json!({}), json!({}))
    }
}

/// The code and words for a blob-store error: only a size or quota limit is
/// `payload_too_large`.
fn blob_fail(e: &flynnos_blobs::Error) -> (&'static str, String) {
    use flynnos_blobs::Error as E;
    match e {
        E::FileTooLarge { limit } => (
            "payload_too_large",
            format!("a file is over the {limit} byte limit; nothing was recorded"),
        ),
        E::StoreFull { limit } => (
            "payload_too_large",
            format!("the blob store would pass its {limit} byte quota; nothing was recorded"),
        ),
        E::Locked => (
            "unavailable",
            "the blob store is busy in another process; try again".into(),
        ),
        _ => ("internal_error", format!("the blob store failed: {e}")),
    }
}

/// The refusal for a path holding a control character, naming the real
/// cause (a NUL byte first) instead of "must be absolute" (FT-1078).
fn control_char_message(p: &str) -> Option<String> {
    if p.contains('\0') {
        return Some(
            "path contains a NUL byte; send the path as it is on ARCADE, with none".into(),
        );
    }
    p.chars().find(|c| c.is_control()).map(|c| {
        format!(
            "path contains a control character (U+{:04X}); send the path as it is on ARCADE, with none",
            u32::from(c)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_slots_are_capped_and_given_back() {
        let a = ReadSlot::acquire(READ_WAIT).unwrap();
        let b = ReadSlot::acquire(READ_WAIT).unwrap();
        assert!(ReadSlot::acquire(Duration::from_millis(50)).is_none());
        drop(a);
        let c = ReadSlot::acquire(Duration::from_millis(50)).unwrap();
        drop((b, c));
        let _d = ReadSlot::acquire(Duration::from_millis(50)).unwrap();
    }

    #[test]
    fn base64_round_trips_and_refuses_junk() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        for n in 0..10u8 {
            let b: Vec<u8> = (0..n).map(|i| i.wrapping_mul(91)).collect();
            assert_eq!(base64_decode(&base64_encode(&b)).unwrap(), b);
        }
        assert_eq!(base64_decode("aGVsbG8").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVs\nbG8h").unwrap(), b"hello!");
        assert_eq!(base64_decode("").unwrap(), b"");
        assert!(base64_decode("a").is_none());
        assert!(base64_decode("aG=s").is_none());
        assert!(base64_decode("aGVsbG8*").is_none());
    }

    /// F-103: a forget committed after an upload's last check, while its
    /// bytes are being written.
    #[test]
    fn a_forget_during_the_write_leaves_no_bytes_and_no_success() {
        use std::sync::Arc;
        let zone = flynnos_platform::HomeZone::default();
        let tron = Arc::new(
            flynnos_tron::Tron::boot(
                disc_store_file::MemStore::new(),
                crate::default_plugins(&zone).unwrap(),
                flynnos_tron::TronConfig::default(),
                Arc::new(flynnos_items::store::SystemClock),
                Arc::new(flynnos_items::store::OsRng),
            )
            .unwrap(),
        );
        let dir =
            std::env::temp_dir().join(format!("flynnos-mcp-midforget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let core = crate::Core::new(
            Arc::clone(&tron),
            crate::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: zone,
            },
        )
        .with_uploads(Uploads::new(dir.clone(), &[], None, DEFAULT_QUOTA).unwrap());
        let who = Principal::mcp("desk-a".to_owned(), "desk-a-conn".to_owned());
        let send = |key: &str| {
            core.upload_bytes(&who, b"synthetic midway".to_vec(), key)
                .unwrap()
        };
        let hash = send("k-midforget-1").map(|(r, _)| r.hash).ok().unwrap();
        let at = hash.clone();
        AFTER_WRITE.set(Some(Box::new(move || {
            let me = Principal::web_owner("flynn", "portal:s1", "pk1");
            let report = tron
                .reader()
                .read(|v, _| flynnos_tron::interim::forget::report(v, &at))
                .unwrap();
            let ops = serde_json::json!([{"op": "forget_file",
                "blob": format!("blob:sha256:{at}"), "uses": report.uses()}]);
            let plan = tron.forget_plan(&me, &ops).unwrap();
            assert!(tron.forget_apply(&me, plan.n, "k-midforget-f").is_ok());
        })));
        assert!(matches!(send("k-midforget-2"), Err(StoreErr::Forgotten(_))));
        let id: flynnos_blobs::BlobId = format!("sha256:{hash}").parse().unwrap();
        assert!(!flynnos_blobs::BlobStore::path_in(&dir, &id).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// FT-1486 (MCPBR-13): a broken blob store is not "payload too large".
    #[test]
    fn a_broken_blob_store_is_not_payload_too_large() {
        use std::sync::Arc;
        let zone = flynnos_platform::HomeZone::default();
        let tron = flynnos_tron::Tron::boot(
            disc_store_file::MemStore::new(),
            crate::default_plugins(&zone).unwrap(),
            flynnos_tron::TronConfig::default(),
            Arc::new(flynnos_items::store::SystemClock),
            Arc::new(flynnos_items::store::OsRng),
        )
        .unwrap();
        let dir = std::env::temp_dir().join(format!("flynnos-mcp-blobfail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let up = Uploads::new(dir.clone(), &[], None, DEFAULT_QUOTA).unwrap();
        let core = crate::Core::new(
            Arc::new(tron),
            crate::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: zone,
            },
        )
        .with_uploads(up);
        // a file where the store wants its directory
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::write(&dir, b"not a directory").unwrap();
        let who = Principal::mcp("desk-a".to_owned(), "desk-a-conn".to_owned());
        let r = core.store_one(&who, b"synthetic".to_vec(), "a.txt", "k-blobfail-01");
        let _ = std::fs::remove_file(&dir);
        assert_eq!(r.unwrap_err().0, "internal_error");
    }
}

//! Attachments on the MCP surface (tickets-spec §6 and §8.1, WP-8a).
//!
//! - `upload` stores files in the content-addressed blob store
//!   (`flynnos-blobs`) and records each new hash in the ledger through TRON
//!   (`BlobRecorded`, one batch, one idempotency key). Sources: a local path
//!   under a configured root (stdio agents), or base64 up to 1 MiB inline.
//!   `POST /blobs` on the HTTP transport comes later.
//! - `attach` / `detach` are plan ops (an `attachment` link to the blob);
//!   this module only renders them on `get`.
//! - Reads: `get` (view work or full) lists each item's attachments with a
//!   `resource_link` to `flynn://blob/sha256:<hex>`, and the result carries
//!   one MCP `resource_link` content block per attachment.

use crate::core::{Core, Ident, arg_refused};
use crate::result::{write_done, write_refused};
use crate::validate::ArgError;
use flynnos_items::model::View;
use flynnos_items::store::{BlobIn, Committed, Failure};
use flynnos_tron::{Done, Principal};
use rmcp::model::{CallToolResult, ContentBlock, Resource};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Largest inline base64 file (decoded), tickets-spec §6.
pub const MAX_INLINE: usize = 1024 * 1024;
/// Files per `upload` call.
pub const MAX_FILES: usize = 20;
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
const NOT_UPLOADABLE: &str = "that path is not a regular file this server may upload (it must be under an upload root, with no links or .. in the way)";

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

    /// Open the file `p` names for upload: checked against the roots as
    /// written (no `.` or `..`), opened without following a final link and
    /// without blocking (a FIFO cannot hang the call), required to be a
    /// regular file, and its real path, read back from the open file,
    /// checked against the roots again (a linked parent directory). Returns
    /// the open file and the caller's own file name.
    fn open_path(&self, p: &str) -> Result<(File, String), (&'static str, String)> {
        let path = Path::new(p);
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
                "resource_link": blob_uri(h),
                // FT-650: the ready-made viewer id, so nobody builds it
                "view": format!("@view/sha256:{h}"),
            });
            if let Some(c) = meta.and_then(|m| m.get("caption")) {
                j["caption"] = c.clone();
            }
            if let (Some(p), Some(b)) = (previews, b) {
                let mut pv = p.cached(h, &b.mime, full).unwrap_or_else(|| {
                    p.request(h, &b.mime);
                    json!({"state": "pending"})
                });
                // FT-649: a base64 thumbnail inside JSON text is no picture
                // to a model and only fills its context; the row already
                // names the file (resource_link) and its viewer (view)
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
            let Some(uri) = a["resource_link"].as_str() else {
                continue;
            };
            if !seen.insert(uri.to_owned()) {
                continue;
            }
            let mut res = Resource::new(uri, a["filename"].as_str().unwrap_or("blob"));
            res.mime_type = a["mime"].as_str().map(str::to_owned);
            res.size = a["size"].as_u64();
            res.description = a["caption"].as_str().map(str::to_owned);
            links.push(ContentBlock::resource_link(res));
        }
    }
    r.content.extend(links);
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

    /// The stored bytes of blob `hex` (64 lower-case hex) and its sniffed
    /// type, checked against the hash; at most `cap` bytes. The caller has
    /// checked the reader's scope.
    pub(crate) fn stored_bytes(&self, hex: &str, cap: u64) -> Result<(String, Vec<u8>), ReadErr> {
        let rec = self
            .store
            .read(|v, _| v.blobs.get(hex).map(|b| (b.size, b.mime.clone())));
        let (size, mime) = rec.ok_or(ReadErr::NotFound)?;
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
        // a remote caller never reads this machine's files
        let paths_ok = who.scopes.is_none();
        let mut srcs = Vec::new();
        let mut errs = Vec::new();
        for (i, f) in files.iter().enumerate() {
            let at = format!("/files/{i}");
            match (f.get("path"), f.get("base64")) {
                (Some(Value::String(_)), None) if !paths_ok => errs.push(err(
                    format!("{at}/path"),
                    "not_permitted",
                    format!("a remote connection cannot upload by path; send the file as base64, or {BRIDGE_HINT}"),
                )),
                (Some(Value::String(p)), None) => {
                    if f.get("filename").is_some() {
                        errs.push(err(format!("{at}/filename"), "invalid_argument", "filename goes with base64; a path upload is named by its path".into()));
                        continue;
                    }
                    match up.open_path(p) {
                        Ok((file, _)) if file.metadata().is_ok_and(|m| m.len() == 0) => {
                            errs.push(err(format!("{at}/path"), "invalid_argument", EMPTY.into()));
                        }
                        Ok((file, name)) => match flynnos_links::filename_ok(&name) {
                            Ok(()) => srcs.push(Src::File(file, name)),
                            Err(m) => errs.push(err(format!("{at}/path"), "invalid_argument", format!("the file's name cannot be shown: {m}"))),
                        },
                        Err((code, m)) => errs.push(err(format!("{at}/path"), code, m)),
                    }
                }
                (None, Some(Value::String(b))) => {
                    let Some(name) = f.get("filename").and_then(Value::as_str) else {
                        errs.push(err(
                            format!("{at}/filename"),
                            "invalid_argument",
                            "filename is required with base64 (a string): the name the file is shown under, like notes.md".into(),
                        ));
                        continue;
                    };
                    let name = name.to_owned();
                    if let Err(m) = flynnos_links::filename_ok(&name) {
                        errs.push(err(
                            format!("{at}/filename"),
                            "invalid_argument",
                            bad_filename(&name, &m),
                        ));
                        continue;
                    }
                    // 4 characters carry 3 bytes: refuse before decoding
                    if b.len() / 4 * 3 > MAX_INLINE + 3 {
                        errs.push(err(format!("{at}/base64"), "payload_too_large", format!("inline files are at most {MAX_INLINE} bytes")));
                        continue;
                    }
                    match base64_decode(b) {
                        // FT-601: an empty upload is almost always a failed read
                        Some(d) if d.is_empty() => errs.push(err(format!("{at}/base64"), "invalid_argument", EMPTY.into())),
                        Some(d) if d.len() <= MAX_INLINE => srcs.push(Src::Bytes(d, name)),
                        Some(_) => errs.push(err(format!("{at}/base64"), "payload_too_large", format!("inline files are at most {MAX_INLINE} bytes"))),
                        None => errs.push(err(format!("{at}/base64"), "invalid_argument", "base64 does not decode (standard alphabet, + and /)".into())),
                    }
                }
                _ => errs.push(err(
                    at,
                    "invalid_argument",
                    "each file is {\"path\":\"/abs/file\"} or {\"base64\":\"...\",\"filename\":\"a.png\"}"
                        .into(),
                )),
            }
        }
        if let Some(e) = errs.iter().find(|e| e.code != "invalid_argument") {
            let code = e.code;
            return write_refused(
                op,
                code,
                e.message.clone(),
                json!({"problems": errs.iter().map(|e| json!({"path": e.argument, "code": e.code, "message": e.message})).collect::<Vec<_>>()}),
                json!({}),
            );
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
        for (s, r) in srcs.into_iter().zip(&recs) {
            let put = match s {
                Src::File(f, _) => store.put(f.take(up.max_file + 1)),
                Src::Bytes(b, _) => store.put_bytes(&b),
            }
            .map_err(StoreErr::Blob)?;
            if put.id.hex() != r.hash {
                return Err(StoreErr::Changed);
            }
        }
        let done = self.tron.record_blobs_named(who, &recs, &names, key);
        // ingest: previews are made in the background, by the host
        if let (Ok(Done::Applied(_)), Some(p)) = (&done, &self.previews) {
            for r in &recs {
                p.request(&r.hash, &r.mime);
            }
        }
        Ok((recs, done))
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

    fn blob_error(&self, op: &str, e: flynnos_blobs::Error) -> CallToolResult {
        use flynnos_blobs::Error as E;
        let (code, msg) = match &e {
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
        };
        write_refused(op, code, msg, json!({}), json!({}))
    }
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
}

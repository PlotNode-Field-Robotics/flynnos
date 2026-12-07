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
use flynnos_items::store::BlobIn;
use flynnos_tron::Done;
use rmcp::model::{CallToolResult, ContentBlock, Resource};
use serde_json::{Value, json};
use std::io::Read;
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
    /// The blob store root (`<data_dir>/blobs`).
    pub dir: PathBuf,
    /// Directories a `{path}` upload may read from, canonical. Empty: path
    /// uploads are refused.
    pub roots: Vec<PathBuf>,
    pub max_file: u64,
    pub max_total: u64,
}

impl Uploads {
    /// `roots` are made canonical here; one that does not exist is an error.
    pub fn new(dir: PathBuf, roots: &[PathBuf]) -> Result<Uploads, String> {
        let mut out = Vec::new();
        for r in roots {
            let c = std::fs::canonicalize(r)
                .map_err(|e| format!("upload root {}: {e}", r.display()))?;
            if !c.is_dir() {
                return Err(format!("upload root {} is not a directory", r.display()));
            }
            out.push(c);
        }
        let d = flynnos_blobs::StoreConfig::default();
        Ok(Uploads {
            dir,
            roots: out,
            max_file: d.max_file_bytes,
            max_total: d.max_total_bytes,
        })
    }

    /// The canonical file `p` names, if it is a regular file under a root.
    /// Symlinks are followed first, so a link out of a root is refused.
    fn allowed(&self, p: &str) -> Result<PathBuf, (&'static str, String)> {
        let path = Path::new(p);
        if !path.is_absolute() {
            return Err(("invalid_argument", "path must be absolute".into()));
        }
        if self.roots.is_empty() {
            return Err((
                "not_permitted",
                "no upload roots are configured on this server (flynnos-mcp --upload-root DIR); send the file as base64 instead".into(),
            ));
        }
        let c = std::fs::canonicalize(path)
            .map_err(|_| ("not_found", format!("{p} does not exist or cannot be read")))?;
        if !self.roots.iter().any(|r| c.starts_with(r)) {
            return Err((
                "not_permitted",
                format!("{p} is outside the configured upload roots"),
            ));
        }
        if !c.is_file() {
            return Err(("invalid_argument", format!("{p} is not a regular file")));
        }
        Ok(c)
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
    Path(PathBuf, String),
    Bytes(Vec<u8>, String),
}

fn err(argument: String, code: &'static str, message: String) -> ArgError {
    ArgError {
        argument,
        code,
        message,
    }
}

/// The attachment rows of item `id` (live `attachment` links, link order).
pub fn attachment_rows(v: &View, id: u64) -> Vec<Value> {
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
            });
            if let Some(c) = meta.and_then(|m| m.get("caption")) {
                j["caption"] = c.clone();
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

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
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
        let mut srcs = Vec::new();
        let mut errs = Vec::new();
        for (i, f) in files.iter().enumerate() {
            let at = format!("/files/{i}");
            match (f.get("path"), f.get("base64")) {
                (Some(Value::String(p)), None) => match up.allowed(p) {
                    Ok(c) => {
                        let name = c
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "file".into());
                        srcs.push(Src::Path(c, name));
                    }
                    Err((code, m)) => errs.push(err(format!("{at}/path"), code, m)),
                },
                (None, Some(Value::String(b))) => {
                    let name = f["filename"].as_str().unwrap_or("").to_owned();
                    if name.is_empty() {
                        errs.push(err(
                            format!("{at}/filename"),
                            "invalid_argument",
                            "filename is required with base64".into(),
                        ));
                        continue;
                    }
                    // 4 characters carry 3 bytes: refuse before decoding
                    if b.len() / 4 * 3 > MAX_INLINE + 3 {
                        errs.push(err(format!("{at}/base64"), "payload_too_large", format!("inline files are at most {MAX_INLINE} bytes; put bigger ones under an upload root and send the path")));
                        continue;
                    }
                    match base64_decode(b) {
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
        // bytes first (content-addressed, so a retry stores nothing new),
        // then one ledger batch for the hashes not yet recorded
        let store = match up.open() {
            Ok(s) => s,
            Err(e) => return self.blob_error(op, e),
        };
        let mut stored = Vec::new();
        for s in &srcs {
            let (put, name) = match s {
                Src::Path(p, name) => {
                    let f = match std::fs::File::open(p) {
                        Ok(f) => f,
                        Err(e) => return self.blob_error(op, e.into()),
                    };
                    (store.put(f.take(up.max_file + 1)), name)
                }
                Src::Bytes(b, name) => (store.put_bytes(b), name),
            };
            match put {
                Ok(o) => stored.push((o, name.clone())),
                Err(e) => return self.blob_error(op, e),
            }
        }
        drop(store);
        let recs: Vec<BlobIn> = stored
            .iter()
            .map(|(o, _)| BlobIn {
                hash: o.id.hex(),
                size: o.size,
                mime: flynnos_blobs::sniff_media_type(&o.head).to_owned(),
            })
            .collect();
        let key = args["idempotency_key"].as_str().unwrap_or("").to_owned();
        let rows = |existed: &[bool]| -> Vec<Value> {
            recs.iter()
                .zip(&stored)
                .zip(existed)
                .map(|((r, (_, name)), ex)| {
                    json!({"blob": format!("blob:sha256:{}", r.hash), "size": r.size, "mime": r.mime,
                        "filename": name, "existed": ex, "resource_link": blob_uri(&r.hash)})
                })
                .collect()
        };
        match self.tron.record_blobs(&self.principal(&actor), &recs, &key) {
            Ok(Done::Applied((existed, c))) => {
                let blobs = rows(&existed);
                let mws = json!({"shape": "write-result/0.1", "outcome": "applied", "repeat": "same_key", "operation": op,
                    "applied_count": blobs.len(), "changed": ["/blobs"],
                    "items": blobs.iter().map(|b| json!({"id": b["blob"], "outcome": "applied"})).collect::<Vec<_>>()});
                write_done(
                    mws,
                    json!({"ledger": {"receipt": format!("rc-{}", c.no), "first_seq": c.first_seq, "records": c.count, "head": c.head}, "blobs": blobs}),
                    &format!(
                        "Stored {} file(s). Attach one with plan: {{\"op\":\"attach\",\"id\":\"FT-1\",\"blob\":\"<blob>\",\"filename\":\"<name>\"}}.\nSend the call again only with the same idempotency_key {key:?}.",
                        recs.len()
                    ),
                    false,
                )
            }
            Ok(Done::Replay { rc, .. }) => {
                let blobs = rows(&vec![true; recs.len()]);
                let mws = json!({"shape": "write-result/0.1", "outcome": "applied", "repeat": "same_key", "operation": op, "replayed": true,
                    "first_receipt": format!("rc-{rc}")});
                write_done(
                    mws,
                    json!({"blobs": blobs}),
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
    fn base64_round_trips_and_refuses_junk() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVsbG8").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVs\nbG8h").unwrap(), b"hello!");
        assert_eq!(base64_decode("").unwrap(), b"");
        assert!(base64_decode("a").is_none());
        assert!(base64_decode("aG=s").is_none());
        assert!(base64_decode("aGVsbG8*").is_none());
    }
}

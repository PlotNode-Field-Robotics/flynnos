//! The export/import archive: the data dir as one verified file, for the
//! Mac to ARCADE move (or any backup).
//!
//! Format (version 1, integers big-endian), written and read as a stream:
//!
//! ```text
//! file    = "FLYNNOSX" version:u32(=1) entry* trailer
//! entry   = path_len:u16(>0) path size:u64 content sha256(content):32
//! trailer = 0:u16 count:u32 sha256(every byte before this hash):32
//! ```
//!
//! Paths are relative, `/` separated, with no `.`/`..`/empty parts. Only
//! regular files are archived (the lock file is left out). Every file has its
//! own hash and the whole stream has one more, so a flipped bit, a truncated
//! copy or a stray appended byte is caught before anything is extracted.

use crate::logging::json_string;
use disc_sha256::Sha256;
use flynnos_platform::lock::{LOCK_FILE, create_private_dir};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Present in a data dir while an import is unfinished; `run` and `export` refuse such a dir.
pub const IMPORT_MARKER: &str = "IMPORT-INCOMPLETE";
/// Where an import unpacks before moving into place (inside the data dir, so the same filesystem).
pub const IMPORT_STAGING: &str = ".import-staging";

/// The preview cache beside the blob store.
const PREVIEWS_DIR: &str = "previews";

const MAGIC: &[u8; 8] = b"FLYNNOSX";
const VERSION: u32 = 1;
const MAX_PATH: usize = 1024;

#[derive(Debug)]
pub enum ArchiveError {
    Io(io::Error),
    /// Not an archive, or damaged, or tampered with.
    Bad(String),
    /// A file in the data dir cannot be archived.
    Unsupported(String),
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArchiveError::Io(e) => write!(f, "{e}"),
            ArchiveError::Bad(e) => write!(f, "archive is not valid: {e}"),
            ArchiveError::Unsupported(e) => write!(f, "cannot archive: {e}"),
        }
    }
}

impl std::error::Error for ArchiveError {}

impl From<io::Error> for ArchiveError {
    fn from(e: io::Error) -> Self {
        ArchiveError::Io(e)
    }
}

fn bad<T>(msg: impl Into<String>) -> Result<T, ArchiveError> {
    Err(ArchiveError::Bad(msg.into()))
}

/// What an archive holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub files: u32,
    /// Total content bytes.
    pub bytes: u64,
    /// SHA-256 over the whole stream: the archive's identity. Compare it on
    /// both machines (`import --sha256 <hex>`).
    pub digest: [u8; 32],
}

impl Summary {
    pub fn digest_hex(&self) -> String {
        hex(&self.digest)
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A relative path that stays inside its directory.
pub fn valid_rel_path(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= MAX_PATH
        && !p.contains(['\\', '\0'])
        && p.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}

// ----------------------------------------------------------------- write

struct HashWriter<W: Write> {
    inner: W,
    hash: Sha256,
}

impl<W: Write> HashWriter<W> {
    fn put(&mut self, b: &[u8]) -> io::Result<()> {
        self.hash.update(b);
        self.inner.write_all(b)
    }
}

/// Every regular file under `root`, as sorted relative `/` paths.
fn list_files(root: &Path) -> Result<Vec<String>, ArchiveError> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> Result<(), ArchiveError> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|n| {
                ArchiveError::Unsupported(format!(
                    "file name {n:?} under {} is not valid UTF-8",
                    dir.display()
                ))
            })?;
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let ft = entry.file_type()?;
            if rel == crate::store::MCP_RUN_DIR
                || rel == crate::store::LEDGER_LOCK
                || rel == crate::portal_show::SHOW_DIR
            {
                // the MCP socket and its log, and the ledger's lock: runtime
                // state, not data
                continue;
            }
            if rel == crate::store::AUTH_DIR || rel == crate::store::SECRETS_DIR {
                // remote MCP grants, the owner PIN hash, device secrets and
                // the service's SSH key: never leave the box
                continue;
            }
            if rel == PREVIEWS_DIR {
                // a cache that rebuilds itself. It holds pictures and text
                // made from stored files, which a forget must be able to end
                continue;
            }
            if ft.is_dir() {
                walk(&entry.path(), &rel, out)?;
            } else if ft.is_file() {
                if rel == LOCK_FILE {
                    continue;
                }
                if !valid_rel_path(&rel) {
                    return Err(ArchiveError::Unsupported(format!("odd file name {rel:?}")));
                }
                out.push(rel);
            } else {
                return Err(ArchiveError::Unsupported(format!(
                    "{rel} is not a regular file or directory"
                )));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(root, "", &mut out)?;
    out.sort();
    Ok(out)
}

/// Archive every file of `data_dir` into `out` (a new file, mode 0600). The
/// caller must hold the data-dir lock so nothing changes underneath.
pub fn export(data_dir: &Path, out: &Path) -> Result<Summary, ArchiveError> {
    let files = list_files(data_dir)?;
    let target = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(out)?;
    let mut bw = BufWriter::new(target);
    let s = write_archive(data_dir, &files, &mut bw)?;
    bw.flush()?;
    bw.get_ref().sync_all()?;
    Ok(s)
}

/// Archive every file of `data_dir` into any writer (the kernel's online
/// export path; K-1 stub). A file that changes while it is read is refused,
/// never archived half.
pub fn export_to(data_dir: &Path, out: &mut dyn Write) -> Result<Summary, ArchiveError> {
    let files = list_files(data_dir)?;
    let s = write_archive(data_dir, &files, out)?;
    out.flush()?;
    Ok(s)
}

fn write_archive(
    data_dir: &Path,
    files: &[String],
    out: &mut dyn Write,
) -> Result<Summary, ArchiveError> {
    let mut w = HashWriter {
        inner: out,
        hash: Sha256::new(),
    };
    w.put(MAGIC)?;
    w.put(&VERSION.to_be_bytes())?;
    let mut total = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    for rel in files {
        let path = data_dir.join(rel);
        // a file forgotten after the list was made: no half archive
        let mut src = File::open(&path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => ArchiveError::Unsupported(format!(
                "{rel} was removed while the export ran; run it again"
            )),
            _ => e.into(),
        })?;
        let size = src.metadata()?.len();
        w.put(&(rel.len() as u16).to_be_bytes())?;
        w.put(rel.as_bytes())?;
        w.put(&size.to_be_bytes())?;
        let mut h = Sha256::new();
        let mut left = size;
        while left > 0 {
            let want = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            let n = src.read(&mut buf[..want])?;
            if n == 0 {
                return Err(ArchiveError::Unsupported(format!(
                    "{rel} shrank while being read"
                )));
            }
            h.update(&buf[..n]);
            w.put(&buf[..n])?;
            left -= n as u64;
        }
        if src.read(&mut [0u8; 1])? != 0 {
            return Err(ArchiveError::Unsupported(format!(
                "{rel} grew while being read"
            )));
        }
        w.put(&h.finalize())?;
        total += size;
    }
    w.put(&0u16.to_be_bytes())?;
    w.put(&(files.len() as u32).to_be_bytes())?;
    let digest = w.hash.finalize();
    w.inner.write_all(&digest)?;
    Ok(Summary {
        files: files.len() as u32,
        bytes: total,
        digest,
    })
}

// ------------------------------------------------------------------ read

struct HashReader<R: Read> {
    inner: R,
    hash: Sha256,
}

impl<R: Read> HashReader<R> {
    fn take(&mut self, n: usize) -> Result<Vec<u8>, ArchiveError> {
        let mut b = vec![0u8; n];
        self.fill(&mut b)?;
        Ok(b)
    }

    fn fill(&mut self, b: &mut [u8]) -> Result<(), ArchiveError> {
        self.inner.read_exact(b).map_err(|e| {
            if e.kind() == io::ErrorKind::UnexpectedEof {
                ArchiveError::Bad("archive is truncated".into())
            } else {
                ArchiveError::Io(e)
            }
        })?;
        self.hash.update(b);
        Ok(())
    }

    fn u16(&mut self) -> Result<u16, ArchiveError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
}

/// Read the archive once. For each file, `sink` gets the relative path, the
/// size, and a reader over exactly its content; it must read all of it. The
/// per-file and whole-stream hashes are checked as we go.
fn read_all(
    archive: &Path,
    mut sink: impl FnMut(&str, u64, &mut dyn Read) -> Result<(), ArchiveError>,
) -> Result<Summary, ArchiveError> {
    let mut r = HashReader {
        inner: BufReader::new(File::open(archive)?),
        hash: Sha256::new(),
    };
    if r.take(8)? != MAGIC {
        return bad("wrong magic (not a FlynnOS export)");
    }
    let v = r.take(4)?;
    if u32::from_be_bytes([v[0], v[1], v[2], v[3]]) != VERSION {
        return bad("unsupported archive version");
    }
    let (mut files, mut bytes) = (0u32, 0u64);
    let mut seen = std::collections::BTreeSet::new();
    loop {
        let plen = usize::from(r.u16()?);
        if plen == 0 {
            break;
        }
        let path = String::from_utf8(r.take(plen)?).or_else(|_| bad("file name is not UTF-8"))?;
        if !valid_rel_path(&path) {
            return bad(format!("unsafe file name {path:?}"));
        }
        let top = path.split('/').next().unwrap_or("");
        if [
            LOCK_FILE,
            IMPORT_MARKER,
            IMPORT_STAGING,
            crate::store::MCP_RUN_DIR,
            crate::portal_show::SHOW_DIR,
            crate::store::AUTH_DIR,
            crate::store::SECRETS_DIR,
        ]
        .contains(&top)
        {
            return bad(format!(
                "{path} uses a name reserved for the data dir itself"
            ));
        }
        if !seen.insert(path.clone()) {
            return bad(format!("{path} appears twice"));
        }
        let s = r.take(8)?;
        let size = u64::from_be_bytes(s.try_into().expect("8 bytes"));
        let mut h = Sha256::new();
        {
            let mut content = Content {
                r: &mut r,
                left: size,
                h: &mut h,
            };
            sink(&path, size, &mut content)?;
            if content.left != 0 {
                return Err(ArchiveError::Io(io::Error::other(
                    "file content not fully read",
                )));
            }
        }
        let want = r.take(32)?;
        if h.finalize()[..] != want[..] {
            return bad(format!("{path} fails its checksum"));
        }
        files += 1;
        bytes += size;
    }
    let c = r.take(4)?;
    if u32::from_be_bytes([c[0], c[1], c[2], c[3]]) != files {
        return bad("file count does not match");
    }
    let digest = std::mem::replace(&mut r.hash, Sha256::new()).finalize();
    let mut tail = [0u8; 32];
    r.inner
        .read_exact(&mut tail)
        .map_err(|_| ArchiveError::Bad("archive is truncated".into()))?;
    if tail != digest {
        return bad("whole-archive checksum fails");
    }
    if r.inner.read(&mut [0u8; 1])? != 0 {
        return bad("extra bytes after the end");
    }
    Ok(Summary {
        files,
        bytes,
        digest,
    })
}

struct Content<'a, R: Read> {
    r: &'a mut HashReader<R>,
    left: u64,
    h: &'a mut Sha256,
}

impl<R: Read> Read for Content<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Ok(0);
        }
        let want = buf
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let n = self.r.inner.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "archive is truncated",
            ));
        }
        self.r.hash.update(&buf[..n]);
        self.h.update(&buf[..n]);
        self.left -= n as u64;
        Ok(n)
    }
}

/// Check every hash in `archive` without extracting anything.
pub fn verify(archive: &Path) -> Result<Summary, ArchiveError> {
    read_all(archive, |_, _, content| {
        io::copy(content, &mut io::sink())?;
        Ok(())
    })
}

/// Verify `archive`, then write its files under `dest` (which must exist and
/// hold nothing but the lock file). On any failure everything written is removed.
pub fn extract(archive: &Path, dest: &Path) -> Result<Summary, ArchiveError> {
    let summary = verify(archive)?;
    let mut written: Vec<PathBuf> = Vec::new();
    let result = read_all(archive, |rel, _, content| {
        let path = dest.join(rel);
        if let Some(parent) = path.parent() {
            create_private_dir(parent)?;
        }
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        written.push(path);
        io::copy(content, &mut f)?;
        f.sync_all()?;
        Ok(())
    });
    match result {
        Ok(again) if again == summary => {
            sync_dirs(dest)?;
            Ok(summary)
        }
        Ok(_) => {
            remove_written(dest);
            bad("archive changed while being read")
        }
        Err(e) => {
            remove_written(dest);
            Err(e)
        }
    }
}

/// fsync `dir` and every directory below it.
fn sync_dirs(dir: &Path) -> io::Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            sync_dirs(&e.path())?;
        }
    }
    File::open(dir)?.sync_all()
}

/// Whether `data_dir` holds the leftovers of an import that did not finish.
pub fn import_unfinished(data_dir: &Path) -> bool {
    data_dir.join(IMPORT_MARKER).exists() || data_dir.join(IMPORT_STAGING).exists()
}

/// Remove everything under `dest` except the lock file. Only called on a dir
/// that was empty when the import started.
pub fn remove_written(dest: &Path) {
    if let Ok(rd) = fs::read_dir(dest) {
        for e in rd.flatten() {
            if e.file_name() == LOCK_FILE {
                continue;
            }
            let p = e.path();
            let _ = if e.file_type().is_ok_and(|t| t.is_dir()) {
                fs::remove_dir_all(&p)
            } else {
                fs::remove_file(&p)
            };
        }
    }
}

/// One JSON line describing a summary, for scripts.
pub fn summary_json(s: &Summary) -> String {
    format!(
        "{{\"files\":{},\"bytes\":{},\"sha256\":{}}}",
        s.files,
        s.bytes,
        json_string(&s.digest_hex())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::tmpdir;

    fn sample(dir: &Path) {
        fs::create_dir_all(dir.join("sub/deeper")).unwrap();
        fs::write(dir.join("disc.seg"), b"DISCSEG1 pretend").unwrap();
        fs::write(dir.join("sub/a.txt"), b"alpha").unwrap();
        fs::write(dir.join("sub/deeper/empty"), b"").unwrap();
        fs::write(dir.join(LOCK_FILE), b"123").unwrap();
    }

    fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
        list_files(dir)
            .unwrap()
            .into_iter()
            .map(|p| {
                let b = fs::read(dir.join(&p)).unwrap();
                (p, b)
            })
            .collect()
    }

    #[test]
    fn round_trip_is_exact_and_skips_the_lock() {
        let base = tmpdir("arch-rt");
        let (src, dst, file) = (base.join("src"), base.join("dst"), base.join("x.flynnosx"));
        sample(&src);
        let s = export(&src, &file).unwrap();
        assert_eq!(s.files, 3);
        assert_eq!(s.bytes, 16 + 5);
        assert_eq!(verify(&file).unwrap(), s);
        fs::create_dir_all(&dst).unwrap();
        assert_eq!(extract(&file, &dst).unwrap(), s);
        assert_eq!(tree(&src), tree(&dst));
        assert!(!dst.join(LOCK_FILE).exists());
        // Deterministic: the same dir gives the same archive.
        let file2 = base.join("y.flynnosx");
        assert_eq!(export(&src, &file2).unwrap().digest, s.digest);
        assert_eq!(fs::read(&file).unwrap(), fs::read(&file2).unwrap());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_mcp_socket_dir_is_never_archived() {
        let base = tmpdir("arch-mcp");
        let (src, file) = (base.join("src"), base.join("x.flynnosx"));
        sample(&src);
        let run = src.join(crate::store::MCP_RUN_DIR);
        fs::create_dir_all(&run).unwrap();
        fs::write(run.join("hub.log"), b"log").unwrap();
        fs::write(src.join(crate::store::LEDGER_LOCK), b"").unwrap();
        // a live socket is not a regular file: it would refuse the export
        let _sock = std::os::unix::net::UnixListener::bind(run.join("sock")).unwrap();
        let s = export(&src, &file).unwrap();
        assert_eq!(s.files, 3);
        // and the name is the one the MCP hub uses for the store
        assert_eq!(
            flynnos_mcp::hub::run_dir_name(crate::store::STORE_FILE),
            crate::store::MCP_RUN_DIR
        );
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_auth_dir_is_never_archived() {
        let base = tmpdir("arch-auth");
        let (src, file) = (base.join("src"), base.join("x.flynnosx"));
        sample(&src);
        let n = export(&src, &file).unwrap().files;
        let auth = src.join(crate::store::AUTH_DIR);
        fs::create_dir_all(&auth).unwrap();
        fs::write(auth.join("grants.json"), b"{}").unwrap();
        fs::write(auth.join("pin"), b"$argon2id$x").unwrap();
        fs::write(auth.join(".lock"), b"").unwrap();
        let file2 = base.join("y.flynnosx");
        assert_eq!(export(&src, &file2).unwrap().files, n);
        assert_eq!(fs::read(&file).unwrap(), fs::read(&file2).unwrap());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_secrets_dir_is_never_archived_or_imported() {
        let base = tmpdir("arch-secrets");
        let (src, file) = (base.join("src"), base.join("x.flynnosx"));
        sample(&src);
        let n = export(&src, &file).unwrap().files;
        let sec = src.join(crate::store::SECRETS_DIR);
        fs::create_dir_all(sec.join("values")).unwrap();
        fs::create_dir_all(sec.join("ca")).unwrap();
        fs::write(sec.join("values").join("nuc.secret.json"), b"{}").unwrap();
        fs::write(sec.join("ca").join("ca"), b"-----BEGIN-----").unwrap();
        let file2 = base.join("y.flynnosx");
        assert_eq!(export(&src, &file2).unwrap().files, n);
        assert_eq!(fs::read(&file).unwrap(), fs::read(&file2).unwrap());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn every_kind_of_damage_is_caught() {
        let base = tmpdir("arch-bad");
        let (src, file) = (base.join("src"), base.join("x.flynnosx"));
        sample(&src);
        export(&src, &file).unwrap();
        let good = fs::read(&file).unwrap();

        // A flipped bit anywhere fails verify.
        for i in (0..good.len()).step_by(7) {
            let mut b = good.clone();
            b[i] ^= 1;
            fs::write(&file, &b).unwrap();
            assert!(verify(&file).is_err(), "flip at {i} not caught");
        }
        // Truncation at any point fails verify.
        for cut in 0..good.len() {
            fs::write(&file, &good[..cut]).unwrap();
            assert!(verify(&file).is_err(), "cut at {cut} not caught");
        }
        // Extra bytes at the end.
        let mut b = good.clone();
        b.push(0);
        fs::write(&file, &b).unwrap();
        assert!(verify(&file).is_err());
        // Wrong magic.
        fs::write(&file, b"not an archive at all").unwrap();
        assert!(matches!(verify(&file), Err(ArchiveError::Bad(_))));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_damaged_archive_extracts_nothing() {
        let base = tmpdir("arch-noextract");
        let (src, dst, file) = (base.join("src"), base.join("dst"), base.join("x.flynnosx"));
        sample(&src);
        export(&src, &file).unwrap();
        let mut b = fs::read(&file).unwrap();
        let mid = b.len() - 50;
        b[mid] ^= 0xff;
        fs::write(&file, b).unwrap();
        fs::create_dir_all(&dst).unwrap();
        assert!(extract(&file, &dst).is_err());
        assert_eq!(fs::read_dir(&dst).unwrap().count(), 0);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn unsafe_paths_are_rejected() {
        for p in [
            "", "/abs", "../x", "a/../b", "a//b", "a/./b", "a\\b", "a\0b", "a/",
        ] {
            assert!(!valid_rel_path(p), "{p:?}");
        }
        for p in ["a", "a/b.c", "disc.seg", ".hidden"] {
            assert!(valid_rel_path(p), "{p:?}");
        }
    }

    #[test]
    fn a_hostile_archive_with_a_traversal_path_is_refused() {
        let base = tmpdir("arch-evil");
        let file = base.join("evil.flynnosx");
        write_archive_naming(&file, "../escape");
        let err = verify(&file).unwrap_err();
        assert!(err.to_string().contains("unsafe file name"), "{err}");
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn reserved_top_level_names_are_refused() {
        let base = tmpdir("arch-reserved");
        let file = base.join("r.flynnosx");
        for name in [
            "flynnosd.lock",
            "IMPORT-INCOMPLETE",
            ".import-staging",
            ".import-staging/disc.seg",
            "auth/grants.json",
            "auth/pin",
            "secrets/values/nuc.secret.json",
            "secrets/ca/ca",
        ] {
            write_archive_naming(&file, name);
            let err = verify(&file).unwrap_err();
            assert!(err.to_string().contains("reserved"), "{name}: {err}");
        }
        // The same names deeper down are ordinary files.
        write_archive_naming(&file, "sub/flynnosd.lock");
        verify(&file).unwrap();
        fs::remove_dir_all(&base).unwrap();
    }

    /// Hand-build a well-formed (all hashes right) one-file archive.
    fn write_archive_naming(file: &Path, name: &str) {
        let _ = fs::remove_file(file);
        let mut body = Vec::new();
        body.extend_from_slice(MAGIC);
        body.extend_from_slice(&VERSION.to_be_bytes());
        let name = name.as_bytes();
        body.extend_from_slice(&(name.len() as u16).to_be_bytes());
        body.extend_from_slice(name);
        body.extend_from_slice(&1u64.to_be_bytes());
        body.push(b'x');
        body.extend_from_slice(&disc_sha256::sha256(b"x"));
        body.extend_from_slice(&0u16.to_be_bytes());
        body.extend_from_slice(&1u32.to_be_bytes());
        let d = disc_sha256::sha256(&body);
        body.extend_from_slice(&d);
        fs::write(file, &body).unwrap();
    }

    #[test]
    fn export_refuses_to_overwrite() {
        let base = tmpdir("arch-over");
        let (src, file) = (base.join("src"), base.join("x.flynnosx"));
        sample(&src);
        export(&src, &file).unwrap();
        assert!(matches!(export(&src, &file), Err(ArchiveError::Io(_))));
        fs::remove_dir_all(&base).unwrap();
    }
}

//! Small file helpers: whole-file replace through a temporary file and a
//! rename, append-only JSON lines, and capped reads. Every file Kora writes
//! is 0600 in a 0700 folder: device logs are scrubbed, but still Flynn's.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Make `dir` (and its parents) with mode 0700.
pub fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

/// Replace `path` with `bytes`: written to a temporary file beside it,
/// synced, then renamed over, so a crash leaves the old or the new file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    sync_parent(path)
}

/// Sync the folder holding `path`, so a rename into it survives a crash.
fn sync_parent(path: &Path) -> std::io::Result<()> {
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    File::open(dir)?.sync_all()
}

/// Append one JSON line.
pub fn append_line(path: &Path, value: &impl serde::Serialize) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(value).map_err(std::io::Error::other)?;
    line.push(b'\n');
    let mut f = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(&line)
}

/// Append several lines with one open and one write: all of them or (on an
/// error) possibly none; never half a line.
pub fn append_lines<T: serde::Serialize>(path: &Path, values: &[T]) -> std::io::Result<()> {
    let mut buf = Vec::new();
    for v in values {
        buf.extend(serde_json::to_vec(v).map_err(std::io::Error::other)?);
        buf.push(b'\n');
    }
    let mut f = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(&buf)
}

/// Read a whole small file, refusing one over `max` bytes or one that is not
/// a regular file (a link is not followed).
pub fn read_capped(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut buf = Vec::new();
    f.take(max + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > max {
        return Err(std::io::Error::other("file too large"));
    }
    Ok(buf)
}

/// The file's bytes, through gzip when its name ends in `.gz` (FT-838:
/// past day files of raw events are kept gzipped).
pub fn plain_or_gz(path: &Path, f: File) -> Box<dyn Read> {
    if path.extension().is_some_and(|e| e == "gz") {
        Box::new(flate2::read::MultiGzDecoder::new(BufReader::new(f)))
    } else {
        Box::new(f)
    }
}

/// Gzip `path` to `<path>.gz`: written to a temporary file beside it,
/// synced, renamed into place (and the folder synced), and only then is
/// the plain file removed, so a crash leaves the plain file, or the
/// finished `.gz` (with or without the plain file). Mode 0600.
///
/// When `<path>.gz` exists already (a crash after the rename, or a late
/// line appended to the plain file after the day was gzipped), the plain
/// file's lines are added to it as one more gzip member, never thrown
/// away: [`plain_or_gz`] reads every member. A crash replay may repeat
/// lines; readers already skip or tolerate repeats (batch ids are unique).
pub fn gzip_file(path: &Path) -> std::io::Result<()> {
    let mut gz_name = path.as_os_str().to_owned();
    gz_name.push(".gz");
    let gz = std::path::PathBuf::from(gz_name);
    let mut tmp_name = gz.as_os_str().to_owned();
    tmp_name.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp_name);
    let src = File::open(path)?;
    let mut out = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    match File::open(&gz) {
        // Keep what is gzipped already, then add the plain lines.
        Ok(old) => {
            std::io::copy(&mut BufReader::new(old), &mut out)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut enc = flate2::write::GzEncoder::new(out, flate2::Compression::default());
    std::io::copy(&mut BufReader::new(src), &mut enc)?;
    let out = enc.finish()?;
    out.sync_all()?;
    drop(out);
    fs::rename(&tmp, &gz)?;
    if let Some(dir) = gz.parent()
        && let Ok(d) = File::open(dir)
    {
        let _ = d.sync_all();
    }
    fs::remove_file(path)
}

/// Lines skipped by [`read_lines`] since the service started (torn or
/// damaged lines), for the health view.
static SKIPPED_LINES: AtomicU64 = AtomicU64::new(0);

/// How many damaged lines [`read_lines`] has skipped since start.
pub fn skipped_lines() -> u64 {
    SKIPPED_LINES.load(Ordering::Relaxed)
}

/// Every JSON line of a file that parses as `T`, in order. A missing file
/// is empty.
///
/// Lines are read as bytes: a line that is not UTF-8 or not valid JSON
/// for `T` (a torn last line after a crash, a damaged block) is skipped and
/// counted ([`skipped_lines`]), and reading goes on with the next line, so
/// one bad line never hides the rest of the file.
pub fn read_lines<T: serde::de::DeserializeOwned>(path: &Path) -> Vec<T> {
    read_lines_counted(path).0
}

/// [`read_lines`], also returning how many lines were skipped in this file.
pub fn read_lines_counted<T: serde::de::DeserializeOwned>(path: &Path) -> (Vec<T>, u64) {
    let mut out = Vec::new();
    let mut skipped = 0u64;
    let Ok(f) = File::open(path) else {
        return (out, 0);
    };
    let mut r = BufReader::new(plain_or_gz(path, f));
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match r.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            // an I/O error mid-file: what was read so far stands
            Err(_) => {
                skipped += 1;
                break;
            }
        }
        let line = buf.strip_suffix(b"\n").unwrap_or(&buf);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match std::str::from_utf8(line)
            .ok()
            .and_then(|l| serde_json::from_str(l).ok())
        {
            Some(v) => out.push(v),
            None => skipped += 1,
        }
    }
    if skipped > 0 {
        SKIPPED_LINES.fetch_add(skipped, Ordering::Relaxed);
    }
    (out, skipped)
}

/// Call `f` with each non-empty line's bytes (no newline), in order. A
/// missing file has no lines.
pub fn for_each_line(path: &Path, mut f: impl FnMut(&[u8])) -> std::io::Result<()> {
    let file = match File::open(path) {
        Ok(x) => x,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut r = BufReader::new(plain_or_gz(path, file));
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if r.read_until(b'\n', &mut buf)? == 0 {
            return Ok(());
        }
        let line = buf.strip_suffix(b"\n").unwrap_or(&buf);
        if !line.is_empty() {
            f(line);
        }
    }
}

/// Rewrite a JSON-lines file in place, keeping the lines `keep` says yes
/// to (it sees each non-empty line's bytes without the newline, in order,
/// as [`for_each_line`] does; empty lines are dropped). Streamed through a
/// temporary file beside it, synced, then renamed over (and the folder
/// synced), so a crash leaves the old or the new file. A missing file is left missing. Returns
/// (lines kept, lines dropped).
pub fn rewrite_lines(
    path: &Path,
    mut keep: impl FnMut(&[u8]) -> bool,
) -> std::io::Result<(u64, u64)> {
    let f = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(e) => return Err(e),
    };
    let tmp = path.with_extension("rewrite.tmp");
    let mut out = std::io::BufWriter::new(
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?,
    );
    let mut r = BufReader::new(f);
    let mut buf = Vec::new();
    let (mut kept, mut dropped) = (0u64, 0u64);
    loop {
        buf.clear();
        if r.read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        let line = buf.strip_suffix(b"\n").unwrap_or(&buf);
        if !line.is_empty() && keep(line) {
            out.write_all(line)?;
            out.write_all(b"\n")?;
            kept += 1;
        } else {
            dropped += 1;
        }
    }
    let f = out.into_inner().map_err(|e| e.into_error())?;
    f.sync_all()?;
    drop(f);
    fs::rename(&tmp, path)?;
    sync_parent(path)?;
    Ok((kept, dropped))
}

/// The effective uid of this process: the service user under systemd.
#[allow(unsafe_code)]
pub fn effective_uid() -> u32 {
    // SAFETY: geteuid has no arguments and cannot fail.
    unsafe { libc::geteuid() }
}

/// Is an opened file private to this service: a regular file, owned by
/// the user Kora runs as, with no rights for group or others? The error
/// names the problem, never the file's content.
pub fn check_private(meta: &fs::Metadata, what: &str) -> Result<(), String> {
    if !meta.is_file() {
        return Err(format!("{what} is not a regular file"));
    }
    if meta.uid() != effective_uid() {
        return Err(format!(
            "{what} is not owned by the user Kora runs as (chown it to that user)"
        ));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(format!("{what} is open to group or others (chmod 600)"));
    }
    Ok(())
}

/// [`read_capped`] for a secret: also refused unless [`check_private`]
/// passes on the opened file (so it cannot be swapped between the check
/// and the read). A missing file is `NotFound`; any other refusal is an
/// error of kind `PermissionDenied` carrying the reason.
pub fn read_private(path: &Path, max: u64, what: &str) -> std::io::Result<Vec<u8>> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = f.metadata()?;
    check_private(&meta, what)
        .map_err(|m| std::io::Error::new(std::io::ErrorKind::PermissionDenied, m))?;
    let mut buf = Vec::new();
    f.take(max + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > max {
        return Err(std::io::Error::other("file too large"));
    }
    Ok(buf)
}

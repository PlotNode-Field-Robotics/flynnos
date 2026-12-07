//! Tar and tar.gz listing: stream headers, skip data, never extract.

use std::cell::Cell;
use std::io::{self, Read};
use std::rc::Rc;

use flate2::read::MultiGzDecoder;

use super::{
    ArchiveEntry, ArchiveError, ArchiveKind, ArchiveLimits, ArchiveListing, RATIO_FLOOR,
    check_path, looks_like_archive,
};

const BLOCK: usize = 512;
/// Most bytes of pax / GNU long-name data we will hold.
const META_CAP: u64 = 1024 * 1024;

type Check<'a> = &'a mut dyn FnMut(u64) -> Result<(), ArchiveError>;

/// Reader that counts what passes through.
struct Counting<R> {
    inner: R,
    n: Rc<Cell<u64>>,
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let k = self.inner.read(buf)?;
        self.n.set(self.n.get() + k as u64);
        Ok(k)
    }
}

/// List a plain tar.
pub fn list_tar<R: Read>(src: R, limits: &ArchiveLimits) -> Result<ArchiveListing, ArchiveError> {
    let mut ok = |_| Ok(());
    list_impl(src, limits, ArchiveKind::Tar, &mut ok)
}

/// List a tar.gz. The decompressed stream is capped by
/// [`ArchiveLimits::max_total_uncompressed`] and [`ArchiveLimits::max_ratio`]
/// while it is read, so a gzip bomb stops early. A gzip file that is not a
/// tar inside gives `NotAnArchive`.
pub fn list_tar_gz<R: Read>(
    src: R,
    limits: &ArchiveLimits,
) -> Result<ArchiveListing, ArchiveError> {
    let comp = Rc::new(Cell::new(0u64));
    let counted = Counting {
        inner: src,
        n: comp.clone(),
    };
    // every member of a multi-member gzip, not just the first
    let dec = MultiGzDecoder::new(counted);
    let max_ratio = limits.max_ratio;
    let c2 = comp.clone();
    let mut check = move |unc: u64| {
        if unc >= RATIO_FLOOR && unc / c2.get().max(1) > max_ratio {
            Err(ArchiveError::RatioTooHigh { limit: max_ratio })
        } else {
            Ok(())
        }
    };
    let mut l = list_impl(dec, limits, ArchiveKind::TarGz, &mut check)?;
    l.total_compressed = Some(comp.get());
    Ok(l)
}

/// Most metadata headers (pax, GNU long name, global) in a row. Real archives
/// use one or two before an entry.
const MAX_META_RUN: u32 = 16;

struct Stream<R> {
    r: R,
    /// Bytes consumed from the (decompressed) stream.
    pos: u64,
    /// Hard stop on `pos`, whatever the headers say.
    max_pos: u64,
}

impl<R: Read> Stream<R> {
    /// Fill `buf` exactly. `Ok(false)` on a clean end before any byte.
    fn tick(&self, check: Check<'_>) -> Result<(), ArchiveError> {
        if self.pos > self.max_pos {
            return Err(ArchiveError::TooLarge {
                limit: self.max_pos,
            });
        }
        check(self.pos)
    }

    fn block(&mut self, buf: &mut [u8; BLOCK], check: Check<'_>) -> Result<bool, ArchiveError> {
        let mut got = 0;
        while got < BLOCK {
            match self.r.read(&mut buf[got..]) {
                Ok(0) => {
                    return if got == 0 {
                        Ok(false)
                    } else {
                        Err(ArchiveError::Truncated)
                    };
                }
                Ok(n) => got += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
        self.pos += BLOCK as u64;
        // Every block counts, so header-only streams cannot dodge the caps.
        self.tick(check)?;
        Ok(true)
    }

    /// Discard `n` bytes, checking the caps every 64 KiB.
    fn skip(&mut self, mut n: u64, check: Check<'_>) -> Result<(), ArchiveError> {
        let mut sink = [0u8; 64 * 1024];
        while n > 0 {
            let want = n.min(sink.len() as u64) as usize;
            match self.r.read(&mut sink[..want]) {
                Ok(0) => return Err(ArchiveError::Truncated),
                Ok(k) => {
                    n -= k as u64;
                    self.pos += k as u64;
                    self.tick(check)?;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    fn read_data(&mut self, size: u64, check: Check<'_>) -> Result<Vec<u8>, ArchiveError> {
        if size > META_CAP {
            return Err(ArchiveError::Malformed("oversized header record".into()));
        }
        let mut v = vec![0u8; size as usize];
        self.r.read_exact(&mut v)?;
        self.pos += size;
        self.tick(check)?;
        self.skip(pad(size), check)?;
        Ok(v)
    }
}

fn pad(size: u64) -> u64 {
    (BLOCK as u64 - size % BLOCK as u64) % BLOCK as u64
}

fn field(h: &[u8; BLOCK], a: usize, b: usize) -> &[u8] {
    let f = &h[a..b];
    let end = f.iter().position(|&c| c == 0).unwrap_or(f.len());
    &f[..end]
}

fn parse_num(f: &[u8]) -> Option<u64> {
    if f.first().is_some_and(|b| b & 0x80 != 0) {
        // GNU base-256: big-endian, top bit is the marker.
        let mut v: u64 = (f[0] & 0x7f) as u64;
        for &b in &f[1..] {
            v = v.checked_mul(256)?.checked_add(b as u64)?;
        }
        return Some(v);
    }
    let s: Vec<u8> = f
        .iter()
        .copied()
        .take_while(|&c| c != 0)
        .filter(|&c| c != b' ')
        .collect();
    if s.is_empty() {
        return Some(0);
    }
    let mut v: u64 = 0;
    for c in s {
        if !(b'0'..=b'7').contains(&c) {
            return None;
        }
        v = v.checked_mul(8)?.checked_add((c - b'0') as u64)?;
    }
    Some(v)
}

fn checksum_ok(h: &[u8; BLOCK]) -> bool {
    let Some(stored) = parse_num(&h[148..156]) else {
        return false;
    };
    let sum: u64 = h
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            if (148..156).contains(&i) {
                32
            } else {
                b as u64
            }
        })
        .sum();
    sum == stored
}

/// Pax records: `<len> <key>=<value>\n`. Returns (path, size) overrides.
fn parse_pax(data: &[u8]) -> Result<(Option<String>, Option<u64>), ArchiveError> {
    let bad = || ArchiveError::Malformed("bad pax record".into());
    let (mut path, mut size) = (None, None);
    let mut at = 0;
    while at < data.len() {
        let sp = data[at..].iter().position(|&c| c == b' ').ok_or_else(bad)?;
        let len: usize = std::str::from_utf8(&data[at..at + sp])
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or_else(bad)?;
        if len <= sp + 1 || at + len > data.len() {
            return Err(bad());
        }
        let rec = &data[at + sp + 1..at + len];
        let rec = rec.strip_suffix(b"\n").unwrap_or(rec);
        if let Some(eq) = rec.iter().position(|&c| c == b'=') {
            let (k, v) = (&rec[..eq], &rec[eq + 1..]);
            if k == b"path" {
                path = Some(String::from_utf8_lossy(v).into_owned());
            } else if k == b"size" {
                size = Some(
                    std::str::from_utf8(v)
                        .ok()
                        .and_then(|s| s.parse().ok())
                        .ok_or_else(bad)?,
                );
            }
        }
        at += len;
    }
    Ok((path, size))
}

fn list_impl<R: Read>(
    src: R,
    limits: &ArchiveLimits,
    kind: ArchiveKind,
    check: Check<'_>,
) -> Result<ArchiveListing, ArchiveError> {
    let mut s = Stream {
        r: src,
        pos: 0,
        max_pos: limits.max_total_uncompressed,
    };
    let mut meta_run = 0u32;
    let mut entries: Vec<ArchiveEntry> = Vec::new();
    let mut total: u64 = 0;
    let mut long_name: Option<String> = None;
    let mut pax_path: Option<String> = None;
    let mut pax_size: Option<u64> = None;
    let mut h = [0u8; BLOCK];
    let mut first = true;
    loop {
        let got = match s.block(&mut h, check) {
            Ok(g) => g,
            // Not even a whole first block: not a tar (or not gzip).
            Err(ArchiveError::Io(_) | ArchiveError::Malformed(_) | ArchiveError::Truncated)
                if first =>
            {
                return Err(ArchiveError::NotAnArchive);
            }
            Err(e) => return Err(e),
        };
        if !got {
            if first {
                return Err(ArchiveError::NotAnArchive);
            }
            break;
        }
        if h.iter().all(|&b| b == 0) {
            if first {
                return Err(ArchiveError::NotAnArchive);
            }
            break;
        }
        if !checksum_ok(&h) {
            return Err(if first {
                ArchiveError::NotAnArchive
            } else {
                ArchiveError::Malformed("bad header checksum".into())
            });
        }
        first = false;
        let mut size = parse_num(&h[124..136])
            .ok_or_else(|| ArchiveError::Malformed("bad size field".into()))?;
        let typ = h[156];
        if matches!(typ, b'x' | b'g' | b'K' | b'L') {
            meta_run += 1;
            if meta_run > MAX_META_RUN {
                return Err(ArchiveError::Malformed(
                    "too many metadata headers in a row".into(),
                ));
            }
        } else {
            meta_run = 0;
        }
        match typ {
            b'x' => {
                let data = s.read_data(size, check)?;
                let (p, sz) = parse_pax(&data)?;
                pax_path = p.or(pax_path);
                pax_size = sz.or(pax_size);
                continue;
            }
            b'g' | b'K' => {
                // Global pax and long link targets: not needed for a listing.
                if size > META_CAP {
                    return Err(ArchiveError::Malformed("oversized header record".into()));
                }
                s.skip(size + pad(size), check)?;
                continue;
            }
            b'L' => {
                if size > limits.max_path_len as u64 {
                    return Err(ArchiveError::UnsafePath("overlong name".into()));
                }
                let data = s.read_data(size, check)?;
                let end = data.iter().position(|&c| c == 0).unwrap_or(data.len());
                long_name = Some(String::from_utf8_lossy(&data[..end]).into_owned());
                continue;
            }
            _ => {}
        }
        let mut name = String::from_utf8_lossy(field(&h, 0, 100)).into_owned();
        if &h[257..262] == b"ustar" {
            let prefix = field(&h, 345, 500);
            if !prefix.is_empty() {
                name = format!("{}/{name}", String::from_utf8_lossy(prefix));
            }
        }
        if let Some(p) = pax_path.take() {
            name = p;
        }
        if let Some(l) = long_name.take() {
            name = l;
        }
        if let Some(z) = pax_size.take() {
            size = z;
        }
        check_path(&name, limits)?;
        if entries.len() >= limits.max_entries {
            return Err(ArchiveError::TooManyEntries {
                limit: limits.max_entries,
            });
        }
        let is_dir = match typ {
            b'5' => true,
            b'1' | b'2' => return Err(ArchiveError::Link(name)),
            b'3' | b'4' | b'6' => return Err(ArchiveError::SpecialFile(name)),
            _ => name.ends_with('/'),
        };
        if typ == b'5' && size != 0 {
            return Err(ArchiveError::Malformed("directory with data".into()));
        }
        let data_len = size;
        total = total.saturating_add(data_len);
        if total > limits.max_total_uncompressed {
            return Err(ArchiveError::TooLarge {
                limit: limits.max_total_uncompressed,
            });
        }
        s.skip(data_len.saturating_add(pad(data_len)), check)?;
        entries.push(ArchiveEntry {
            looks_like_archive: looks_like_archive(&name),
            path: name,
            size: data_len,
            compressed_size: None,
            is_dir,
            encrypted: false,
        });
    }
    s.tick(check)?;
    Ok(ArchiveListing {
        kind,
        entries,
        total_uncompressed: total,
        total_compressed: None,
    })
}

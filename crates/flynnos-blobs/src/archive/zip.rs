//! Zip listing from the central directory only.

use std::io::{Read, Seek, SeekFrom};

use super::{
    ArchiveEntry, ArchiveError, ArchiveKind, ArchiveLimits, ArchiveListing, RATIO_FLOOR,
    check_path, looks_like_archive,
};

const EOCD_SIG: u32 = 0x0605_4b50;
const EOCD64_SIG: u32 = 0x0606_4b50;
const LOC64_SIG: u32 = 0x0706_4b50;
const CEN_SIG: u32 = 0x0201_4b50;

fn u16at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn u32at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn u64at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn short() -> ArchiveError {
    ArchiveError::Malformed("structure is cut short".into())
}

/// List a zip without reading any entry data.
pub fn list_zip<R: Read + Seek>(
    src: &mut R,
    limits: &ArchiveLimits,
) -> Result<ArchiveListing, ArchiveError> {
    let len = src.seek(SeekFrom::End(0))?;
    if len < 22 {
        return Err(ArchiveError::NotAnArchive);
    }
    // The end record sits within the last 22 + 65535 bytes (comment is u16).
    let tail_len = len.min(22 + 65535);
    src.seek(SeekFrom::Start(len - tail_len))?;
    let mut tail = vec![0u8; tail_len as usize];
    src.read_exact(&mut tail)?;
    let mut found = None;
    let mut i = tail.len() - 22;
    loop {
        if u32at(&tail, i) == Some(EOCD_SIG) {
            let clen = u16at(&tail, i + 20).unwrap_or(0) as usize;
            if i + 22 + clen <= tail.len() {
                found = Some(i);
                break;
            }
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }
    let i = found.ok_or(ArchiveError::NotAnArchive)?;
    let eocd_pos = len - tail_len + i as u64;
    let e = &tail[i..];
    let (disk, cd_disk) = (
        u16at(e, 4).ok_or_else(short)?,
        u16at(e, 6).ok_or_else(short)?,
    );
    let mut count = u16at(e, 10).ok_or_else(short)? as u64;
    let mut cd_size = u32at(e, 12).ok_or_else(short)? as u64;
    let mut cd_off = u32at(e, 16).ok_or_else(short)? as u64;
    let mut end_of_cd_limit = eocd_pos;
    if disk != 0 || cd_disk != 0 {
        return Err(ArchiveError::Malformed("multi-disk archive".into()));
    }
    if (count == 0xffff || cd_size == 0xffff_ffff || cd_off == 0xffff_ffff) && eocd_pos >= 20 {
        // Zip64: the locator sits right before the end record.
        let mut loc = [0u8; 20];
        src.seek(SeekFrom::Start(eocd_pos - 20))?;
        src.read_exact(&mut loc)?;
        if u32at(&loc, 0) == Some(LOC64_SIG) {
            let off64 = u64at(&loc, 8).ok_or_else(short)?;
            if off64.checked_add(56).is_none_or(|e| e > eocd_pos) {
                return Err(ArchiveError::Malformed("bad zip64 record offset".into()));
            }
            let mut rec = [0u8; 56];
            src.seek(SeekFrom::Start(off64))?;
            src.read_exact(&mut rec)?;
            if u32at(&rec, 0) != Some(EOCD64_SIG) {
                return Err(ArchiveError::Malformed("bad zip64 record".into()));
            }
            count = u64at(&rec, 32).ok_or_else(short)?;
            cd_size = u64at(&rec, 40).ok_or_else(short)?;
            cd_off = u64at(&rec, 48).ok_or_else(short)?;
            end_of_cd_limit = off64;
        }
    }
    if count > limits.max_entries as u64 {
        return Err(ArchiveError::TooManyEntries {
            limit: limits.max_entries,
        });
    }
    if cd_size > limits.max_central_dir_bytes {
        return Err(ArchiveError::TooLarge {
            limit: limits.max_central_dir_bytes,
        });
    }
    if cd_off
        .checked_add(cd_size)
        .is_none_or(|e| e > end_of_cd_limit)
        || cd_size < count.saturating_mul(46)
    {
        return Err(ArchiveError::Malformed(
            "central directory out of range".into(),
        ));
    }
    src.seek(SeekFrom::Start(cd_off))?;
    let mut cd = vec![0u8; cd_size as usize];
    src.read_exact(&mut cd)?;

    let mut entries = Vec::with_capacity(count as usize);
    let mut ranges: Vec<(u64, u64)> = Vec::with_capacity(count as usize);
    let mut total: u64 = 0;
    let mut total_c: u64 = 0;
    let mut at = 0usize;
    for _ in 0..count {
        if u32at(&cd, at) != Some(CEN_SIG) {
            return Err(ArchiveError::Malformed(
                "bad central directory entry".into(),
            ));
        }
        let made_by = u16at(&cd, at + 4).ok_or_else(short)?;
        let flags = u16at(&cd, at + 8).ok_or_else(short)?;
        let method = u16at(&cd, at + 10).ok_or_else(short)?;
        let mut csize = u32at(&cd, at + 20).ok_or_else(short)? as u64;
        let mut usize_ = u32at(&cd, at + 24).ok_or_else(short)? as u64;
        let nlen = u16at(&cd, at + 28).ok_or_else(short)? as usize;
        let elen = u16at(&cd, at + 30).ok_or_else(short)? as usize;
        let clen = u16at(&cd, at + 32).ok_or_else(short)? as usize;
        let ext_attr = u32at(&cd, at + 38).ok_or_else(short)?;
        let mut lho = u32at(&cd, at + 42).ok_or_else(short)? as u64;
        let name_at = at + 46;
        let extra_at = name_at + nlen;
        let next = extra_at + elen + clen;
        let name_raw = cd.get(name_at..extra_at).ok_or_else(short)?;
        let extra = cd.get(extra_at..extra_at + elen).ok_or_else(short)?;
        if next > cd.len() {
            return Err(short());
        }
        // Zip64 extended information: fields appear only for the 32-bit
        // fields that were saturated, in this order.
        let mut x = 0;
        while x + 4 <= extra.len() {
            let id = u16at(extra, x).ok_or_else(short)?;
            let sz = u16at(extra, x + 2).ok_or_else(short)? as usize;
            let body = extra.get(x + 4..x + 4 + sz).ok_or_else(short)?;
            if id == 1 {
                let mut p = 0;
                if usize_ == 0xffff_ffff {
                    usize_ = u64at(body, p).ok_or_else(short)?;
                    p += 8;
                }
                if csize == 0xffff_ffff {
                    csize = u64at(body, p).ok_or_else(short)?;
                    p += 8;
                }
                if lho == 0xffff_ffff {
                    lho = u64at(body, p).ok_or_else(short)?;
                }
            }
            x += 4 + sz;
        }
        if flags & (1 << 13) != 0 {
            return Err(ArchiveError::Malformed(
                "central directory is encrypted (masked headers)".into(),
            ));
        }
        let name = String::from_utf8_lossy(name_raw).into_owned();
        check_path(&name, limits)?;
        if entries.len() >= limits.max_entries {
            return Err(ArchiveError::TooManyEntries {
                limit: limits.max_entries,
            });
        }
        // Unix mode lives in the high half of the external attributes when
        // the archive was made on Unix (host byte 3) or OS X (19).
        if matches!(made_by >> 8, 3 | 19) {
            match (ext_attr >> 16) & 0o170000 {
                0o120000 => return Err(ArchiveError::Link(name)),
                0o020000 | 0o060000 | 0o010000 | 0o140000 => {
                    return Err(ArchiveError::SpecialFile(name));
                }
                _ => {}
            }
        }
        total = total.saturating_add(usize_);
        total_c = total_c.saturating_add(csize);
        if total > limits.max_total_uncompressed {
            return Err(ArchiveError::TooLarge {
                limit: limits.max_total_uncompressed,
            });
        }
        if usize_ >= RATIO_FLOOR && usize_ / csize.max(1) > limits.max_ratio {
            return Err(ArchiveError::RatioTooHigh {
                limit: limits.max_ratio,
            });
        }
        // Lower bound of where this entry's bytes live: local header (30 +
        // name) plus the stored data.
        let end = lho
            .saturating_add(30)
            .saturating_add(nlen as u64)
            .saturating_add(csize);
        if end > cd_off {
            return Err(ArchiveError::Overlap);
        }
        ranges.push((lho, end));
        let is_dir = name.ends_with('/') || name.ends_with('\\');
        entries.push(ArchiveEntry {
            looks_like_archive: looks_like_archive(&name),
            path: name,
            size: usize_,
            compressed_size: Some(csize),
            is_dir,
            encrypted: flags & ((1 << 0) | (1 << 6)) != 0,
        });
        let _ = method;
        at = next;
    }
    if at != cd.len() {
        return Err(ArchiveError::Malformed(
            "extra bytes after the last central directory entry".into(),
        ));
    }
    if total >= RATIO_FLOOR && total / total_c.max(1) > limits.max_ratio {
        return Err(ArchiveError::RatioTooHigh {
            limit: limits.max_ratio,
        });
    }
    ranges.sort_unstable();
    if ranges.windows(2).any(|w| w[0].1 > w[1].0) {
        return Err(ArchiveError::Overlap);
    }
    Ok(ArchiveListing {
        kind: ArchiveKind::Zip,
        entries,
        total_uncompressed: total,
        total_compressed: Some(total_c),
    })
}

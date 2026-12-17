//! A small, strict zip reader for Proving Ground artifacts: stored and
//! deflated entries only, no zip64, no encryption, everything in memory
//! with hard caps (a zip bomb stops at the cap). Names are kept as text and
//! never become paths on disk.

use std::collections::BTreeMap;
use std::io::Read;

/// Most entries read.
pub const MAX_ENTRIES: usize = 2000;
/// The largest one file, unpacked.
pub const MAX_FILE: u64 = 32 << 20;
/// The largest total, unpacked.
pub const MAX_TOTAL: u64 = 96 << 20;

fn u16le(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Unpack every file entry (directories are skipped) into name to bytes.
pub fn unpack(zip: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    // the end of central directory record: the last 22..=65557 bytes
    let lo = zip.len().saturating_sub(22 + 65_535);
    let eocd = (lo..=zip.len().saturating_sub(22))
        .rev()
        .find(|&i| u32le(zip, i) == Some(0x0605_4b50))
        .ok_or("not a zip file")?;
    let count = usize::from(u16le(zip, eocd + 10).ok_or("short zip")?);
    let cd_off = u32le(zip, eocd + 16).ok_or("short zip")? as usize;
    if count == 0xffff || cd_off == 0xffff_ffff {
        return Err("zip64 is not read".into());
    }
    if count > MAX_ENTRIES {
        return Err("too many entries".into());
    }
    let mut out = BTreeMap::new();
    let mut total: u64 = 0;
    let mut p = cd_off;
    for _ in 0..count {
        if u32le(zip, p) != Some(0x0201_4b50) {
            return Err("bad central directory".into());
        }
        let flags = u16le(zip, p + 8).ok_or("short zip")?;
        let method = u16le(zip, p + 10).ok_or("short zip")?;
        let crc = u32le(zip, p + 16).ok_or("short zip")?;
        let csize = u64::from(u32le(zip, p + 20).ok_or("short zip")?);
        let usize_ = u64::from(u32le(zip, p + 24).ok_or("short zip")?);
        let nlen = usize::from(u16le(zip, p + 28).ok_or("short zip")?);
        let xlen = usize::from(u16le(zip, p + 30).ok_or("short zip")?);
        let clen = usize::from(u16le(zip, p + 32).ok_or("short zip")?);
        let local = u32le(zip, p + 42).ok_or("short zip")? as usize;
        let name_b = zip.get(p + 46..p + 46 + nlen).ok_or("short zip")?;
        let name = String::from_utf8_lossy(name_b).to_string();
        p += 46 + nlen + xlen + clen;
        if name.ends_with('/') {
            continue;
        }
        if flags & 1 != 0 {
            return Err("encrypted entries are not read".into());
        }
        if usize_ > MAX_FILE {
            return Err(format!("{name} is too large"));
        }
        total += usize_;
        if total > MAX_TOTAL {
            return Err("the artifact unpacks too large".into());
        }
        if u32le(zip, local) != Some(0x0403_4b50) {
            return Err("bad local header".into());
        }
        let lnlen = usize::from(u16le(zip, local + 26).ok_or("short zip")?);
        let lxlen = usize::from(u16le(zip, local + 28).ok_or("short zip")?);
        let start = local + 30 + lnlen + lxlen;
        let data = zip
            .get(start..start + csize as usize)
            .ok_or("entry runs past the end")?;
        let bytes = match method {
            0 => data.to_vec(),
            8 => {
                let mut v = Vec::new();
                flate2::read::DeflateDecoder::new(data)
                    .take(MAX_FILE + 1)
                    .read_to_end(&mut v)
                    .map_err(|_| format!("{name}: bad deflate data"))?;
                v
            }
            m => return Err(format!("{name}: compression method {m} is not read")),
        };
        if bytes.len() as u64 != usize_ {
            return Err(format!("{name}: size does not match"));
        }
        let mut c = flate2::Crc::new();
        c.update(&bytes);
        if c.sum() != crc {
            return Err(format!("{name}: checksum does not match"));
        }
        out.insert(name, bytes);
    }
    Ok(out)
}

/// Write a zip (stored entries) from name and bytes. Tests and fixtures
/// build fake bundles with it.
pub fn pack(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();
    for (name, data) in files {
        let mut c = flate2::Crc::new();
        c.update(data);
        let crc = c.sum();
        let off = out.len() as u32;
        let n = name.as_bytes();
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(n.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(n);
        out.extend_from_slice(data);
        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(n.len() as u16).to_le_bytes());
        cd.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        cd.extend_from_slice(&off.to_le_bytes());
        cd.extend_from_slice(n);
    }
    let cd_off = out.len() as u32;
    let cd_len = cd.len() as u32;
    out.extend_from_slice(&cd);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_len.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_refusals() {
        let z = pack(&[("a/truth.json", b"{}"), ("a/kmsg.txt", b"hello\n")]);
        let m = unpack(&z).unwrap();
        assert_eq!(m["a/kmsg.txt"], b"hello\n");
        assert!(unpack(b"nope").is_err());
        let mut bad = z.clone();
        // flip a data byte: the checksum catches it
        let i = bad.windows(5).position(|w| w == b"hello").unwrap();
        bad[i] = b'j';
        assert!(unpack(&bad).is_err());
    }
}

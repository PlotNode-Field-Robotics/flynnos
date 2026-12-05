#![allow(dead_code)]
//! Test helpers: temp dirs and hand-built zip and tar bytes (listing reads
//! structure only, so the builders can lie about sizes).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static N: AtomicU64 = AtomicU64::new(0);

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        let p = std::env::temp_dir().join(format!(
            "flynnos-blobs-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // Blob files are read-only; make them removable on every platform.
        fn walk(p: &Path) {
            if let Ok(rd) = std::fs::read_dir(p) {
                for e in rd.flatten() {
                    let path = e.path();
                    if path.is_dir() {
                        walk(&path);
                    } else if let Ok(m) = std::fs::metadata(&path) {
                        #[cfg(windows)]
                        {
                            let mut perm = m.permissions();
                            perm.set_readonly(false);
                            let _ = std::fs::set_permissions(&path, perm);
                        }
                        let _ = m;
                    }
                }
            }
        }
        walk(&self.0);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn data(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(name),
    )
    .unwrap()
}

#[derive(Clone)]
pub struct Z {
    pub name: String,
    pub body: Vec<u8>,
    pub made_by: u16,
    pub ext_attr: u32,
    pub claim_usize: Option<u64>,
    pub claim_csize: Option<u64>,
    pub lho_override: Option<u32>,
    pub flags: u16,
}

impl Z {
    pub fn file(name: &str, body: &[u8]) -> Z {
        Z {
            name: name.into(),
            body: body.to_vec(),
            made_by: 0x031e,
            ext_attr: 0o100644 << 16,
            claim_usize: None,
            claim_csize: None,
            lho_override: None,
            flags: 0,
        }
    }
}

/// A zip of stored (uncompressed) entries, with optional lies in the central
/// directory.
pub fn zip(entries: &[Z]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();
    for z in entries {
        let lho = out.len() as u32;
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(z.body.len() as u32).to_le_bytes());
        out.extend_from_slice(&(z.body.len() as u32).to_le_bytes());
        out.extend_from_slice(&(z.name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(z.name.as_bytes());
        out.extend_from_slice(&z.body);
        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&z.made_by.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&z.flags.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes()); // method stored
        cd.extend_from_slice(&0u32.to_le_bytes()); // time/date
        cd.extend_from_slice(&0u32.to_le_bytes()); // crc
        cd.extend_from_slice(&(z.claim_csize.unwrap_or(z.body.len() as u64) as u32).to_le_bytes());
        cd.extend_from_slice(&(z.claim_usize.unwrap_or(z.body.len() as u64) as u32).to_le_bytes());
        cd.extend_from_slice(&(z.name.len() as u16).to_le_bytes());
        cd.extend_from_slice(&[0; 8]); // extra, comment, disk, internal attrs
        cd.extend_from_slice(&z.ext_attr.to_le_bytes());
        cd.extend_from_slice(&z.lho_override.unwrap_or(lho).to_le_bytes());
        cd.extend_from_slice(z.name.as_bytes());
    }
    let cd_off = out.len() as u32;
    out.extend_from_slice(&cd);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(cd.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn octal(v: u64, width: usize) -> Vec<u8> {
    let s = format!("{:0w$o}\0", v, w = width - 1);
    s.into_bytes()
}

pub fn tar_header(name: &str, size: u64, typeflag: u8, linkname: &str) -> [u8; 512] {
    let mut h = [0u8; 512];
    let n = name.as_bytes();
    h[..n.len().min(100)].copy_from_slice(&n[..n.len().min(100)]);
    h[100..108].copy_from_slice(&octal(0o644, 8));
    if size < 8u64.pow(11) {
        h[124..136].copy_from_slice(&octal(size, 12));
    } else {
        // GNU base-256 for sizes that do not fit in octal.
        h[124] = 0x80;
        h[128..136].copy_from_slice(&size.to_be_bytes());
    }
    h[148..156].copy_from_slice(b"        ");
    h[156] = typeflag;
    let l = linkname.as_bytes();
    h[157..157 + l.len()].copy_from_slice(l);
    h[257..263].copy_from_slice(b"ustar\0");
    let sum: u64 = h.iter().map(|&b| b as u64).sum();
    h[148..155].copy_from_slice(&octal(sum, 7));
    h[155] = b' ';
    h
}

pub fn tar_entry(out: &mut Vec<u8>, name: &str, body: &[u8], typeflag: u8, linkname: &str) {
    out.extend_from_slice(&tar_header(name, body.len() as u64, typeflag, linkname));
    out.extend_from_slice(body);
    let pad = (512 - body.len() % 512) % 512;
    out.extend(std::iter::repeat_n(0u8, pad));
}

pub fn tar_end(out: &mut Vec<u8>) {
    out.extend(std::iter::repeat_n(0u8, 1024));
}

pub fn gzip(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

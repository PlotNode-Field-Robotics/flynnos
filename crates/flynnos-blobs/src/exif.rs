//! Minimal, bounded EXIF GPS reader for JPEG. Reads only the APP1 segment
//! and the GPS IFD; every offset is bounds-checked.

use std::io::Read;

/// A photo location. Micro-degrees keep it integer (about 0.11 m).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gps {
    pub lat_microdeg: i32,
    pub lon_microdeg: i32,
}

/// Most bytes of a JPEG scanned for the EXIF segment.
const SCAN_LIMIT: u64 = 256 * 1024;

/// Find EXIF GPS in a JPEG stream, if any. Never fails: damaged or absent
/// EXIF is `None`.
pub fn gps_from_jpeg(src: impl Read) -> Option<Gps> {
    gps_from_tiff(&exif_tiff(src)?)
}

/// The EXIF orientation of a JPEG, 1 to 8 (the TIFF tag 0x0112 values), if
/// it has one. Never fails: damaged or absent EXIF is `None`.
pub fn orientation_from_jpeg(src: impl Read) -> Option<u8> {
    orientation_from_tiff(&exif_tiff(src)?)
}

/// The TIFF block of the first EXIF segment of a JPEG (bounded scan).
fn exif_tiff(src: impl Read) -> Option<Vec<u8>> {
    let mut r = src.take(SCAN_LIMIT);
    let mut two = [0u8; 2];
    r.read_exact(&mut two).ok()?;
    if two != [0xff, 0xd8] {
        return None;
    }
    loop {
        // Next marker: 0xFF then a non-0xFF, non-zero byte.
        let mut b = [0u8; 1];
        r.read_exact(&mut b).ok()?;
        if b[0] != 0xff {
            return None;
        }
        let mut m = 0xffu8;
        while m == 0xff {
            r.read_exact(&mut b).ok()?;
            m = b[0];
        }
        // Start of scan or end of image: no more metadata segments.
        if m == 0xda || m == 0xd9 {
            return None;
        }
        // Standalone markers have no length.
        if m == 0x01 || (0xd0..=0xd7).contains(&m) {
            continue;
        }
        r.read_exact(&mut two).ok()?;
        let len = u16::from_be_bytes(two) as usize;
        if len < 2 {
            return None;
        }
        let mut seg = vec![0u8; len - 2];
        r.read_exact(&mut seg).ok()?;
        if m == 0xe1 && seg.starts_with(b"Exif\0\0") {
            return Some(seg[6..].to_vec());
        }
    }
}

struct Tiff<'a> {
    d: &'a [u8],
    le: bool,
}

impl Tiff<'_> {
    fn u16(&self, at: usize) -> Option<u16> {
        let b: [u8; 2] = self.d.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    }
    fn u32(&self, at: usize) -> Option<u32> {
        let b: [u8; 4] = self.d.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }
    /// Entry in the IFD at `ifd`: (tag, type, count, offset of the 4-byte value field).
    fn entries(&self, ifd: usize) -> Option<Vec<(u16, u16, u32, usize)>> {
        let n = self.u16(ifd)? as usize;
        let mut v = Vec::new();
        for i in 0..n.min(256) {
            let e = ifd.checked_add(2)?.checked_add(i.checked_mul(12)?)?;
            v.push((
                self.u16(e)?,
                self.u16(e.checked_add(2)?)?,
                self.u32(e.checked_add(4)?)?,
                e.checked_add(8)?,
            ));
        }
        Some(v)
    }
    /// Three rationals (deg, min, sec) at the offset stored in a value field.
    fn dms(&self, value_field: usize) -> Option<f64> {
        let off = self.u32(value_field)? as usize;
        let mut parts = [0f64; 3];
        for (i, p) in parts.iter_mut().enumerate() {
            let n = self.u32(off.checked_add(i * 8)?)? as f64;
            let d = self.u32(off.checked_add(i * 8)?.checked_add(4)?)? as f64;
            if d == 0.0 {
                return None;
            }
            *p = n / d;
        }
        Some(parts[0] + parts[1] / 60.0 + parts[2] / 3600.0)
    }
}

fn orientation_from_tiff(d: &[u8]) -> Option<u8> {
    let le = match d.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let t = Tiff { d, le };
    if t.u16(2)? != 42 {
        return None;
    }
    let ifd0 = t.u32(4)? as usize;
    let (_, ty, count, vf) = t.entries(ifd0)?.into_iter().find(|e| e.0 == 0x0112)?;
    if ty != 3 || count != 1 {
        return None;
    }
    let v = t.u16(vf)?;
    (1..=8).contains(&v).then_some(v as u8)
}

fn gps_from_tiff(d: &[u8]) -> Option<Gps> {
    let le = match d.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let t = Tiff { d, le };
    if t.u16(2)? != 42 {
        return None;
    }
    let ifd0 = t.u32(4)? as usize;
    let gps_ptr = t
        .entries(ifd0)?
        .into_iter()
        .find(|e| e.0 == 0x8825)
        .and_then(|e| t.u32(e.3))? as usize;
    let mut lat_ref = None;
    let mut lon_ref = None;
    let mut lat = None;
    let mut lon = None;
    for (tag, ty, count, vf) in t.entries(gps_ptr)? {
        match tag {
            1 if ty == 2 => lat_ref = d.get(vf).copied(),
            3 if ty == 2 => lon_ref = d.get(vf).copied(),
            2 if ty == 5 && count == 3 => lat = t.dms(vf),
            4 if ty == 5 && count == 3 => lon = t.dms(vf),
            _ => {}
        }
    }
    let mut lat = lat?;
    let mut lon = lon?;
    if lat_ref? == b'S' {
        lat = -lat;
    }
    if lon_ref? == b'W' {
        lon = -lon;
    }
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    Some(Gps {
        lat_microdeg: (lat * 1e6).round() as i32,
        lon_microdeg: (lon * 1e6).round() as i32,
    })
}

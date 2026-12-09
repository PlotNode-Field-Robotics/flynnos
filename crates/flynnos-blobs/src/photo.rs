//! Photos (FT-290): display images with the EXIF orientation honoured, and
//! the HEIC seam.
//!
//! * The original is never touched: a display image is a new, smaller image
//!   made on demand from the stored blob, with the rotation baked in and all
//!   metadata (EXIF, GPS) gone.
//! * HEIC is not decoded here and not converted on ARCADE by default (no C
//!   dependency, F-051.4). The browser path is the iOS-converted JPEG the
//!   Portal uploads next to the original. A pure-Rust or C decoder can be
//!   plugged in later behind [`HeicDecoder`]; [`NotConverted`] is the default
//!   and says so.

use std::fs::File;
use std::io::{Cursor, Read, Seek};

use image::{DynamicImage, ImageFormat, codecs::jpeg::JpegEncoder};

use crate::config::StoreConfig;
use crate::error::{Error, Result};
use crate::exif::orientation_from_jpeg;
use crate::thumb::{decode_capped, is_image};

/// Quality of a JPEG display image.
const JPEG_QUALITY: u8 = 85;

/// A display-sized image, upright, with no metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayImage {
    /// `image/jpeg` for a JPEG original, else `image/png`.
    pub media_type: &'static str,
    pub width: u32,
    pub height: u32,
    /// The stored image's size, before any rotation.
    pub orig_width: u32,
    pub orig_height: u32,
    pub bytes: Vec<u8>,
    /// The EXIF orientation that was applied (1 when none).
    pub orientation: u8,
}

/// Turn an image upright from its EXIF orientation value (1 to 8; anything
/// else leaves it as is).
pub fn apply_orientation(img: DynamicImage, orientation: u8) -> DynamicImage {
    match orientation {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

/// An upright image no bigger than `max_dim` on its longest side, JPEG for a
/// JPEG original and PNG otherwise.
///
/// **Worker only.** This decodes untrusted bytes (EXIF parse, full decode),
/// so it must run only inside the jailed `flynnos-preview` worker (the image
/// `page` job calls [`display_png`]), never in the server or MCP process; the
/// worker pool already limits how many run at once
/// (`max_concurrent_previews`). It shrinks before it rotates, so the extra
/// copy the rotation makes is display-sized.
pub fn display_image<R: Read + Seek>(
    src: R,
    media_type: &str,
    max_dim: u32,
    cfg: &StoreConfig,
) -> Result<DisplayImage> {
    render(src, media_type, max_dim, cfg, true)
}

/// Like [`display_image`], but always PNG (what the worker's page job
/// answers with). Worker only.
pub fn display_png<R: Read + Seek>(
    src: R,
    media_type: &str,
    max_dim: u32,
    cfg: &StoreConfig,
) -> Result<DisplayImage> {
    render(src, media_type, max_dim, cfg, false)
}

fn render<R: Read + Seek>(
    mut src: R,
    media_type: &str,
    max_dim: u32,
    cfg: &StoreConfig,
    jpeg_out: bool,
) -> Result<DisplayImage> {
    if !is_image(media_type) {
        return Err(Error::Image(format!(
            "{media_type} is not a displayable image"
        )));
    }
    let orientation = if media_type == "image/jpeg" {
        let o = orientation_from_jpeg(&mut src).unwrap_or(1);
        src.rewind()?;
        o
    } else {
        1
    };
    let (img, orig_width, orig_height) =
        decode_capped(src, media_type, cfg.max_image_pixels, cfg.max_image_alloc)?;
    // shrink first (a square bound is the same either way up), then rotate
    let max_dim = max_dim.max(1);
    let img = if img.width() > max_dim || img.height() > max_dim {
        img.thumbnail(max_dim, max_dim)
    } else {
        img
    };
    let img = apply_orientation(img, orientation);
    let img_err = |e: image::ImageError| Error::Image(e.to_string());
    let mut out = Cursor::new(Vec::new());
    let mt = if jpeg_out && media_type == "image/jpeg" {
        let rgb = DynamicImage::ImageRgb8(img.to_rgb8());
        rgb.write_with_encoder(JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY))
            .map_err(img_err)?;
        "image/jpeg"
    } else {
        DynamicImage::ImageRgba8(img.to_rgba8())
            .write_to(&mut out, ImageFormat::Png)
            .map_err(img_err)?;
        "image/png"
    };
    Ok(DisplayImage {
        media_type: mt,
        width: img.width(),
        height: img.height(),
        orig_width,
        orig_height,
        bytes: out.into_inner(),
        orientation,
    })
}

/// Why a HEIC file was not turned into a displayable image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeicError {
    /// No decoder is installed. The message says what to do instead.
    NotConverted(&'static str),
    /// A decoder ran and could not read the file.
    Failed(String),
}

impl std::fmt::Display for HeicError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HeicError::NotConverted(m) => f.write_str(m),
            HeicError::Failed(m) => write!(f, "heic decode failed: {m}"),
        }
    }
}

impl std::error::Error for HeicError {}

/// Makes a displayable JPEG from HEIC bytes. Implementations must be safe on
/// hostile input (run them in the jailed worker, never in the server).
pub trait HeicDecoder: Send + Sync {
    /// The most HEIC bytes this decoder will be handed.
    fn max_input(&self) -> u64 {
        64 * 1024 * 1024
    }
    fn to_jpeg(&self, heic: &[u8]) -> std::result::Result<Vec<u8>, HeicError>;
}

/// The default: nothing is converted on ARCADE. The browser uploads the
/// iOS-converted JPEG next to the HEIC original, and the original is kept.
#[derive(Debug, Clone, Copy, Default)]
pub struct NotConverted;

/// What [`NotConverted`] tells the caller.
pub const NOT_CONVERTED_MESSAGE: &str = "HEIC is not converted on ARCADE; use the iOS-converted JPEG the browser uploads (the original is kept)";

impl HeicDecoder for NotConverted {
    fn to_jpeg(&self, _heic: &[u8]) -> std::result::Result<Vec<u8>, HeicError> {
        Err(HeicError::NotConverted(NOT_CONVERTED_MESSAGE))
    }
}

/// Read at most the decoder's input cap from `blob` and ask it for a JPEG.
/// The blob file is only read; the original stays as stored.
pub fn heic_to_jpeg(
    decoder: &dyn HeicDecoder,
    blob: File,
) -> std::result::Result<Vec<u8>, HeicError> {
    let cap = decoder.max_input();
    let mut bytes = Vec::new();
    blob.take(cap.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| HeicError::Failed(format!("read failed: {e}")))?;
    if bytes.len() as u64 > cap {
        return Err(HeicError::Failed(format!("over {cap} bytes")));
    }
    decoder.to_jpeg(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GenericImageView, Rgb, RgbImage};

    /// A 4x2 JPEG with an EXIF orientation block spliced after SOI.
    fn jpeg_with_orientation(o: Option<u16>) -> Vec<u8> {
        let img = RgbImage::from_pixel(4, 2, Rgb([200, 30, 30]));
        let mut raw = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(img)
            .write_with_encoder(JpegEncoder::new_with_quality(&mut raw, 90))
            .unwrap();
        let raw = raw.into_inner();
        let Some(o) = o else { return raw };
        // big-endian TIFF: header, IFD0 at 8 with one SHORT entry, no next IFD
        let mut tiff = b"MM\0*\0\0\0\x08\0\x01".to_vec();
        tiff.extend_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1]);
        tiff.extend_from_slice(&o.to_be_bytes());
        tiff.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        let mut seg = b"Exif\0\0".to_vec();
        seg.extend_from_slice(&tiff);
        let mut out = raw[..2].to_vec();
        out.extend_from_slice(&[0xff, 0xe1]);
        out.extend_from_slice(&((seg.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&seg);
        out.extend_from_slice(&raw[2..]);
        out
    }

    #[test]
    fn orientation_is_read_from_exif() {
        for o in 1..=8u16 {
            let j = jpeg_with_orientation(Some(o));
            assert_eq!(orientation_from_jpeg(&j[..]), Some(o as u8));
        }
        assert_eq!(
            orientation_from_jpeg(&jpeg_with_orientation(None)[..]),
            None
        );
        assert_eq!(
            orientation_from_jpeg(&jpeg_with_orientation(Some(9))[..]),
            None
        );
        assert_eq!(orientation_from_jpeg(&b"not a jpeg"[..]), None);
    }

    #[test]
    fn rotated_photo_is_shown_upright() {
        let cfg = StoreConfig::default();
        // a 4x2 photo marked "rotate 90 to view" is 2x4 when displayed
        let j = jpeg_with_orientation(Some(6));
        let d = display_image(Cursor::new(j), "image/jpeg", 100, &cfg).unwrap();
        assert_eq!((d.width, d.height, d.orientation), (2, 4, 6));
        assert_eq!(d.media_type, "image/jpeg");
        // metadata is gone from the display image
        assert_eq!(orientation_from_jpeg(&d.bytes[..]), None);
        // no orientation: as stored
        let j = jpeg_with_orientation(None);
        let d = display_image(Cursor::new(j), "image/jpeg", 100, &cfg).unwrap();
        assert_eq!((d.width, d.height, d.orientation), (4, 2, 1));
        // and shrunk to fit
        let j = jpeg_with_orientation(Some(8));
        let d = display_image(Cursor::new(j), "image/jpeg", 2, &cfg).unwrap();
        assert_eq!((d.width, d.height), (1, 2));
    }

    #[test]
    fn every_orientation_moves_pixels_as_exif_says() {
        // 2x1: left red, right blue
        let mut img = RgbImage::new(2, 1);
        img.put_pixel(0, 0, Rgb([255, 0, 0]));
        img.put_pixel(1, 0, Rgb([0, 0, 255]));
        let at = |o: u8| apply_orientation(DynamicImage::ImageRgb8(img.clone()), o);
        let red = [255, 0, 0, 255];
        let blue = [0, 0, 255, 255];
        let px = |i: &DynamicImage, x, y| i.get_pixel(x, y).0;
        assert_eq!(px(&at(1), 0, 0), red);
        assert_eq!(px(&at(2), 0, 0), blue); // mirrored
        assert_eq!(px(&at(3), 0, 0), blue); // turned half way
        assert_eq!(px(&at(4), 0, 0), red); // flipped top to bottom: one row, same
        assert_eq!(at(5).dimensions(), (1, 2));
        assert_eq!(px(&at(5), 0, 0), red); // transpose
        assert_eq!(px(&at(6), 0, 0), red); // 90 clockwise: left end goes to top
        assert_eq!(px(&at(6), 0, 1), blue);
        assert_eq!(px(&at(7), 0, 0), blue); // transverse
        assert_eq!(px(&at(8), 0, 0), blue); // 90 counter-clockwise: left end goes to bottom
        assert_eq!(px(&at(8), 0, 1), red);
        assert_eq!(at(0).dimensions(), (2, 1));
    }

    #[test]
    fn display_png_is_png_even_for_a_jpeg() {
        let cfg = StoreConfig::default();
        let j = jpeg_with_orientation(Some(6));
        let d = display_png(Cursor::new(j), "image/jpeg", 100, &cfg).unwrap();
        assert_eq!((d.media_type, d.width, d.height), ("image/png", 2, 4));
        assert_eq!((d.orig_width, d.orig_height), (4, 2));
        assert!(d.bytes.starts_with(b"\x89PNG"));
    }

    #[test]
    fn png_is_shown_as_png_and_refuses_non_images() {
        let cfg = StoreConfig::default();
        let mut png = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(RgbImage::new(8, 4))
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let d = display_image(Cursor::new(png.into_inner()), "image/png", 4, &cfg).unwrap();
        assert_eq!((d.media_type, d.width, d.height), ("image/png", 4, 2));
        let e = display_image(Cursor::new(vec![0u8; 4]), "application/pdf", 4, &cfg);
        assert!(matches!(e, Err(Error::Image(_))));
    }

    #[test]
    fn heic_is_not_converted_by_default() {
        let dir = std::env::temp_dir().join(format!("flynnos-photo-heic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.heic");
        std::fs::write(&p, b"\0\0\0\x18ftypheic....").unwrap();
        let r = heic_to_jpeg(&NotConverted, File::open(&p).unwrap());
        assert_eq!(r, Err(HeicError::NotConverted(NOT_CONVERTED_MESSAGE)));
        // the original is still there, untouched
        assert_eq!(std::fs::read(&p).unwrap(), b"\0\0\0\x18ftypheic....");
        // a plugged-in decoder is used, within its input cap
        struct Fake;
        impl HeicDecoder for Fake {
            fn max_input(&self) -> u64 {
                8
            }
            fn to_jpeg(&self, h: &[u8]) -> std::result::Result<Vec<u8>, HeicError> {
                Ok(h.to_vec())
            }
        }
        let r = heic_to_jpeg(&Fake, File::open(&p).unwrap());
        assert!(matches!(r, Err(HeicError::Failed(_))));
        std::fs::write(&p, b"12345678").unwrap();
        assert_eq!(
            heic_to_jpeg(&Fake, File::open(&p).unwrap()).unwrap(),
            b"12345678"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

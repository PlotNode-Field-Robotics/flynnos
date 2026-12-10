//! Image thumbnails: decode under caps, shrink, re-encode as PNG. The
//! re-encode writes pixels only, so EXIF and every other metadata block is
//! gone from the thumbnail.

use std::io::{BufReader, Cursor, Read, Seek};

use image::{DynamicImage, ImageFormat, ImageReader, Limits};

use crate::error::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumbnail {
    /// Size of the original image, as stored (not turned by EXIF).
    pub orig_width: u32,
    pub orig_height: u32,
    /// Size of the thumbnail itself: upright, and never larger than the
    /// original.
    pub width: u32,
    pub height: u32,
    /// PNG bytes.
    pub png: Vec<u8>,
}

fn format_for(media_type: &str) -> Option<ImageFormat> {
    match media_type {
        "image/jpeg" => Some(ImageFormat::Jpeg),
        "image/png" => Some(ImageFormat::Png),
        "image/gif" => Some(ImageFormat::Gif),
        "image/webp" => Some(ImageFormat::WebP),
        _ => None,
    }
}

pub(crate) fn is_image(media_type: &str) -> bool {
    format_for(media_type).is_some()
}

/// Decode an image under the caps: the header is read first and an image
/// over `max_pixels` is refused before any pixel memory is allocated; the
/// decode then runs with an allocation cap as a second line of defence.
/// Returns the image and its original size.
pub(crate) fn decode_capped<R: Read + Seek>(
    mut src: R,
    media_type: &str,
    max_pixels: u64,
    max_alloc: u64,
) -> Result<(DynamicImage, u32, u32)> {
    let fmt = format_for(media_type).ok_or_else(|| Error::Image("not a supported image".into()))?;
    let img_err = |e: image::ImageError| Error::Image(e.to_string());

    // Pass 1: header only, to check dimensions before allocating anything.
    let (w, h) = ImageReader::with_format(BufReader::new(&mut src), fmt)
        .into_dimensions()
        .map_err(img_err)?;
    if (w as u64).saturating_mul(h as u64) > max_pixels {
        return Err(Error::Image(format!(
            "image is {w}x{h}, over the pixel cap"
        )));
    }
    src.rewind()?;

    // Pass 2: decode with an allocation cap as a second line of defence.
    let mut reader = ImageReader::with_format(BufReader::new(&mut src), fmt);
    let mut limits = Limits::default();
    limits.max_image_width = Some(w);
    limits.max_image_height = Some(h);
    limits.max_alloc = Some(max_alloc);
    reader.limits(limits);
    let img = reader.decode().map_err(img_err)?;
    Ok((img, w, h))
}

/// Make a thumbnail no bigger than `max_dim` on its longest side. Refuses
/// images over `max_pixels` before decoding (reading only the header).
pub(crate) fn make_thumbnail<R: Read + Seek>(
    mut src: R,
    media_type: &str,
    max_dim: u32,
    max_pixels: u64,
    max_alloc: u64,
) -> Result<Thumbnail> {
    let img_err = |e: image::ImageError| Error::Image(e.to_string());
    // a JPEG marked "turn" is made upright, as the page image is (FT-450);
    // the size fields stay the stored image's own
    let orientation = if media_type == "image/jpeg" {
        let o = crate::exif::orientation_from_jpeg(&mut src).unwrap_or(1);
        src.rewind()?;
        o
    } else {
        1
    };
    let (img, w, h) = decode_capped(src, media_type, max_pixels, max_alloc)?;
    // shrink only: an image already inside the bound keeps its own size
    // (`thumbnail` would scale a small one up), as the page image does
    let max_dim = max_dim.max(1);
    let small = if img.width() > max_dim || img.height() > max_dim {
        img.thumbnail(max_dim, max_dim)
    } else {
        img
    };
    let small = crate::photo::apply_orientation(small, orientation);
    // PNG can store 8 and 16 bit grey/rgb(a); normalise everything else.
    let small = DynamicImage::ImageRgba8(small.to_rgba8());
    let mut out = Cursor::new(Vec::new());
    small
        .write_to(&mut out, ImageFormat::Png)
        .map_err(img_err)?;
    Ok(Thumbnail {
        orig_width: w,
        orig_height: h,
        width: small.width(),
        height: small.height(),
        png: out.into_inner(),
    })
}

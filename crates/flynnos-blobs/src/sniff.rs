/// Media type from the first bytes (`image/heic` for iPhone photos). The filename and its extension are never
/// consulted. Unknown binary is `application/octet-stream`; short text with no
/// control bytes is `text/plain`.
pub fn sniff_media_type(head: &[u8]) -> &'static str {
    let h = head;
    if h.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if h.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if h.starts_with(b"GIF87a") || h.starts_with(b"GIF89a") {
        "image/gif"
    } else if h.len() >= 12 && &h[0..4] == b"RIFF" && &h[8..12] == b"WEBP" {
        "image/webp"
    } else if is_heic(h) {
        "image/heic"
    } else if h.starts_with(b"%PDF-") {
        "application/pdf"
    } else if h.starts_with(b"PK\x03\x04") || h.starts_with(b"PK\x05\x06") {
        "application/zip"
    } else if h.starts_with(&[0x1f, 0x8b]) {
        "application/gzip"
    } else if h.len() >= 262 && &h[257..262] == b"ustar" {
        "application/x-tar"
    } else if h.starts_with(b"BZh") && h.len() > 3 && (b'1'..=b'9').contains(&h[3]) {
        "application/x-bzip2"
    } else if h.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0]) {
        "application/x-xz"
    } else if h.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        "application/zstd"
    } else if h.starts_with(&[b'7', b'z', 0xbc, 0xaf, 0x27, 0x1c]) {
        "application/x-7z-compressed"
    } else if h.starts_with(b"Rar!\x1a\x07") {
        "application/vnd.rar"
    } else if looks_like_text(h) {
        "text/plain"
    } else {
        "application/octet-stream"
    }
}

/// An ISO base media file whose major brand is one of the HEIC/HEIF ones
/// (iPhone photos). AVIF has its own brands and is not matched.
fn is_heic(h: &[u8]) -> bool {
    h.len() >= 12
        && &h[4..8] == b"ftyp"
        && matches!(
            &h[8..12],
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"mif1" | b"msf1"
        )
}

fn looks_like_text(h: &[u8]) -> bool {
    if h.is_empty() {
        return false;
    }
    // The head may cut a multi-byte character; allow an incomplete tail.
    let s = match std::str::from_utf8(h) {
        Ok(s) => s,
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&h[..e.valid_up_to()]).unwrap(),
        Err(_) => return false,
    };
    s.chars()
        .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
}

#[cfg(test)]
mod tests {
    use super::sniff_media_type;

    #[test]
    fn heic_is_named_and_svg_is_only_text() {
        assert_eq!(
            sniff_media_type(b"\0\0\0\x18ftypheic\0\0\0\0mif1heic"),
            "image/heic"
        );
        assert_eq!(
            sniff_media_type(b"\0\0\0\x18ftypavif\0\0\0\0"),
            "application/octet-stream"
        );
        // sniffing never says svg or html: markup is just text, and the files
        // host (serve.rs) is what refuses to show it inline
        assert_eq!(
            sniff_media_type(b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>1</script></svg>"),
            "text/plain"
        );
    }
}

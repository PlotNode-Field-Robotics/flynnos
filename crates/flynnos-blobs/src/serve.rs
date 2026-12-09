//! The files-host policy (M4, FT-288), as pure functions. The router (a later
//! lane) asks [`policy`] what to send for a stored blob and applies the
//! result as is.
//!
//! * Only a short list of types is shown in the browser at all, and only
//!   inside a CSP sandbox: PNG, JPEG, GIF, WebP and plain text that does not
//!   look like markup. Everything else is a download.
//! * SVG, HTML, XML, JavaScript, PDF (its pages are shown as images instead),
//!   HEIC and unknown bytes are always `Content-Disposition: attachment`, sent
//!   as `application/octet-stream` so a browser has nothing to run.
//! * Sniffing never says "svg" or "html" (markup sniffs as `text/plain`), so
//!   this module also looks at the first bytes and the file name's extension
//!   before it lets text be shown.
//! * The files host serves no cookies and honours none: the response carries
//!   no `Set-Cookie`, and the router must drop the request's `Cookie` and
//!   `Authorization` headers ([`IGNORED_REQUEST_HEADERS`]).

/// How a response is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    /// Shown by the browser, inside the sandbox CSP.
    InlineSandboxed,
    /// Saved, never shown.
    Attachment,
}

/// The CSP on every files-host response.
pub const CSP: &str = "default-src 'none'; sandbox";

/// Request headers the files host ignores (it has no sessions).
pub const IGNORED_REQUEST_HEADERS: &[&str] = &["cookie", "authorization", "proxy-authorization"];

/// What to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServePolicy {
    pub disposition: Disposition,
    /// The `Content-Type` to send.
    pub content_type: String,
    /// Every response header, in order, name and value. Never includes a
    /// `Set-Cookie`.
    pub headers: Vec<(&'static str, String)>,
}

impl ServePolicy {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Extensions that are always a download, whatever the bytes say.
const MARKUP_EXT: &[&str] = &[
    "svg", "svgz", "html", "htm", "xhtml", "shtml", "xml", "xsl", "xslt", "js", "mjs", "cjs",
    "jsx", "ts", "wasm", "hta", "mht", "mhtml", "php", "jsp", "asp", "aspx",
];

/// Whether the first bytes look like markup or script: after an optional BOM
/// and white space, a `<`, or a `<?xml`, or a doctype; or a leading
/// `javascript:` style header. Conservative on purpose.
fn looks_like_markup(head: &[u8]) -> bool {
    let h = head.strip_prefix(&[0xef, 0xbb, 0xbf][..]).unwrap_or(head);
    // UTF-16 text (BOM) is never shown
    if h.starts_with(&[0xff, 0xfe]) || h.starts_with(&[0xfe, 0xff]) {
        return true;
    }
    let t: Vec<u8> = h
        .iter()
        .copied()
        .skip_while(|b| b.is_ascii_whitespace())
        .take(64)
        .map(|b| b.to_ascii_lowercase())
        .collect();
    t.starts_with(b"<") || t.starts_with(b"javascript:") || t.starts_with(b"data:")
}

fn extension(filename: Option<&str>) -> Option<String> {
    let name = filename?.rsplit(['/', '\\']).next()?;
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())
}

/// Inline or download, from the sniffed type, the first bytes (up to 512)
/// and the display name. The declared type of an upload is never an input.
pub fn disposition(media_type: &str, head: &[u8], filename: Option<&str>) -> Disposition {
    let ext = extension(filename);
    if ext.as_deref().is_some_and(|e| MARKUP_EXT.contains(&e)) {
        return Disposition::Attachment;
    }
    match media_type {
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" => Disposition::InlineSandboxed,
        "text/plain" if !looks_like_markup(head) => Disposition::InlineSandboxed,
        _ => Disposition::Attachment,
    }
}

/// `Content-Disposition` value: `attachment` always carries the name;
/// `inline` carries it too. The name is cut to its last path part, made safe
/// for a quoted ASCII string, and given in `filename*` (RFC 5987) when it
/// is not plain ASCII.
fn content_disposition(kind: &str, filename: Option<&str>) -> String {
    let base = filename
        .and_then(|f| f.rsplit(['/', '\\']).next())
        .map(str::trim)
        .filter(|f| !f.is_empty() && *f != "." && *f != "..")
        .unwrap_or("file");
    let ascii: String = base
        .chars()
        .map(|c| {
            if c.is_ascii() && !c.is_control() && c != '"' && c != '\\' && c != '%' {
                c
            } else {
                '_'
            }
        })
        .take(120)
        .collect();
    let mut out = format!("{kind}; filename=\"{ascii}\"");
    // Whenever the quoted name had to change anything (non-ASCII, quote,
    // percent, control, or a cut), the real name goes in `filename*`.
    if ascii != base {
        let mut enc = String::new();
        // whole characters only, so the cut never splits a UTF-8 sequence
        for c in base.chars().filter(|c| !c.is_control()) {
            let mut one = String::new();
            let mut buf = [0u8; 4];
            for &b in c.encode_utf8(&mut buf).as_bytes() {
                if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                    one.push(b as char);
                } else {
                    one.push_str(&format!("%{b:02X}"));
                }
            }
            if enc.len() + one.len() > 360 {
                break;
            }
            enc.push_str(&one);
        }
        out.push_str(&format!("; filename*=UTF-8''{enc}"));
    }
    out
}

/// The whole answer for one stored blob. `blob_hex` is the content hash (it
/// makes the response cacheable for ever: the bytes at that address never
/// change); `size` is the byte length.
pub fn policy(
    media_type: &str,
    head: &[u8],
    filename: Option<&str>,
    blob_hex: &str,
    size: u64,
) -> ServePolicy {
    let disp = disposition(media_type, head, filename);
    let (content_type, kind) = match disp {
        Disposition::InlineSandboxed if media_type == "text/plain" => {
            ("text/plain; charset=utf-8".to_string(), "inline")
        }
        Disposition::InlineSandboxed => (media_type.to_string(), "inline"),
        Disposition::Attachment => ("application/octet-stream".to_string(), "attachment"),
    };
    let headers = vec![
        ("Content-Type", content_type.clone()),
        ("Content-Length", size.to_string()),
        ("Content-Disposition", content_disposition(kind, filename)),
        ("X-Content-Type-Options", "nosniff".to_string()),
        ("Content-Security-Policy", CSP.to_string()),
        ("Cross-Origin-Resource-Policy", "same-site".to_string()),
        ("Referrer-Policy", "no-referrer".to_string()),
        (
            "Cache-Control",
            "private, max-age=31536000, immutable".to_string(),
        ),
        ("ETag", format!("\"sha256-{blob_hex}\"")),
    ];
    ServePolicy {
        disposition: disp,
        content_type,
        headers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG: &[u8] =
        b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(document.cookie)</script></svg>";

    #[test]
    fn svg_with_a_script_is_download_only() {
        // sniffed as text, named .svg or not: never inline
        for name in [Some("evil.svg"), Some("evil.txt"), None] {
            let p = policy("text/plain", SVG, name, "ab", SVG.len() as u64);
            assert_eq!(p.disposition, Disposition::Attachment, "{name:?}");
            assert_eq!(p.content_type, "application/octet-stream");
            assert!(
                p.header("content-disposition")
                    .unwrap()
                    .starts_with("attachment;")
            );
        }
    }

    #[test]
    fn markup_script_and_unknown_are_always_downloads() {
        for (m, head, name) in [
            ("text/plain", &b"<!DOCTYPE html><p>x"[..], Some("a.html")),
            ("text/plain", &b"  \n<?xml version=\"1.0\"?><a/>"[..], None),
            ("text/plain", &b"\xef\xbb\xbf<html>"[..], None),
            ("text/plain", &b"alert(1)"[..], Some("x.js")),
            ("text/plain", &b"alert(1)"[..], Some("x.MJS")),
            ("text/plain", &b"plain"[..], Some("feed.xml")),
            ("text/plain", &b"\xff\xfe<\0s\0"[..], None),
            ("application/octet-stream", &b"\x00\x01"[..], None),
            ("application/zip", &b"PK\x03\x04"[..], Some("a.zip")),
            ("application/pdf", &b"%PDF-1.7"[..], Some("a.pdf")),
            ("image/heic", &b"....ftypheic"[..], Some("a.heic")),
            ("image/svg+xml", SVG, Some("a.svg")),
            ("text/html", &b"<p>"[..], None),
            ("application/javascript", &b"x"[..], None),
            // an image-looking name does not rescue markup bytes
            ("text/plain", SVG, Some("cat.png")),
        ] {
            assert_eq!(
                disposition(m, head, name),
                Disposition::Attachment,
                "{m} {name:?}"
            );
        }
    }

    #[test]
    fn images_and_plain_text_show_in_the_sandbox() {
        assert_eq!(
            disposition("image/png", b"\x89PNG", Some("a.png")),
            Disposition::InlineSandboxed
        );
        for m in ["image/jpeg", "image/gif", "image/webp"] {
            assert_eq!(disposition(m, b"", None), Disposition::InlineSandboxed);
        }
        let p = policy("text/plain", b"hello", Some("n.txt"), "ab", 5);
        assert_eq!(p.disposition, Disposition::InlineSandboxed);
        assert_eq!(p.content_type, "text/plain; charset=utf-8");
    }

    #[test]
    fn header_set_is_exact_and_has_no_cookies() {
        let p = policy("image/png", b"\x89PNG", Some("a.png"), "cafe", 12);
        assert_eq!(
            p.header("Content-Security-Policy"),
            Some("default-src 'none'; sandbox")
        );
        assert_eq!(p.header("X-Content-Type-Options"), Some("nosniff"));
        assert_eq!(p.header("Cross-Origin-Resource-Policy"), Some("same-site"));
        assert_eq!(p.header("Content-Length"), Some("12"));
        assert_eq!(p.header("ETag"), Some("\"sha256-cafe\""));
        assert!(p.header("Set-Cookie").is_none());
        assert!(IGNORED_REQUEST_HEADERS.contains(&"cookie"));
        // every response, inline or not, has the three security headers
        let d = policy("application/zip", b"PK", Some("a.zip"), "cafe", 2);
        for q in [&p, &d] {
            assert!(q.header("content-security-policy").is_some());
            assert!(q.header("x-content-type-options").is_some());
            assert!(q.header("cross-origin-resource-policy").is_some());
        }
    }

    #[test]
    fn filename_star_is_cut_on_a_character_and_covers_replaced_characters() {
        // many 3-byte characters: the cut must land between characters
        let long = "€".repeat(200);
        let p = policy("application/zip", b"PK", Some(&long), "ab", 1);
        let v = p.header("content-disposition").unwrap();
        let enc = v.split("filename*=UTF-8''").nth(1).unwrap();
        assert!(enc.len() <= 360);
        assert_eq!(enc.len() % 9, 0, "whole characters only: {enc}");
        // a percent sign is replaced in the quoted name, so filename* has it
        let p = policy("application/zip", b"PK", Some("100%.zip"), "ab", 1);
        let v = p.header("content-disposition").unwrap();
        assert!(v.contains("filename=\"100_.zip\""), "{v}");
        assert!(v.contains("filename*=UTF-8''100%25.zip"), "{v}");
        // a plain name has no filename*
        let p = policy("application/zip", b"PK", Some("plain.zip"), "ab", 1);
        assert!(
            !p.header("content-disposition")
                .unwrap()
                .contains("filename*")
        );
    }

    #[test]
    fn filenames_cannot_break_the_header() {
        let p = policy(
            "application/zip",
            b"PK",
            Some("a\"b\r\nSet-Cookie: x=1.zip"),
            "ab",
            1,
        );
        let v = p.header("content-disposition").unwrap();
        assert!(!v.contains('\r') && !v.contains('\n'));
        assert!(!v.contains("\"b"));
        let p = policy(
            "application/zip",
            b"PK",
            Some("../../Rechnung März.zip"),
            "ab",
            1,
        );
        let v = p.header("content-disposition").unwrap();
        assert!(v.contains("filename=\"Rechnung M_rz.zip\""), "{v}");
        assert!(
            v.contains("filename*=UTF-8''Rechnung%20M%C3%A4rz.zip"),
            "{v}"
        );
        let p = policy("application/zip", b"PK", None, "ab", 1);
        assert_eq!(
            p.header("content-disposition"),
            Some("attachment; filename=\"file\"")
        );
    }
}

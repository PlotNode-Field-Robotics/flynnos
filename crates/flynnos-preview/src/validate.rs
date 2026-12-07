//! The caller's check of a worker's answer. The worker read untrusted bytes,
//! so its answer is untrusted too: only the kinds that media type may
//! produce are accepted, only known fields are kept (rebuilt, never copied),
//! numbers and lists are capped, text is cleaned of control, ANSI, bidi and
//! invisible characters, and a thumbnail must really decode as a PNG of at
//! most [`THUMB_MAX`] pixels a side.

use serde_json::{Map, Value, json};

/// Longest side of any thumbnail.
pub const THUMB_MAX: u64 = 256;
/// Most archive entries kept.
pub const MAX_ENTRIES: usize = 10_000;
/// Longest entry path, in characters.
pub const MAX_PATH: usize = 4096;
/// Longest extracted text, in bytes.
pub const MAX_TEXT: usize = 64 * 1024;
/// Longest reason or error, in characters.
pub const MAX_REASON: usize = 300;

/// Unicode format characters (Cf) and the soft hyphen: bidi controls,
/// zero-width characters and the like.
fn is_format(c: char) -> bool {
    matches!(c as u32,
        0x00AD | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2
        | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F
        | 0xFEFF | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F
        | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F)
}

/// One line of text for people: control and format characters become
/// U+FFFD (so a hidden one shows), cut at `max` characters.
pub fn clean(s: &str, max: usize) -> String {
    s.chars()
        .take(max)
        .map(|c| {
            if c.is_control() || is_format(c) {
                '\u{fffd}'
            } else {
                c
            }
        })
        .collect()
}

/// Body text: as [`clean`], but newlines, tabs and form feeds stay; cut at
/// `max` bytes on a character boundary.
fn clean_text(s: &str, max: usize) -> (String, bool) {
    let mut out = String::new();
    for c in s.chars() {
        let c = if matches!(c, '\n' | '\t' | '\u{c}') {
            c
        } else if c.is_control() || is_format(c) {
            '\u{fffd}'
        } else {
            c
        };
        if out.len() + c.len_utf8() > max {
            return (out, true);
        }
        out.push(c);
    }
    (out, false)
}

fn uint(v: &Value, k: &str, max: u64) -> Result<u64, String> {
    v[k].as_u64()
        .filter(|n| *n <= max)
        .ok_or_else(|| format!("{k} is not a number up to {max}"))
}

fn flag(v: &Value, k: &str) -> Result<bool, String> {
    v[k].as_bool()
        .ok_or_else(|| format!("{k} is not true or false"))
}

fn reason(v: &Value) -> String {
    clean(v["reason"].as_str().unwrap_or(""), MAX_REASON)
}

/// A base64 PNG that decodes, at most [`THUMB_MAX`] a side, matching the
/// width and height it claims.
fn thumb(v: &Value, out: &mut Map<String, Value>) -> Result<(), String> {
    png_of(v, out, THUMB_MAX, THUMB_MAX)
}

/// A base64 PNG that decodes, at most `max_w` x `max_h`, matching the width
/// and height it claims.
fn png_of(v: &Value, out: &mut Map<String, Value>, max_w: u64, max_h: u64) -> Result<(), String> {
    let b = v["png"].as_str().ok_or("png is missing")?;
    let png = crate::b64::decode(b).ok_or("png is not base64")?;
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("png is not a PNG".into());
    }
    let mut r =
        image::ImageReader::with_format(std::io::Cursor::new(&png), image::ImageFormat::Png);
    let mut lim = image::Limits::default();
    lim.max_image_width = Some(max_w as u32);
    lim.max_image_height = Some(max_h as u32);
    lim.max_alloc = Some((max_w * max_h * 4 + 1024 * 1024).max(4 * 1024 * 1024));
    r.limits(lim);
    let img = r
        .decode()
        .map_err(|e| format!("png does not decode: {e}"))?;
    let (w, h) = (u64::from(img.width()), u64::from(img.height()));
    if uint(v, "width", max_w)? != w || uint(v, "height", max_h)? != h || w == 0 || h == 0 {
        return Err("thumbnail size does not match its PNG".into());
    }
    out.insert("width".into(), json!(w));
    out.insert("height".into(), json!(h));
    out.insert("png".into(), json!(b));
    Ok(())
}

/// The jail policy every answer must meet: rlimits and the seccomp allow
/// list, always (landlock is a second layer and may be missing).
pub fn jail_ok(report: &Value) -> bool {
    report["rlimits"] == true && report["seccomp"] == "allowlist"
}

/// A jail report rebuilt from known fields only.
pub fn jail_report(report: &Value) -> Value {
    let landlock = report["landlock"]
        .as_str()
        .filter(|l| matches!(*l, "full" | "partial" | "none" | "off"))
        .unwrap_or("unknown");
    json!({"rlimits": report["rlimits"] == true, "landlock": landlock,
        "seccomp": if jail_ok(report) { "allowlist" } else { "none" }})
}

/// The kinds a media type may produce.
fn allowed(media: &str) -> &'static [&'static str] {
    match media {
        "image/jpeg" | "image/png" | "image/gif" | "image/webp" => {
            &["image", "image_refused", "error"]
        }
        "application/zip" | "application/x-tar" | "application/gzip" => {
            &["archive", "archive_refused", "none", "error"]
        }
        "application/pdf" => &["pdf", "pdf_refused", "deferred", "error"],
        crate::JAIL_PROBE => &["probe"],
        _ => &["none", "error"],
    }
}

/// The most text a viewer text job keeps, in bytes.
pub const MAX_DOC_TEXT: usize = 1024 * 1024;

/// The kinds a viewer job may produce for a media type.
fn allowed_view(media: &str, job: &crate::job::Job) -> &'static [&'static str] {
    use crate::job::Job;
    let image = matches!(
        media,
        "image/jpeg" | "image/png" | "image/gif" | "image/webp"
    );
    match (job, media) {
        (Job::Page { .. }, "application/pdf") => &["page", "pdf_refused", "deferred", "error"],
        (Job::Page { .. }, _) if image => &["page", "image_refused", "error"],
        (Job::Text { .. }, "application/pdf") => &["pdf_text", "pdf_refused", "deferred", "error"],
        (Job::Text { format }, "text/plain") if format == "html" => &["text", "error"],
        _ => &["error"],
    }
}

/// Check and rebuild one answer of `job` for `media`: the preview's rules
/// for [`crate::job::Job::Preview`], the viewer's for the others.
pub fn job_result(media: &str, job: &crate::job::Job, v: &Value) -> Result<Value, String> {
    use crate::job::{Job, MAX_HEIGHT, MAX_WIDTH};
    if *job == Job::Preview {
        return result(media, v);
    }
    let kind = v["kind"].as_str().ok_or("no kind")?;
    if !allowed_view(media, job).contains(&kind) {
        return Err(format!("{media} cannot produce {}", clean(kind, 40)));
    }
    let mut o = Map::new();
    o.insert("kind".into(), json!(kind));
    match kind {
        "page" => {
            let pages = uint(v, "pages", 1_000_000)?;
            let page = uint(v, "page", pages)?;
            if page == 0 {
                return Err("page is 0".into());
            }
            if let Job::Page { page: want, width } = job {
                if u64::from(*want) != page {
                    return Err("the worker rendered another page".into());
                }
                if v.get("png").is_some() {
                    png_of(
                        v,
                        &mut o,
                        u64::from((*width).min(MAX_WIDTH)),
                        u64::from(MAX_HEIGHT),
                    )?;
                }
            }
            o.insert("page".into(), json!(page));
            o.insert("pages".into(), json!(pages));
            for k in ["orig_width", "orig_height"] {
                if v.get(k).is_some() {
                    o.insert(k.into(), json!(uint(v, k, 1 << 20)?));
                }
            }
            if let Some(m) = v["render_error"].as_str() {
                o.insert("render_error".into(), json!(clean(m, MAX_REASON)));
            }
            if let Some(t) = v["text"].as_str() {
                let (t, cut) = clean_text(t, MAX_TEXT);
                o.insert("text".into(), json!(t));
                o.insert(
                    "text_truncated".into(),
                    json!(cut || v["text_truncated"] == true),
                );
            }
        }
        "pdf_text" => {
            o.insert("pages".into(), json!(uint(v, "pages", 1_000_000)?));
            let list = v["texts"].as_array().ok_or("texts is not a list")?;
            if list.len() > 2000 {
                return Err("more than 2000 pages of text".into());
            }
            let mut used = 0;
            let mut cut_any = v["truncated"] == true;
            let mut texts = Vec::with_capacity(list.len());
            for t in list {
                let (t, cut) = clean_text(t.as_str().unwrap_or(""), MAX_DOC_TEXT - used);
                used += t.len();
                cut_any |= cut;
                texts.push(json!(t));
            }
            o.insert("texts".into(), json!(texts));
            o.insert("truncated".into(), json!(cut_any));
        }
        "text" => {
            let (t, cut) = clean_text(v["text"].as_str().unwrap_or(""), MAX_DOC_TEXT);
            o.insert("format".into(), json!("markdown"));
            o.insert("text".into(), json!(t));
            o.insert("truncated".into(), json!(cut || v["truncated"] == true));
        }
        _ => {
            o.insert("reason".into(), json!(reason(v)));
        }
    }
    Ok(Value::Object(o))
}

/// Body text as people may see it: control, bidi and invisible characters
/// become U+FFFD; newlines and tabs stay; cut at `max` bytes. True when cut.
pub fn clean_body(s: &str, max: usize) -> (String, bool) {
    clean_text(s, max)
}

/// Check and rebuild one answer for `media`.
pub fn result(media: &str, v: &Value) -> Result<Value, String> {
    let kind = v["kind"].as_str().ok_or("no kind")?;
    if !allowed(media).contains(&kind) {
        return Err(format!("{media} cannot produce {}", clean(kind, 40)));
    }
    let mut o = Map::new();
    o.insert("kind".into(), json!(kind));
    match kind {
        "image" => {
            thumb(v, &mut o)?;
            o.insert("orig_width".into(), json!(uint(v, "orig_width", 1 << 20)?));
            o.insert(
                "orig_height".into(),
                json!(uint(v, "orig_height", 1 << 20)?),
            );
            let gps = match &v["gps"] {
                Value::Null => Value::Null,
                Value::Array(a) if a.len() == 2 => {
                    let la = a[0].as_i64().filter(|x| x.abs() <= 90_000_000);
                    let lo = a[1].as_i64().filter(|x| x.abs() <= 180_000_000);
                    match (la, lo) {
                        (Some(la), Some(lo)) => json!([la, lo]),
                        _ => return Err("gps is out of range".into()),
                    }
                }
                _ => return Err("gps is not [lat, lon]".into()),
            };
            o.insert("gps".into(), gps);
        }
        "archive" => {
            let a = v["archive"].as_str().unwrap_or("");
            if !["zip", "tar", "tar_gz"].contains(&a) {
                return Err("archive is not zip, tar or tar_gz".into());
            }
            o.insert("archive".into(), json!(a));
            let list = v["entries"].as_array().ok_or("entries is not a list")?;
            if list.len() > MAX_ENTRIES {
                return Err(format!("more than {MAX_ENTRIES} entries"));
            }
            let mut entries = Vec::with_capacity(list.len());
            for e in list {
                let path = e["path"].as_str().ok_or("an entry has no path")?;
                entries.push(json!({
                    "path": clean(path, MAX_PATH),
                    "size": uint(e, "size", u64::MAX)?,
                    "compressed_size": e["compressed_size"].as_u64(),
                    "is_dir": flag(e, "is_dir")?,
                    "encrypted": flag(e, "encrypted")?,
                    "looks_like_archive": flag(e, "looks_like_archive")?,
                }));
            }
            o.insert("entries".into(), json!(entries));
            o.insert(
                "total_uncompressed".into(),
                json!(uint(v, "total_uncompressed", u64::MAX)?),
            );
            o.insert(
                "total_compressed".into(),
                json!(v["total_compressed"].as_u64()),
            );
        }
        "pdf" => {
            o.insert("pages".into(), json!(uint(v, "pages", 1_000_000)?));
            if v.get("png").is_some() {
                thumb(v, &mut o)?;
            }
            if let Some(m) = v["render_error"].as_str() {
                o.insert("render_error".into(), json!(clean(m, MAX_REASON)));
            }
            if let Some(t) = v["text"].as_str() {
                let (t, cut) = clean_text(t, MAX_TEXT);
                o.insert("text".into(), json!(t));
                o.insert(
                    "text_truncated".into(),
                    json!(cut || v["text_truncated"] == true),
                );
            }
        }
        "probe" => {
            for (k, x) in v.as_object().into_iter().flatten() {
                if k != "kind" && (x.is_boolean() || x.is_i64()) {
                    o.insert(clean(k, 40), x.clone());
                }
            }
        }
        "none" => {}
        _ => {
            o.insert("reason".into(), json!(reason(v)));
        }
    }
    Ok(Value::Object(o))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_kinds_a_media_type_makes_pass() {
        assert!(result("image/png", &json!({"kind": "archive", "entries": []})).is_err());
        assert!(result("text/plain", &json!({"kind": "pdf", "pages": 1})).is_err());
        assert!(result("text/plain", &json!({"kind": "probe"})).is_err());
        let r = result("text/plain", &json!({"kind": "none", "extra": "dropped"})).unwrap();
        assert_eq!(r, json!({"kind": "none"}));
    }

    #[test]
    fn names_and_text_are_cleaned_and_capped() {
        let r = result(
            "application/zip",
            &json!({"kind": "archive", "archive": "zip", "total_uncompressed": 1,
                "entries": [{"path": "a\u{1b}[31m\u{202e}b", "size": 1, "is_dir": false,
                    "encrypted": false, "looks_like_archive": false}]}),
        )
        .unwrap();
        assert_eq!(r["entries"][0]["path"], "a\u{fffd}[31m\u{fffd}b");
        let long = "x".repeat(MAX_TEXT + 10);
        let r = result(
            "application/pdf",
            &json!({"kind": "pdf", "pages": 3, "text": long}),
        )
        .unwrap();
        assert_eq!(r["text"].as_str().unwrap().len(), MAX_TEXT);
        assert_eq!(r["text_truncated"], true);
    }

    #[test]
    fn a_thumbnail_must_decode_and_be_small() {
        let fake = json!({"kind": "image", "width": 10, "height": 10, "orig_width": 10,
            "orig_height": 10, "png": crate::b64::encode(b"\x89PNG\r\n\x1a\nnot really"), "gps": null});
        assert!(result("image/png", &fake).is_err());
        let mut big = Vec::new();
        image::DynamicImage::new_rgb8(300, 10)
            .write_to(&mut std::io::Cursor::new(&mut big), image::ImageFormat::Png)
            .unwrap();
        let big = json!({"kind": "image", "width": 300, "height": 10, "orig_width": 300,
            "orig_height": 10, "png": crate::b64::encode(&big), "gps": null});
        assert!(result("image/png", &big).is_err());
    }
}

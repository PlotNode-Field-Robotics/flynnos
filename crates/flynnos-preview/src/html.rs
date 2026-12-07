//! HTML shown as sanitised Markdown (viewer phase 1, F-024 #3): the file is
//! parsed in the jailed worker and only its text survives. Scripts, styles,
//! frames, forms, embedded objects, comments and every attribute except an
//! `http(s)`/`mailto` link target and an image's `alt` are dropped; nothing
//! is ever fetched. Headings, paragraphs, lists, `pre`, emphasis, code and
//! table cells become their Markdown forms. Input and output are capped.

use serde_json::{Value, json};
use std::fs::File;
use std::io::Read;

/// The largest HTML file read.
pub const MAX_HTML_BYTES: u64 = 4 * 1024 * 1024;
/// The most Markdown made.
pub const MAX_MARKDOWN: usize = 1024 * 1024;

/// Elements whose whole content is dropped.
const SKIP: &[&str] = &[
    "script", "style", "head", "noscript", "template", "iframe", "object", "embed", "svg", "math",
    "frameset", "frame", "select", "textarea", "button", "canvas", "audio", "video",
];

/// The worker job: the blob as HTML, out as Markdown.
pub fn to_markdown(blob: File) -> Value {
    let mut bytes = Vec::new();
    if let Err(e) = blob.take(MAX_HTML_BYTES + 1).read_to_end(&mut bytes) {
        return json!({"kind": "error", "reason": format!("read failed: {e}")});
    }
    if bytes.len() as u64 > MAX_HTML_BYTES {
        return json!({"kind": "error", "reason": format!("over {MAX_HTML_BYTES} bytes")});
    }
    let src = String::from_utf8_lossy(&bytes);
    let (text, truncated) = convert(&src);
    json!({"kind": "text", "format": "markdown", "text": text, "truncated": truncated})
}

struct Out {
    s: String,
    /// Inside `pre`: whitespace is kept.
    pre: u32,
    /// The pending space between words.
    space: bool,
    truncated: bool,
}

impl Out {
    fn push(&mut self, t: &str) {
        if self.s.len() + t.len() > MAX_MARKDOWN {
            self.truncated = true;
            return;
        }
        self.s.push_str(t);
    }

    fn text(&mut self, t: &str) {
        if self.pre > 0 {
            self.push(t);
            return;
        }
        for (i, w) in t.split_ascii_whitespace().enumerate() {
            let lead = i > 0 || t.starts_with(|c: char| c.is_ascii_whitespace());
            if (lead || self.space) && !self.s.is_empty() && !self.s.ends_with(['\n', ' ']) {
                self.push(" ");
            }
            self.space = false;
            self.push(w);
        }
        if t.ends_with(|c: char| c.is_ascii_whitespace()) {
            self.space = true;
        }
    }

    /// An opening marker (`**`, `[`): the space before it comes first.
    fn open(&mut self, t: &str) {
        if self.space && !self.s.is_empty() && !self.s.ends_with(['\n', ' ']) {
            self.push(" ");
        }
        self.space = false;
        self.push(t);
    }

    /// End the current block: at most one blank line.
    fn block(&mut self) {
        self.space = false;
        while self.s.ends_with(' ') {
            self.s.pop();
        }
        if self.s.is_empty() || self.s.ends_with("\n\n") {
            return;
        }
        self.push(if self.s.ends_with('\n') { "\n" } else { "\n\n" });
    }

    fn line(&mut self) {
        self.space = false;
        while self.s.ends_with(' ') {
            self.s.pop();
        }
        if !self.s.is_empty() && !self.s.ends_with('\n') {
            self.push("\n");
        }
    }
}

/// One tag: its lower-case name, whether it closes, and its attributes.
struct Tag {
    name: String,
    close: bool,
    attrs: Vec<(String, String)>,
}

fn parse_tag(t: &str) -> Option<Tag> {
    let t = t.trim();
    let (close, t) = match t.strip_prefix('/') {
        Some(r) => (true, r.trim_start()),
        None => (false, t),
    };
    let t = t.strip_suffix('/').unwrap_or(t);
    let end = t.find(|c: char| c.is_ascii_whitespace()).unwrap_or(t.len());
    let name = t[..end].to_ascii_lowercase();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let mut attrs = Vec::new();
    let mut rest = &t[end..];
    while !rest.is_empty() && attrs.len() < 32 {
        rest = rest.trim_start();
        let k_end = rest
            .find(|c: char| c == '=' || c.is_ascii_whitespace())
            .unwrap_or(rest.len());
        let key = rest[..k_end].to_ascii_lowercase();
        rest = rest[k_end..].trim_start();
        let mut val = String::new();
        if let Some(r) = rest.strip_prefix('=') {
            let r = r.trim_start();
            if let Some(q) = r.chars().next().filter(|c| *c == '"' || *c == '\'') {
                let body = &r[1..];
                let e = body.find(q).unwrap_or(body.len());
                val = body[..e].to_string();
                rest = body.get(e + 1..).unwrap_or("");
            } else {
                let e = r.find(|c: char| c.is_ascii_whitespace()).unwrap_or(r.len());
                val = r[..e].to_string();
                rest = &r[e..];
            }
        }
        if key.is_empty() {
            break;
        }
        attrs.push((key, decode_entities(&val)));
    }
    Some(Tag { name, close, attrs })
}

fn attr<'a>(t: &'a Tag, k: &str) -> Option<&'a str> {
    t.attrs
        .iter()
        .find(|(a, _)| a == k)
        .map(|(_, v)| v.as_str())
}

/// A link target worth showing: `http`, `https` or `mailto`, no spaces or
/// brackets. Anything else (`javascript:`, `data:`, relative) is dropped.
fn safe_href(h: &str) -> Option<String> {
    let h = h.trim();
    let lower = h.to_ascii_lowercase();
    let ok_scheme = ["http://", "https://", "mailto:"]
        .iter()
        .any(|s| lower.starts_with(s));
    (ok_scheme
        && h.len() <= 2048
        && !h
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "()<>[]".contains(c)))
    .then(|| h.to_string())
}

/// Decode the character references people use.
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest[1..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '#'))
            .map(|e| e + 1)
            .unwrap_or(rest.len());
        let name = &rest[1..end];
        let ch = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            "hellip" => Some('…'),
            "copy" => Some('©'),
            "reg" => Some('®'),
            "deg" => Some('°'),
            "times" => Some('×'),
            _ => name
                .strip_prefix("#x")
                .or_else(|| name.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32)
                .filter(|c| *c != '\0')
                .map(|c| if c == '\u{a0}' { ' ' } else { c }),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = rest.get(end..).unwrap_or("");
                if let Some(r) = rest.strip_prefix(';') {
                    rest = r;
                }
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Convert HTML text to Markdown; true when the result was cut.
pub fn convert(src: &str) -> (String, bool) {
    let mut o = Out {
        s: String::new(),
        pre: 0,
        space: false,
        truncated: false,
    };
    // the element whose content is being skipped, and its depth
    let mut skip: Option<(String, u32)> = None;
    // open links: the target to print after the link text
    let mut links: Vec<Option<String>> = Vec::new();
    let mut rest = src;
    while !rest.is_empty() && !o.truncated {
        let Some(lt) = rest.find('<') else {
            if skip.is_none() {
                o.text(&decode_entities(rest));
            }
            break;
        };
        if lt > 0 && skip.is_none() {
            o.text(&decode_entities(&rest[..lt]));
        }
        rest = &rest[lt..];
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.find("-->").map_or("", |e| &r[e + 3..]);
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            rest = rest.find('>').map_or("", |e| &rest[e + 1..]);
            continue;
        }
        let Some(gt) = rest.find('>') else {
            // a lone '<' is text
            if skip.is_none() {
                o.text(&decode_entities(rest));
            }
            break;
        };
        let raw = &rest[1..gt];
        rest = &rest[gt + 1..];
        let Some(tag) = parse_tag(raw) else {
            if skip.is_none() {
                o.text(&decode_entities(&format!("<{raw}>")));
            }
            continue;
        };
        if let Some((name, depth)) = &mut skip {
            if *name == tag.name {
                if tag.close {
                    *depth -= 1;
                    if *depth == 0 {
                        skip = None;
                    }
                } else {
                    *depth += 1;
                }
            }
            continue;
        }
        if SKIP.contains(&tag.name.as_str()) {
            if !tag.close && !raw.trim_end().ends_with('/') {
                skip = Some((tag.name.clone(), 1));
            }
            continue;
        }
        let n = tag.name.as_str();
        match (n, tag.close) {
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", false) => {
                o.block();
                let level = usize::from(n.as_bytes()[1] - b'0');
                o.push(&format!("{} ", "#".repeat(level)));
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", true) => o.block(),
            (
                "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "nav"
                | "aside" | "table" | "ul" | "ol" | "dl" | "figure" | "form" | "body",
                _,
            ) => o.block(),
            ("blockquote", false) => {
                o.block();
                o.push("> ");
            }
            ("blockquote", true) => o.block(),
            ("br", _) => o.line(),
            ("hr", _) => {
                o.block();
                o.push("---");
                o.block();
            }
            ("li", false) => {
                o.line();
                o.push("- ");
            }
            ("dt" | "dd" | "tr" | "li", _) => o.line(),
            ("td" | "th", false) => {
                if !o.s.ends_with('\n') && !o.s.is_empty() {
                    o.push(" | ");
                }
            }
            ("pre", false) => {
                o.block();
                o.push("```\n");
                o.pre += 1;
            }
            ("pre", true) => {
                o.pre = o.pre.saturating_sub(1);
                o.line();
                o.push("```");
                o.block();
            }
            ("code" | "kbd" | "samp", false) if o.pre == 0 => o.open("`"),
            ("code" | "kbd" | "samp", true) if o.pre == 0 => o.push("`"),
            ("strong" | "b", false) => o.open("**"),
            ("strong" | "b", true) => o.push("**"),
            ("em" | "i", false) => o.open("*"),
            ("em" | "i", true) => o.push("*"),
            ("a", false) => {
                if attr(&tag, "href").and_then(safe_href).is_some() {
                    o.open("[");
                }
                links.push(attr(&tag, "href").and_then(safe_href));
            }
            ("a", true) => {
                if let Some(Some(h)) = links.pop() {
                    o.push(&format!("]({h})"));
                }
            }
            ("img", _) => {
                let alt = attr(&tag, "alt").unwrap_or("").trim();
                o.text(&format!(
                    " [image{}{}] ",
                    if alt.is_empty() { "" } else { ": " },
                    alt
                ));
            }
            _ => {}
        }
    }
    let mut s = o.s.trim().to_string();
    // no more than one blank line anywhere
    while s.contains("\n\n\n") {
        s = s.replace("\n\n\n", "\n\n");
    }
    (s, o.truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_styles_and_attributes_are_gone() {
        let (md, cut) = convert(
            "<html><head><title>T</title><style>body{}</style></head><body>\
             <h1 onclick=\"x()\">Pump <b>manual</b></h1><script>alert(1)</script>\
             <p>Turn the <i>valve</i> &amp; wait&nbsp;5&#160;min.</p>\
             <iframe src=\"https://evil\">no</iframe>\
             <ul><li>one</li><li>two <a href=\"javascript:x\">bad</a></li></ul>\
             <p>See <a href=\"https://example.org/x\">the site</a>.</p>\
             <pre>a  b\n  c</pre><img src=\"x.png\" alt=\"wiring\"><!-- note --></body></html>",
        );
        assert!(!cut);
        assert!(md.starts_with("# Pump **manual**"), "{md}");
        assert!(!md.contains("alert") && !md.contains("body{}") && !md.contains("evil"));
        assert!(!md.contains("onclick") && !md.contains("javascript") && !md.contains("note"));
        assert!(md.contains("Turn the *valve* & wait 5 min."), "{md}");
        assert!(md.contains("- one\n- two bad"), "{md}");
        assert!(md.contains("[the site](https://example.org/x)"), "{md}");
        assert!(md.contains("```\na  b\n  c\n```"), "{md}");
        assert!(md.contains("[image: wiring]"), "{md}");
    }

    #[test]
    fn broken_html_does_not_hang_or_panic() {
        for s in [
            "<",
            "<<<>>>",
            "<a href=\"x",
            "<script>never closed",
            "&#xFFFFFFFF; &#0; &unknown; &",
            "<p>\u{202e}é</p>",
            "<svg><svg></svg>still skipped</svg>after",
        ] {
            let (md, _) = convert(s);
            assert!(md.len() < 100, "{s} -> {md}");
        }
        assert_eq!(convert("<svg><svg></svg>x</svg>after").0, "after");
    }

    #[test]
    fn the_output_is_capped() {
        let big = "<p>word</p>".repeat(MAX_MARKDOWN / 4);
        let (md, cut) = convert(&big);
        assert!(cut && md.len() <= MAX_MARKDOWN);
    }
}

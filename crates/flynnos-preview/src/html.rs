//! HTML shown as sanitised Markdown (viewer phase 1, F-024 #3): the file is
//! parsed in the jailed worker and only its text survives. Scripts, styles,
//! frames, forms, embedded objects, comments and every attribute except an
//! `http(s)`/`mailto` link target and an image's `alt` are dropped; nothing
//! is ever fetched. Headings, paragraphs, lists, `pre`, emphasis, code and
//! table cells become their Markdown forms. Input and output are capped.
//!
//! **The output is inert Markdown.** Every character of the file's text (and
//! of an image's `alt`) that Markdown or HTML would read as markup is
//! escaped: `\ ` * _ [ ] ( ) ! #` and `|` get a backslash, `&`, `<` and `>`
//! become `&amp;`, `&lt;` and `&gt;`, a line that starts like a list item
//! (`-`, `+`, `1.`) is escaped, and a `pre` block's fence is longer than any
//! run of backticks inside it. So no Markdown renderer (PORTAL's, a web
//! view's, Claude's) can find a link, an image, raw HTML or a fence that the
//! converter did not make itself. Inline `code` is shown as plain text.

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

/// Escape text for Markdown (see the module docs). `line_start`: the text
/// begins a line, so a list-like start is escaped too.
pub fn escape(t: &str, line_start: bool) -> String {
    let mut out = String::with_capacity(t.len() + 8);
    for c in t.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\\' | '`' | '*' | '_' | '[' | ']' | '(' | ')' | '!' | '#' | '|' | '~' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    if line_start {
        let b = out.as_bytes();
        let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
        if matches!(b.first(), Some(b'-' | b'+' | b'=')) {
            out.insert(0, '\\');
        } else if digits > 0 && matches!(b.get(digits), Some(b'.' | b')')) {
            out.insert(digits, '\\');
        }
    }
    out
}

/// The longest run of backticks in `s`.
fn longest_backticks(s: &str) -> usize {
    let (mut best, mut run) = (0, 0);
    for c in s.chars() {
        if c == '`' {
            run += 1;
            best = best.max(run);
        } else {
            run = 0;
        }
    }
    best
}

struct Out {
    s: String,
    /// Inside `pre`: whitespace is kept.
    pre: u32,
    /// Where the open `pre` block's content starts in `s`.
    pre_at: Option<usize>,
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

    fn at_line_start(&self) -> bool {
        self.s.is_empty() || self.s.ends_with('\n')
    }

    fn text(&mut self, t: &str) {
        if self.pre > 0 {
            // a code block: kept as it is (its fence is made long enough
            // when it closes), only control characters dropped
            let clean: String = t
                .chars()
                .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                .collect();
            self.push(&clean);
            return;
        }
        for (i, w) in t.split_ascii_whitespace().enumerate() {
            let lead = i > 0 || t.starts_with(|c: char| c.is_ascii_whitespace());
            if (lead || self.space) && !self.s.is_empty() && !self.s.ends_with(['\n', ' ']) {
                self.push(" ");
            }
            self.space = false;
            let start = self.at_line_start();
            self.push(&escape(w, start));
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

    /// Close an open `pre` block with fences longer than any backtick run
    /// in it.
    fn close_pre(&mut self) {
        let Some(at) = self.pre_at.take() else {
            return;
        };
        let body = self.s.split_off(at.min(self.s.len()));
        let fence = "`".repeat(longest_backticks(&body).max(2) + 1);
        let body = body.trim_matches('\n');
        self.s.push_str(&format!("{fence}\n{body}\n{fence}"));
        if self.s.len() > MAX_MARKDOWN {
            // the cap cut it: still a closed block
            let mut cut = MAX_MARKDOWN.saturating_sub(fence.len() + 1);
            while !self.s.is_char_boundary(cut) {
                cut -= 1;
            }
            self.s.truncate(cut);
            self.s.push('\n');
            self.s.push_str(&fence);
            self.truncated = true;
        }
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
    // `<script/x>` is a script tag, as browsers read it
    let end = t
        .find(|c: char| c.is_ascii_whitespace() || c == '/')
        .unwrap_or(t.len());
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
        pre_at: None,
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
                if o.pre == 0 {
                    o.block();
                    o.pre_at = Some(o.s.len());
                }
                o.pre += 1;
            }
            ("pre", true) => {
                if o.pre == 1 {
                    o.close_pre();
                    o.block();
                }
                o.pre = o.pre.saturating_sub(1);
            }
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
                // made here, so its own brackets are escaped too: never an image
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
    if o.pre > 0 {
        o.close_pre();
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
        assert!(md.contains("Turn the *valve* &amp; wait 5 min."), "{md}");
        assert!(md.contains("- one\n- two bad"), "{md}");
        assert!(md.contains("[the site](https://example.org/x)"), "{md}");
        assert!(md.contains("```\na  b\n  c\n```"), "{md}");
        assert!(md.contains("\\[image: wiring\\]"), "{md}");
    }

    /// Each way text could become markup in the Markdown made from it.
    #[test]
    fn nothing_in_the_text_becomes_markup() {
        let cases = [
            // a remote image written as text, or hidden in alt
            ("<p>![x](https://evil/t.png)</p>", "!["),
            ("<img alt=\"![x](https://evil/t.png)\">", "!["),
            // a link to javascript: written as text
            ("<p>[click](javascript:alert(1))</p>", "]("),
            // raw HTML written as text, entity-encoded, or double-encoded
            ("<p>&lt;script&gt;alert(1)&lt;/script&gt;</p>", "<script"),
            ("<p>&amp;lt;img src=x&amp;gt;</p>", "&lt;img"),
            // a tag browsers read as script, written oddly
            ("<script/x>alert(1)</script>after", "alert"),
            // list items, headings and quotes written as text
            ("<p>- not a list</p>", "\n- not"),
            ("<p>1. not a list</p>", "\n1. not"),
            ("<p># not a heading</p>", "\n# not"),
            ("<p>&gt; not a quote</p>", "\n> not"),
            // emphasis and code written as text
            ("<p>*a* _b_ `c`</p>", "*a*"),
        ];
        for (html, bad) in cases {
            let (md, _) = convert(html);
            let md = format!("\n{md}");
            assert!(!md.contains(bad), "{html} -> {md}");
        }
        // a pre block cannot be closed early by its own backticks
        let (md, _) = convert("<pre>a\n```\n[x](https://evil)\n</pre><p>after</p>");
        assert!(md.starts_with("````\n"), "{md}");
        assert!(md.contains("\n````\n\nafter"), "{md}");
        // and an unclosed pre is closed at the end
        let (md, _) = convert("<pre>x ``` y");
        assert!(md.starts_with("````\n") && md.ends_with("\n````"), "{md}");
    }

    /// Bump [`crate::VIEW_DERIVER_VERSION`] whenever what the converter
    /// makes changes (cached Markdown made by the old rules is then never
    /// served), and update the pinned output here with it.
    #[test]
    fn the_output_is_pinned_to_the_view_deriver_version() {
        let (md, _) = convert("<h2>A*b</h2><p>1. x &amp; <b>y</b> [z]</p><pre>`q`</pre>");
        assert_eq!(
            (crate::VIEW_DERIVER_VERSION, md.as_str()),
            (2, "## A\\*b\n\n1\\. x &amp; **y** \\[z\\]\n\n```\n`q`\n```")
        );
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

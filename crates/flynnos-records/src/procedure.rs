//! Procedures (Stage 4, F-061.1): the skills every Claude follows, kept as
//! `procedure` records (`PRC-n`), a kind inside the `rule` type beside the
//! instruction records.
//!
//! A procedure is a set of files: `SKILL.md` (the Agent Skills format: YAML
//! front matter with `name` and `description`, then Markdown) and any
//! reference files beside it. Each file is a blob in the content-addressed
//! store; the record holds only the **manifest** (path, sha256, size of each
//! file) and the manifest's **digest**, which is the procedure's content
//! hash. One record is one version: a changed procedure is a new record with
//! the next `version`, so an old digest stays loadable for whoever pinned it.
//!
//! An agent proposes (`propose`); only the owner's `confirm` makes a version
//! `live` and writes `confirmed_hash` (the digest it confirmed). What is
//! served ([`current`], [`pinned`]) is checked again here on every read,
//! trusting no field a caller could fill in: the record is live (or retired,
//! for a pinned load), its digest is the digest of its files, the confirmed
//! hash equals it, and the owner role wrote that hash.
//!
//! Pure: no I/O. The blob bytes are read by the server (`get @skill/<name>`),
//! which checks each file against its sha256 and the front matter with
//! [`parse_skill_md`].

use crate::kinds::PROCEDURE;
use flynnos_items::canon;
use flynnos_items::model::{ItemState, View};
use flynnos_items::schema::FieldMap;
use serde_json::{Value, json};

/// The manifest format the digest is taken over. A change to what the digest
/// covers is a new format number. `/2` covers the name, the version, the
/// focus selectors and the files: everything that freezes at confirm. (No
/// `/1` record was ever confirmed, so `/1` is not read.)
pub const MANIFEST_FORMAT: &str = "procedure-manifest/2";
/// The file every procedure has, at the top of its file tree.
pub const SKILL_FILE: &str = "SKILL.md";
/// The most files one procedure has.
pub const MAX_FILES: usize = 50;
/// The longest file path in a manifest.
pub const MAX_PATH: usize = 200;
/// The longest name (Agent Skills: 64).
pub const MAX_NAME: usize = 64;
/// The longest description (Agent Skills: 1024).
pub const MAX_DESCRIPTION: usize = 1024;
/// The longest `compatibility` (Agent Skills: 500).
pub const MAX_COMPATIBILITY: usize = 500;
/// The largest file a manifest may name (the blob store's own limit is the
/// real one; this keeps a manifest's sizes sane).
pub const MAX_FILE_SIZE: i64 = 1 << 30;
/// The largest `SKILL.md` (the Agent Skills guide asks for under 500 lines).
pub const MAX_SKILL_MD: u64 = 256 * 1024;
/// The most bytes of front matter read.
pub const MAX_FRONT_BYTES: usize = 64 * 1024;
/// The most lines of front matter read.
pub const MAX_FRONT_LINES: usize = 200;
/// The highest version number.
pub const MAX_VERSION: i64 = 1_000_000;
/// The largest file a procedure carries. Every file, whatever its name, is
/// UTF-8 text of at most this size, read and checked for hidden characters
/// before it is proposed and again when it is served. (No binary files: an
/// agent can read any blob as text, so nothing goes unchecked.)
pub const MAX_TEXT_FILE: u64 = 1024 * 1024;

/// A character a reader cannot see that changes what a model reads: every
/// Default_Ignorable_Code_Point (zero-width, bidi controls, tag characters,
/// the byte-order mark, variation selectors, Hangul fillers, ...), the rest
/// of category Cf, the line and paragraph separators, private-use
/// characters, noncharacters, and controls other than tab, newline and
/// carriage return (a carriage return is allowed only before a newline: see
/// [`text_ok`]). Unassigned code points are not refused: that needs the
/// Unicode tables, which this crate does not carry.
pub fn hidden_char(c: char) -> bool {
    let u = c as u32;
    if c.is_control() {
        return !matches!(c, '\t' | '\n' | '\r');
    }
    matches!(u,
        // Default_Ignorable_Code_Point (Unicode 16)
        0x00AD | 0x034F | 0x061C | 0x115F..=0x1160 | 0x17B4..=0x17B5 | 0x180B..=0x180F
        | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0x3164 | 0xFE00..=0xFE0F
        | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFF8 | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A
        | 0xE0000..=0xE0FFF
        // the rest of Cf, the format characters
        | 0x0600..=0x0605 | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2 | 0xFFF9..=0xFFFB
        | 0x110BD | 0x110CD | 0x13430..=0x1343F
        // line and paragraph separators
        | 0x2028..=0x2029
        // private use
        | 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD
        // noncharacters
        | 0xFDD0..=0xFDEF)
        || (u & 0xFFFE) == 0xFFFE
}

/// The first hidden character in `text` and its line: a [`hidden_char`], or
/// a carriage return not followed by a newline (a lone one makes a terminal
/// write over the text before it). A byte-order mark as the very first
/// character is the file's encoding mark, not text, and is allowed there
/// only.
fn first_hidden(text: &str) -> Option<(usize, char)> {
    let mut line = 1;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\n' {
            line += 1;
        } else if (c == '\r' && it.peek() != Some(&'\n')) || hidden_char(c) {
            return Some((line, c));
        }
    }
    None
}

/// `text` has no hidden characters; the error names the first one as
/// `<U+XXXX>` with its line.
pub fn text_ok(text: &str) -> Result<(), String> {
    match first_hidden(text) {
        None => Ok(()),
        Some((n, c)) => Err(format!(
            "line {n} has a hidden character <U+{:04X}> (zero-width, bidi, tag, private-use, control characters and a carriage return not before a newline are refused)",
            c as u32
        )),
    }
}

/// Check one procedure file's bytes: UTF-8 text of at most
/// [`MAX_TEXT_FILE`] with no hidden characters, whatever its name.
pub fn check_file(path: &str, bytes: &[u8]) -> Result<String, String> {
    if bytes.len() as u64 > MAX_TEXT_FILE {
        return Err(format!("{path}: a file is at most {MAX_TEXT_FILE} bytes"));
    }
    let t = std::str::from_utf8(bytes)
        .map_err(|_| format!("{path}: every file is UTF-8 text (no binary files)"))?;
    text_ok(t).map_err(|e| format!("{path}: {e}"))?;
    Ok(t.to_owned())
}

/// `text` with every hidden character (a lone carriage return too) written
/// as `<U+XXXX>`, and whether there was one (for the owner's `show`). A
/// leading byte-order mark is allowed ([`text_ok`]) and left out.
pub fn visible(text: &str) -> (String, bool) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = String::with_capacity(text.len());
    let mut any = false;
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if (c == '\r' && it.peek() != Some(&'\n')) || hidden_char(c) {
            any = true;
            out.push_str(&format!("<U+{:04X}>", c as u32));
        } else {
            out.push(c);
        }
    }
    (out, any)
}

/// One file of a procedure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestFile {
    pub path: String,
    /// 64 lowercase hex digits.
    pub sha256: String,
    pub size: u64,
}

impl ManifestFile {
    pub fn to_json(&self) -> Value {
        json!({"path": self.path, "sha256": self.sha256, "size": self.size})
    }
}

/// Whether `s` is an Agent Skills name: 1 to 64 lowercase letters, digits
/// and hyphens, not starting or ending with a hyphen, no two hyphens in a
/// row.
pub fn name_ok(s: &str) -> Result<(), String> {
    if s.is_empty() || s.len() > MAX_NAME {
        return Err(format!("a procedure name is 1 to {MAX_NAME} characters"));
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err("a procedure name uses lowercase letters, digits and hyphens only".into());
    }
    if s.starts_with('-') || s.ends_with('-') || s.contains("--") {
        return Err(
            "a procedure name does not start or end with a hyphen or have two in a row".into(),
        );
    }
    Ok(())
}

/// Whether `p` is a safe relative file path: parts of letters, digits, `.`,
/// `_` and `-` joined by `/`, no empty part, no `.` or `..`.
pub fn path_ok(p: &str) -> Result<(), String> {
    if p.is_empty() || p.len() > MAX_PATH {
        return Err(format!("a file path is 1 to {MAX_PATH} characters"));
    }
    for part in p.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(format!(
                "{p:?}: a file path is relative, with no empty, . or .. parts"
            ));
        }
        if !part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err(format!(
                "{p:?}: a file path uses letters, digits, . _ - and / only"
            ));
        }
    }
    Ok(())
}

/// Whether `h` is 64 lowercase hex digits.
pub fn hex64_ok(h: &str) -> bool {
    h.len() == 64
        && h.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Whether `d` is a digest as records write it: `sha256:` and 64 hex.
pub fn digest_ok(d: &str) -> bool {
    d.strip_prefix("sha256:").is_some_and(hex64_ok)
}

/// The files of a manifest as a record holds them, checked: a list of
/// `{path, sha256, size}`, at most [`MAX_FILES`], safe and unique paths,
/// exactly one `SKILL.md` at the top. Returns the files sorted by path.
pub fn files_of(v: &Value) -> Result<Vec<ManifestFile>, String> {
    let a = v.as_array().ok_or("files is a list")?;
    if a.is_empty() || a.len() > MAX_FILES {
        return Err(format!("a procedure has 1 to {MAX_FILES} files"));
    }
    let mut out = Vec::with_capacity(a.len());
    for f in a {
        let path = f
            .get("path")
            .and_then(Value::as_str)
            .ok_or("each file has a path")?;
        path_ok(path)?;
        let sha = f
            .get("sha256")
            .and_then(Value::as_str)
            .ok_or("each file has a sha256")?;
        if !hex64_ok(sha) {
            return Err(format!("{path}: sha256 is 64 lowercase hex digits"));
        }
        let size = f
            .get("size")
            .and_then(Value::as_i64)
            .filter(|n| (0..=MAX_FILE_SIZE).contains(n))
            .ok_or_else(|| format!("{path}: size is a byte count"))?;
        if size as u64 > MAX_TEXT_FILE {
            return Err(format!(
                "{path}: a file is at most {MAX_TEXT_FILE} bytes (every file is text)"
            ));
        }
        out.push(ManifestFile {
            path: path.to_owned(),
            sha256: sha.to_owned(),
            size: size as u64,
        });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    // paths compared without case: two that differ only in case, and a file
    // that is also a folder (`a` and `a/b`), would clash when written out
    let mut lower: Vec<String> = out.iter().map(|f| f.path.to_ascii_lowercase()).collect();
    lower.sort();
    if let Some(w) = lower.windows(2).find(|w| w[0] == w[1]) {
        return Err(format!(
            "{} is listed twice (paths are compared without case)",
            w[0]
        ));
    }
    let top = SKILL_FILE.to_ascii_lowercase();
    for p in &lower {
        let folder = format!("{p}/");
        if lower.iter().any(|q| q.starts_with(&folder)) {
            return Err(format!("{p} is both a file and a folder"));
        }
        if *p != top && p.rsplit('/').next() == Some(top.as_str()) {
            return Err(format!("{p}: {SKILL_FILE} is only at the top"));
        }
    }
    match out.iter().find(|f| f.path.eq_ignore_ascii_case(SKILL_FILE)) {
        Some(f) if f.path != SKILL_FILE => {
            return Err(format!("{} is spelled {SKILL_FILE}", f.path));
        }
        Some(f) if f.size > MAX_SKILL_MD => {
            return Err(format!(
                "{SKILL_FILE} is {} bytes; at most {MAX_SKILL_MD}",
                f.size
            ));
        }
        Some(_) => {}
        None => return Err(format!("a procedure has a {SKILL_FILE} at the top")),
    }
    Ok(out)
}

/// What a procedure version is: everything its digest covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: i64,
    /// Sorted, no repeats.
    pub focus_on: Vec<String>,
    /// Sorted by path.
    pub files: Vec<ManifestFile>,
}

impl Manifest {
    pub fn new(name: &str, version: i64, focus_on: &[String], files: &[ManifestFile]) -> Self {
        let mut focus_on = focus_on.to_vec();
        focus_on.sort();
        focus_on.dedup();
        let mut files = files.to_vec();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Manifest {
            name: name.to_owned(),
            version,
            focus_on,
            files,
        }
    }

    /// The manifest digest: `sha256:` and the SHA-256 of the canonical JSON
    /// (RFC 8785) of `{format, name, version, focus_on, files}`, the
    /// selectors sorted, the files sorted by path, each `{path, sha256,
    /// size}`. This is the procedure's content hash.
    pub fn digest(&self) -> String {
        let m = json!({
            "format": MANIFEST_FORMAT,
            "name": self.name,
            "version": self.version,
            "focus_on": self.focus_on,
            "files": self.files.iter().map(ManifestFile::to_json).collect::<Vec<_>>(),
        });
        format!("sha256:{}", canon::hash_value(&m))
    }
}

/// The manifest of a record's own fields, or `None` when one is missing or
/// not well formed (`focus_on` may be absent: no selectors).
pub fn manifest_of(fields: &FieldMap) -> Option<Manifest> {
    let name = fields.get("name").and_then(Value::as_str)?;
    name_ok(name).ok()?;
    let version = fields
        .get("version")
        .and_then(Value::as_i64)
        .filter(|v| (1..=MAX_VERSION).contains(v))?;
    let focus_on: Vec<String> = match fields.get("focus_on") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| x.as_str().filter(|s| selector_ok(s)).map(str::to_owned))
            .collect::<Option<_>>()?,
        Some(_) => return None,
    };
    let files = files_of(fields.get("files")?).ok()?;
    Some(Manifest::new(name, version, &focus_on, &files))
}

/// The digest of a record's own fields ([`manifest_of`]).
pub fn digest_of(fields: &FieldMap) -> Option<String> {
    manifest_of(fields).map(|m| m.digest())
}

/// Whether `s` selects a focus: an item kind (`build`, `project`) or
/// `tag:` and a tag (`tag:power`).
pub fn selector_ok(s: &str) -> bool {
    let body = s.strip_prefix("tag:").unwrap_or(s);
    !body.is_empty()
        && body.len() <= 50
        && body
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

// ------------------------------------------------------------ front matter

/// What `SKILL.md`'s front matter says, checked against the Agent Skills
/// format.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frontmatter {
    pub name: String,
    pub description: String,
    /// Other top-level keys, in order (`license`, `metadata`, ...).
    pub other_keys: Vec<String>,
    /// The `metadata` map's plain `key: value` lines (the format's string to
    /// string map), in order; other lines under it are not read.
    pub metadata: Vec<(String, String)>,
}

impl Frontmatter {
    /// One `metadata` value.
    pub fn meta(&self, key: &str) -> Option<&str> {
        self.metadata
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// The `metadata` key that says which skills catalogue a procedure is in
/// (FT-171): `desk`, `worker` or both (space or comma separated). Fails
/// closed: without it, or with `runbook` or nothing known, a procedure is in
/// no catalogue (a runbook: listed nowhere, loaded by its URI).
pub const CATALOGUE_KEY: &str = "flynnos-catalogue";

/// The catalogues a procedure is listed in, from its front matter (empty:
/// a runbook).
pub fn catalogues(f: &Frontmatter) -> Vec<&'static str> {
    let Some(v) = f.meta(CATALOGUE_KEY) else {
        return Vec::new();
    };
    let words: Vec<&str> = v
        .split([' ', ','])
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .collect();
    if words.contains(&"runbook") {
        return Vec::new();
    }
    ["desk", "worker"]
        .into_iter()
        .filter(|c| words.contains(c))
        .collect()
}

/// The `key: value` lines of a `metadata` block: only its direct children
/// (the lines at the block's first indent; deeper lines belong to a child
/// and are not read). A flow map (`metadata: {...}`) and a key given twice
/// are refused, so what the owner reads is what is used.
fn metadata_lines(first: &str, more: &[&str]) -> Result<Vec<(String, String)>, String> {
    if !first.trim().is_empty() {
        return Err(
            "metadata is a block of key: value lines (no flow map or value on its line)".into(),
        );
    }
    let indent = |l: &str| l.len() - l.trim_start_matches([' ', '\t']).len();
    let Some(base) = more
        .iter()
        .find(|l| !l.trim().is_empty())
        .map(|l| indent(l))
    else {
        return Ok(Vec::new());
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for l in more
        .iter()
        .filter(|l| !l.trim().is_empty() && indent(l) == base)
    {
        let t = l.trim();
        if t.starts_with('#') {
            continue;
        }
        let Some((k, v)) = t.split_once(':') else {
            return Err(format!("metadata: {t:?} is not a key: value line"));
        };
        let k = k.trim();
        if k.is_empty()
            || !k
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(format!("metadata: {k:?} is not a plain key"));
        }
        if out.iter().any(|(x, _)| x == k) {
            return Err(format!("metadata: {k} is given twice"));
        }
        let v = v.trim();
        if v.starts_with(['{', '[', '|', '>', '&', '*', '!']) {
            return Err(format!("metadata: {k} is a plain or quoted string"));
        }
        let v = v
            .strip_prefix('"')
            .and_then(|x| x.strip_suffix('"'))
            .or_else(|| v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
            .unwrap_or(v);
        out.push((k.to_owned(), v.to_owned()));
    }
    Ok(out)
}

/// One scalar of the YAML subset front matter is read with.
fn scalar(first: &str, more: &[&str], key: &str) -> Result<String, String> {
    let first = first.trim();
    // a block scalar: `|` or `>`, maybe with chomping and indent marks
    if let Some(head) = first.strip_prefix('|').or_else(|| first.strip_prefix('>')) {
        if !head.chars().all(|c| matches!(c, '+' | '-' | '1'..='9')) {
            return Err(format!("{key}: a block scalar header is | or > alone"));
        }
        let lines: Vec<&str> = more.iter().map(|l| l.trim()).collect();
        let s = if first.starts_with('|') {
            lines.join("\n")
        } else {
            // folded: lines join with a space, a blank line is a newline
            let mut out = String::new();
            for l in lines {
                if l.is_empty() {
                    out.push('\n');
                } else {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push(' ');
                    }
                    out.push_str(l);
                }
            }
            out
        };
        return Ok(s.trim().to_owned());
    }
    if let Some(rest) = first.strip_prefix('"') {
        if !more.is_empty() {
            return Err(format!(
                "{key}: a quoted value stays on one line (or use a > block)"
            ));
        }
        let body = rest
            .strip_suffix('"')
            .ok_or_else(|| format!("{key}: the quote is not closed"))?;
        let mut out = String::new();
        let mut it = body.chars();
        while let Some(c) = it.next() {
            if c == '"' {
                return Err(format!("{key}: a quote inside the value is written \\\""));
            }
            if c != '\\' {
                out.push(c);
                continue;
            }
            match it.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                _ => return Err(format!("{key}: an escape it cannot read")),
            }
        }
        return Ok(out);
    }
    if let Some(rest) = first.strip_prefix('\'') {
        if !more.is_empty() {
            return Err(format!(
                "{key}: a quoted value stays on one line (or use a > block)"
            ));
        }
        let body = rest
            .strip_suffix('\'')
            .ok_or_else(|| format!("{key}: the quote is not closed"))?;
        if body.replace("''", "").contains('\'') {
            return Err(format!("{key}: a quote inside the value is written ''"));
        }
        return Ok(body.replace("''", "'"));
    }
    // plain: a trailing ` #` comment goes; continuation lines join with a space
    let first = match first.find(" #") {
        Some(i) => first[..i].trim_end(),
        None => first,
    };
    let mut parts: Vec<&str> = Vec::new();
    if !first.is_empty() {
        parts.push(first);
    }
    parts.extend(more.iter().map(|l| l.trim()).filter(|l| !l.is_empty()));
    let s = parts.join(" ");
    if s.starts_with(['[', '{', '&', '*', '!', '%', '@', '`']) {
        return Err(format!("{key}: write it as plain text or quote it"));
    }
    Ok(s)
}

/// Split a `SKILL.md` into its front matter lines and the body, or say why
/// it has none.
fn split(text: &str) -> Result<(Vec<&str>, &str), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let first = lines.next().unwrap_or("");
    if first.trim_end_matches(['\r', '\n']) != "---" {
        return Err(format!("{SKILL_FILE} starts with a --- front matter line"));
    }
    let mut at = first.len();
    let mut head = Vec::new();
    for l in lines {
        at += l.len();
        let bare = l.trim_end_matches(['\r', '\n']);
        if bare == "---" || bare == "..." {
            return Ok((head, &text[at..]));
        }
        if head.len() >= MAX_FRONT_LINES || at > MAX_FRONT_BYTES {
            return Err(format!(
                "the front matter is over {MAX_FRONT_LINES} lines or {MAX_FRONT_BYTES} bytes"
            ));
        }
        head.push(bare);
    }
    Err(format!(
        "{SKILL_FILE}'s front matter is not closed with a --- line"
    ))
}

/// Read and check `SKILL.md`'s front matter: a YAML block between `---`
/// lines with a `name` (an Agent Skills name) and a `description` (1 to 1024
/// characters); `compatibility`, when there, is at most 500. Other keys are
/// kept by name only. The subset read: top-level `key: value` lines, plain,
/// single- or double-quoted one-line values, `|` and `>` blocks, indented
/// continuation lines, `#` comments.
pub fn parse_skill_md(text: &str) -> Result<Frontmatter, String> {
    if text.len() as u64 > MAX_SKILL_MD {
        return Err(format!("{SKILL_FILE} is over {MAX_SKILL_MD} bytes"));
    }
    text_ok(text).map_err(|e| format!("{SKILL_FILE}: {e}"))?;
    let (head, _body) = split(text)?;
    let mut keys: Vec<(String, String)> = Vec::new();
    let mut metadata = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut i = 0;
    while i < head.len() {
        let l = head[i];
        i += 1;
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if l.starts_with([' ', '\t']) {
            return Err("an indented line with no key above it".into());
        }
        let Some((k, v)) = l.split_once(':') else {
            return Err(format!("{t:?} is not a key: value line"));
        };
        let k = k.trim();
        if k.is_empty() || k.contains(' ') {
            return Err(format!("{t:?} is not a key: value line"));
        }
        // plain keys only: a quoted `"allowed-tools"` is the same key to a
        // YAML reader and must not hide from the owner's flag
        if !k
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(format!(
                "front-matter key {k:?}: keys are plain lowercase letters, digits and -"
            ));
        }
        if !seen.insert(k.to_owned()) {
            return Err(format!("{k} is given twice"));
        }
        // the indented lines that belong to this key
        let start = i;
        while i < head.len() && (head[i].starts_with([' ', '\t']) || head[i].trim().is_empty()) {
            i += 1;
        }
        let more = &head[start..i];
        if k == "metadata" {
            metadata = metadata_lines(v, more)?;
        }
        let v = if matches!(k, "name" | "description" | "compatibility") {
            scalar(v, more, k)?
        } else {
            String::new()
        };
        keys.push((k.to_owned(), v));
    }
    let get = |k: &str| keys.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone());
    let name = get("name").ok_or("the front matter needs name")?;
    name_ok(&name)?;
    let description = get("description").ok_or("the front matter needs description")?;
    let n = description.chars().count();
    if description.trim().is_empty() || n > MAX_DESCRIPTION {
        return Err(format!(
            "description is 1 to {MAX_DESCRIPTION} characters (it is {n})"
        ));
    }
    if let Some(c) = get("compatibility")
        && c.chars().count() > MAX_COMPATIBILITY
    {
        return Err(format!(
            "compatibility is at most {MAX_COMPATIBILITY} characters"
        ));
    }
    Ok(Frontmatter {
        name,
        description,
        other_keys: keys
            .into_iter()
            .map(|(k, _)| k)
            .filter(|k| k != "name" && k != "description")
            .collect(),
        metadata,
    })
}

/// [`parse_skill_md`], and the name in it is the procedure's name.
pub fn check_skill_md(text: &str, name: &str) -> Result<Frontmatter, String> {
    let f = parse_skill_md(text)?;
    if f.name != name {
        return Err(format!(
            "{SKILL_FILE} says name {:?}, the procedure is {name:?}",
            f.name
        ));
    }
    Ok(f)
}

// ------------------------------------------------------------ what is served

/// A procedure version that may be served, every check passed (owned, so a
/// reader can keep it after the view's lock is gone).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Served {
    /// The record's internal id.
    pub id: u64,
    /// The record's version number (its `v:N`).
    pub item_version: u32,
    pub name: String,
    pub version: i64,
    pub digest: String,
    /// Sorted by path.
    pub files: Vec<ManifestFile>,
    /// `live` or `retired`.
    pub state: String,
    /// It is the version `get @skill/<name>` serves now.
    pub current: bool,
    pub focus_on: Vec<String>,
    pub confirmed_by: Option<String>,
}

impl Served {
    /// The `SKILL.md` entry.
    pub fn skill_file(&self) -> &ManifestFile {
        self.files
            .iter()
            .find(|f| f.path == SKILL_FILE)
            .expect("files_of keeps a SKILL.md")
    }
}

fn text<'a>(it: &'a ItemState, f: &str) -> Option<&'a str> {
    it.fields.get(f).and_then(Value::as_str)
}

/// The record as a served version, or `None` unless **all** of these hold:
/// it is a procedure, neither voided nor closed; its state is `live` or
/// `retired`; its files are well formed and their digest is its `digest`;
/// its `confirmed_hash` is that same digest; and the owner role wrote the
/// `confirmed_hash` (read from the ledger's own record of who wrote what).
pub fn trusted(view: &View, it: &ItemState) -> Option<Served> {
    if it.kind != PROCEDURE || it.voided || it.closed.is_some() {
        return None;
    }
    let state = text(it, "state")?;
    if !matches!(state, "live" | "retired") {
        return None;
    }
    let m = manifest_of(&it.fields)?;
    let digest = m.digest();
    if text(it, "digest") != Some(digest.as_str())
        || text(it, "confirmed_hash") != Some(digest.as_str())
    {
        return None;
    }
    if !flynnos_tron::clu::set_by_owner(view, it.id, "confirmed_hash") {
        return None;
    }
    Some(Served {
        id: it.id,
        item_version: it.version,
        name: m.name,
        version: m.version,
        digest,
        files: m.files,
        state: state.to_owned(),
        current: false,
        focus_on: m.focus_on,
        confirmed_by: text(it, "confirmed_by").map(str::to_owned),
    })
}

/// The version of `name` served now: the live, trusted record with the
/// highest `version` (then the highest id).
pub fn current(view: &View, name: &str) -> Option<Served> {
    view.items
        .values()
        .filter(|it| it.kind == PROCEDURE && text(it, "name") == Some(name))
        .filter_map(|it| trusted(view, it))
        .filter(|s| s.state == "live")
        .max_by_key(|s| (s.version, s.id))
        .map(|mut s| {
            s.current = true;
            s
        })
}

/// The version of `name` with this digest, live or retired, if the owner
/// confirmed it: what a pinned worker loads.
pub fn pinned(view: &View, name: &str, digest: &str) -> Option<Served> {
    let now = current(view, name).map(|s| s.id);
    view.items
        .values()
        .filter(|it| {
            it.kind == PROCEDURE
                && text(it, "name") == Some(name)
                && text(it, "digest") == Some(digest)
        })
        .filter_map(|it| trusted(view, it))
        .max_by_key(|s| s.id)
        .map(|mut s| {
            s.current = now == Some(s.id);
            s
        })
}

/// Why nothing is served for a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Miss {
    /// No procedure record has this name.
    Unknown,
    /// Records exist, but none is live and confirmed by the owner.
    NotLive,
    /// No confirmed version has this digest.
    NoSuchDigest,
}

impl Miss {
    pub fn as_str(self) -> &'static str {
        match self {
            Miss::Unknown => "no procedure has this name",
            Miss::NotLive => "this procedure has no version the owner confirmed that is live",
            Miss::NoSuchDigest => {
                "no version of this procedure the owner confirmed has this digest"
            }
        }
    }
}

/// `@skill/<name>` (`pin` None) or `@skill/<name>@<digest>`.
pub fn lookup(view: &View, name: &str, pin: Option<&str>) -> Result<Served, Miss> {
    let found = match pin {
        None => current(view, name),
        Some(d) => pinned(view, name, d),
    };
    found.ok_or_else(|| {
        let known = view
            .items
            .values()
            .any(|it| it.kind == PROCEDURE && !it.voided && text(it, "name") == Some(name));
        match (known, pin) {
            (false, _) => Miss::Unknown,
            (true, None) => Miss::NotLive,
            (true, Some(_)) => Miss::NoSuchDigest,
        }
    })
}

/// The current procedures for a focus item: those whose `focus_on` names the
/// item's kind or one of its tags (`tag:<tag>`), by name.
pub fn for_focus(view: &View, focus: &ItemState) -> Vec<Served> {
    let tags: Vec<String> = focus
        .fields
        .get("tags")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|t| format!("tag:{t}"))
                .collect()
        })
        .unwrap_or_default();
    let mut names: Vec<&str> = view
        .items
        .values()
        .filter(|it| it.kind == PROCEDURE && !it.voided)
        .filter_map(|it| text(it, "name"))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
        .into_iter()
        .filter_map(|n| current(view, n))
        .filter(|s| {
            s.focus_on
                .iter()
                .any(|x| *x == focus.kind || tags.iter().any(|t| t == x))
        })
        .collect()
}

/// Parse `@skill/<name>` or `@skill/<name>@sha256:<hex>`.
pub fn parse_ref(id: &str) -> Option<(&str, Option<&str>)> {
    let rest = id.strip_prefix("@skill/")?;
    let (name, pin) = match rest.split_once('@') {
        Some((n, d)) => (n, Some(d)),
        None => (rest, None),
    };
    name_ok(name).ok()?;
    if let Some(d) = pin
        && !digest_ok(d)
    {
        return None;
    }
    Some((name, pin))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, n: u8) -> ManifestFile {
        ManifestFile {
            path: path.into(),
            sha256: format!("{n:064x}"),
            size: 10,
        }
    }

    #[test]
    fn the_catalogue_comes_from_metadata_and_fails_closed() {
        let parse = |extra: &str| {
            parse_skill_md(&format!("---\nname: n\ndescription: d\n{extra}---\nbody\n"))
        };
        let fm = |extra: &str| parse(extra).unwrap();
        // no key, an unknown word, or runbook: no catalogue
        assert!(catalogues(&fm("")).is_empty());
        assert!(catalogues(&fm("metadata:\n  author: x\n")).is_empty());
        assert!(catalogues(&fm("metadata:\n  flynnos-catalogue: runbook\n")).is_empty());
        assert!(catalogues(&fm("metadata:\n  flynnos-catalogue: phone\n")).is_empty());
        assert!(catalogues(&fm("metadata:\n  flynnos-catalogue: desk runbook\n")).is_empty());
        let f = fm("metadata:\n  author: x\n  flynnos-catalogue: worker\n");
        assert_eq!(f.meta("author"), Some("x"));
        assert_eq!(catalogues(&f), ["worker"]);
        assert_eq!(
            catalogues(&fm("metadata:\n  flynnos-catalogue: \"desk, worker\"\n")),
            ["desk", "worker"]
        );
        // only direct children are read
        let nested = fm("metadata:\n  other:\n    flynnos-catalogue: desk\n");
        assert!(catalogues(&nested).is_empty());
        // a catalogue line outside metadata is not read
        assert!(catalogues(&fm("license: flynnos-catalogue: desk\n")).is_empty());
        // refused: a flow map, a key twice, a block or flow value
        for bad in [
            "metadata: {flynnos-catalogue: desk}\n",
            "metadata:\n  flynnos-catalogue: worker\n  flynnos-catalogue: desk\n",
            "metadata:\n  flynnos-catalogue: [desk]\n",
            "metadata:\n  flynnos-catalogue: |\n    desk\n",
            "metadata:\n  \"flynnos-catalogue\": desk\n",
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn names_follow_agent_skills() {
        for ok in ["orient", "work-ticket", "a", "x1-y2", &"a".repeat(64)] {
            assert!(name_ok(ok).is_ok(), "{ok}");
        }
        for no in [
            "",
            "Orient",
            "-a",
            "a-",
            "a--b",
            "a_b",
            "a b",
            &"a".repeat(65),
        ] {
            assert!(name_ok(no).is_err(), "{no}");
        }
    }

    #[test]
    fn paths_are_relative_and_plain() {
        for ok in ["SKILL.md", "references/api.md", "scripts/run-1.sh"] {
            assert!(path_ok(ok).is_ok(), "{ok}");
        }
        for no in ["", "/etc/x", "a//b", "../x", "a/./b", "a b", "a\\b", "x/"] {
            assert!(path_ok(no).is_err(), "{no}");
        }
    }

    fn digest(name: &str, version: i64, focus: &[&str], files: &[ManifestFile]) -> String {
        let focus: Vec<String> = focus.iter().map(|s| (*s).to_owned()).collect();
        Manifest::new(name, version, &focus, files).digest()
    }

    #[test]
    fn the_digest_covers_everything_that_freezes() {
        let a = vec![file("SKILL.md", 1), file("ref/a.md", 2)];
        let b = vec![file("ref/a.md", 2), file("SKILL.md", 1)];
        let d = digest("orient", 1, &["build", "tag:x"], &a);
        assert!(digest_ok(&d), "{d}");
        // order of files and selectors, and repeats, do not matter
        assert_eq!(d, digest("orient", 1, &["tag:x", "build", "build"], &b));
        assert_ne!(d, digest("orient-2", 1, &["build", "tag:x"], &a));
        assert_ne!(d, digest("orient", 2, &["build", "tag:x"], &a));
        assert_ne!(d, digest("orient", 1, &["build"], &a));
        let mut c = a.clone();
        c[1].sha256 = format!("{:064x}", 3);
        assert_ne!(d, digest("orient", 1, &["build", "tag:x"], &c));
        let mut s = a.clone();
        s[0].size = 11;
        assert_ne!(d, digest("orient", 1, &["build", "tag:x"], &s));
        // a record's fields give the same digest; no focus_on is none
        let f = json!({"name":"orient","version":1,"files":[a[0].to_json(),a[1].to_json()]});
        assert_eq!(
            digest_of(f.as_object().unwrap()),
            Some(digest("orient", 1, &[], &a))
        );
        let bad = json!({"name":"orient","version":0,"files":[a[0].to_json()]});
        assert_eq!(digest_of(bad.as_object().unwrap()), None);
    }

    #[test]
    fn files_need_a_skill_md_and_unique_paths() {
        let ok = json!([{"path":"SKILL.md","sha256":format!("{:064x}",1),"size":3}]);
        assert_eq!(files_of(&ok).unwrap().len(), 1);
        let none = json!([{"path":"README.md","sha256":format!("{:064x}",1),"size":3}]);
        assert!(files_of(&none).unwrap_err().contains("SKILL.md"));
        let deep = json!([{"path":"x/SKILL.md","sha256":format!("{:064x}",1),"size":3}]);
        assert!(files_of(&deep).is_err());
        let twice = json!([
            {"path":"SKILL.md","sha256":format!("{:064x}",1),"size":3},
            {"path":"SKILL.md","sha256":format!("{:064x}",2),"size":3}]);
        assert!(files_of(&twice).unwrap_err().contains("twice"));
        let upper = json!([{"path":"SKILL.md","sha256":"A".repeat(64),"size":3}]);
        assert!(files_of(&upper).is_err());
        assert!(files_of(&json!([])).is_err());
        let h = |n: u8| format!("{n:064x}");
        let bad = [
            (
                json!([{"path":"SKILL.md","sha256":h(1),"size":3},
                {"path":"a.md","sha256":h(2),"size":3},{"path":"A.md","sha256":h(3),"size":3}]),
                "twice",
            ),
            (
                json!([{"path":"SKILL.md","sha256":h(1),"size":3},
                {"path":"ref","sha256":h(2),"size":3},{"path":"ref/x.md","sha256":h(3),"size":3}]),
                "file and a folder",
            ),
            (
                json!([{"path":"SKILL.md","sha256":h(1),"size":3},
                {"path":"sub/skill.md","sha256":h(2),"size":3}]),
                "only at the top",
            ),
            (
                json!([{"path":"skill.md","sha256":h(1),"size":3}]),
                "spelled",
            ),
            (
                json!([{"path":"SKILL.md","sha256":h(1),"size":MAX_SKILL_MD + 1}]),
                "at most",
            ),
        ];
        for (v, want) in bad {
            let e = files_of(&v).unwrap_err();
            assert!(e.contains(want), "{want}: {e}");
        }
        let edge = json!([{"path":"SKILL.md","sha256":h(1),"size":MAX_SKILL_MD}]);
        assert!(files_of(&edge).is_ok());
    }

    #[test]
    fn hidden_characters_are_refused_and_shown() {
        for c in [
            '\u{200B}',
            '\u{200F}',
            '\u{202E}',
            '\u{2066}',
            '\u{2069}',
            '\u{2060}',
            '\u{2064}',
            '\u{FEFF}',
            '\u{FE0F}',
            '\u{E0041}',
            '\u{E007F}',
            '\u{E0100}',
            '\u{E000}',
            '\u{F0000}',
            '\u{00AD}',
            '\u{0007}',
            '\u{009B}',
            '\u{1D173}',
            // the rest of Default_Ignorable_Code_Point, and the separators
            '\u{034F}',
            '\u{115F}',
            '\u{1160}',
            '\u{3164}',
            '\u{FFA0}',
            '\u{17B4}',
            '\u{17B5}',
            '\u{180B}',
            '\u{180D}',
            '\u{180F}',
            '\u{2065}',
            '\u{FFF0}',
            '\u{FFF8}',
            '\u{E0080}',
            '\u{E00FF}',
            '\u{E01F0}',
            '\u{E0FFF}',
            '\u{2028}',
            '\u{2029}',
            '\u{FFFF}',
            '\u{FDD0}',
        ] {
            let t = format!("---\nname: orient\ndescription: d\n---\nrun {c}this\n");
            let e = parse_skill_md(&t).unwrap_err();
            assert!(e.contains(&format!("<U+{:04X}>", c as u32)), "{e}");
            assert!(e.contains("line 5"), "{e}");
            let (v, any) = visible(&t);
            assert!(any && v.contains(&format!("<U+{:04X}>", c as u32)), "{v}");
            assert!(check_file("references/a.md", t.as_bytes()).is_err());
            assert!(check_file("img.png", t.as_bytes()).is_err());
        }
        // ordinary letters near those ranges pass
        for c in [
            '\u{1161}', '\u{3165}', '\u{FFA1}', '\u{2027}', '\u{FFFD}', '\u{E0}',
        ] {
            assert!(!hidden_char(c), "{c:?}");
        }
        // plain text, tabs, CRLF and other scripts pass
        let fine = "---\r\nname: orient\r\ndescription: d \u{00E9}\u{4E2D}\t\r\n---\r\nok\n";
        assert!(parse_skill_md(fine).is_ok());
        assert_eq!(visible(fine), (fine.to_owned(), false));
        // a byte-order mark only as the very first character
        assert!(check_file("a.md", "\u{feff}ok\n".as_bytes()).is_ok());
        assert_eq!(visible("\u{feff}ok\n"), ("ok\n".to_owned(), false));
        for late in ["a\u{feff}\n", "\u{feff}\u{feff}a\n", "\n\u{feff}"] {
            assert!(text_ok(late).is_err(), "{late:?}");
        }
        // a carriage return only before a newline
        for lone in ["a\rb\n", "a\r", "\r\r\n"] {
            let e = text_ok(lone).unwrap_err();
            assert!(e.contains("<U+000D>"), "{e}");
            let (v, any) = visible(lone);
            assert!(any && v.contains("<U+000D>"), "{v}");
        }
        let t = "---\nname: orient\ndescription: d\n---\nsafe\rrm -rf\n";
        assert!(parse_skill_md(t).unwrap_err().contains("<U+000D>"));
        // every file is UTF-8 text of at most 1 MiB, whatever its name
        for p in ["img.png", "notes.md", "Makefile"] {
            assert!(
                check_file(p, &[0xff, 0xfe, 0x00])
                    .unwrap_err()
                    .contains("UTF-8")
            );
        }
        assert_eq!(check_file("img.png", b"plain").unwrap(), "plain");
        let over = vec![b'a'; MAX_TEXT_FILE as usize + 1];
        assert!(check_file("x.bin", &over).unwrap_err().contains("at most"));
        let big = json!([{"path":"SKILL.md","sha256":format!("{:064x}", 1),"size":3},
            {"path":"ref/a.bin","sha256":format!("{:064x}", 2),"size":MAX_TEXT_FILE + 1}]);
        assert!(files_of(&big).unwrap_err().contains("at most"));
    }

    #[test]
    fn front_matter_keys_are_plain() {
        for k in [
            "\"allowed-tools\"",
            "'allowed-tools'",
            "Allowed-Tools",
            "allowed_tools",
            "a.b",
        ] {
            let t = format!("---\nname: orient\ndescription: d\n{k}: Bash\n---\n");
            let e = parse_skill_md(&t).unwrap_err();
            assert!(e.contains("plain"), "{k}: {e}");
        }
        let t = "---\nname: orient\ndescription: d\nallowed-tools: Bash\n---\n";
        assert_eq!(parse_skill_md(t).unwrap().other_keys, vec!["allowed-tools"]);
    }

    #[test]
    fn front_matter_is_read_within_its_caps() {
        let many: String = (0..MAX_FRONT_LINES + 1)
            .map(|i| format!("k{i}: v\n"))
            .collect();
        let t = format!("---\nname: orient\ndescription: d\n{many}---\n");
        assert!(
            parse_skill_md(&t)
                .unwrap_err()
                .contains("front matter is over")
        );
        let wide = format!(
            "---\nname: orient\ndescription: d\nx: {}\n---\n",
            "y".repeat(MAX_FRONT_BYTES)
        );
        assert!(
            parse_skill_md(&wide)
                .unwrap_err()
                .contains("front matter is over")
        );
        let big = format!(
            "---\nname: orient\ndescription: d\n---\n{}",
            "z".repeat(MAX_SKILL_MD as usize)
        );
        assert!(parse_skill_md(&big).unwrap_err().contains("bytes"));
        // just under the line cap is read
        let fine: String = (0..MAX_FRONT_LINES - 2)
            .map(|i| format!("k{i}: v\n"))
            .collect();
        let t = format!("---\nname: orient\ndescription: d\n{fine}---\n");
        assert!(parse_skill_md(&t).is_ok());
    }

    #[test]
    fn front_matter_plain_quoted_and_blocks() {
        let t = "---\nname: orient\ndescription: Re-ground against FlynnOS. # note\nlicense: MIT\nmetadata:\n  author: someone\n---\n# Orient\n";
        let f = parse_skill_md(t).unwrap();
        assert_eq!(f.name, "orient");
        assert_eq!(f.description, "Re-ground against FlynnOS.");
        assert_eq!(f.other_keys, vec!["license", "metadata"]);
        let q = "---\r\nname: \"orient\"\r\ndescription: 'Flynn''s brief'\r\n---\r\nbody";
        assert_eq!(parse_skill_md(q).unwrap().description, "Flynn's brief");
        let folded = "---\nname: orient\ndescription: >\n  one\n  two\n\n  three\n---\n";
        assert_eq!(
            parse_skill_md(folded).unwrap().description,
            "one two\nthree"
        );
        let lit = "---\nname: orient\ndescription: |-\n  one\n  two\n---\n";
        assert_eq!(parse_skill_md(lit).unwrap().description, "one\ntwo");
        let cont = "---\nname: orient\ndescription: one\n  two\n---\n";
        assert_eq!(parse_skill_md(cont).unwrap().description, "one two");
        let bom = "\u{feff}---\nname: orient\ndescription: d\n---\n";
        assert!(parse_skill_md(bom).is_ok());
    }

    #[test]
    fn front_matter_refusals() {
        let cases = [
            ("# no front matter\n", "starts with"),
            ("---\nname: orient\ndescription: d\n", "not closed"),
            ("---\ndescription: d\n---\n", "needs name"),
            ("---\nname: orient\n---\n", "needs description"),
            ("---\nname: Orient\ndescription: d\n---\n", "lowercase"),
            (
                "---\nname: orient\ndescription: \"\"\n---\n",
                "description is 1",
            ),
            ("---\nname: orient\nname: x\ndescription: d\n---\n", "twice"),
            (
                "---\nname: orient\ndescription: \"open\n---\n",
                "not closed",
            ),
            ("---\n  name: orient\n---\n", "indented"),
            (
                "---\nname: orient\ndescription: [a, b]\n---\n",
                "plain text",
            ),
            ("---\njust words\n---\n", "key: value"),
        ];
        for (t, want) in cases {
            let e = parse_skill_md(t).unwrap_err();
            assert!(e.contains(want), "{t:?}: {e}");
        }
        let long = format!(
            "---\nname: orient\ndescription: {}\n---\n",
            "x".repeat(1025)
        );
        assert!(parse_skill_md(&long).is_err());
        let compat = format!(
            "---\nname: orient\ndescription: d\ncompatibility: {}\n---\n",
            "x".repeat(501)
        );
        assert!(
            parse_skill_md(&compat)
                .unwrap_err()
                .contains("compatibility")
        );
        let ok = "---\nname: orient\ndescription: d\n---\n";
        assert!(check_skill_md(ok, "orient").is_ok());
        assert!(check_skill_md(ok, "brief").unwrap_err().contains("orient"));
    }

    #[test]
    fn skill_refs() {
        let d = format!("sha256:{}", "a".repeat(64));
        assert_eq!(parse_ref("@skill/orient"), Some(("orient", None)));
        assert_eq!(
            parse_ref(&format!("@skill/orient@{d}")),
            Some(("orient", Some(d.as_str())))
        );
        for no in [
            "@skill/",
            "@skill/Orient",
            "@skill/orient@sha256:xyz",
            "@skill/orient@",
            "@skills/orient",
        ] {
            assert_eq!(parse_ref(no), None, "{no}");
        }
    }

    #[test]
    fn selectors() {
        for ok in ["build", "project", "tag:power", "tag:mcp-friction"] {
            assert!(selector_ok(ok), "{ok}");
        }
        for no in ["", "tag:", "Build", "tag:a b", "x:y"] {
            assert!(!selector_ok(no), "{no}");
        }
    }
}

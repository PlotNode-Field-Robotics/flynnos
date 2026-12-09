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
/// covers is a new format number; old digests keep their meaning.
pub const MANIFEST_FORMAT: &str = "procedure-manifest/1";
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
        out.push(ManifestFile {
            path: path.to_owned(),
            sha256: sha.to_owned(),
            size: size as u64,
        });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    if let Some(w) = out.windows(2).find(|w| w[0].path == w[1].path) {
        return Err(format!("{} is listed twice", w[0].path));
    }
    if !out.iter().any(|f| f.path == SKILL_FILE) {
        return Err(format!("a procedure has a {SKILL_FILE} at the top"));
    }
    Ok(out)
}

/// The manifest digest: `sha256:` and the SHA-256 of the canonical JSON
/// (RFC 8785) of `{format, name, files}`, the files sorted by path, each
/// `{path, sha256, size}`. This is the procedure's content hash.
pub fn manifest_digest(name: &str, files: &[ManifestFile]) -> String {
    let mut files: Vec<&ManifestFile> = files.iter().collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let m = json!({
        "format": MANIFEST_FORMAT,
        "name": name,
        "files": files.iter().map(|f| f.to_json()).collect::<Vec<_>>(),
    });
    format!("sha256:{}", canon::hash_value(&m))
}

/// The digest of a record's own `name` and `files`, or `None` when either is
/// missing or not well formed.
pub fn digest_of(fields: &FieldMap) -> Option<String> {
    let name = fields.get("name").and_then(Value::as_str)?;
    name_ok(name).ok()?;
    let files = files_of(fields.get("files")?).ok()?;
    Some(manifest_digest(name, &files))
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
    let (head, _body) = split(text)?;
    let mut keys: Vec<(String, String)> = Vec::new();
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
        if keys.iter().any(|(x, _)| x == k) {
            return Err(format!("{k} is given twice"));
        }
        // the indented lines that belong to this key
        let start = i;
        while i < head.len() && (head[i].starts_with([' ', '\t']) || head[i].trim().is_empty()) {
            i += 1;
        }
        let more = &head[start..i];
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
    let name = text(it, "name")?;
    name_ok(name).ok()?;
    let files = files_of(it.fields.get("files")?).ok()?;
    let digest = manifest_digest(name, &files);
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
        name: name.to_owned(),
        version: it.fields.get("version").and_then(Value::as_i64)?,
        digest,
        files,
        state: state.to_owned(),
        current: false,
        focus_on: it
            .fields
            .get("focus_on")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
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

    #[test]
    fn the_digest_is_over_the_sorted_manifest() {
        let a = vec![file("SKILL.md", 1), file("ref/a.md", 2)];
        let b = vec![file("ref/a.md", 2), file("SKILL.md", 1)];
        let d = manifest_digest("orient", &a);
        assert!(digest_ok(&d), "{d}");
        assert_eq!(d, manifest_digest("orient", &b));
        assert_ne!(d, manifest_digest("orient-2", &a));
        let mut c = a.clone();
        c[1].sha256 = format!("{:064x}", 3);
        assert_ne!(d, manifest_digest("orient", &c));
        let mut s = a.clone();
        s[0].size = 11;
        assert_ne!(d, manifest_digest("orient", &s));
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

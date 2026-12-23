//! SKILL CHECK (R9, FT-176): the Agent Skills format is the runbook format,
//! and CI checks it.
//!
//! A *skill folder* is a directory with a `SKILL.md`. This crate finds every
//! one under `docs/`, `plugins/` and `skills/` (or the paths it is given) and
//! checks it against:
//!
//! - **The Agent Skills format**: the open specification at
//!   <https://agentskills.io/specification> and Anthropic's Agent Skills
//!   documentation (overview and authoring best practices under
//!   <https://docs.claude.com/en/docs/agents-and-tools/agent-skills/>). From
//!   them: `SKILL.md` starts with YAML front matter; `name` is 1 to 64
//!   lowercase letters, digits and hyphens (no leading, trailing or double
//!   hyphen), equals the folder name, and holds no reserved word (`anthropic`,
//!   `claude`); `description` is 1 to 1024 characters with no XML tags;
//!   `compatibility` is at most 500; the only front-matter fields are `name`,
//!   `description`, `license`, `compatibility`, `metadata` and
//!   `allowed-tools`; the body is under 500 lines; files the body links to
//!   exist inside the folder.
//! - **FlynnOS's own rules** for what may be served: every file is UTF-8 text
//!   of at most 1 MiB with no hidden characters, at most 50 files, safe paths,
//!   no symlinks, `SKILL.md` only at the top; and the `flynnos-catalogue`
//!   opt-in line (F-074): a direct child of `metadata`, whose words are
//!   `desk` and `worker` (together), or `runbook` alone.
//! - **No secrets-looking strings** (RL-49, RL-51): private-key blocks,
//!   well-known token prefixes, JWTs, bearer tokens and `password: value`
//!   style assignments with a literal value. Placeholders such as `<token>`
//!   pass. This is a tripwire, not a scanner: the repo's secret scanning and
//!   push protection stay on.
//! - **Runbooks are skill folders**: a loose `.md` file directly in a
//!   `runbooks/` folder is refused; a runbook is `runbooks/<name>/SKILL.md`.
//!
//! The front-matter reader is `flynnos_records::procedure::parse_skill_md`,
//! the same code the server runs when it proposes and serves a procedure, so
//! CI and ARCADE cannot disagree about what is valid. Everything else here is
//! `std`. The checks are pure ([`check_skill`]) and the file walk is separate
//! ([`check_tree`]).
//!
//! Nothing here makes a procedure live: a procedure goes live only on the
//! owner's confirm (RL-29). This only says whether a draft is well formed.

use flynnos_records::procedure::{
    CATALOGUE_KEY, MAX_FILES, SKILL_FILE, check_file, parse_skill_md, path_ok,
};
use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

/// The command's GEM entry: name, synopsis, help.
pub const COMMANDS: &[(&str, &str, &str)] = &[(
    "skill-check",
    "skill-check [--root DIR] [PATH...]",
    "checks every skill folder (a runbook is one) under docs/, plugins/ and skills/, or the given paths, against the Agent Skills format, the flynnos-catalogue line and a secrets tripwire; exits 1 on any problem",
)];

/// The usage text.
pub const USAGE: &str = "skill-check [--root DIR] [PATH...]

Checks skill folders (a folder with a SKILL.md; a runbook is one) against the
Agent Skills format. With no PATH it looks under docs/, plugins/ and skills/ of
--root (default: the current directory). Prints one FAIL line per problem and
exits 1 if there is any, 2 on a usage error.";

/// The front-matter fields the Agent Skills format defines.
pub const ALLOWED_FIELDS: &[&str] = &[
    "name",
    "description",
    "license",
    "compatibility",
    "metadata",
    "allowed-tools",
];

/// The words the format's reserved list bars from a skill name.
pub const RESERVED_NAME_WORDS: &[&str] = &["anthropic", "claude"];

/// The body of `SKILL.md` is under this many lines (the authoring advice).
pub const MAX_BODY_LINES: usize = 500;

/// The `flynnos-catalogue` words (F-074).
pub const CATALOGUE_WORDS: &[&str] = &["desk", "worker", "runbook"];

/// The most files read from one folder before the check gives up on it.
const READ_CAP: usize = 200;

/// One problem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// The skill folder, as shown.
    pub skill: String,
    /// A file inside it, when the problem is in one.
    pub file: Option<String>,
    pub line: Option<usize>,
    pub msg: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.skill)?;
        if let Some(file) = &self.file {
            write!(f, "/{file}")?;
            if let Some(n) = self.line {
                write!(f, ":{n}")?;
            }
        }
        write!(f, ": {}", self.msg)
    }
}

/// What a run found.
#[derive(Debug, Default)]
pub struct Report {
    /// Skill folders checked.
    pub skills: usize,
    pub findings: Vec<Finding>,
}

/// The files of one skill folder: path from the folder (`/`-joined) and bytes.
pub type Files = Vec<(String, Vec<u8>)>;

struct Sink<'a> {
    skill: &'a str,
    out: Vec<Finding>,
}

impl Sink<'_> {
    fn add(&mut self, file: Option<&str>, line: Option<usize>, msg: impl Into<String>) {
        self.out.push(Finding {
            skill: self.skill.to_owned(),
            file: file.map(str::to_owned),
            line,
            msg: msg.into(),
        });
    }
}

/// Check one skill folder. `dir_name` is the folder's own name (the `name` in
/// `SKILL.md` must equal it), `label` is how findings show it.
pub fn check_skill(dir_name: &str, label: &str, files: &[(String, Vec<u8>)]) -> Vec<Finding> {
    let mut s = Sink {
        skill: label,
        out: Vec::new(),
    };
    if files.len() > MAX_FILES {
        s.add(
            None,
            None,
            format!("{} files; a skill has at most {MAX_FILES}", files.len()),
        );
    }
    let mut texts: Vec<(&str, &str)> = Vec::new();
    let mut skill_text: Option<&str> = None;
    for (path, bytes) in files {
        if let Err(e) = path_ok(path) {
            s.add(Some(path), None, e);
            continue;
        }
        let name = path.rsplit('/').next().unwrap_or(path);
        if name.eq_ignore_ascii_case(SKILL_FILE) && path != SKILL_FILE {
            s.add(
                Some(path),
                None,
                format!("{SKILL_FILE} is spelled exactly so and sits at the top of the folder"),
            );
        }
        match check_file(path, bytes) {
            Err(e) => s.add(Some(path), None, e),
            Ok(_) => {
                // check_file read it as UTF-8 text already
                if let Ok(t) = std::str::from_utf8(bytes) {
                    texts.push((path.as_str(), t));
                    if path == SKILL_FILE {
                        skill_text = Some(t);
                    }
                }
            }
        }
    }
    if !files.iter().any(|(p, _)| p == SKILL_FILE) {
        s.add(None, None, format!("no {SKILL_FILE} at the top"));
    }
    if let Some(text) = skill_text {
        check_skill_md(&mut s, dir_name, text, files);
    }
    for (path, text) in &texts {
        for (i, line) in text.lines().enumerate() {
            if let Some(what) = secret_in(line) {
                s.add(
                    Some(path),
                    Some(i + 1),
                    format!("looks like a secret ({what}); name secrets, never write them"),
                );
            }
        }
    }
    s.out
}

fn check_skill_md(s: &mut Sink<'_>, dir_name: &str, text: &str, files: &[(String, Vec<u8>)]) {
    let f = match parse_skill_md(text) {
        Ok(f) => f,
        Err(e) => {
            s.add(Some(SKILL_FILE), None, e);
            return;
        }
    };
    if f.name != dir_name {
        s.add(
            Some(SKILL_FILE),
            None,
            format!(
                "name is {:?} but the folder is {dir_name:?}; they must match",
                f.name
            ),
        );
    }
    for w in RESERVED_NAME_WORDS {
        if f.name.contains(w) {
            s.add(
                Some(SKILL_FILE),
                None,
                format!("name holds the reserved word {w:?}"),
            );
        }
    }
    if has_xml_tag(&f.description) {
        s.add(
            Some(SKILL_FILE),
            None,
            "description holds an XML tag; write plain text",
        );
    }
    for k in &f.other_keys {
        if !ALLOWED_FIELDS.contains(&k.as_str()) {
            s.add(
                Some(SKILL_FILE),
                None,
                format!(
                    "front-matter field {k:?} is not in the format (allowed: {})",
                    ALLOWED_FIELDS.join(", ")
                ),
            );
        }
    }
    check_catalogue(s, text, &f);
    let (body, first_body_line) = body_of(text);
    let n = body.lines().count();
    if n > MAX_BODY_LINES {
        s.add(
            Some(SKILL_FILE),
            None,
            format!(
                "the body is {n} lines; keep it under {MAX_BODY_LINES} (move detail into files it links to)"
            ),
        );
    }
    check_links(s, SKILL_FILE, body, first_body_line, files);
    // the folder's other Markdown files link inside it too
    for (path, bytes) in files {
        if path != SKILL_FILE
            && path.ends_with(".md")
            && let Ok(t) = std::str::from_utf8(bytes)
        {
            check_links(s, path, t, 1, files);
        }
    }
}

/// The `flynnos-catalogue` line (F-074).
fn check_catalogue(s: &mut Sink<'_>, text: &str, f: &flynnos_records::procedure::Frontmatter) {
    match f.meta(CATALOGUE_KEY) {
        Some(v) => {
            let words: Vec<&str> = v
                .split([' ', ','])
                .map(str::trim)
                .filter(|w| !w.is_empty())
                .collect();
            if words.is_empty() {
                s.add(
                    Some(SKILL_FILE),
                    None,
                    format!("{CATALOGUE_KEY} is empty; use desk, worker, or runbook"),
                );
            }
            for w in &words {
                if !CATALOGUE_WORDS.contains(w) {
                    s.add(
                        Some(SKILL_FILE),
                        None,
                        format!(
                            "{CATALOGUE_KEY} word {w:?} is unknown (words: {})",
                            CATALOGUE_WORDS.join(", ")
                        ),
                    );
                }
            }
            if words.contains(&"runbook") && words.len() > 1 {
                s.add(
                    Some(SKILL_FILE),
                    None,
                    format!("{CATALOGUE_KEY}: runbook stands alone (it is listed nowhere)"),
                );
            }
        }
        None => {
            // the server reads the line only as a direct child of `metadata`;
            // anywhere else it silently means "no catalogue"
            let (head, _) = front_lines(text);
            if head.iter().any(|l| l.contains(CATALOGUE_KEY)) {
                s.add(
                    Some(SKILL_FILE),
                    None,
                    format!("{CATALOGUE_KEY} counts only as a plain `key: value` line directly under metadata"),
                );
            }
        }
    }
}

/// The front-matter lines (between the `---` lines) and the line number the
/// body starts at.
fn front_lines(text: &str) -> (Vec<&str>, usize) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut it = text.lines();
    let mut head = Vec::new();
    if it.next().map(str::trim_end) != Some("---") {
        return (head, 1);
    }
    let mut n = 1;
    for l in it {
        n += 1;
        let t = l.trim_end();
        if t == "---" || t == "..." {
            return (head, n + 1);
        }
        head.push(l);
    }
    (head, n + 1)
}

/// The body after the front matter, and its first line number.
fn body_of(text: &str) -> (&str, usize) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (_, start) = front_lines(text);
    let mut at = 0;
    for (i, l) in text.split_inclusive('\n').enumerate() {
        if i + 1 == start {
            break;
        }
        at += l.len();
    }
    (&text[at.min(text.len())..], start)
}

/// An XML-looking tag: `<` then a letter or `/`, a name, and a closing `>`.
fn has_xml_tag(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'<' {
            let mut j = i + 1;
            if j < b.len() && b[j] == b'/' {
                j += 1;
            }
            if j < b.len() && b[j].is_ascii_alphabetic() {
                while j < b.len()
                    && (b[j].is_ascii_alphanumeric() || matches!(b[j], b'-' | b'_' | b':'))
                {
                    j += 1;
                }
                // attributes or a self-closing slash may follow, then `>`
                while j < b.len() && b[j] != b'>' && b[j] != b'<' && b[j] != b'\n' {
                    j += 1;
                }
                if j < b.len() && b[j] == b'>' {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

// ------------------------------------------------------------------ links

/// The relative files `[text](target)` links in the body point to, outside
/// code fences.
fn link_targets(body: &str, first_line: usize) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut fence: Option<char> = None;
    for (i, line) in body.lines().enumerate() {
        let t = line.trim_start();
        let marker = if t.starts_with("```") {
            Some('`')
        } else if t.starts_with("~~~") {
            Some('~')
        } else {
            None
        };
        if let Some(m) = marker {
            match fence {
                None => fence = Some(m),
                Some(open) if open == m => fence = None,
                Some(_) => {}
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        let mut rest = line;
        while let Some(p) = rest.find("](") {
            let after = &rest[p + 2..];
            let Some(end) = after.find(')') else { break };
            let inner = after[..end].trim();
            let target = if let Some(r) = inner.strip_prefix('<') {
                r.split('>').next().unwrap_or("")
            } else {
                inner.split_whitespace().next().unwrap_or("")
            };
            let target = target.split(['#', '?']).next().unwrap_or("");
            if !target.is_empty()
                && !target.contains("://")
                && !target.starts_with('#')
                && !target.starts_with("mailto:")
                && !target.starts_with("tel:")
            {
                out.push((first_line + i, target.to_owned()));
            }
            rest = &after[end + 1..];
        }
    }
    out
}

/// A relative link resolved against the folder of the file it is in (`base`,
/// `/`-joined, empty at the top): the clean path from the skill top, or why
/// it is not inside the folder.
fn resolve(base: &str, target: &str) -> Result<String, String> {
    if target.starts_with('/') {
        return Err("is absolute; links stay inside the skill folder".into());
    }
    let mut parts: Vec<&str> = base.split('/').filter(|p| !p.is_empty()).collect();
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err("leaves the skill folder".into());
                }
            }
            s => parts.push(s),
        }
    }
    Ok(parts.join("/"))
}

/// Check the links of one Markdown file (`file`, from the skill top).
fn check_links(
    s: &mut Sink<'_>,
    file: &str,
    body: &str,
    first_line: usize,
    files: &[(String, Vec<u8>)],
) {
    let have: BTreeSet<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
    let base = file.rsplit_once('/').map_or("", |(d, _)| d);
    for (line, target) in link_targets(body, first_line) {
        match resolve(base, &target) {
            Err(e) => s.add(Some(file), Some(line), format!("link {target:?} {e}")),
            Ok(p) => {
                let dir = format!("{p}/");
                let ok = p.is_empty()
                    || have.contains(p.as_str())
                    || have.iter().any(|h| h.starts_with(&dir));
                if !ok {
                    s.add(
                        Some(file),
                        Some(line),
                        format!("link {target:?} points to a file that is not in the folder"),
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------- secrets

/// Token shapes: a prefix and the least number of key characters after it.
const PREFIXES: &[(&str, usize)] = &[
    ("ghp_", 30),
    ("gho_", 30),
    ("ghu_", 30),
    ("ghs_", 30),
    ("ghr_", 30),
    ("github_pat_", 30),
    ("glpat-", 16),
    ("sk-", 24),
    ("sk_live_", 16),
    ("pk_live_", 16),
    ("rk_live_", 16),
    ("xoxb-", 16),
    ("xoxp-", 16),
    ("xoxa-", 16),
    ("xoxs-", 16),
    ("AKIA", 16),
    ("ASIA", 16),
    ("AIza", 30),
];

/// Words that, followed by `=` or `:` and a literal, look like a credential.
const SECRET_KEYS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "token",
    "api_key",
    "api-key",
    "apikey",
    "private_key",
    "authorization",
];

fn key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
}

fn distinct(s: &str) -> usize {
    s.chars().collect::<BTreeSet<_>>().len()
}

/// Whether `v` reads like a real secret literal rather than a placeholder,
/// a path or a word.
fn secret_value(v: &str) -> bool {
    let low = v.to_ascii_lowercase();
    v.len() >= 16
        && v.bytes().any(|b| b.is_ascii_digit())
        && v.bytes().any(|b| b.is_ascii_alphabetic())
        && distinct(v) >= 8
        && !v.starts_with(['<', '$', '%', '{', '/', '[', '(', '*'])
        && !v.contains(['/', '.', '<', '>', '{', '}', '$'])
        && !low.contains("xxxx")
        && !low.contains("example")
        && !low.contains("placeholder")
}

/// The first secret-looking thing in a line, named, or `None`.
pub fn secret_in(line: &str) -> Option<&'static str> {
    if line.contains("-----BEGIN") && line.contains("PRIVATE KEY") {
        return Some("a private key block");
    }
    for (prefix, min) in PREFIXES {
        for (i, _) in line.match_indices(prefix) {
            if line[..i].chars().next_back().is_some_and(key_char) {
                continue;
            }
            let run: String = line[i + prefix.len()..]
                .chars()
                .take_while(|c| key_char(*c))
                .collect();
            if run.len() >= *min && distinct(&run) >= 8 {
                return Some("a token with a well-known prefix");
            }
        }
    }
    for (i, _) in line.match_indices("eyJ") {
        if line[..i].chars().next_back().is_some_and(key_char) {
            continue;
        }
        let b64 = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
        let mut rest = &line[i..];
        let mut ok = true;
        for n in 0..3 {
            let seg: usize = rest.chars().take_while(|c| b64(*c)).count();
            if seg < 10 {
                ok = false;
                break;
            }
            rest = &rest[seg..];
            if n < 2 {
                match rest.strip_prefix('.') {
                    Some(r) => rest = r,
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
        }
        if ok {
            return Some("a JSON web token");
        }
    }
    let low = line.to_ascii_lowercase();
    for (i, _) in low.match_indices("bearer ") {
        let v: String = line[i + 7..]
            .chars()
            .take_while(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '~' | '+' | '/' | '=' | '-')
            })
            .collect();
        if v.len() >= 20 && v.bytes().any(|b| b.is_ascii_digit()) && distinct(&v) >= 8 {
            return Some("a bearer token");
        }
    }
    for key in SECRET_KEYS {
        for (i, _) in low.match_indices(key) {
            // the key ends here; a longer word (`tokens_used`) is not it
            let after = &line[i + key.len()..];
            let after = after.trim_start_matches(['"', '\'', '`', ' ']);
            let Some(after) = after.strip_prefix(['=', ':']) else {
                continue;
            };
            let after = after.trim_start_matches([' ', '"', '\'', '`']);
            let mut value = after
                .split(|c: char| {
                    c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ',' | ';' | ')')
                })
                .next()
                .unwrap_or("");
            if *key == "authorization" && value.eq_ignore_ascii_case("bearer") {
                continue; // the bearer scan above judges the token
            }
            if value.ends_with('\\') {
                value = &value[..value.len() - 1];
            }
            if secret_value(value) {
                return Some("a credential assigned a literal value");
            }
        }
    }
    None
}

// ------------------------------------------------------------------- walk

fn skip_dir(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "target" | "node_modules")
}

/// A skill folder has a file named exactly `SKILL.md` (a page called
/// `skill.md` elsewhere, such as a GEM page, is not one).
fn is_skill_dir(dir: &Path) -> Result<bool, String> {
    // listed by name, not probed by path: a case-insensitive file system
    // would find `skill.md` when asked for `SKILL.md`
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for e in rd {
        let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
        if e.file_name() == SKILL_FILE && !e.file_type().is_ok_and(|t| t.is_dir()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Every file under `dir` as `(path from dir, bytes)`, sorted. A symlink, a
/// name that is not UTF-8 or a read past [`READ_CAP`] files is a finding.
fn read_folder(dir: &Path, label: &str, findings: &mut Vec<Finding>) -> Result<Files, String> {
    fn go(
        base: &Path,
        dir: &Path,
        label: &str,
        out: &mut Files,
        findings: &mut Vec<Finding>,
    ) -> Result<(), String> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .collect::<Result<_, _>>()
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            let rel = p
                .strip_prefix(base)
                .unwrap_or(&p)
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let meta = std::fs::symlink_metadata(&p).map_err(|e| format!("{rel}: {e}"))?;
            let bad = |msg: &str, findings: &mut Vec<Finding>| {
                findings.push(Finding {
                    skill: label.to_owned(),
                    file: Some(rel.clone()),
                    line: None,
                    msg: msg.to_owned(),
                });
            };
            if e.file_name().to_str().is_none() {
                bad("the file name is not UTF-8", findings);
            } else if meta.file_type().is_symlink() {
                bad("a symlink; a skill holds plain files only", findings);
            } else if meta.is_dir() {
                go(base, &p, label, out, findings)?;
            } else if out.len() >= READ_CAP {
                bad("too many files; the rest are not read", findings);
                return Ok(());
            } else {
                let bytes = std::fs::read(&p).map_err(|e| format!("{rel}: {e}"))?;
                out.push((rel, bytes));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    go(dir, dir, label, &mut out, findings)?;
    Ok(out)
}

struct Walk<'a> {
    root: &'a Path,
    report: Report,
}

impl Walk<'_> {
    fn label(&self, dir: &Path) -> String {
        dir.strip_prefix(self.root)
            .unwrap_or(dir)
            .display()
            .to_string()
    }

    fn visit(&mut self, dir: &Path, depth: usize) -> Result<(), String> {
        if is_skill_dir(dir)? {
            let name = dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_owned();
            let label = self.label(dir);
            let mut findings = Vec::new();
            let files = read_folder(dir, &label, &mut findings)?;
            findings.extend(check_skill(&name, &label, &files));
            self.report.skills += 1;
            self.report.findings.extend(findings);
            return Ok(());
        }
        if depth > 12 {
            return Ok(());
        }
        let in_runbooks = dir.file_name().is_some_and(|n| n == "runbooks");
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .collect::<Result<_, _>>()
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                // never followed; a link to a folder could hide a skill
                if std::fs::metadata(&p).is_ok_and(|m| m.is_dir()) && !skip_dir(&name) {
                    self.report.findings.push(Finding {
                        skill: self.label(dir),
                        file: Some(name.clone()),
                        line: None,
                        msg: "a symlink to a folder; it is not followed, so a skill behind it would go unchecked".into(),
                    });
                }
            } else if meta.is_dir() {
                if !skip_dir(&name) {
                    self.visit(&p, depth + 1)?;
                }
            } else if in_runbooks && meta.is_file() && name.ends_with(".md") {
                self.report.findings.push(Finding {
                    skill: self.label(dir),
                    file: Some(name.clone()),
                    line: None,
                    msg: format!(
                        "a runbook is a skill folder: move it to {name_stem}/SKILL.md with front matter",
                        name_stem = name.trim_end_matches(".md")
                    ),
                });
            }
        }
        Ok(())
    }
}

/// Check every skill folder under the given paths, or, with none, under
/// `docs/`, `plugins/` and `skills/` of `root`. A path that is not under the
/// current directory is tried against `root`.
pub fn check_tree(root: &Path, paths: &[PathBuf]) -> Result<Report, String> {
    let starts: Vec<PathBuf> = if paths.is_empty() {
        ["docs", "plugins", "skills"]
            .iter()
            .map(|d| root.join(d))
            .filter(|p| p.is_dir())
            .collect()
    } else {
        let mut v = Vec::new();
        for p in paths {
            if p.is_dir() {
                v.push(p.clone());
            } else if root.join(p).is_dir() {
                v.push(root.join(p));
            } else {
                return Err(format!("{}: not a directory", p.display()));
            }
        }
        v
    };
    let mut w = Walk {
        root,
        report: Report::default(),
    };
    for s in &starts {
        w.visit(s, 0)?;
    }
    // The default run must have checked something: a wrong `--root` or a moved
    // tree is not a pass.
    if paths.is_empty() && w.report.skills == 0 && w.report.findings.is_empty() {
        return Err(format!(
            "{}: no skill folder under docs/, plugins/ or skills/",
            root.display()
        ));
    }
    Ok(w.report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(name: &str, front_extra: &str, body: &str) -> Files {
        let text = format!(
            "---\nname: {name}\ndescription: Use this to water the synthetic plants.\n{front_extra}---\n{body}"
        );
        vec![(SKILL_FILE.to_owned(), text.into_bytes())]
    }

    fn msgs(dir: &str, files: &Files) -> Vec<String> {
        check_skill(dir, dir, files)
            .into_iter()
            .map(|f| f.to_string())
            .collect()
    }

    fn has(v: &[String], needle: &str) -> bool {
        v.iter().any(|m| m.contains(needle))
    }

    #[test]
    fn a_valid_skill_passes() {
        let mut f = skill(
            "water-plants",
            "license: MIT\nmetadata:\n  author: nobody\n  flynnos-catalogue: desk worker\n",
            "# Water\n\nSee [the details](notes/details.md) and [site](https://example.test/a).\n\n```\n[not a link](missing.md)\n```\n",
        );
        f.push(("notes/details.md".into(), b"Pour slowly.\n".to_vec()));
        assert_eq!(msgs("water-plants", &f), Vec::<String>::new());
    }

    #[test]
    fn a_runbook_catalogue_and_no_catalogue_pass() {
        let f = skill("a", "metadata:\n  flynnos-catalogue: runbook\n", "Body\n");
        assert!(msgs("a", &f).is_empty());
        let f = skill("a", "", "Body\n");
        assert!(msgs("a", &f).is_empty());
    }

    #[test]
    fn front_matter_problems() {
        // no front matter
        let f = vec![(SKILL_FILE.to_owned(), b"# just a page\n".to_vec())];
        assert!(has(&msgs("a", &f), "front matter"));
        // name and folder differ
        let f = skill("other", "", "x\n");
        assert!(has(&msgs("a", &f), "must match"));
        // bad name shape (the shared reader)
        let f = skill("Water_Plants", "", "x\n");
        assert!(has(&msgs("Water_Plants", &f), "lowercase"));
        // reserved word
        let f = skill("claude-helper", "", "x\n");
        assert!(has(&msgs("claude-helper", &f), "reserved word"));
        // a field the format does not have
        let f = skill("a", "version: 3\n", "x\n");
        assert!(has(&msgs("a", &f), "\"version\" is not in the format"));
        // XML tag in the description
        let text = "---\nname: a\ndescription: Use <b>this</b> now.\n---\nx\n";
        let f = vec![(SKILL_FILE.to_owned(), text.as_bytes().to_vec())];
        assert!(has(&msgs("a", &f), "XML tag"));
        // a comparison sign is not a tag
        assert!(!has_xml_tag("keep a < b and c > d"));
        // missing description
        let f = vec![(SKILL_FILE.to_owned(), b"---\nname: a\n---\nx\n".to_vec())];
        assert!(has(&msgs("a", &f), "description"));
        // description too long
        let long = "d".repeat(1025);
        let text = format!("---\nname: a\ndescription: {long}\n---\nx\n");
        let f = vec![(SKILL_FILE.to_owned(), text.into_bytes())];
        assert!(has(&msgs("a", &f), "1024"));
    }

    #[test]
    fn catalogue_line_problems() {
        let bad = |extra: &str| msgs("a", &skill("a", extra, "x\n"));
        assert!(has(
            &bad("metadata:\n  flynnos-catalogue: phone\n"),
            "unknown"
        ));
        assert!(has(
            &bad("metadata:\n  flynnos-catalogue: desk runbook\n"),
            "stands alone"
        ));
        assert!(has(&bad("metadata:\n  flynnos-catalogue: \"\"\n"), "empty"));
        // not a direct child of metadata: the server would silently ignore it
        assert!(has(
            &bad("metadata:\n  other:\n    flynnos-catalogue: desk\n"),
            "directly under metadata"
        ));
        // a flow map the shared reader refuses
        assert!(!bad("metadata: {flynnos-catalogue: desk}\n").is_empty());
    }

    #[test]
    fn size_and_file_rules() {
        let body = "line\n".repeat(501);
        let f = skill("a", "", &body);
        assert!(has(&msgs("a", &f), "501 lines"));
        let body = "line\n".repeat(500);
        assert!(msgs("a", &skill("a", "", &body)).is_empty());

        // no SKILL.md
        let f: Files = vec![("readme.md".into(), b"hi\n".to_vec())];
        assert!(has(&msgs("a", &f), "no SKILL.md"));
        // wrong spelling and a nested one
        let mut f = skill("a", "", "x\n");
        f.push(("sub/skill.md".into(), b"x\n".to_vec()));
        assert!(has(&msgs("a", &f), "sits at the top"));
        // binary, hidden character, unsafe path
        let mut f = skill("a", "", "x\n");
        f.push(("blob.bin".into(), vec![0xff, 0xfe, 0x00]));
        f.push(("zw.md".into(), "a\u{200b}b\n".as_bytes().to_vec()));
        f.push(("../up.md".into(), b"x\n".to_vec()));
        let m = msgs("a", &f);
        assert!(has(&m, "UTF-8"));
        assert!(has(&m, "U+200B"));
        assert!(has(&m, "relative"));
        // too many files
        let mut f = skill("a", "", "x\n");
        for i in 0..MAX_FILES {
            f.push((format!("f{i}.md"), b"x\n".to_vec()));
        }
        assert!(has(&msgs("a", &f), "at most 50"));
    }

    #[test]
    fn links_must_exist_inside_the_folder() {
        let body = "[a](ref/a.md) [b](ref/missing.md#top) [c](../outside.md) [d](ref/) [e](#here) [f](mailto:x@example.test)\n";
        let mut f = skill("a", "", body);
        f.push(("ref/a.md".into(), b"ok\n".to_vec()));
        // other Markdown files and absolute links are checked too
        let mut g = f.clone();
        g.push((
            "ref/b.md".into(),
            b"[up](../ref/a.md) [gone](nope.md) [abs](/etc/hosts)\n".to_vec(),
        ));
        let m = msgs("a", &g);
        assert!(has(&m, "a/ref/b.md:1: link \"nope.md\" points to a file"));
        assert!(has(&m, "link \"/etc/hosts\" is absolute"));
        assert!(!has(&m, "../ref/a.md"));
        let m = msgs("a", &f);
        assert!(has(&m, "\"ref/missing.md\" points to a file that is not"));
        assert!(has(&m, "\"../outside.md\" leaves the skill folder"));
        assert_eq!(m.len(), 2, "{m:?}");
        // the line number counts the front matter
        let hit = check_skill("a", "a", &f)
            .into_iter()
            .find(|x| x.msg.contains("missing.md"))
            .unwrap();
        assert_eq!(hit.line, Some(5));
        assert_eq!(hit.file.as_deref(), Some("SKILL.md"));
    }

    #[test]
    fn secrets_are_caught_and_placeholders_pass() {
        // synthetic shapes only; none of these is a real credential
        // (the well-known prefixes are joined at run time so no literal in
        // this file looks like a token to a scanner)
        let pat = ["ghp", "_Ab12Cd34Ef56Gh78Ij90Kl12Mn34Op56Qr78"].concat();
        let akia = ["AKI", "AIOSFODNN7ABCDEFG"].concat();
        let pem = ["-----BEGIN OPENSSH PRIV", "ATE KEY-----"].concat();
        let hits: Vec<String> = vec![
            pem,
            format!("use {pat} here"),
            format!("key {akia}"),
            "export TOKEN=abc123def456ghi789jkl".into(),
            "password: \"Zx9Qw8Er7Ty6Ui5Op\"".into(),
            "Authorization: Bearer Zx9Qw8Er7Ty6Ui5Op4As3Df2".into(),
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcdefghij1234567890".into(),
            "api_key = 'k3y9Zx8Qw7Er6Ty5Ui4'".into(),
        ];
        for h in &hits {
            assert!(secret_in(h).is_some(), "{h}");
        }
        let passes = [
            "export TOKEN=<token>",
            "set the password: <ask Flynn>",
            "token: $FLYNNOS_TOKEN",
            "the token file lives at /etc/flynnos/token",
            "ghp_xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
            "risk-assessment-for-the-whole-house-and-garden",
            "tokens_used: 1234567890123456",
            "password: changeme",
            "Authorization: Bearer <token>",
            "api_key = example.test/abc1234567890123",
        ];
        for p in passes {
            assert_eq!(secret_in(p), None, "{p}");
        }
        // found inside a reference file, with its line
        let mut f = skill("a", "", "x\n");
        f.push((
            "ref/setup.md".into(),
            b"fine\npassword: \"Zx9Qw8Er7Ty6Ui5Op\"\n".to_vec(),
        ));
        let r = check_skill("a", "a", &f);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].file.as_deref(), Some("ref/setup.md"));
        assert_eq!(r[0].line, Some(2));
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("skill-check-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_walk_finds_folders_and_loose_runbooks() {
        let root = scratch("walk");
        let good = root.join("docs/runbooks/water-plants");
        std::fs::create_dir_all(&good).unwrap();
        std::fs::write(
            good.join("SKILL.md"),
            "---\nname: water-plants\ndescription: Water the synthetic plants.\n---\nBody\n",
        )
        .unwrap();
        let wrong = root.join("plugins/p/skills/feed-cats");
        std::fs::create_dir_all(&wrong).unwrap();
        std::fs::write(
            wrong.join("SKILL.md"),
            "---\nname: feed-dogs\ndescription: Feed.\n---\nBody\n",
        )
        .unwrap();
        std::fs::write(root.join("docs/runbooks/loose.md"), "# loose\n").unwrap();
        std::fs::create_dir_all(root.join("docs/target")).unwrap();
        std::fs::write(root.join("docs/other.md"), "# not a skill\n").unwrap();

        let r = check_tree(&root, &[]).unwrap();
        assert_eq!(r.skills, 2);
        let m: Vec<String> = r.findings.iter().map(|f| f.to_string()).collect();
        assert_eq!(m.len(), 2, "{m:?}");
        assert!(has(&m, "must match"));
        assert!(has(
            &m,
            "a runbook is a skill folder: move it to loose/SKILL.md"
        ));

        // a named path checks only that folder
        let r = check_tree(&root, &[PathBuf::from("docs/runbooks/water-plants")]).unwrap();
        assert_eq!((r.skills, r.findings.len()), (1, 0));
        assert!(check_tree(&root, &[PathBuf::from("nope")]).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_default_run_that_finds_no_skill_is_an_error() {
        let root = scratch("none");
        assert!(
            check_tree(&root, &[]).is_err(),
            "no docs/, plugins/, skills/"
        );
        std::fs::create_dir_all(root.join("docs")).unwrap();
        assert!(check_tree(&root, &[]).is_err(), "an empty docs/");
        // A named folder without skills is what the caller asked for.
        assert!(check_tree(&root, &[PathBuf::from("docs")]).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_skill_directory_is_flagged() {
        let root = scratch("dirlink");
        let real = root.join("elsewhere/feed-cats");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(
            real.join("SKILL.md"),
            "---\nname: feed-cats\ndescription: Synthetic.\n---\nBody\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::os::unix::fs::symlink(&real, root.join("docs/feed-cats")).unwrap();
        let r = check_tree(&root, &[]).unwrap();
        assert_eq!(r.skills, 0);
        assert!(
            r.findings
                .iter()
                .any(|f| f.msg.contains("symlink to a folder")),
            "{:?}",
            r.findings
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_refused() {
        let root = scratch("link");
        let d = root.join("skills/a");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("SKILL.md"),
            "---\nname: a\ndescription: Synthetic.\n---\nBody\n",
        )
        .unwrap();
        std::os::unix::fs::symlink("/etc/hosts", d.join("hosts")).unwrap();
        let r = check_tree(&root, &[]).unwrap();
        assert!(r.findings.iter().any(|f| f.msg.contains("symlink")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_gem_entry_is_listed() {
        assert_eq!(COMMANDS.len(), 1);
        assert!(COMMANDS[0].1.starts_with("skill-check"));
    }
}

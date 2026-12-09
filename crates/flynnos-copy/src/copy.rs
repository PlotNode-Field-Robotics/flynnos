//! The nightly copy: read the records through the MCP door, render the
//! design repo's owned files with the mirror's renderers, check them against
//! the repo (C1 chain fidelity, C2 parser fidelity), and, in write mode,
//! commit what changed and push it.
//!
//! Safety, in one place for the reviewer:
//! * the only paths ever written are the ones `flynnos_mirror::classify`
//!   owns, further checked by [`safe_owned`]; each write walks the path's
//!   directories with `symlink_metadata` and refuses a symlink anywhere;
//! * a path someone edited by hand since the last copy is never overwritten
//!   (see [`decide`]); a symlink or submodule at an owned path stops the run;
//! * nothing is deleted;
//! * everything printed or stored for logs is a count or a short class word;
//!   file contents go only to the report file the caller names.

use crate::config::{CopyConfig, Mode, OnHandEdit};
use crate::convert::{Zone, d_from_fields, f_from_fields, instr_from_fields};
use crate::door::{Door, DoorError};
use crate::git::{Entry, Git, GitError, commit_message};
use crate::lock::{LockError, RunLock};
use crate::state::{CopyState, LastRun};
use crate::util::{date_of_days, sha_hex};
use flynnos_mirror::check::{c1_chain_fidelity, c2_parser_fidelity};
use flynnos_mirror::manifest::OWNED_DIRS;
use flynnos_mirror::parse::parse_f_file;
use flynnos_mirror::render::{
    LogSection, QuestionRecord, render_d_file, render_f_file, render_instructions, render_log_day,
    render_questions,
};
use flynnos_mirror::{
    FDecision, InstrFile, Instruction, LegacyDecision, OwnedKind, Verdict, classify,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The header of `docs/decisions-flynnos.md` when the repo has no such file
/// yet. When it has one, its own header is kept (the chain has no record for
/// it).
pub const DEFAULT_F_HEADER: &str = "# FlynnOS decisions (private copy)\n\n";

/// `m:<n>` used in a commit when the server gave no marker.
const NO_MARKER: &str = "m:unknown";

/// `[copy]` out of a `flynnos.toml` (see `config::from_flynnos_toml`).
pub fn config_from_text(text: &str, machine: Option<&str>) -> Result<CopyConfig, String> {
    crate::config::from_flynnos_toml(text, machine)
}

/// Process exit codes of `flynnos-copy copy`.
pub mod exit {
    pub const OK: u8 = 0;
    pub const FAILED: u8 = 1;
    pub const USAGE: u8 = 2;
    /// A content difference between the chain and the repo (verify), or a
    /// failed fidelity check: nothing was pushed.
    pub const CONTENT_DIFF: u8 = 3;
    /// A hand edit (or a hand-added file) on an owned path was left alone.
    pub const HAND_EDIT: u8 = 4;
    /// The push was refused after every retry.
    pub const PUSH_FAILED: u8 = 5;
    /// Another copy holds the lock (EX_TEMPFAIL).
    pub const BUSY: u8 = 75;
}

/// Why a run stopped. No variant carries source text.
#[derive(Debug)]
pub enum CopyError {
    Busy,
    Io(&'static str),
    Door(DoorError),
    Tool {
        tool: String,
        code: String,
    },
    Shape(&'static str),
    Git(GitError),
    /// A symlink, a path outside the owned set, or the like.
    Unsafe(&'static str),
    /// Stored words whose bytes do not match their own hash.
    Integrity,
    /// The push was refused after every retry.
    PushFailed,
}

impl CopyError {
    /// A short fixed word for `last.json` and the failure comment.
    pub fn class(&self) -> &'static str {
        match self {
            CopyError::Busy => "busy",
            CopyError::Io(_) => "io",
            CopyError::Door(_) => "door",
            CopyError::Tool { .. } => "tool",
            CopyError::Shape(_) => "shape",
            CopyError::Git(_) => "git",
            CopyError::Unsafe(_) => "unsafe",
            CopyError::Integrity => "integrity",
            CopyError::PushFailed => "push_failed",
        }
    }

    pub fn exit_code(&self) -> u8 {
        match self {
            CopyError::Busy => exit::BUSY,
            CopyError::PushFailed => exit::PUSH_FAILED,
            _ => exit::FAILED,
        }
    }
}

impl std::fmt::Display for CopyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CopyError::Busy => write!(f, "busy: another copy is running"),
            CopyError::Io(w) => write!(f, "i/o error: {w}"),
            CopyError::Door(e) => write!(f, "{e}"),
            CopyError::Tool { tool, code } => write!(f, "{tool} refused: {code}"),
            CopyError::Shape(w) => write!(f, "unexpected reply: {w}"),
            CopyError::Git(e) => write!(f, "{e}"),
            CopyError::Unsafe(w) => write!(f, "refused: {w}"),
            CopyError::Integrity => write!(f, "stored words do not match their hash"),
            CopyError::PushFailed => write!(f, "the push was refused after every retry"),
        }
    }
}

impl std::error::Error for CopyError {}

impl From<DoorError> for CopyError {
    fn from(e: DoorError) -> Self {
        CopyError::Door(e)
    }
}

impl From<GitError> for CopyError {
    fn from(e: GitError) -> Self {
        CopyError::Git(e)
    }
}

// ------------------------------------------------------------ owned paths

/// Is `path` one the copy may write? Owned by the manifest, and plain: no
/// control characters, no `.git*` component, nothing odd in a name.
pub fn safe_owned(path: &str) -> bool {
    classify(path).is_some()
        && path.len() <= 300
        && !path.chars().any(|c| c.is_control())
        && !path.split('/').any(|c| {
            c.to_ascii_lowercase().starts_with(".git") || c.ends_with('.') || c.ends_with(' ')
        })
}

/// Write `text` to `root/rel`, creating directories, never following a
/// symlink: every directory on the way is checked with `symlink_metadata`,
/// the file goes to a new temp name in its directory (`create_new` never
/// opens an existing link) and is renamed over the target.
pub fn write_owned(root: &Path, rel: &str, text: &str) -> Result<(), CopyError> {
    use std::io::Write;
    if !safe_owned(rel) {
        return Err(CopyError::Unsafe("a path outside the owned set"));
    }
    let comps: Vec<&str> = rel.split('/').collect();
    let (name, dirs) = comps.split_last().ok_or(CopyError::Unsafe("empty path"))?;
    let mut cur = root.to_path_buf();
    for d in dirs {
        cur.push(d);
        match std::fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_dir() => {}
            Ok(_) => {
                return Err(CopyError::Unsafe(
                    "a symlink or file where a directory belongs",
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&cur).map_err(|_| CopyError::Io("create directory"))?;
            }
            Err(_) => return Err(CopyError::Io("inspect directory")),
        }
    }
    let target = cur.join(name);
    match std::fs::symlink_metadata(&target) {
        Ok(m) if m.file_type().is_file() => {}
        Ok(_) => {
            return Err(CopyError::Unsafe(
                "a symlink or directory where a file belongs",
            ));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(CopyError::Io("inspect file")),
    }
    let tmp = cur.join(format!(".copy-{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|_| CopyError::Io("create temp file"))?;
    f.write_all(text.as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|_| CopyError::Io("write file"))?;
    std::fs::rename(&tmp, &target).map_err(|_| CopyError::Io("rename file"))
}

/// A symlink or submodule on an owned path, or on one of its directories.
fn check_tree_safety(tree: &BTreeMap<String, Entry>) -> Result<(), CopyError> {
    let mut roots: BTreeSet<String> = OWNED_DIRS
        .iter()
        .map(|d| d.trim_end_matches('/').to_string())
        .collect();
    roots.insert("docs".into());
    for (p, e) in tree {
        let link = e.mode == "120000" || e.mode == "160000";
        if !link {
            continue;
        }
        let under_owned = OWNED_DIRS
            .iter()
            .any(|d| p.starts_with(d) || format!("{p}/") == *d);
        if classify(p).is_some() || roots.contains(p) || under_owned {
            return Err(CopyError::Unsafe("a symlink or submodule on an owned path"));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- client

struct Client<'a> {
    door: &'a mut dyn Door,
    session: Option<String>,
}

impl Client<'_> {
    fn call(&mut self, tool: &str, mut args: Value) -> Result<Value, CopyError> {
        if let (Some(s), Some(m)) = (&self.session, args.as_object_mut()) {
            m.insert("session".into(), json!(s));
        }
        let r = self.door.call(tool, args)?;
        if r.is_error {
            return Err(CopyError::Tool {
                tool: tool.to_string(),
                code: r.body["error"]["code"]
                    .as_str()
                    .unwrap_or("error")
                    .to_string(),
            });
        }
        Ok(r.body)
    }

    fn rows(
        &mut self,
        kind: &str,
        fields: &[&str],
        filter: Option<Value>,
    ) -> Result<Vec<Map<String, Value>>, CopyError> {
        let mut rows = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut q = json!({"kinds": [kind], "state": "any", "fields": fields, "limit": 200});
            if let Some(f) = &filter {
                q["filter"] = f.clone();
            }
            if let Some(c) = &cursor {
                q["cursor"] = json!(c);
            }
            let r = self.call("find", json!({"queries": [q], "max_bytes": 200_000}))?;
            let one = &r["results"][0];
            if one.get("error").is_some() {
                return Err(CopyError::Shape("find query refused"));
            }
            for row in one["rows"].as_array().cloned().unwrap_or_default() {
                if let Value::Object(m) = row {
                    rows.push(m);
                }
            }
            match one["next_cursor"].as_str() {
                Some(n) => cursor = Some(n.to_string()),
                None => return Ok(rows),
            }
        }
    }
}

fn id_num(id: &str) -> Option<u32> {
    id.split_once('-')?.1.parse().ok()
}

fn s_of(m: &Map<String, Value>, k: &str) -> Option<String> {
    m.get(k).and_then(Value::as_str).map(str::to_string)
}

// ----------------------------------------------------------------- chain

/// What the chain holds, as the mirror's structs and texts.
#[derive(Debug, Default)]
pub struct Chain {
    pub marker: String,
    pub d: Vec<LegacyDecision>,
    pub d_preamble: Option<String>,
    pub f: Vec<FDecision>,
    pub instr: BTreeMap<InstrFile, Vec<Instruction>>,
    /// Ready texts by path: words, archives, components, logs.
    pub texts: BTreeMap<String, String>,
    pub questions: Vec<QuestionRecord>,
    /// Log sections by day, `docs/log/<date>.md`.
    pub log_sections: BTreeMap<String, Vec<LogSection>>,
    /// Articles with an import key this copy cannot place.
    pub unmapped: u64,
}

fn offset_minutes(z: &Zone) -> i64 {
    let s = z.offset.as_str();
    let sign = if s.starts_with('-') { -1 } else { 1 };
    let t = s.trim_start_matches(['+', '-']);
    let (h, m) = t.split_once(':').unwrap_or((t, "0"));
    sign * (h.parse::<i64>().unwrap_or(0) * 60 + m.parse::<i64>().unwrap_or(0))
}

fn one_line(s: &str, max: usize) -> String {
    let t: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    t.chars().take(max).collect()
}

fn agent_word(s: &str) -> String {
    let w: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'))
        .take(48)
        .collect();
    if w.is_empty() { "agent".into() } else { w }
}

/// Read every record the copy renders, at the marker `brief` gives.
pub fn read_chain(door: &mut dyn Door, cfg: &CopyConfig, zone: &Zone) -> Result<Chain, CopyError> {
    let mut c = Client {
        door,
        session: None,
    };
    let b = c.call("brief", json!({}))?;
    c.session = b["session"].as_str().map(str::to_string);
    let mut ch = Chain {
        marker: b["marker"].as_str().unwrap_or(NO_MARKER).to_string(),
        ..Chain::default()
    };

    for r in c.rows(
        "legacy_decision",
        &[
            "heading",
            "md",
            "title",
            "decided_at",
            "when_text",
            "who",
            "group_of",
            "addenda",
            "file_pos",
        ],
        None,
    )? {
        let n = s_of(&r, "id")
            .and_then(|i| id_num(&i))
            .ok_or(CopyError::Shape("decision id"))?;
        ch.d.push(d_from_fields(n, &r));
    }
    for r in c.rows(
        "decision",
        &[
            "title",
            "decided_at",
            "when_text",
            "body",
            "addenda",
            "file_pos",
        ],
        None,
    )? {
        let n = s_of(&r, "id")
            .and_then(|i| id_num(&i))
            .ok_or(CopyError::Shape("decision id"))?;
        ch.f.push(f_from_fields(n, &r));
    }
    for r in c.rows(
        "instruction",
        &["file", "code", "md", "file_pos", "state"],
        None,
    )? {
        if s_of(&r, "state").as_deref() == Some("retired") {
            continue;
        }
        let Some(file) = s_of(&r, "file").and_then(|f| InstrFile::from_name(&f)) else {
            return Err(CopyError::Shape("instruction file"));
        };
        ch.instr
            .entry(file)
            .or_default()
            .push(instr_from_fields(file, &r));
    }

    // articles that came from a file: archives, components, logs, the D header
    let f = json!({"import_key": {"exists": true}, "type": {"ne": "words"}});
    for r in c.rows("article", &["import_key", "body"], Some(f))? {
        let (Some(key), Some(body)) = (s_of(&r, "import_key"), s_of(&r, "body")) else {
            ch.unmapped += 1;
            continue;
        };
        let Some(path) = key.strip_prefix("ea:") else {
            ch.unmapped += 1;
            continue;
        };
        if path == "docs/decisions.md#preamble" {
            ch.d_preamble = Some(body);
        } else if matches!(
            classify(path),
            Some(
                OwnedKind::Pending
                    | OwnedKind::OpenQuestions
                    | OwnedKind::Component
                    | OwnedKind::Log
            )
        ) && safe_owned(path)
        {
            ch.texts.insert(path.to_string(), body);
        } else {
            ch.unmapped += 1;
        }
    }

    // owner words: the parts of each file, joined
    for r in c.rows(
        "article",
        &["file", "import_hash", "import_len"],
        Some(json!({"type": "words"})),
    )? {
        let (Some(id), Some(file)) = (s_of(&r, "id"), s_of(&r, "file")) else {
            return Err(CopyError::Shape("words article"));
        };
        let path = format!("docs/source/{file}");
        if !safe_owned(&path) || classify(&path) != Some(OwnedKind::Words) {
            return Err(CopyError::Unsafe(
                "a words file name that is not a plain name",
            ));
        }
        let g = c.call(
            "get",
            json!({"ids": [id], "view": "work", "max_bytes": 200_000}),
        )?;
        let prefix = format!("{file}.part-");
        let mut parts: Vec<(u32, String)> = Vec::new();
        for a in g["items"][0]["attachments"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            let (Some(name), Some(blob)) = (a["filename"].as_str(), a["blob"].as_str()) else {
                continue;
            };
            if let Some(n) = name
                .strip_prefix(&prefix)
                .and_then(|n| n.parse::<u32>().ok())
                && let Some(hex) = blob.strip_prefix("blob:sha256:")
            {
                parts.push((n, hex.to_string()));
            }
        }
        parts.sort();
        parts.dedup_by_key(|p| p.0);
        let mut bytes = Vec::new();
        for (_, hex) in &parts {
            bytes.extend(c.door.read_blob(hex)?);
        }
        if let (Some(len), Some(hash)) = (
            r.get("import_len").and_then(Value::as_u64),
            r.get("import_hash").and_then(Value::as_str),
        ) {
            let len = len as usize;
            if bytes.len() < len || sha_hex(&bytes[..len]) != hash {
                return Err(CopyError::Integrity);
            }
        }
        let text = String::from_utf8(bytes).map_err(|_| CopyError::Integrity)?;
        ch.texts.insert(path, text);
    }

    // after the switch: new questions and the log sections
    if !cfg.switch_marker.is_empty() {
        for r in c.rows(
            "question",
            &["subject", "body", "status", "answer", "origin_note"],
            None,
        )? {
            let status = s_of(&r, "status").unwrap_or_default();
            let imported = s_of(&r, "origin_note").is_some_and(|n| n.starts_with("import "));
            if imported || status == "dropped" {
                continue;
            }
            ch.questions.push(QuestionRecord {
                id: s_of(&r, "id").ok_or(CopyError::Shape("question id"))?,
                title: one_line(&s_of(&r, "subject").unwrap_or_default(), 200),
                answered: status == "answered",
                body: s_of(&r, "body").unwrap_or_default(),
                answer: s_of(&r, "answer"),
            });
        }
        ch.questions.sort_by_key(|q| id_num(&q.id).unwrap_or(0));
        let off = offset_minutes(zone);
        for (kind, text_f, who_f) in [
            ("checkpoint", "summary", "session"),
            ("handoff", "objective", "receiver"),
        ] {
            for r in c.rows(kind, &[text_f, who_f, "updated"], None)? {
                let Some(ms) = r.get("updated").and_then(Value::as_i64) else {
                    continue;
                };
                let local = ms / 1000 + off * 60;
                let day = date_of_days(local.div_euclid(86_400));
                let sod = local.rem_euclid(86_400);
                ch.log_sections
                    .entry(format!("docs/log/{day}.md"))
                    .or_default()
                    .push(LogSection {
                        hhmm: format!("{:02}:{:02}", sod / 3600, sod % 3600 / 60),
                        summary: one_line(&s_of(&r, text_f).unwrap_or_default(), 120),
                        agent: if kind == "handoff" {
                            "handoff".into()
                        } else {
                            agent_word(&s_of(&r, who_f).unwrap_or_default())
                        },
                    });
            }
        }
        for v in ch.log_sections.values_mut() {
            v.sort_by(|a, b| (&a.hhmm, &a.summary).cmp(&(&b.hhmm, &b.summary)));
        }
    }
    Ok(ch)
}

/// Render every owned file the chain backs. `f_header` is the header of
/// `docs/decisions-flynnos.md` (the repo's own, or the default).
pub fn render_paths(ch: &Chain, f_header: &str) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    if !ch.d.is_empty() {
        out.insert(
            "docs/decisions.md".into(),
            render_d_file(ch.d_preamble.as_deref().unwrap_or(""), &ch.d),
        );
    }
    if !ch.f.is_empty() {
        out.insert(
            "docs/decisions-flynnos.md".into(),
            render_f_file(f_header, &ch.f),
        );
    }
    for (f, secs) in &ch.instr {
        if !secs.is_empty() {
            out.insert(f.name().to_string(), render_instructions(secs));
        }
    }
    for (p, t) in &ch.texts {
        out.insert(p.clone(), t.clone());
    }
    if !ch.questions.is_empty() {
        out.insert("docs/questions.md".into(), render_questions(&ch.questions));
    }
    for (p, secs) in &ch.log_sections {
        let body = out.get(p).cloned().unwrap_or_default();
        let fresh: Vec<LogSection> = secs
            .iter()
            .filter(|s| {
                let head = format!("## {} {} ({})", s.hhmm, s.summary, s.agent);
                !body.lines().any(|l| l == head)
            })
            .cloned()
            .collect();
        if !fresh.is_empty() && safe_owned(p) {
            out.insert(p.clone(), render_log_day(&body, &fresh));
        }
    }
    out.retain(|p, _| safe_owned(p));
    out
}

// ---------------------------------------------------------------- judging

/// How one path compares.
#[derive(Debug, Clone)]
pub struct Judged {
    /// `identical`, `formatting`, `content`, `parse_error`, `missing`, `extra`.
    pub label: &'static str,
    /// Passes C1 and C2.
    pub ok: bool,
    /// The chain's render equals the render of the parsed repo file (C1).
    pub c1_ok: bool,
    /// A unified diff for the report file (private text; never printed).
    pub diff: Option<String>,
}

/// C1 and C2 for one path. `rendered` is the chain's text, `repo` the repo's.
pub fn judge(path: &str, rendered: Option<&str>, repo: Option<&str>) -> Judged {
    let j = |label, ok, c1_ok, diff| Judged {
        label,
        ok,
        c1_ok,
        diff,
    };
    let (r, t) = match (rendered, repo) {
        (Some(r), Some(t)) => (r, t),
        (Some(_), None) => return j("missing", false, false, None),
        (None, Some(_)) => return j("extra", false, false, None),
        (None, None) => return j("identical", true, true, None),
    };
    let (Ok(c1), Ok(c2)) = (c1_chain_fidelity(path, r, t), c2_parser_fidelity(path, t)) else {
        return j("parse_error", false, false, None);
    };
    let c1_ok = matches!(c1, Verdict::Identical);
    match (c1, c2) {
        (Verdict::Content(d), _) => j("content", false, false, Some(d)),
        (_, Verdict::Content(d)) => j("content", false, c1_ok, Some(d)),
        _ if r == t => j("identical", true, true, None),
        _ => j("formatting", true, c1_ok, None),
    }
}

/// What to do with each path in write mode.
#[derive(Debug, Default)]
pub struct Plan {
    pub writes: Vec<(String, String)>,
    pub created: u64,
    pub hand_edits: Vec<String>,
    pub judged: Vec<(String, Judged)>,
}

/// Decide, per path, whether the copy may write it.
///
/// A path whose repo text already equals the render needs nothing. A path
/// whose blob on the remote is the one the last copy saw is unedited: write.
/// A path with no such baseline, or a different blob, was edited by hand
/// unless the chain already agrees with it (C1), in which case the write only
/// changes formatting. A path the repo has and the chain does not is a
/// hand-added file: never deleted, never overwritten.
pub fn decide(
    rendered: &BTreeMap<String, String>,
    repo: &BTreeMap<String, String>,
    tree: &BTreeMap<String, Entry>,
    state: &CopyState,
) -> Plan {
    let mut plan = Plan::default();
    let paths: BTreeSet<&String> = rendered.keys().chain(repo.keys()).collect();
    for p in paths {
        let (r, t) = (rendered.get(p), repo.get(p));
        let judged = judge(p, r.map(String::as_str), t.map(String::as_str));
        match (r, t) {
            (Some(r), None) => {
                plan.writes.push((p.clone(), r.clone()));
                plan.created += 1;
            }
            (None, Some(_)) => plan.hand_edits.push(p.clone()),
            (Some(r), Some(t)) if r != t => {
                let unedited = tree
                    .get(p)
                    .is_some_and(|e| state.blobs.get(p) == Some(&e.sha));
                if unedited || judged.c1_ok {
                    plan.writes.push((p.clone(), r.clone()));
                } else {
                    plan.hand_edits.push(p.clone());
                }
            }
            _ => {}
        }
        plan.judged.push((p.clone(), judged));
    }
    plan
}

// ------------------------------------------------------------------ run

/// What a run settled on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    ContentDiff,
    HandEdit,
}

impl Status {
    pub fn exit_code(self) -> u8 {
        match self {
            Status::Ok => exit::OK,
            Status::ContentDiff => exit::CONTENT_DIFF,
            Status::HandEdit => exit::HAND_EDIT,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::ContentDiff => "content_diff",
            Status::HandEdit => "hand_edit",
        }
    }
}

/// Settings of one run besides the config.
#[derive(Debug, Clone)]
pub struct Opts {
    pub zone: Zone,
    /// `YYYY-MM-DD`, for the report's name.
    pub date: String,
    /// Where the report (with diffs: private text) goes; none, no report.
    pub report_dir: Option<PathBuf>,
    /// Verify against this revision of the clone instead of the remote head.
    pub against: Option<String>,
}

/// What a run produced. Counts and class words only, plus the private
/// report text for the caller to put in a file.
#[derive(Debug)]
pub struct Outcome {
    pub status: Status,
    pub mode: Mode,
    pub marker: String,
    pub counts: BTreeMap<String, u64>,
    pub pushed: bool,
    pub report: String,
}

impl Outcome {
    /// The stdout summary, `copy/1`: counts only.
    pub fn summary_json(&self) -> Value {
        json!({"format": "copy/1", "mode": self.mode.as_str(), "status": self.status.word(),
               "marker": self.marker, "pushed": self.pushed, "counts": self.counts})
    }

    /// The `last.json` record.
    pub fn last(&self, now: u64) -> LastRun {
        LastRun {
            status: self.status.word().into(),
            mode: self.mode.as_str().into(),
            marker: self.marker.clone(),
            counts: self.counts.clone(),
            error: None,
            at: now,
        }
    }
}

fn read_repo(
    git: &mut Git,
    tree: &BTreeMap<String, Entry>,
) -> Result<BTreeMap<String, String>, CopyError> {
    let mut m = BTreeMap::new();
    for (p, e) in tree {
        if classify(p).is_some() && safe_owned(p) {
            let bytes = git.blob(&e.sha)?;
            m.insert(p.clone(), String::from_utf8_lossy(&bytes).into_owned());
        }
    }
    Ok(m)
}

fn owned_blobs(tree: &BTreeMap<String, Entry>) -> BTreeMap<String, String> {
    tree.iter()
        .filter(|(p, _)| classify(p).is_some())
        .map(|(p, e)| (p.clone(), e.sha.clone()))
        .collect()
}

fn tally(counts: &mut BTreeMap<String, u64>, judged: &[(String, Judged)]) {
    for (_, j) in judged {
        *counts.entry(j.label.to_string()).or_insert(0) += 1;
    }
    counts.insert("paths".into(), judged.len() as u64);
}

fn report_text(o: &Opts, mode: Mode, marker: &str, plan: &Plan) -> String {
    let mut s = format!(
        "# Copy report {} ({}, {})\n\nPrivate: this file holds repo text. Never commit or post it.\n\n",
        o.date,
        mode.as_str(),
        marker
    );
    for (p, j) in &plan.judged {
        s.push_str(&format!("- `{p}`: {}\n", j.label));
    }
    for (p, j) in &plan.judged {
        if let Some(d) = &j.diff {
            s.push_str(&format!("\n## {p}\n\n```diff\n{d}\n```\n"));
        }
    }
    if !plan.hand_edits.is_empty() {
        s.push_str("\n## Left alone (edited or added by hand)\n\n");
        for p in &plan.hand_edits {
            s.push_str(&format!("- `{p}`\n"));
        }
    }
    s
}

fn chain_counts(ch: &Chain, repo: &BTreeMap<String, String>, counts: &mut BTreeMap<String, u64>) {
    let n = |x: usize| x as u64;
    counts.insert("legacy_decision_records".into(), n(ch.d.len()));
    counts.insert("decision_records".into(), n(ch.f.len()));
    counts.insert(
        "instruction_records".into(),
        n(ch.instr.values().map(Vec::len).sum()),
    );
    counts.insert("text_files".into(), n(ch.texts.len()));
    counts.insert("questions".into(), n(ch.questions.len()));
    counts.insert("log_days".into(), n(ch.log_sections.len()));
    counts.insert("unmapped_articles".into(), ch.unmapped);
    if let Some(Ok(f)) = repo
        .get("docs/decisions-flynnos.md")
        .map(|t| parse_f_file(t))
    {
        counts.insert("decisions_in_repo".into(), n(f.decisions.len()));
    }
}

/// Take the one-run-at-a-time lock (before any door is opened).
pub fn acquire(cfg: &CopyConfig) -> Result<RunLock, CopyError> {
    std::fs::create_dir_all(&cfg.state_dir).map_err(|_| CopyError::Io("state dir"))?;
    match RunLock::try_acquire(&cfg.state_dir.join("run.lock")) {
        Ok(l) => Ok(l),
        Err(LockError::Busy) => Err(CopyError::Busy),
        Err(LockError::Io(_)) => Err(CopyError::Io("lock file")),
    }
}

/// The nightly copy. Needs the lock (see [`acquire`]), reads the chain through `door`, and in
/// write mode commits and pushes through `git`.
pub fn run(
    door: &mut dyn Door,
    cfg: &CopyConfig,
    o: &Opts,
    git: &mut Git,
    _lock: &RunLock,
) -> Result<Outcome, CopyError> {
    let state_path = cfg.state_dir.join("copy-state.json");
    let mut state = CopyState::load(&state_path).map_err(|_| CopyError::Io("state file"))?;
    let chain = read_chain(door, cfg, &o.zone)?;
    match cfg.mode {
        Mode::Verify => verify(cfg, o, git, &chain, &mut state, &state_path),
        Mode::Write => write(cfg, o, git, &chain, &mut state, &state_path),
    }
}

/// The repo as the copy sees it: head commit, tree, owned file texts.
type Loaded = (String, BTreeMap<String, Entry>, BTreeMap<String, String>);

/// Bring the clone to the remote head (or to `--against`), return the tree
/// and the repo texts.
fn load_repo(cfg: &CopyConfig, o: &Opts, git: &mut Git) -> Result<Loaded, CopyError> {
    let rev = match &o.against {
        Some(r) => {
            if !crate::git::valid_rev(r) {
                return Err(CopyError::Unsafe("revision"));
            }
            r.clone()
        }
        None => {
            git.ensure_clone(&cfg.remote)?;
            git.sync(&cfg.remote, &cfg.branch)?;
            format!("origin/{}", cfg.branch)
        }
    };
    let head = git.rev_parse(&rev)?;
    let tree = git.tree(&head)?;
    check_tree_safety(&tree)?;
    let texts = read_repo(git, &tree)?;
    Ok((head, tree, texts))
}

fn f_header_of(repo: &BTreeMap<String, String>) -> String {
    repo.get("docs/decisions-flynnos.md")
        .and_then(|t| parse_f_file(t).ok())
        .map_or_else(|| DEFAULT_F_HEADER.to_string(), |f| f.preamble)
}

fn verify(
    cfg: &CopyConfig,
    o: &Opts,
    git: &mut Git,
    chain: &Chain,
    state: &mut CopyState,
    state_path: &Path,
) -> Result<Outcome, CopyError> {
    let (_, tree, repo) = load_repo(cfg, o, git)?;
    let rendered = render_paths(chain, &f_header_of(&repo));
    let mut plan = Plan::default();
    let paths: BTreeSet<&String> = rendered.keys().chain(repo.keys()).collect();
    for p in paths {
        plan.judged.push((
            p.clone(),
            judge(
                p,
                rendered.get(p).map(String::as_str),
                repo.get(p).map(String::as_str),
            ),
        ));
    }
    let mut counts = BTreeMap::new();
    tally(&mut counts, &plan.judged);
    chain_counts(chain, &repo, &mut counts);
    let ok = plan.judged.iter().all(|(_, j)| j.ok);
    if ok && o.against.is_none() {
        // a clean verify is the baseline the first write compares with
        state.blobs = owned_blobs(&tree);
        state.marker = chain.marker.clone();
        state
            .save(state_path)
            .map_err(|_| CopyError::Io("state file"))?;
    }
    Ok(Outcome {
        status: if ok { Status::Ok } else { Status::ContentDiff },
        mode: Mode::Verify,
        marker: chain.marker.clone(),
        counts,
        pushed: false,
        report: report_text(o, Mode::Verify, &chain.marker, &plan),
    })
}

fn write(
    cfg: &CopyConfig,
    o: &Opts,
    git: &mut Git,
    chain: &Chain,
    state: &mut CopyState,
    state_path: &Path,
) -> Result<Outcome, CopyError> {
    if o.against.is_some() {
        return Err(CopyError::Unsafe("--against is for verify only"));
    }
    let mut prev_head: Option<String> = None;
    for _attempt in 0..cfg.push_retries {
        let (head, tree, repo) = load_repo(cfg, o, git)?;
        if prev_head.as_deref() == Some(head.as_str()) {
            // the remote did not move, so the push was refused for another reason
            return Err(CopyError::PushFailed);
        }
        let rendered = render_paths(chain, &f_header_of(&repo));
        let plan = decide(&rendered, &repo, &tree, state);
        let mut counts = BTreeMap::new();
        tally(&mut counts, &plan.judged);
        chain_counts(chain, &repo, &mut counts);
        counts.insert("hand_edits".into(), plan.hand_edits.len() as u64);
        let stop = cfg.on_hand_edit == OnHandEdit::Stop && !plan.hand_edits.is_empty();
        let writes: &[(String, String)] = if stop { &[] } else { &plan.writes };
        counts.insert("written".into(), writes.len() as u64);
        counts.insert("created".into(), if stop { 0 } else { plan.created });
        let status = if plan.hand_edits.is_empty() {
            Status::Ok
        } else {
            Status::HandEdit
        };
        let mut outcome = Outcome {
            status,
            mode: Mode::Write,
            marker: chain.marker.clone(),
            counts,
            pushed: false,
            report: report_text(o, Mode::Write, &chain.marker, &plan),
        };
        for (p, t) in writes {
            write_owned(&cfg.repo_dir, p, t)?;
        }
        let mut pushed_head = head.clone();
        if !writes.is_empty() {
            let paths: Vec<String> = writes.iter().map(|(p, _)| p.clone()).collect();
            git.add(&paths)?;
            if git.staged()? > 0 {
                let body = vec![
                    format!("written {}, created {}", writes.len(), plan.created),
                    format!("hand edits left alone {}", plan.hand_edits.len()),
                    format!("decisions {}", chain.f.len()),
                ];
                git.commit(&commit_message(&chain.marker, writes.len(), &body))?;
                if !git.push(&cfg.branch)? {
                    prev_head = Some(head);
                    continue;
                }
                outcome.pushed = true;
                pushed_head = git.rev_parse("HEAD")?;
            }
        }
        let after = git.tree(&pushed_head)?;
        let before = std::mem::take(&mut state.blobs);
        state.blobs = owned_blobs(&after);
        // a path left alone keeps its old baseline, so it stays "edited"
        for p in &plan.hand_edits {
            match before.get(p) {
                Some(b) => state.blobs.insert(p.clone(), b.clone()),
                None => state.blobs.remove(p),
            };
        }
        state.marker = chain.marker.clone();
        state
            .save(state_path)
            .map_err(|_| CopyError::Io("state file"))?;
        return Ok(outcome);
    }
    Err(CopyError::PushFailed)
}

/// Post a counts-only comment on the standing Sea ticket through the second
/// door. Best effort: the caller ignores a failure.
pub fn notify(door: &mut dyn Door, ticket: &str, text: &str) -> Result<(), CopyError> {
    let mut c = Client {
        door,
        session: None,
    };
    let b = c.call("brief", json!({}))?;
    c.session = b["session"].as_str().map(str::to_string);
    let key = format!(
        "nc-{}",
        &sha_hex(format!("{ticket}{text}").as_bytes())[..16]
    );
    c.call(
        "comment",
        json!({"id": ticket, "body": text, "idempotency_key": key}),
    )
    .map(|_| ())
}

/// The failure comment: a class word and counts, nothing else.
pub fn failure_text(status: &str, error: Option<&str>, counts: &BTreeMap<String, u64>) -> String {
    let mut s = format!("nightly copy: {status}");
    if let Some(e) = error {
        s.push_str(&format!(" ({e})"));
    }
    for (k, v) in counts {
        s.push_str(&format!(", {k} {v}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_owned_paths_pass() {
        for ok in [
            "RULES.md",
            "docs/decisions.md",
            "docs/source/2026-01-03-garden-1.md",
            "docs/source/-rf.md",
            "docs/components/irrigation.md",
        ] {
            assert!(safe_owned(ok), "{ok}");
        }
        for bad in [
            "../RULES.md",
            "/etc/passwd",
            "docs/source/../../x",
            "docs/source/.git/config",
            "docs/source/.GITHUB",
            "docs/design/other.md",
            "docs/source/a\nb.md",
            "docs/source/a\\b.md",
            "docs//source/a.md",
            "",
        ] {
            assert!(!safe_owned(bad), "{bad:?}");
        }
    }

    #[test]
    fn writes_refuse_symlinks_and_stay_inside() {
        let dir = std::env::temp_dir().join(format!("fcopy-wr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("root");
        let outside = dir.join("outside");
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        write_owned(&root, "docs/log/2026-01-01.md", "a\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("docs/log/2026-01-01.md")).unwrap(),
            "a\n"
        );
        // a directory that is a link
        std::os::unix::fs::symlink(&outside, root.join("docs/components")).unwrap();
        assert!(matches!(
            write_owned(&root, "docs/components/x.md", "b"),
            Err(CopyError::Unsafe(_))
        ));
        // a file that is a link
        std::os::unix::fs::symlink(outside.join("target"), root.join("docs/log/link.md")).unwrap();
        assert!(matches!(
            write_owned(&root, "docs/log/link.md", "b"),
            Err(CopyError::Unsafe(_))
        ));
        assert!(matches!(
            write_owned(&root, "../escape.md", "b"),
            Err(CopyError::Unsafe(_))
        ));
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn symlinks_on_owned_paths_stop_the_run() {
        let mut t = BTreeMap::new();
        let e = |m: &str| Entry {
            mode: m.into(),
            sha: "a".repeat(40),
        };
        t.insert("docs/design/x.md".into(), e("100644"));
        assert!(check_tree_safety(&t).is_ok());
        t.insert("docs/components".into(), e("120000"));
        assert!(check_tree_safety(&t).is_err());
        let mut t = BTreeMap::new();
        t.insert("docs/source/a.md".into(), e("120000"));
        assert!(check_tree_safety(&t).is_err());
        let mut t = BTreeMap::new();
        t.insert("docs/log/sub".into(), e("160000"));
        assert!(check_tree_safety(&t).is_err());
        // a link elsewhere is not our business
        let mut t = BTreeMap::new();
        t.insert("README.md".into(), e("120000"));
        assert!(check_tree_safety(&t).is_ok());
    }

    #[test]
    fn decide_never_overwrites_a_hand_edit() {
        let sha = |c: char| c.to_string().repeat(40);
        let log = "docs/log/2026-01-05.md";
        let comp = "docs/components/irrigation.md";
        let rendered: BTreeMap<String, String> = [
            (log.to_string(), "# Log\nchain\n".to_string()),
            (comp.to_string(), "# Comp\nnew\n".to_string()),
            ("docs/source/new.md".to_string(), "words\n".to_string()),
        ]
        .into();
        let repo: BTreeMap<String, String> = [
            (log.to_string(), "# Log\nhand edit\n".to_string()),
            (comp.to_string(), "# Comp\nold\n".to_string()),
            ("docs/source/orphan.md".to_string(), "x\n".to_string()),
        ]
        .into();
        let tree: BTreeMap<String, Entry> = [
            (
                log.to_string(),
                Entry {
                    mode: "100644".into(),
                    sha: sha('b'),
                },
            ),
            (
                comp.to_string(),
                Entry {
                    mode: "100644".into(),
                    sha: sha('c'),
                },
            ),
        ]
        .into();
        let mut state = CopyState::default();
        state.blobs.insert(log.into(), sha('a')); // moved since: hand edit
        state.blobs.insert(comp.into(), sha('c')); // unchanged: ours to write
        let p = decide(&rendered, &repo, &tree, &state);
        let w: Vec<&str> = p.writes.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(w, vec![comp, "docs/source/new.md"]);
        assert_eq!(
            p.hand_edits,
            vec![log.to_string(), "docs/source/orphan.md".to_string()]
        );
        assert_eq!(p.created, 1);
    }

    #[test]
    fn exit_codes_are_distinct() {
        let all = [
            exit::OK,
            exit::FAILED,
            exit::USAGE,
            exit::CONTENT_DIFF,
            exit::HAND_EDIT,
            exit::PUSH_FAILED,
            exit::BUSY,
        ];
        let set: BTreeSet<u8> = all.into_iter().collect();
        assert_eq!(set.len(), all.len());
        assert_eq!(CopyError::Busy.exit_code(), 75);
    }

    #[test]
    fn offsets_and_one_line() {
        assert_eq!(offset_minutes(&Zone::default()), -420);
        assert_eq!(one_line("a\nb\t c", 10), "a b c");
        assert_eq!(agent_word("a b;c"), "abc");
        assert_eq!(agent_word(""), "agent");
    }
}

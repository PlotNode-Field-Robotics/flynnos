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
use flynnos_mirror::parse::{parse_d_file, parse_f_file, parse_instructions};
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
    /// An owned file was left out because a record behind it is not live.
    pub const NOT_LIVE: u8 = 6;
    /// A record read came back short, masked, refused or out of step.
    pub const READ_FAILED: u8 = 7;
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
    /// A read of one record class failed or came back short (the class and
    /// a fixed reason word, never text).
    Read {
        kind: &'static str,
        why: &'static str,
    },
    /// The chain moved while it was being read.
    Snapshot,
    /// A write would drop a decision or an instruction section the repo has.
    Shrink,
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
            CopyError::Read { .. } => "read",
            CopyError::Snapshot => "snapshot",
            CopyError::Shrink => "shrink",
            CopyError::PushFailed => "push_failed",
        }
    }

    pub fn exit_code(&self) -> u8 {
        match self {
            CopyError::Busy => exit::BUSY,
            CopyError::PushFailed => exit::PUSH_FAILED,
            CopyError::Read { .. } | CopyError::Snapshot => exit::READ_FAILED,
            _ => exit::FAILED,
        }
    }

    /// The class, with the record class and reason for a failed read:
    /// `read:decision:short`. For `last.json` and the failure comment.
    pub fn label(&self) -> String {
        match self {
            CopyError::Read { kind, why } => format!("read:{kind}:{why}"),
            e => e.class().to_string(),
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
            CopyError::Read { kind, why } => write!(f, "reading {kind} records failed: {why}"),
            CopyError::Snapshot => write!(f, "the chain moved while it was being read"),
            CopyError::Shrink => write!(f, "a write would remove a decision or a section"),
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
        kind: &'static str,
        fields: &[&str],
        filter: Option<Value>,
    ) -> Result<Vec<Map<String, Value>>, CopyError> {
        let rd = |why| CopyError::Read { kind, why };
        let mut rows = Vec::new();
        let mut cursor: Option<String> = None;
        let mut total: Option<u64> = None;
        loop {
            let mut q = json!({"kinds": [kind], "state": "any", "fields": fields, "limit": 200});
            if let Some(f) = &filter {
                q["filter"] = f.clone();
            }
            if let Some(c) = &cursor {
                q["cursor"] = json!(c);
            }
            let r = self
                .call("find", json!({"queries": [q], "max_bytes": 200_000}))
                .map_err(|e| match e {
                    CopyError::Tool { .. } => rd("refused"),
                    e => e,
                })?;
            if r["results"].as_array().map(Vec::len) != Some(1) {
                return Err(rd("results"));
            }
            if r["skipped_queries"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
            {
                return Err(rd("skipped"));
            }
            if r.get("failed").is_some_and(|f| !f.is_null()) {
                return Err(rd("failed"));
            }
            let one = &r["results"][0];
            if one.get("error").is_some() {
                return Err(rd("refused"));
            }
            let t = one["counts"]["total"].as_u64().ok_or_else(|| rd("count"))?;
            if *total.get_or_insert(t) != t {
                return Err(rd("moved"));
            }
            for row in one["rows"].as_array().cloned().unwrap_or_default() {
                if has_mask(&row) {
                    return Err(rd("masked"));
                }
                if let Value::Object(m) = row {
                    rows.push(m);
                }
            }
            match one["next_cursor"].as_str() {
                Some(n) => cursor = Some(n.to_string()),
                None => {
                    if one["truncated"] == json!(true) {
                        return Err(rd("truncated"));
                    }
                    break;
                }
            }
        }
        if Some(rows.len() as u64) != total {
            return Err(rd("short"));
        }
        Ok(rows)
    }
}

/// The text a masked (sensitive) field shows. A row holding it was not read
/// in full, so the run fails rather than render it.
const MASK: &str = "\u{2022}\u{2022}\u{2022}";

/// Does any string in `v` equal the mask?
pub fn has_mask(v: &Value) -> bool {
    match v {
        Value::String(s) => s == MASK,
        Value::Array(a) => a.iter().any(has_mask),
        Value::Object(m) => m.values().any(has_mask),
        _ => false,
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
    /// Words articles the importer did not make (left out, counted).
    pub words_skipped: u64,
    /// Owned paths left out of this run because a record behind them is
    /// not live; the repo's own text of them is not compared or touched.
    pub skipped: BTreeSet<String>,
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

/// Is an instruction record's text the owner's, in force? `live`, or
/// `confirmed` for a section that goes live on confirm (the default).
pub fn is_live(state: Option<&str>, goes_live: Option<&str>) -> bool {
    match state {
        Some("live") => true,
        Some("confirmed") => goes_live.is_none_or(|g| g == "on_confirm"),
        _ => false,
    }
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
            .ok_or(CopyError::Read {
                kind: "legacy_decision",
                why: "id",
            })?;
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
            .ok_or(CopyError::Read {
                kind: "decision",
                why: "id",
            })?;
        ch.f.push(f_from_fields(n, &r));
    }
    let write_mode = cfg.mode == Mode::Write;
    let mut not_live: BTreeSet<InstrFile> = BTreeSet::new();
    for r in c.rows(
        "instruction",
        &["file", "code", "md", "file_pos", "state", "goes_live"],
        None,
    )? {
        let state = s_of(&r, "state");
        let Some(file) = s_of(&r, "file").and_then(|f| InstrFile::from_name(&f)) else {
            return Err(CopyError::Read {
                kind: "instruction",
                why: "file",
            });
        };
        if write_mode {
            // only text the owner has made live may reach a rules file
            if !is_live(state.as_deref(), s_of(&r, "goes_live").as_deref()) {
                not_live.insert(file);
                continue;
            }
        } else if state.as_deref() == Some("retired") {
            continue;
        }
        ch.instr
            .entry(file)
            .or_default()
            .push(instr_from_fields(file, &r));
    }
    for f in not_live {
        // the whole file stays as it is in the repo
        ch.instr.remove(&f);
        ch.skipped.insert(f.name().to_string());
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
            if ch.d_preamble.replace(body).is_some() {
                return Err(CopyError::Read {
                    kind: "article",
                    why: "duplicate import key",
                });
            }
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
            if ch.texts.insert(path.to_string(), body).is_some() {
                return Err(CopyError::Read {
                    kind: "article",
                    why: "duplicate import key",
                });
            }
        } else {
            ch.unmapped += 1;
        }
    }

    // owner words: the parts of each file, joined. Only articles the
    // importer made (an import key naming the file, a hash and a length)
    // count as his words; any other words article is skipped and counted.
    let words_err = |why| CopyError::Read { kind: "words", why };
    for r in c.rows(
        "article",
        &["file", "import_key", "import_hash", "import_len", "label"],
        Some(json!({"type": "words"})),
    )? {
        let (Some(id), Some(file)) = (s_of(&r, "id"), s_of(&r, "file")) else {
            return Err(words_err("id"));
        };
        let path = format!("docs/source/{file}");
        if !safe_owned(&path) || classify(&path) != Some(OwnedKind::Words) {
            return Err(CopyError::Unsafe(
                "a words file name that is not a plain name",
            ));
        }
        let label_ok = matches!(
            s_of(&r, "label").as_deref(),
            None | Some("relayed" | "owner" | "owner_confirmed")
        );
        let (Some(len), Some(hash)) = (
            r.get("import_len").and_then(Value::as_u64),
            s_of(&r, "import_hash"),
        ) else {
            ch.words_skipped += 1;
            continue;
        };
        if s_of(&r, "import_key") != Some(format!("ea:{path}")) || !label_ok {
            ch.words_skipped += 1;
            continue;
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
        // parts 1..=n, each once: a gap or a repeat is not his file
        if parts
            .iter()
            .enumerate()
            .any(|(i, (n, _))| *n as usize != i + 1)
        {
            return Err(words_err("parts"));
        }
        let mut bytes = Vec::new();
        for (_, hex) in &parts {
            bytes.extend(c.door.read_blob(hex)?);
        }
        if bytes.len() as u64 != len || sha_hex(&bytes) != hash {
            return Err(words_err("integrity"));
        }
        let text = String::from_utf8(bytes).map_err(|_| words_err("integrity"))?;
        if ch.texts.insert(path, text).is_some() {
            return Err(words_err("duplicate"));
        }
    }

    // after the switch: new questions and the log sections
    if !cfg.switch_marker.is_empty() {
        for r in c.rows(
            "question",
            &[
                "subject",
                "body",
                "status",
                "answer",
                "origin_note",
                "import_key",
            ],
            None,
        )? {
            let status = s_of(&r, "status").unwrap_or_default();
            let imported = s_of(&r, "import_key").is_some()
                || s_of(&r, "origin_note").is_some_and(|n| n.starts_with("import "));
            if imported || status == "dropped" {
                continue;
            }
            ch.questions.push(QuestionRecord {
                id: s_of(&r, "id").ok_or(CopyError::Read {
                    kind: "question",
                    why: "id",
                })?,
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
    // one snapshot (spec 9.6): the chain must not have moved while we read
    let again = c.call("brief", json!({}))?;
    if again["marker"].as_str().unwrap_or(NO_MARKER) != ch.marker {
        return Err(CopyError::Snapshot);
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
                if unedited || (judged.ok && judged.c1_ok) {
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
    /// A file was left out because a record behind it is not live.
    NotLive,
}

impl Status {
    pub fn exit_code(self) -> u8 {
        match self {
            Status::Ok => exit::OK,
            Status::ContentDiff => exit::CONTENT_DIFF,
            Status::HandEdit => exit::HAND_EDIT,
            Status::NotLive => exit::NOT_LIVE,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::ContentDiff => "content_diff",
            Status::HandEdit => "hand_edit",
            Status::NotLive => "not_live",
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
    /// Tests only: allow a remote that is not the GitHub repo (and the file
    /// transport for it). Write mode otherwise refuses any other remote.
    pub allow_local_remote: bool,
    /// Tests only: allow a case-insensitive filesystem.
    pub allow_case_insensitive: bool,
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
    counts.insert("words_skipped".into(), ch.words_skipped);
    counts.insert("not_live_files".into(), ch.skipped.len() as u64);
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
    if !o.allow_case_insensitive {
        let parent = cfg.repo_dir.parent().ok_or(CopyError::Io("repo dir"))?;
        std::fs::create_dir_all(parent).map_err(|_| CopyError::Io("repo dir"))?;
        if case_insensitive(parent)? {
            return Err(CopyError::Unsafe("a case-insensitive filesystem"));
        }
    }
    if cfg.mode == Mode::Write && !o.allow_local_remote && !remote_ok(&cfg.remote) {
        return Err(CopyError::Unsafe(
            "write mode pushes only to the everything-app repo on GitHub",
        ));
    }
    let state_path = cfg.state_dir.join("copy-state.json");
    let mut state = CopyState::load(&state_path).map_err(|_| CopyError::Io("state file"))?;
    let chain = read_chain(door, cfg, &o.zone)?;
    match cfg.mode {
        Mode::Verify => verify(cfg, o, git, &chain, &mut state, &state_path),
        Mode::Write => write(cfg, o, git, &chain, &mut state, &state_path),
    }
}

/// The only remote write mode pushes to: the private repo over ssh.
pub fn remote_ok(r: &str) -> bool {
    r.strip_prefix("git@github.com:")
        .and_then(|x| x.strip_suffix("/everything-app.git"))
        .is_some_and(|owner| {
            (1..=39).contains(&owner.len())
                && !owner.starts_with('-')
                && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// Does the filesystem under `dir` treat `A` and `a` as one name? Two
/// names that differ only in case would then be one file, which a path
/// check on the chain's names cannot see.
pub fn case_insensitive(dir: &Path) -> Result<bool, CopyError> {
    let probe = dir.join(format!(".CaseProbe-{}", std::process::id()));
    let lower = dir.join(format!(".caseprobe-{}", std::process::id()));
    std::fs::write(&probe, b"").map_err(|_| CopyError::Io("case probe"))?;
    let same = lower.exists();
    let _ = std::fs::remove_file(&probe);
    Ok(same)
}

/// Write a file only its owner can read (the report holds repo text).
pub fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(text.as_bytes())
}

/// No decision id and no instruction section the repo file has may be gone
/// from what is about to replace it.
pub fn check_no_shrink(path: &str, rendered: &str, repo: &str) -> Result<(), CopyError> {
    let ids = |text: &str| -> Option<BTreeSet<String>> {
        match classify(path)? {
            OwnedKind::LegacyDecisions => Some(
                parse_d_file(text)
                    .ok()?
                    .decisions
                    .iter()
                    .map(|d| format!("D-{}", d.n))
                    .collect(),
            ),
            OwnedKind::FlynnDecisions => Some(
                parse_f_file(text)
                    .ok()?
                    .decisions
                    .iter()
                    .map(|d| format!("F-{}", d.n))
                    .collect(),
            ),
            OwnedKind::Instruction(f) => Some(
                parse_instructions(f, text)
                    .iter()
                    .map(|i| i.code.clone())
                    .collect(),
            ),
            _ => None,
        }
    };
    let Some(had) = ids(repo) else {
        return Ok(()); // not a kind of file with ids, or the repo copy does not parse
    };
    match ids(rendered) {
        Some(now) if had.is_subset(&now) => Ok(()),
        _ => Err(CopyError::Shrink),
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
        let (head, tree, mut repo) = load_repo(cfg, o, git)?;
        // files left out because a record behind them is not live
        repo.retain(|p, _| !chain.skipped.contains(p));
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
        let status = if !plan.hand_edits.is_empty() {
            Status::HandEdit
        } else if !chain.skipped.is_empty() {
            Status::NotLive
        } else {
            Status::Ok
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
            if let Some(old) = repo.get(p) {
                check_no_shrink(p, t, old)?;
            }
        }
        let mut pushed_head = head.clone();
        if !writes.is_empty() {
            // Stage the exact bytes straight into the object store and the
            // index: no working-tree file, so no attribute filter (eol,
            // encoding) and no symlink can change them.
            let mut want: Vec<(String, String, String)> = Vec::new();
            for (p, t) in writes {
                let local = crate::util::git_blob_id(t.as_bytes());
                let sha = git.hash_object(t.as_bytes())?;
                if sha != local {
                    return Err(CopyError::Git(GitError::Shape("blob id differs")));
                }
                let mode = match tree.get(p) {
                    Some(e) if e.mode == "100755" => "100755",
                    _ => "100644",
                };
                git.update_index(mode, &sha, p)?;
                want.push((p.clone(), sha, mode.to_string()));
            }
            if git.staged()? > 0 {
                let body = vec![
                    format!("written {}, created {}", writes.len(), plan.created),
                    format!("hand edits left alone {}", plan.hand_edits.len()),
                    format!("decisions {}", chain.f.len()),
                ];
                let new_head = git.commit(&commit_message(&chain.marker, writes.len(), &body))?;
                // what was committed is what we computed, before it leaves
                let committed = git.tree(&new_head)?;
                for (p, sha, mode) in &want {
                    let ok = committed
                        .get(p)
                        .is_some_and(|e| &e.sha == sha && &e.mode == mode);
                    if !ok {
                        return Err(CopyError::Git(GitError::Shape("committed blob differs")));
                    }
                }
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
        for p in plan.hand_edits.iter().chain(chain.skipped.iter()) {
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

/// The idempotency key of a failure comment: it carries the time, so the
/// same failure on two nights posts twice.
pub fn notify_key(ticket: &str, text: &str, now: u64) -> String {
    format!(
        "nc-{}",
        &sha_hex(format!("{ticket}|{text}|{now}").as_bytes())[..16]
    )
}

/// Post a counts-only comment on the standing Sea ticket through the second
/// door. Best effort: the caller ignores a failure.
pub fn notify(door: &mut dyn Door, ticket: &str, text: &str, now: u64) -> Result<(), CopyError> {
    let mut c = Client {
        door,
        session: None,
    };
    let b = c.call("brief", json!({}))?;
    c.session = b["session"].as_str().map(str::to_string);
    let key = notify_key(ticket, text, now);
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
    fn only_live_text_is_the_owners() {
        assert!(is_live(Some("live"), None));
        assert!(is_live(Some("confirmed"), None));
        assert!(is_live(Some("confirmed"), Some("on_confirm")));
        assert!(!is_live(Some("confirmed"), Some("on_switch")));
        assert!(!is_live(Some("proposed"), None));
        assert!(!is_live(None, None));
        assert!(!is_live(Some("retired"), None));
    }

    #[test]
    fn the_mask_is_found_anywhere_in_a_row() {
        let m = "\u{2022}\u{2022}\u{2022}";
        assert!(has_mask(&json!({"a": [1, {"b": m}]})));
        assert!(!has_mask(&json!({"a": "x", "b": [m.to_string() + "x"]})));
    }

    #[test]
    fn the_only_remote_write_mode_pushes_to() {
        assert!(remote_ok(
            "git@github.com:PlotNode-Field-Robotics/everything-app.git"
        ));
        for bad in [
            "github-everything-app:PlotNode-Field-Robotics/everything-app.git",
            "git@github.com:o/other.git",
            "git@evil.example:o/everything-app.git",
            "git@github.com:-o/everything-app.git",
            "git@github.com:a/b/everything-app.git",
            "/tmp/x/everything-app.git",
            "ext::sh/everything-app.git",
        ] {
            assert!(!remote_ok(bad), "{bad}");
        }
    }

    #[test]
    fn a_write_may_not_drop_a_decision_the_repo_has() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../flynnos-mirror/tests/fixtures/repo/docs/decisions.md");
        let full = std::fs::read_to_string(p).unwrap();
        assert!(check_no_shrink("docs/decisions.md", &full, &full).is_ok());
        let cut = full.rfind("\n## D-").unwrap() + 1;
        let short = &full[..cut];
        assert!(matches!(
            check_no_shrink("docs/decisions.md", short, &full),
            Err(CopyError::Shrink)
        ));
        // adding is fine; a file with no ids is not checked
        assert!(check_no_shrink("docs/decisions.md", &full, short).is_ok());
        assert!(check_no_shrink("docs/log/2026-01-01.md", "", "x").is_ok());
        // an instruction section may not go either
        let rules = "# Rules\n\n## R1. a\n\nx\n\n## R2. b\n\ny\n";
        assert!(check_no_shrink("RULES.md", "# Rules\n\n## R1. a\n\nx\n", rules).is_err());
        assert!(check_no_shrink("RULES.md", rules, rules).is_ok());
    }

    #[test]
    fn failure_comments_repeat_on_a_new_night() {
        let a = notify_key("FT-9", "nightly copy: failed", 1000);
        assert_eq!(a, notify_key("FT-9", "nightly copy: failed", 1000));
        assert_ne!(a, notify_key("FT-9", "nightly copy: failed", 1000 + 86_400));
    }

    #[test]
    fn the_report_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("fcopy-priv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("r.md");
        write_private(&f, "x").unwrap();
        let mode = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // the filesystem probe runs
        assert!(case_insensitive(&dir).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_failures_name_the_record_class_not_its_text() {
        let e = CopyError::Read {
            kind: "decision",
            why: "short",
        };
        assert_eq!(e.label(), "read:decision:short");
        assert_eq!(e.exit_code(), exit::READ_FAILED);
        assert_eq!(CopyError::Snapshot.exit_code(), exit::READ_FAILED);
        assert_eq!(Status::NotLive.exit_code(), exit::NOT_LIVE);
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

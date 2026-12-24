//! Procedures on the MCP surface (Stage 4, FT-169 and FT-172): the fallback
//! read every client has, with no skills extension needed.
//!
//! - `get @skill/<name>`: the live procedure the owner confirmed, its
//!   `SKILL.md` text (read from the blob store and checked against its
//!   sha256 and the Agent Skills front matter), its files (each a
//!   `flynn://blob/...` link for `resources/read`) and its digest;
//! - `get @skill/<name>@sha256:<hex>`: that version, for a pinned worker,
//!   live or retired, as long as the owner confirmed it;
//! - `get @skill`: the names, versions and digests served now.
//!
//! With the skills extension (SEP-2640, FT-171) the same versions are served
//! natively: `skills/list` (one menu for every key, F-074), `skills/get` and
//! `resources/read` of `skill://<name>/<path>` ([`Core::skills_list`]).
//!
//! A load is recorded: the result names the record (`record.id`), so the
//! session's read log keeps which version (and so which digest) it loaded,
//! and the log feed gets one `procedure loaded` line (name, digest, agent).
//!
//! The pure checks (what may be served, the front matter) are
//! `flynnos_records::procedure`; this module only reads the bytes.
//! `plan` also checks a `propose` op's `SKILL.md` here ([`Core::check_proposals`])
//! before the kernel plans it, as only the server can read the blob.

use crate::blobs::{ReadErr, blob_uri};
use crate::core::{Core, Ident, id_str, vtok};
use crate::validate::ArgError;
use flynnos_items::model::View;
use flynnos_records::kinds::PROCEDURE;
use flynnos_records::procedure::{self, SKILL_FILE};
use flynnos_sextant::retract;
use flynnos_sextant::{RState, Retraction};
use serde_json::{Value, json};
use std::sync::Arc;

/// The registry's name in `get`.
pub const REGISTRY: &str = "@skill";

/// The skills extension's URIs (FT-171): `skill://<name>/<path>`, the
/// current version's file at that path.
pub const SKILL_SCHEME: &str = "skill://";

/// `SKILL.md`, for matching in patterns.
pub const SKILL_FILE_NAME: &str = "SKILL.md";

/// The most skills one `skills/list` names (the format's advice: under 100
/// per server).
pub const MAX_LISTED: usize = 99;

/// A file's URI in the skills extension.
pub fn skill_uri(name: &str, path: &str) -> String {
    format!("{SKILL_SCHEME}{name}/{path}")
}

/// `skill://<name>/<path>` split, or `None` when it is not one.
pub fn parse_skill_uri(uri: &str) -> Option<(&str, &str)> {
    let (name, path) = uri.strip_prefix(SKILL_SCHEME)?.split_once('/')?;
    (procedure::name_ok(name).is_ok() && procedure::path_ok(path).is_ok()).then_some((name, path))
}

/// One skill as the skills extension serves it: the current version,
/// every check passed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillEntry {
    pub name: String,
    pub description: String,
    pub version: i64,
    pub digest: String,
    /// The `PRC-n` that holds it.
    pub record: String,
    /// The catalogues it is listed in (none: a runbook).
    pub catalogues: Vec<&'static str>,
    pub files: Vec<procedure::ManifestFile>,
}

/// Why a skill or skill file is not served.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillMiss {
    /// No current version passes its checks (the text says why).
    NotServed(String),
    /// The connection may not read.
    NotPermitted,
}

fn why(e: &ReadErr) -> String {
    match e {
        ReadErr::NotFound => "the blob is not recorded in this ledger".into(),
        ReadErr::NotPermitted => "this connection may not read files".into(),
        ReadErr::TooLarge(n) => format!("the file is {n} bytes, over the read limit"),
        ReadErr::Unavailable(m) => m.clone(),
    }
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// The text of one blob, checked against its hash and read as UTF-8.
    fn blob_text(&self, hex: &str, who: &Ident) -> Result<String, String> {
        let bytes = self.blob_bytes(hex, who, procedure::MAX_SKILL_MD)?;
        String::from_utf8(bytes).map_err(|_| format!("{SKILL_FILE} is not UTF-8 text"))
    }

    /// A blob's bytes, refused before any byte is read when the size the
    /// ledger recorded is over `cap`.
    fn blob_bytes(&self, hex: &str, who: &Ident, cap: u64) -> Result<Vec<u8>, String> {
        let size = self.store.read(|v, _| v.blobs.get(hex).map(|b| b.size));
        if let Some(n) = size
            && n > cap
        {
            return Err(format!("it is {n} bytes; at most {cap} is read"));
        }
        let (_, bytes) = self.read_blob(&blob_uri(hex), who).map_err(|e| why(&e))?;
        Ok(bytes)
    }

    /// Every file of a version other than `SKILL.md` is UTF-8 text of at
    /// most 1 MiB with no hidden characters (checked again on every serve:
    /// the plan check is not the only door a record comes through). A
    /// version that passed is remembered by its digest.
    fn other_files_ok(
        &self,
        digest: &str,
        files: &[procedure::ManifestFile],
        who: &Ident,
    ) -> Result<(), String> {
        // before the remembered pass: a file can be forgotten after it
        for f in files.iter().filter(|f| f.path != SKILL_FILE) {
            if let Some(note) = self.forgotten_note(&f.sha256) {
                return Err(format!("{}: {note}", f.path));
            }
        }
        let key = format!("files:{digest}");
        if passed(&key) {
            return Ok(());
        }
        for f in files.iter().filter(|f| f.path != SKILL_FILE) {
            let bytes = self
                .blob_bytes(&f.sha256, who, procedure::MAX_TEXT_FILE)
                .map_err(|m| format!("{}: {m}", f.path))?;
            procedure::check_file(&f.path, &bytes)?;
        }
        pass(key);
        Ok(())
    }

    /// `get @skill`, `@skill/<name>` and `@skill/<name>@sha256:<hex>`, or
    /// `None` for an id that is not one of those.
    pub(crate) fn skill_registry(&self, id: &str, who: &Ident, max_bytes: usize) -> Option<Value> {
        if id == REGISTRY {
            let list = self.store.read(|v, _| {
                let mut names: Vec<&str> = v
                    .items
                    .values()
                    .filter(|it| it.kind == PROCEDURE && !it.voided)
                    .filter_map(|it| it.fields.get("name").and_then(Value::as_str))
                    .collect();
                names.sort_unstable();
                names.dedup();
                names
                    .into_iter()
                    .filter_map(|n| procedure::current(v, n))
                    .map(|s| {
                        // how often this digest was loaded (FT-177): distinct
                        // agent and connection pairs, first and last
                        let loads = self.procedure_loads.of_digest(&s.digest).map_or(
                            json!({"loads": 0}),
                            |x| {
                                json!({"loads": x.loads, "agents": x.agents.len(),
                                "first": x.first_ms, "last": x.last_ms})
                            },
                        );
                        json!({"name": s.name, "version": s.version, "digest": s.digest,
                            "get": format!("{REGISTRY}/{}", s.name), "loads": loads})
                    })
                    .collect::<Vec<_>>()
            });
            return Some(json!({"id": id, "kind": "registry", "fields": {"procedures": list}}));
        }
        let (name, pin) = procedure::parse_ref(id)?;
        // under one read: what may be served, as owned values
        let found = self.store.read(|v, _| {
            procedure::lookup(v, name, pin).map(|s| {
                let record = json!({"id": id_str(self, v, s.id), "v": vtok(s.item_version)});
                (s, record)
            })
        });
        let (s, record) = match found {
            Ok(x) => x,
            Err(miss) => {
                return Some(json!({"id": id, "kind": "registry", "fields": {
                    "served": false, "name": name, "reason": miss.as_str(),
                    "next": "get {\"ids\":[\"@skill\"]} lists the procedures there are"}}));
            }
        };
        let refuse = |reason: String| {
            json!({"id": id, "kind": "registry", "fields": {
                "served": false, "name": s.name, "digest": s.digest,
                "record": record, "reason": reason}})
        };
        let skill = s.skill_file().clone();
        let text = match self.blob_text(&skill.sha256, who) {
            Ok(t) => t,
            Err(m) => return Some(refuse(format!("{SKILL_FILE}: {m}"))),
        };
        let front = match procedure::check_skill_md(&text, &s.name) {
            Ok(f) => f,
            Err(m) => return Some(refuse(format!("{SKILL_FILE}: {m}"))),
        };
        if let Err(m) = self.other_files_ok(&s.digest, &s.files, who) {
            return Some(refuse(m));
        }
        let files: Vec<Value> = s
            .files
            .iter()
            .map(|f| json!({"path": f.path, "sha256": f.sha256, "size": f.size, "uri": blob_uri(&f.sha256)}))
            .collect();
        let mut fields = json!({
            "served": true,
            "name": s.name,
            "description": front.description,
            "version": s.version,
            "state": s.state,
            "current": s.current,
            "digest": s.digest,
            "pin": format!("{REGISTRY}/{}@{}", s.name, s.digest),
            "record": record,
            "confirmed_by": s.confirmed_by,
            "focus_on": s.focus_on,
            "catalogues": procedure::catalogues(&front),
            "files": files,
        });
        // the text gets what is left of the budget
        let room = max_bytes
            .saturating_sub(crate::core::size_of(&fields) + 300)
            .max(1024);
        if text.len() > room {
            let mut cut = room;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            fields["skill_md"] = json!(&text[..cut]);
            fields["text_truncated"] = json!(true);
            fields["text_more"] = json!(format!(
                "resources/read {} has the whole file, or raise max_bytes",
                blob_uri(&skill.sha256)
            ));
        } else {
            fields["skill_md"] = json!(text);
        }
        let rid = record["id"].as_str().unwrap_or("").to_owned();
        self.note_load(&s.name, &rid, &s.digest, who);
        Some(json!({"id": id, "kind": "registry", "fields": fields}))
    }

    /// One `procedure loaded` line on the log feed (name, digest, agent and
    /// connection) and the load in the persistent record (FT-177). The
    /// session's read log also keeps the record and version.
    fn note_load(&self, name: &str, id: &str, digest: &str, who: &Ident) {
        let (agent, session) = who
            .actor
            .as_ref()
            .map_or(("-", "-"), |a| (a.agent.as_str(), a.session.as_str()));
        let now = self.store.read(|_, now| now);
        self.procedure_loads
            .loaded(name, id, digest, agent, session, now);
        self.logs.log(
            "mcp",
            iotower::Level::Info,
            "procedure loaded",
            &[
                ("name", name),
                ("digest", digest),
                ("agent", agent),
                ("session", session),
            ],
        );
    }

    /// Every file of every procedure a plan proposes or writes, read from
    /// the blob store and checked: the `SKILL.md` front matter (its name is
    /// the procedure's), and no hidden characters in any text file. It looks
    /// at `propose`, a `create` of a `procedure`, an `update` whose `set` has
    /// `files` or `name` (merged with the record it names), and the template
    /// of a `for_each`. A blob that is not recorded is left to the op itself,
    /// which says so; a value a template fills in later is checked when the
    /// procedure is served.
    pub(crate) fn check_proposals(&self, ops: &Value, who: &Ident) -> Vec<ArgError> {
        let mut found: Vec<Found> = Vec::new();
        for (i, op) in ops.as_array().into_iter().flatten().enumerate() {
            self.skill_mds(op, &format!("/ops/{i}"), &mut found);
        }
        let mut errs = Vec::new();
        if found.len() > MAX_CHECKED {
            errs.push(ArgError {
                argument: "/ops".into(),
                code: "invalid_argument",
                message: format!(
                    "a plan writes at most {MAX_CHECKED} procedure files (each is read and checked); split it"
                ),
            });
            return errs;
        }
        for f in found {
            let skill = f.path == SKILL_FILE;
            let cap = if skill {
                procedure::MAX_SKILL_MD
            } else {
                procedure::MAX_TEXT_FILE
            };
            // a blob that passed this same check is not read again
            let key = if skill {
                format!("skill:{}:{}", f.name.as_deref().unwrap_or("-"), f.hex)
            } else {
                format!("file:{}", f.hex)
            };
            // a forgotten file goes on to the read, which says so
            if self.forgotten_note(&f.hex).is_none() && passed(&key) {
                continue;
            }
            let msg = match self.blob_bytes(&f.hex, who, cap) {
                Err(m) if m == why(&ReadErr::NotFound) => continue,
                Err(m) => format!("{} cannot be read: {m}", f.path),
                Ok(bytes) if skill => {
                    let checked = match std::str::from_utf8(&bytes) {
                        Err(_) => Err(format!("{SKILL_FILE} is not UTF-8 text")),
                        Ok(text) => match &f.name {
                            Some(n) => procedure::check_skill_md(text, n).map(|_| ()),
                            None => procedure::parse_skill_md(text).map(|_| ()),
                        },
                    };
                    match checked {
                        Ok(()) => {
                            pass(key);
                            continue;
                        }
                        Err(m) => format!("{SKILL_FILE}: {m}"),
                    }
                }
                Ok(bytes) => match procedure::check_file(&f.path, &bytes) {
                    Ok(_) => {
                        pass(key);
                        continue;
                    }
                    Err(m) => m,
                },
            };
            errs.push(ArgError {
                argument: f.at,
                code: "invalid_argument",
                message: msg,
            });
        }
        errs
    }

    /// Every file one op writes into a procedure.
    fn skill_mds(&self, op: &Value, at: &str, out: &mut Vec<Found>) {
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        let (name, files, files_at) = match op.get("op").and_then(Value::as_str) {
            Some("propose") => (
                s(op, "name"),
                op.get("files").cloned(),
                format!("{at}/files"),
            ),
            Some("create") if op.get("kind").and_then(Value::as_str) == Some(PROCEDURE) => {
                let f = &op["fields"];
                (
                    s(f, "name"),
                    f.get("files").cloned(),
                    format!("{at}/fields/files"),
                )
            }
            Some("update") => {
                let set = &op["set"];
                if set.get("files").is_none() && set.get("name").is_none() {
                    return;
                }
                // the record it names, for what the set leaves as it is
                let item = op.get("id").and_then(Value::as_str).and_then(|id| {
                    self.store.read(|v, _| {
                        flynnos_items::plan::parse_id(&**self.store.schema(), id)
                            .ok()
                            .and_then(|n| v.items.get(&n))
                            .filter(|it| it.kind == PROCEDURE)
                            .map(|it| {
                                (
                                    it.fields.get("name").cloned(),
                                    it.fields.get("files").cloned(),
                                )
                            })
                    })
                });
                if op.get("id").is_some() && item.is_none() {
                    return; // not a procedure
                }
                let (iname, ifiles) = item.unwrap_or_default();
                let name =
                    s(set, "name").or_else(|| iname.and_then(|n| n.as_str().map(str::to_owned)));
                let files = set.get("files").cloned().or(ifiles);
                (name, files, format!("{at}/set/files"))
            }
            Some("for_each") => {
                if let Some(t) = op.get("template") {
                    self.skill_mds(t, &format!("{at}/template"), out);
                }
                return;
            }
            _ => return,
        };
        let Some(files) = files else { return };
        for (j, f) in files.as_array().into_iter().flatten().enumerate() {
            let Some(path) = f.get("path").and_then(Value::as_str) else {
                continue;
            };
            let Some(sha) = f.get("sha256").and_then(Value::as_str) else {
                continue;
            };
            let hex = sha.strip_prefix("blob:").unwrap_or(sha);
            let hex = hex.strip_prefix("sha256:").unwrap_or(hex);
            if procedure::hex64_ok(hex) {
                out.push(Found {
                    at: format!("{files_at}/{j}/sha256"),
                    name: name.clone(),
                    path: path.to_owned(),
                    hex: hex.to_owned(),
                });
            }
        }
    }
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// The procedure versions a read served to session `handle`, kept for
    /// its retractions (FT-177): every served `@skill/...` row in the result.
    pub(crate) fn note_session_loads(&self, handle: &str, sc: &Value) {
        let mut rows = Vec::new();
        served_rows(sc, &mut rows);
        if rows.is_empty() {
            return;
        }
        let now = self.store.read(|_, now| now);
        for f in rows {
            let g = |k: &str| f.get(k).and_then(Value::as_str).unwrap_or("");
            let id = f["record"]["id"].as_str().unwrap_or("");
            let current = f.get("current").and_then(Value::as_bool) == Some(true);
            self.procedure_loads
                .seen(handle, g("name"), id, g("digest"), current, now);
        }
    }
}

/// The `fields` of every served procedure in a `get` result: only the
/// top-level `items` whose id is `@skill/...` (never a row nested inside
/// some other item's text or fields).
fn served_rows<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
    for it in v
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if it.get("kind").and_then(Value::as_str) == Some("registry")
            && it
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|i| i.starts_with("@skill/"))
            && let Some(f) = it.get("fields")
            && f.get("served") == Some(&Value::Bool(true))
            && f.get("pin").is_some_and(Value::is_string)
            && f.get("digest").is_some_and(Value::is_string)
        {
            out.push(f);
        }
    }
}

/// The checks that passed, by what they covered: `skill:<name>:<hex>`,
/// `file:<hex>` and `files:<digest>`. Content-addressed, so a pass holds for
/// every store; a failure is never kept (the blob may be uploaded later).
fn passes() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static P: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    P.get_or_init(Default::default)
}

/// The most passes kept; past it the set starts again.
const MAX_PASSES: usize = 4096;

fn passed(key: &str) -> bool {
    passes()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(key)
}

fn pass(key: String) {
    let mut p = passes().lock().unwrap_or_else(|p| p.into_inner());
    if p.len() >= MAX_PASSES {
        p.clear();
    }
    p.insert(key);
}

/// The most procedure files one plan may write (each is read and checked).
const MAX_CHECKED: usize = 2 * procedure::MAX_FILES;

/// One file a plan writes into a procedure.
struct Found {
    /// The JSON pointer of its `sha256`.
    at: String,
    /// The procedure's name, when known.
    name: Option<String>,
    path: String,
    hex: String,
}

/// How much file text one `owner show` carries; past it a file is listed
/// as not shown, to be read on its own with `owner show PRC-n <path>`.
pub const SHOW_BUDGET: usize = 1024 * 1024;

/// What the owner reads before he confirms (`sudo flynnosd owner show
/// PRC-n [path]`): every field that the digest covers, the digest worked out
/// again from them, every file read from the store at `blob_dir` and checked
/// against its hash (text in full while the budget lasts; a file that is
/// not UTF-8 text of at most 1 MiB is marked refused, never passed over),
/// the front matter checked against the procedure's name, and every
/// front-matter key, `allowed-tools` flagged. With `path`, that one file's
/// text in full and the others listed, still read and checked, so a hidden
/// character in any of them is flagged (FT-1797). Shown whatever the state,
/// so a proposal can be read.
pub fn show_procedure(
    view: &flynnos_items::model::View,
    schema: &dyn flynnos_items::Schema,
    blob_dir: &std::path::Path,
    id: &str,
    path: Option<&str>,
) -> Result<Value, String> {
    let n = flynnos_items::plan::parse_id(schema, id)?;
    let it = view
        .items
        .get(&n)
        .filter(|it| !it.voided && it.kind == PROCEDURE)
        .ok_or_else(|| format!("{id} is not a procedure"))?;
    let f = &it.fields;
    let m = procedure::manifest_of(f).ok_or("the record's manifest is not well formed")?;
    if let Some(p) = path
        && !m.files.iter().any(|x| x.path == p)
    {
        return Err(format!("{id} has no file {p}"));
    }
    let digest = m.digest();
    let stored = f.get("digest").and_then(Value::as_str).unwrap_or("");
    // SKILL.md first, then the rest in path order
    let mut order: Vec<&procedure::ManifestFile> = m.files.iter().collect();
    order.sort_by_key(|x| (x.path != SKILL_FILE, x.path.clone()));
    let mut left = SHOW_BUDGET;
    let mut front = json!({"ok": false, "error": "SKILL.md was not read"});
    let mut files = Vec::new();
    for x in order {
        let mut row = x.to_json();
        let skill = x.path == SKILL_FILE;
        // SKILL.md is always shown: it is what a reader of the skill sees
        let wanted = skill || path.is_none_or(|p| p == x.path);
        let cap = if skill {
            procedure::MAX_SKILL_MD
        } else {
            procedure::MAX_TEXT_FILE
        };
        // a file that cannot be shown is refused (it would be refused when
        // served too), never labelled and passed over
        if let Some(t) = view.forgotten_at(&x.sha256) {
            row["kind"] = json!("refused");
            row["problem"] = json!(format!(
                "forgotten by Flynn on {} (UTC)",
                flynnos_items::model::utc_date(t)
            ));
        } else if x.size > cap {
            row["kind"] = json!("refused");
            row["problem"] = json!(format!("it is {} bytes; a file is at most {cap}", x.size));
        } else {
            match crate::blobs::read_stored(blob_dir, &x.sha256, cap) {
                Err(e) => {
                    row["kind"] = json!("refused");
                    row["problem"] = json!(e);
                }
                Ok(bytes) => {
                    let checked = procedure::check_file(&x.path, &bytes);
                    match std::str::from_utf8(&bytes) {
                        Err(_) => {
                            row["kind"] = json!("refused");
                            row["problem"] = json!("not UTF-8 text (no binary files)");
                        }
                        Ok(t) => {
                            if skill {
                                front = front_matter(t, &m.name);
                            }
                            if let Err(e) = checked {
                                row["problem"] = json!(e);
                            }
                            // said on the row: its text may not be in the reply
                            if procedure::text_ok(t).is_err() {
                                row["hidden"] = json!(true);
                            }
                            if !wanted {
                                row["kind"] = json!("listed");
                            } else if t.len() <= left {
                                left -= t.len();
                                row["kind"] = json!("text");
                                row["text"] = json!(t);
                            } else {
                                row["kind"] = json!("not_shown");
                            }
                        }
                    }
                }
            }
        }
        files.push(row);
    }
    Ok(json!({
        "id": flynnos_items::ids::display(it.id),
        "v": crate::core::vtok(it.version),
        "state": f.get("state").cloned().unwrap_or(json!("proposed")),
        "name": m.name,
        "version": m.version,
        "focus_on": m.focus_on,
        "digest": digest,
        "digest_matches_record": stored == digest,
        "proposed_by": f.get("proposed_by").cloned().unwrap_or(Value::Null),
        "front_matter": front,
        "only": path,
        "files": files,
    }))
}

/// The front matter as `show` reports it: checked against the procedure's
/// name, with its keys when it parses at all.
fn front_matter(text: &str, name: &str) -> Value {
    match procedure::parse_skill_md(text) {
        Err(e) => json!({"ok": false, "error": e}),
        Ok(fm) => {
            let cats = procedure::catalogues(&fm);
            let catalogue = if cats.is_empty() {
                "runbook (listed in no catalogue)".to_owned()
            } else {
                cats.join(" ")
            };
            let mut v = json!({"ok": true, "name": fm.name, "description": fm.description,
                "other_keys": fm.other_keys, "catalogue": catalogue,
                "allowed_tools": fm.other_keys.iter().any(|k| k == "allowed-tools")});
            if let Err(e) = procedure::check_skill_md(text, name) {
                v["ok"] = json!(false);
                v["error"] = json!(e);
            }
            v
        }
    }
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// The current version of `name` for the skills extension, checked as
    /// `get @skill/<name>` checks it (owner-confirmed digest, `SKILL.md`
    /// against the format and the name, every file text). Not a load.
    fn skill_entry_of(&self, name: &str, who: &Ident) -> Result<SkillEntry, SkillMiss> {
        if who.missing_scope(false).is_some() {
            return Err(SkillMiss::NotPermitted);
        }
        let (s, record) = self
            .store
            .read(|v, _| {
                procedure::current(v, name).map(|s| {
                    let r = id_str(self, v, s.id);
                    (s, r)
                })
            })
            .ok_or_else(|| SkillMiss::NotServed(format!("no live procedure is named {name}")))?;
        let text = self
            .blob_text(&s.skill_file().sha256, who)
            .map_err(|m| SkillMiss::NotServed(format!("{SKILL_FILE}: {m}")))?;
        let front = procedure::check_skill_md(&text, &s.name)
            .map_err(|m| SkillMiss::NotServed(format!("{SKILL_FILE}: {m}")))?;
        self.other_files_ok(&s.digest, &s.files, who)
            .map_err(SkillMiss::NotServed)?;
        Ok(SkillEntry {
            catalogues: procedure::catalogues(&front),
            name: s.name,
            description: front.description,
            version: s.version,
            digest: s.digest,
            record,
            files: s.files,
        })
    }

    /// `skills/list` (FT-171, F-074): the current procedures that opt in with
    /// a `flynnos-catalogue` line, by name, at most [`MAX_LISTED`]. Every key
    /// sees the same list; runbooks are never listed. A procedure that fails
    /// a check is left out.
    pub fn skills_list(&self, who: &Ident) -> Vec<SkillEntry> {
        if who.missing_scope(false).is_some() {
            return Vec::new();
        }
        let names = self.store.read(|v, _| {
            let mut n: Vec<String> = v
                .items
                .values()
                .filter(|it| it.kind == PROCEDURE && !it.voided)
                .filter_map(|it| it.fields.get("name").and_then(Value::as_str))
                .map(str::to_owned)
                .collect();
            n.sort_unstable();
            n.dedup();
            n
        });
        names
            .iter()
            .filter_map(|n| self.skill_entry_of(n, who).ok())
            .filter(|e| !e.catalogues.is_empty())
            .take(MAX_LISTED)
            .collect()
    }

    /// `skills/get`: the current version of `name`, listed or not (a runbook
    /// loads here by its URI), for any key. Recorded as a
    /// load (FT-177), on this connection's live sessions too.
    pub fn skills_get(&self, name: &str, who: &Ident) -> Result<SkillEntry, SkillMiss> {
        let e = self.skill_entry_of(name, who)?;
        self.note_load(&e.name, &e.record, &e.digest, who);
        self.note_conn_loads(&e, who);
        Ok(e)
    }

    /// A load through the skills extension carries no session handle, so it
    /// is recorded on every live session of this agent minted on this
    /// connection (and on the handle itself if the connection is one): their
    /// next `brief` then gets the retraction when the version changes.
    fn note_conn_loads(&self, e: &SkillEntry, who: &Ident) {
        let (Some(sx), Some(a)) = (self.sextant.as_ref(), who.actor.as_ref()) else {
            return;
        };
        let now = self.store.read(|_, now| now);
        for s in sx.live_sessions() {
            if s.agent != a.agent {
                continue;
            }
            if s.id == a.session {
                // the connection is this session: its own load
                self.procedure_loads
                    .seen(&s.id, &e.name, &e.record, &e.digest, true, now);
            } else if s.conn == a.session {
                // another session on the label: it gets the retraction,
                // but this is not its own load of the version
                self.procedure_loads
                    .seen_inferred(&s.id, &e.name, &e.record, &e.digest, now);
            }
        }
    }

    /// `resources/read` of `skill://<name>/<path>`: that file of the current
    /// version, its bytes checked against the manifest. Reading `SKILL.md`
    /// is recorded as a load.
    pub fn read_skill_file(&self, uri: &str, who: &Ident) -> Result<(String, Vec<u8>), ReadErr> {
        let (name, path) = parse_skill_uri(uri).ok_or(ReadErr::NotFound)?;
        let e = match self.skill_entry_of(name, who) {
            Ok(e) => e,
            Err(SkillMiss::NotPermitted) => return Err(ReadErr::NotPermitted),
            Err(SkillMiss::NotServed(_)) => return Err(ReadErr::NotFound),
        };
        let f = e
            .files
            .iter()
            .find(|f| f.path == path)
            .ok_or(ReadErr::NotFound)?;
        let (_, bytes) = self.read_blob(&blob_uri(&f.sha256), who)?;
        if bytes.len() as u64 != f.size {
            return Err(ReadErr::Unavailable(
                "the stored file is not its manifest's size".into(),
            ));
        }
        if path == SKILL_FILE {
            self.note_load(&e.name, &e.record, &e.digest, who);
            self.note_conn_loads(&e, who);
        }
        let mime = if path.ends_with(".md") {
            "text/markdown"
        } else {
            "text/plain"
        };
        Ok((mime.to_owned(), bytes))
    }

    /// Keep the procedure-load record in a file (FT-177), shared by every
    /// client of this kernel.
    pub fn with_procedure_loads(mut self, l: Arc<crate::loads::Loads>) -> Self {
        self.procedure_loads = l;
        self
    }

    /// A changed procedure is a retraction (FT-177): for each version
    /// session `sid` loaded while it was current, when another version is
    /// current now (or none is live), one retraction on the record it
    /// loaded, told once per change. Added to `computed`; what to record as
    /// told once delivered comes back as (digest, the current digest).
    pub(crate) fn procedure_retractions(
        &self,
        sid: &str,
        v: &View,
        computed: &mut retract::Computed,
    ) -> Vec<(String, Option<String>)> {
        let schema = self.store.schema();
        let mut told = Vec::new();
        let loaded = self.procedure_loads.of_session(sid);
        for l in &loaded {
            if !l.was_current {
                continue; // a pin of an older version was asked for
            }
            let cur = procedure::current(v, &l.name);
            let now = cur.as_ref().map(|c| c.digest.clone());
            if now.as_deref() == Some(l.digest.as_str()) || l.told.as_ref() == Some(&now) {
                continue;
            }
            // the session itself already loaded the version that is current
            // now (a load inferred from the connection does not count)
            if now
                .as_deref()
                .is_some_and(|d| loaded.iter().any(|x| x.digest == d && !x.inferred))
            {
                continue;
            }
            let Some(old) = flynnos_items::plan::parse_id(&**schema, &l.id)
                .ok()
                .and_then(|n| v.items.get(&n))
            else {
                continue;
            };
            told.push((l.digest.clone(), now.clone()));
            // the record's own change (retired, voided) is retracted already
            if computed.retractions.iter().any(|r| r.item == old.id) {
                continue;
            }
            // the change: the confirm of what is current, else the old
            // record's own last change
            let cause = cur.as_ref().and_then(|c| v.items.get(&c.id)).unwrap_or(old);
            let (seq, by) = cause
                .history
                .last()
                .map_or((v.last_seq, String::new()), |h| {
                    (h.seq, h.meta.agent.clone())
                });
            let short = |d: &str| d.chars().take(19).collect::<String>();
            let is = match &cur {
                Some(c) => format!(
                    "{} version {} ({}) {}; get @skill/{}",
                    c.name,
                    c.version,
                    flynnos_items::ids::display(c.id),
                    short(&c.digest),
                    c.name
                ),
                None => format!("{}: no version is live", l.name),
            };
            computed.retractions.push(Retraction {
                id: format!("r:{seq}:{}", l.id),
                session: sid.to_owned(),
                item: old.id,
                class: retract::classify(old),
                seen_v: old.version,
                seen_m: 0,
                now_v: old.version,
                seq,
                changed: vec!["current".into()],
                was: format!("{} {} (the version loaded)", l.name, short(&l.digest)),
                is: is.chars().take(retract::WAS_IS_MAX).collect(),
                by,
                state: RState::Undelivered,
                delivered_ms: None,
                acked_ms: None,
            });
        }
        computed
            .retractions
            .sort_by(|a, b| (a.class, a.seq, &a.id).cmp(&(b.class, b.seq, &b.id)));
        told
    }
}

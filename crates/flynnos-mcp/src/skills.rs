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
use flynnos_records::kinds::PROCEDURE;
use flynnos_records::procedure::{self, SKILL_FILE};
use serde_json::{Value, json};

/// The registry's name in `get`.
pub const REGISTRY: &str = "@skill";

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
                        json!({"name": s.name, "version": s.version, "digest": s.digest,
                            "get": format!("{REGISTRY}/{}", s.name)})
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
                    "served": false, "name": name, "reason": miss.as_str()}}));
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
        self.note_load(&s.name, &s.digest, who);
        Some(json!({"id": id, "kind": "registry", "fields": fields}))
    }

    /// One `procedure loaded` line on the log feed: name, digest, agent and
    /// session (the session's read log also keeps the record and version).
    fn note_load(&self, name: &str, digest: &str, who: &Ident) {
        let (agent, session) = who
            .actor
            .as_ref()
            .map_or(("-", "-"), |a| (a.agent.as_str(), a.session.as_str()));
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
            if passed(&key) {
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
/// text in full and the others listed. Shown whatever the state, so a
/// proposal can be read.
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
        if x.size > cap {
            row["kind"] = json!("refused");
            row["problem"] = json!(format!("it is {} bytes; a file is at most {cap}", x.size));
        } else if !wanted && !skill {
            row["kind"] = json!("listed");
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
                            row["kind"] = json!("text");
                            if let Err(e) = checked {
                                row["problem"] = json!(e);
                            }
                            if wanted && t.len() <= left {
                                left -= t.len();
                                row["text"] = json!(t);
                            } else if wanted {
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
            let mut v = json!({"ok": true, "name": fm.name, "description": fm.description,
                "other_keys": fm.other_keys,
                "allowed_tools": fm.other_keys.iter().any(|k| k == "allowed-tools")});
            if let Err(e) = procedure::check_skill_md(text, name) {
                v["ok"] = json!(false);
                v["error"] = json!(e);
            }
            v
        }
    }
}

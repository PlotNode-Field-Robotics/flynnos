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
        let (_, bytes) = self.read_blob(&blob_uri(hex), who).map_err(|e| why(&e))?;
        String::from_utf8(bytes).map_err(|_| format!("{SKILL_FILE} is not UTF-8 text"))
    }

    /// `get @skill`, `@skill/<name>` and `@skill/<name>@sha256:<hex>`, or
    /// `None` for an id that is not one of those.
    pub(crate) fn skill_registry(&self, id: &str, who: &Ident, max_bytes: usize) -> Option<Value> {
        if id == REGISTRY {
            let list = self.store.read(|v, _| {
                let mut names: Vec<&str> = v
                    .items
                    .values()
                    .filter(|it| it.kind == flynnos_records::kinds::PROCEDURE && !it.voided)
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

    /// The `SKILL.md` of each `propose` op in a plan, read from the blob
    /// store and checked: the Agent Skills front matter, and its name is the
    /// procedure's. A blob that is not recorded is left to the op itself,
    /// which says so.
    pub(crate) fn check_proposals(&self, ops: &Value, who: &Ident) -> Vec<ArgError> {
        let mut errs = Vec::new();
        for (i, op) in ops.as_array().into_iter().flatten().enumerate() {
            if op.get("op").and_then(Value::as_str) != Some("propose") {
                continue;
            }
            let Some(name) = op.get("name").and_then(Value::as_str) else {
                continue;
            };
            let files = op.get("files").and_then(Value::as_array);
            let Some((j, sha)) = files.into_iter().flatten().enumerate().find_map(|(j, f)| {
                (f.get("path").and_then(Value::as_str) == Some(SKILL_FILE))
                    .then(|| f.get("sha256").and_then(Value::as_str).map(|s| (j, s)))
                    .flatten()
            }) else {
                continue;
            };
            let hex = sha.strip_prefix("blob:").unwrap_or(sha);
            let hex = hex.strip_prefix("sha256:").unwrap_or(hex);
            if !procedure::hex64_ok(hex) {
                continue;
            }
            let at = format!("/ops/{i}/files/{j}/sha256");
            match self.blob_text(hex, who) {
                Err(m) if m == why(&ReadErr::NotFound) => {}
                Err(m) => errs.push(ArgError {
                    argument: at,
                    code: "invalid_argument",
                    message: format!("{SKILL_FILE} cannot be read: {m}"),
                }),
                Ok(text) => {
                    if let Err(m) = procedure::check_skill_md(&text, name) {
                        errs.push(ArgError {
                            argument: at,
                            code: "invalid_argument",
                            message: format!("{SKILL_FILE}: {m}"),
                        });
                    }
                }
            }
        }
        errs
    }
}

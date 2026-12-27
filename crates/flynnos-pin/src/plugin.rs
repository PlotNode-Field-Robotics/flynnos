//! The plugin renderer (FT-173): the confirmed procedures as a Claude Code
//! plugin, so the skills and the FlynnOS connector reach chat on desktop, web
//! and phone through a private plugin repo.
//!
//! `flynnos-pin plugin-render --out DIR -- <door>` reads each procedure
//! through the normal door (`get @skill`, `get @skill/<name>`, every file by
//! `resources/read`), as `pin` does, and refuses a render unless every check
//! passes. It renders only a procedure the owner confirmed and that is live
//! and current: a proposed, retired or otherwise unserved record is never
//! rendered. Every file is checked against its sha256 and size, the manifest
//! digest is worked out again, and each skill passes the same `skill-check`
//! rules CI applies to the repo's own skills (Agent Skills format, hidden
//! characters, links, secret shapes).
//!
//! What it writes under `DIR` (sorted, byte for byte the same for the same
//! input, no clock in it):
//!
//! - `.claude-plugin/plugin.json`: name, description and a version that
//!   changes exactly when the rendered content does;
//! - `.mcp.json`: the connector entry, an HTTP server whose URL is the
//!   `[plugin] plugin_connector_url` setting (never in code);
//! - `skills/<name>/<path>`: each procedure's files;
//! - `README.md`: what the folder is, and that it is generated;
//! - `flynnos-render.json` (format [`FORMAT`]): each procedure's name, version,
//!   `PRC-n`, digest and manifest, and the tree digest.
//!
//! Path safety: a file name comes from a record, so it is checked twice (the
//! record check, then again here): relative, plain characters, no `.` or `..`
//! part, no part starting `.git`. Nothing is written outside `DIR`; no link
//! is followed (`DIR`, `.claude-plugin`, `skills` and the staging folder must
//! be real folders). `DIR` may be empty (a `.git` is left alone), or hold
//! exactly what the last render wrote: a `flynnos-render.json` of format
//! [`FORMAT`] that lists every file, and every file under the managed entries
//! matching it (no file added, changed or missing). Anything else is refused
//! and nothing is deleted.
//!
//! A procedure whose `SKILL.md` sets `allowed-tools` (tools pre-approved for
//! Claude) is refused: the render fails, naming each such procedure, before
//! anything is deleted or written. So is one whose front matter the record's
//! parser cannot read, since `allowed-tools` could hide in it.
//!
//! This is the render only. Pushing the folder to the private repo needs a
//! GitHub write token that Flynn creates (FT-215); that step is not here.

use crate::door::Door;
use crate::pin::{MAX_BYTES, Pinned, check_bytes, digest_ok, hex};
use flynnos_records::procedure::{self, SKILL_FILE};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// The render manifest's format.
pub const FORMAT: &str = "plugin-render/1";
/// The render manifest, at the top of the folder.
pub const RENDER_FILE: &str = "flynnos-render.json";
/// The plugin's name in `plugin.json`.
pub const PLUGIN_NAME: &str = "flynnos";
/// The connector's name in `.mcp.json`.
pub const CONNECTOR_NAME: &str = "flynnos";
/// The scratch folder a write builds in (inside `DIR`).
const STAGING: &str = ".flynnos-render.tmp";
/// What a render owns at the top of `DIR`.
const MANAGED: &[&str] = &[
    ".claude-plugin",
    ".mcp.json",
    "README.md",
    "skills",
    RENDER_FILE,
];

/// The command's GEM entry: name, synopsis, help.
pub const COMMANDS: &[(&str, &str, &str)] = &[(
    "flynnos-pin plugin-render",
    "flynnos-pin plugin-render --out DIR [--config FILE] [--machine NAME] [--name NAME]... -- DOOR...",
    "render the confirmed desk procedures as a Claude Code plugin (skills, the connector entry from [plugin] plugin_connector_url, a render manifest) into DIR, checked and byte-for-byte repeatable; the push to the private repo is not part of it (FT-215)",
)];

/// What a fetch found.
#[derive(Debug, Default)]
pub struct Fetched {
    /// Each procedure with the text of its files, in `files` order.
    pub procs: Vec<(Pinned, Vec<String>)>,
    /// Listed procedures left out, with the reason.
    pub skipped: Vec<(String, String)>,
}

/// Why this procedure is not renderable now, from its `get @skill/<name>`
/// fields: it must be served, current, live and confirmed by the owner. (The
/// server already serves only such a version; this is the second look.)
fn not_renderable(f: &Value) -> Option<String> {
    if f["served"] != json!(true) {
        return Some(
            f["reason"]
                .as_str()
                .unwrap_or("not served: no live version the owner confirmed")
                .to_owned(),
        );
    }
    if f["current"] != json!(true) {
        return Some("not the current version".into());
    }
    if f["state"] != json!("live") {
        return Some("not live".into());
    }
    if !f["confirmed_by"].as_str().is_some_and(|s| !s.is_empty()) {
        return Some("no owner confirmation on the record".into());
    }
    None
}

/// Read the procedures to render through `door`. With no `names`, every
/// procedure `get @skill` lists that is in the `desk` catalogue; with names,
/// exactly those (a runbook may be named). A listed procedure that is not
/// renderable is skipped and reported; a named one that is not is an error.
/// Any procedure that is renderable but fails a check is an error: nothing is
/// rendered from a set with a bad member.
pub fn fetch(door: &mut dyn Door, names: &[String]) -> Result<Fetched, String> {
    let listed = names.is_empty();
    let names: Vec<String> = if listed {
        let r = door
            .call("get", json!({"ids": ["@skill"], "max_bytes": MAX_BYTES}))
            .map_err(|e| format!("get @skill: {e}"))?;
        if r.is_error {
            return Err(format!("get @skill refused: {}", r.body));
        }
        r.body["items"][0]["fields"]["procedures"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p["name"].as_str().map(str::to_owned))
            .collect()
    } else {
        names.to_vec()
    };
    let mut out = Fetched::default();
    for n in names {
        procedure::name_ok(&n)?;
        if out.procs.iter().any(|(p, _)| p.name == n) {
            return Err(format!("{n} is named twice"));
        }
        let id = format!("@skill/{n}");
        let r = door
            .call("get", json!({"ids": [id], "max_bytes": MAX_BYTES}))
            .map_err(|e| format!("get {id}: {e}"))?;
        let f = &r.body["items"][0]["fields"];
        let miss = if r.is_error {
            Some("the server refused".to_owned())
        } else {
            not_renderable(f)
        };
        if let Some(why) = miss {
            if listed {
                out.skipped.push((n, why));
                continue;
            }
            return Err(format!("{id} is not rendered: {why}"));
        }
        if listed
            && !f["catalogues"]
                .as_array()
                .is_some_and(|c| c.iter().any(|w| w == "desk"))
        {
            out.skipped
                .push((n, "not in the desk catalogue (name it to render it)".into()));
            continue;
        }
        let p = Pinned::from_json(&json!({"name": f["name"], "version": f["version"],
            "id": f["record"]["id"], "digest": f["digest"], "focus_on": f["focus_on"],
            "files": f["files"]}))?;
        if p.name != n {
            return Err(format!("{id} answered with {}", p.name));
        }
        digest_ok(&p)?;
        let mut texts = Vec::new();
        for file in &p.files {
            let bytes = door
                .read_blob(&file.sha256)
                .map_err(|e| format!("{n}/{}: {e}", file.path))?;
            texts.push(check_bytes(&p, file, &bytes)?);
        }
        skill_check_rules(&p, &texts)?;
        out.procs.push((p, texts));
    }
    if out.procs.is_empty() {
        return Err("no confirmed procedure to render (none is in the desk catalogue; name one with --name)".into());
    }
    Ok(out)
}

/// The repo's own skill rules (`skill-check`) over one procedure's files.
fn skill_check_rules(p: &Pinned, texts: &[String]) -> Result<(), String> {
    let files: Vec<(String, Vec<u8>)> = p
        .files
        .iter()
        .zip(texts)
        .map(|(f, t)| (f.path.clone(), t.as_bytes().to_vec()))
        .collect();
    let found = skill_check::check_skill(&p.name, &p.name, &files);
    if found.is_empty() {
        Ok(())
    } else {
        Err(found
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; "))
    }
}

/// A rendered folder: relative path to bytes, in path order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    pub files: BTreeMap<String, Vec<u8>>,
    /// `sha256:<hex>` over every file but `plugin.json` and the render
    /// manifest (those carry it).
    pub digest: String,
    /// The plugin version written to `plugin.json`.
    pub version: String,
}

/// Whether a `SKILL.md`'s front matter sets `allowed-tools` (a top-level
/// key, plain or quoted).
pub fn sets_allowed_tools(text: &str) -> bool {
    let mut lines = text.strip_prefix('\u{feff}').unwrap_or(text).lines();
    if lines.next().is_none_or(|l| l.trim_end() != "---") {
        return false;
    }
    for l in lines {
        // the front matter ends at `---` or `...`, as the record's parser does
        if matches!(l.trim_end(), "---" | "...") {
            return false;
        }
        let k = l.trim_end();
        if ["allowed-tools", "\"allowed-tools\"", "'allowed-tools'"]
            .iter()
            .any(|key| {
                k.strip_prefix(key)
                    .is_some_and(|r| r.trim_start().starts_with(':'))
            })
        {
            return true;
        }
    }
    false
}

fn json_bytes(v: &Value) -> Vec<u8> {
    format!("{v:#}\n").into_bytes()
}

/// A path under the rendered folder is safe: the record's own check again,
/// plus no part starting `.git` (a nested repo or git attributes would act
/// on the plugin repo).
fn safe_path(p: &str) -> Result<(), String> {
    procedure::path_ok(p)?;
    if p.split('/')
        .any(|part| part.to_ascii_lowercase().starts_with(".git"))
    {
        return Err(format!("{p:?}: a part of a path never starts with .git"));
    }
    Ok(())
}

const README: &str = "# FlynnOS plugin\n\nGenerated by `flynnos-pin plugin-render` from the procedures the owner\nconfirmed. Do not edit by hand: the next render replaces everything here.\n\n- `skills/`: one folder per procedure (Agent Skills format).\n- `.mcp.json`: the FlynnOS connector (remote MCP).\n- `flynnos-render.json`: what was rendered, with each procedure's digest.\n";

fn put(files: &mut BTreeMap<String, Vec<u8>>, path: String, bytes: Vec<u8>) -> Result<(), String> {
    if files.insert(path.clone(), bytes).is_some() {
        return Err(format!("{path} is rendered twice"));
    }
    Ok(())
}

/// An `https://` URL for a connector entry: a plain host (letters, digits,
/// `.` and `-`), an optional port, an optional path of plain characters; no
/// user info, query or fragment.
pub fn connector_url_ok(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("https://") else {
        return false;
    };
    if s.len() > 300 {
        return false;
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    let host_ok = !host.is_empty()
        && host.split('.').all(|l| {
            !l.is_empty()
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    let port_ok =
        port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()));
    let path_ok = path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
        && !path.contains("..")
        && !path.contains("//");
    host_ok && port_ok && path_ok
}

/// Render `procs` into a folder tree. Pure: no clock, no I/O, no order
/// dependence (the input is sorted by name). `connector_url` is the
/// `[plugin] plugin_connector_url` setting.
pub fn render(procs: &[(Pinned, Vec<String>)], connector_url: &str) -> Result<Tree, String> {
    if connector_url.is_empty() {
        return Err(
            "plugin_connector_url is not set in [plugin]: the connector URL is configuration, never code"
                .into(),
        );
    }
    if !connector_url_ok(connector_url) {
        return Err("plugin_connector_url is not a plain https URL".into());
    }
    if procs.is_empty() {
        return Err("nothing to render".into());
    }
    let mut sorted: Vec<&(Pinned, Vec<String>)> = procs.iter().collect();
    sorted.sort_by(|a, b| a.0.name.cmp(&b.0.name));
    // a skill that pre-approves tools for Claude is refused, whole render.
    // The record's own front-matter parser has the last word: a SKILL.md it
    // cannot read is refused (so a key written in a form the quick check
    // above would miss never gets through), and so is one whose other keys
    // include allowed-tools in any case.
    let mut pre: Vec<&str> = Vec::new();
    let mut unreadable: Vec<String> = Vec::new();
    for (p, texts) in &sorted {
        for (f, t) in p.files.iter().zip(texts.iter()) {
            if f.path != SKILL_FILE {
                continue;
            }
            if sets_allowed_tools(t) {
                pre.push(p.name.as_str());
                continue;
            }
            match procedure::parse_skill_md(t) {
                Err(e) => unreadable.push(format!("{}: {e}", p.name)),
                Ok(fm)
                    if fm
                        .other_keys
                        .iter()
                        .any(|k| k.eq_ignore_ascii_case("allowed-tools")) =>
                {
                    pre.push(p.name.as_str());
                }
                Ok(_) => {}
            }
        }
    }
    if !unreadable.is_empty() {
        return Err(format!(
            "refused: the front matter of SKILL.md cannot be read, so allowed-tools cannot be ruled out: {}",
            unreadable.join("; ")
        ));
    }
    if !pre.is_empty() {
        return Err(format!(
            "refused: {} set allowed-tools in SKILL.md, which pre-approves tools for Claude; the plugin never renders such a procedure (remove the field and confirm a new version): {}",
            pre.len(),
            pre.join(", ")
        ));
    }
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (p, texts) in &sorted {
        procedure::name_ok(&p.name)?;
        if p.files.len() != texts.len() || !p.files.iter().any(|f| f.path == SKILL_FILE) {
            return Err(format!("{}: files and texts do not agree", p.name));
        }
        for (f, t) in p.files.iter().zip(texts.iter()) {
            safe_path(&f.path)?;
            // the bytes are the manifest's, checked again at the last step
            let sha = hex(&disc_sha256::sha256(t.as_bytes()));
            if sha != f.sha256 || t.len() as u64 != f.size {
                return Err(format!(
                    "{}/{}: the bytes are not the manifest's",
                    p.name, f.path
                ));
            }
            put(
                &mut files,
                format!("skills/{}/{}", p.name, f.path),
                t.as_bytes().to_vec(),
            )?;
        }
    }
    let mcp = json!({"mcpServers": {CONNECTOR_NAME: {"type": "http", "url": connector_url}}});
    put(&mut files, ".mcp.json".into(), json_bytes(&mcp))?;
    put(&mut files, "README.md".into(), README.as_bytes().to_vec())?;
    // the digest covers everything rendered so far
    let mut listing = String::new();
    for (path, bytes) in &files {
        listing.push_str(&format!("{path}\0{}\n", hex(&disc_sha256::sha256(bytes))));
    }
    let digest = format!("sha256:{}", hex(&disc_sha256::sha256(listing.as_bytes())));
    let version = format!("1.0.0-r{}", &digest["sha256:".len().."sha256:".len() + 12]);
    let plugin = json!({
        "name": PLUGIN_NAME,
        "version": version,
        "description": "FlynnOS procedures as skills, and the FlynnOS connector. Generated from the confirmed procedures; do not edit.",
        "license": "MIT OR Apache-2.0",
        "keywords": ["flynnos", "skills", "procedures"],
    });
    put(
        &mut files,
        ".claude-plugin/plugin.json".into(),
        json_bytes(&plugin),
    )?;
    let mut procedures = Vec::new();
    for (p, _) in &sorted {
        procedures.push(p.to_json());
    }
    // every file but this one, so the next render can tell a hand edit
    let listed: Vec<Value> = files
        .iter()
        .map(|(path, bytes)| json!({"path": path, "sha256": hex(&disc_sha256::sha256(bytes))}))
        .collect();
    let manifest = json!({
        "format": FORMAT,
        "tree_digest": digest,
        "version": version,
        "procedures": procedures,
        "files": listed,
    });
    put(&mut files, RENDER_FILE.into(), json_bytes(&manifest))?;
    Ok(Tree {
        files,
        digest,
        version,
    })
}

fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

fn io(p: &Path, e: std::io::Error) -> String {
    format!("{}: {e}", p.display())
}

/// Write a file that must not exist yet (never through a link).
fn create_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|e| io(path, e))
}

/// Remove a file or folder this render owns, never through a link.
fn remove_owned(p: &Path) -> Result<(), String> {
    let m = match std::fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io(p, e)),
    };
    if m.file_type().is_symlink() {
        return Err(format!(
            "{} is a link; a render never goes through one",
            p.display()
        ));
    }
    if m.is_dir() {
        std::fs::remove_dir_all(p).map_err(|e| io(p, e))
    } else {
        std::fs::remove_file(p).map_err(|e| io(p, e))
    }
}

/// Every regular file under `dir`, as `/`-joined paths from `base` to its
/// sha256; a link or any other kind of entry is an error.
fn walk_hashes(dir: &Path, base: &Path, out: &mut BTreeMap<String, String>) -> Result<(), String> {
    for e in std::fs::read_dir(dir).map_err(|e| io(dir, e))? {
        let p = e.map_err(|e| io(dir, e))?.path();
        let m = std::fs::symlink_metadata(&p).map_err(|e| io(&p, e))?;
        if m.is_dir() {
            walk_hashes(&p, base, out)?;
        } else if m.is_file() {
            let rel = p
                .strip_prefix(base)
                .unwrap_or(&p)
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let bytes = std::fs::read(&p).map_err(|e| io(&p, e))?;
            out.insert(rel, hex(&disc_sha256::sha256(&bytes)));
        } else {
            return Err(format!("{} is a link or not a plain file", p.display()));
        }
    }
    Ok(())
}

/// `out` holds rendered content, so it must be exactly the last render's: a
/// `flynnos-render.json` of format [`FORMAT`], and the files under the managed
/// entries are the ones it lists, byte for byte. Otherwise the folder is
/// refused and nothing is deleted.
fn check_previous(out: &Path) -> Result<(), String> {
    let refuse = |why: String| {
        Err(format!(
            "{} holds rendered content that is not the last render's ({why}); nothing was deleted: move it away or empty the folder",
            out.display()
        ))
    };
    let rf = out.join(RENDER_FILE);
    match std::fs::symlink_metadata(&rf) {
        Ok(m) if m.is_file() => {}
        _ => return refuse(format!("no {RENDER_FILE}")),
    }
    let v: Value = match std::fs::read(&rf)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
    {
        Some(v) => v,
        None => return refuse(format!("{RENDER_FILE} is not JSON")),
    };
    if v["format"] != json!(FORMAT) {
        return refuse(format!("{RENDER_FILE} is not {FORMAT}"));
    }
    let mut want: BTreeMap<String, String> = BTreeMap::new();
    for f in v["files"].as_array().into_iter().flatten() {
        if let (Some(p), Some(h)) = (f["path"].as_str(), f["sha256"].as_str()) {
            want.insert(p.to_owned(), h.to_owned());
        }
    }
    if want.is_empty() {
        return refuse(format!("{RENDER_FILE} lists no files"));
    }
    let mut have = BTreeMap::new();
    for m in MANAGED.iter().filter(|m| **m != RENDER_FILE) {
        let p = out.join(m);
        match std::fs::symlink_metadata(&p) {
            Err(_) => {}
            Ok(md) if md.is_dir() => walk_hashes(&p, out, &mut have)?,
            Ok(md) if md.is_file() => {
                let bytes = std::fs::read(&p).map_err(|e| io(&p, e))?;
                have.insert((*m).to_owned(), hex(&disc_sha256::sha256(&bytes)));
            }
            Ok(_) => return refuse(format!("{m} is a link or not a plain file")),
        }
    }
    for (path, h) in &have {
        match want.get(path) {
            None => return refuse(format!("{path} was added")),
            Some(w) if w != h => return refuse(format!("{path} was changed")),
            Some(_) => {}
        }
    }
    if let Some(path) = want.keys().find(|p| !have.contains_key(*p)) {
        return refuse(format!("{path} is missing"));
    }
    Ok(())
}

/// Write `tree` into `out`. `out` is created if missing, is never a link,
/// and may hold only what a render wrote (and a `.git`): anything else is
/// refused before a byte changes. The tree is built in a scratch folder
/// inside `out` and then moved into place, the render manifest last (it is
/// removed first, so a half-written folder never looks complete).
pub fn write(out: &Path, tree: &Tree) -> Result<(), String> {
    if is_link(out) {
        return Err(format!(
            "{} is a link; a render never goes through one",
            out.display()
        ));
    }
    match std::fs::symlink_metadata(out) {
        Ok(m) if !m.is_dir() => return Err(format!("{} is not a folder", out.display())),
        Ok(_) => {}
        Err(_) => std::fs::create_dir_all(out).map_err(|e| io(out, e))?,
    }
    if is_link(out) {
        return Err(format!(
            "{} is a link; a render never goes through one",
            out.display()
        ));
    }
    let mut has_content = false;
    for e in std::fs::read_dir(out).map_err(|e| io(out, e))? {
        let name = e.map_err(|e| io(out, e))?.file_name();
        let name = name.to_string_lossy();
        if name == ".git" || name == STAGING {
            continue;
        }
        if MANAGED.contains(&name.as_ref()) {
            has_content = true;
            continue;
        }
        return Err(format!(
            "{} holds {name}, which a render did not write; use an empty folder or the one a render filled",
            out.display()
        ));
    }
    for m in MANAGED.iter().copied().chain([STAGING]) {
        if is_link(&out.join(m)) {
            return Err(format!(
                "{} is a link; a render never goes through one",
                out.join(m).display()
            ));
        }
    }
    if has_content {
        check_previous(out)?;
    }
    // a path that would leave the staging folder never gets this far, but
    // this is the last place to say no
    for path in tree.files.keys() {
        if path.is_empty()
            || path.starts_with('/')
            || path
                .split('/')
                .any(|c| c.is_empty() || c == "." || c == "..")
        {
            return Err(format!("{path:?} is not a path under the plugin folder"));
        }
    }
    let stage = out.join(STAGING);
    remove_owned(&stage)?;
    std::fs::create_dir(&stage).map_err(|e| io(&stage, e))?;
    for (path, bytes) in &tree.files {
        let dest = stage.join(path);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| io(parent, e))?;
        }
        create_new(&dest, bytes)?;
    }
    // building the stage took time: a hand edit made meanwhile must be
    // refused, not lost. Check again just before the first delete.
    if has_content && let Err(e) = check_previous(out) {
        let _ = remove_owned(&stage);
        return Err(e);
    }
    remove_owned(&out.join(RENDER_FILE))?;
    for m in MANAGED.iter().filter(|m| **m != RENDER_FILE) {
        remove_owned(&out.join(m))?;
    }
    for m in MANAGED.iter().filter(|m| **m != RENDER_FILE) {
        let from = stage.join(m);
        if std::fs::symlink_metadata(&from).is_ok() {
            std::fs::rename(&from, out.join(m)).map_err(|e| io(&from, e))?;
        }
    }
    let from = stage.join(RENDER_FILE);
    std::fs::rename(&from, out.join(RENDER_FILE)).map_err(|e| io(&from, e))?;
    std::fs::remove_dir(&stage).map_err(|e| io(&stage, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::door::{DoorError, Reply};
    use flynnos_records::procedure::{Manifest, ManifestFile};
    use std::collections::HashMap;
    use std::path::PathBuf;

    const URL: &str = "https://mcp.example.test/mcp";

    fn skill(name: &str, catalogue: Option<&str>) -> String {
        let meta = catalogue
            .map(|c| format!("metadata:\n  flynnos-catalogue: {c}\n"))
            .unwrap_or_default();
        format!(
            "---\nname: {name}\ndescription: Do the {name} thing.\n{meta}---\n# {name}\n\nSteps.\n"
        )
    }

    fn file(path: &str, text: &str) -> ManifestFile {
        ManifestFile {
            path: path.into(),
            sha256: hex(&disc_sha256::sha256(text.as_bytes())),
            size: text.len() as u64,
        }
    }

    /// A door serving several procedures the way the server does.
    #[derive(Default)]
    struct Fake {
        procs: Vec<(String, Value)>,
        blobs: HashMap<String, Vec<u8>>,
    }

    impl Fake {
        /// A live, confirmed, current procedure in the desk catalogue.
        fn add(&mut self, name: &str, extra: &[(&str, &str)]) -> &mut Value {
            let mut files = vec![(SKILL_FILE.to_owned(), skill(name, Some("desk")))];
            files.extend(
                extra
                    .iter()
                    .map(|(p, t)| ((*p).to_owned(), (*t).to_owned())),
            );
            self.add_files(name, &files)
        }

        fn add_files(&mut self, name: &str, files: &[(String, String)]) -> &mut Value {
            let mf: Vec<ManifestFile> = files.iter().map(|(p, t)| file(p, t)).collect();
            let digest = Manifest::new(name, 3, &[], &mf).digest();
            for (p, t) in files {
                self.blobs.insert(file(p, t).sha256, t.as_bytes().to_vec());
            }
            self.procs.push((
                name.to_owned(),
                json!({"served": true, "current": true, "state": "live",
                    "confirmed_by": "owner", "name": name, "version": 3,
                    "digest": digest, "focus_on": [], "record": {"id": "PRC-7"},
                    "catalogues": ["desk"],
                    "files": mf.iter().map(ManifestFile::to_json).collect::<Vec<_>>()}),
            ));
            &mut self.procs.last_mut().unwrap().1
        }
    }

    impl Door for Fake {
        fn call(&mut self, tool: &str, args: Value) -> Result<Reply, DoorError> {
            assert_eq!(tool, "get");
            let id = args["ids"][0].as_str().unwrap_or("").to_owned();
            let body = if id == "@skill" {
                let l: Vec<Value> = self.procs.iter().map(|(n, _)| json!({"name": n})).collect();
                json!({"items": [{"fields": {"procedures": l}}]})
            } else {
                let n = id.strip_prefix("@skill/").unwrap_or("");
                match self.procs.iter().find(|(x, _)| x == n) {
                    Some((_, f)) => json!({"items": [{"fields": f}]}),
                    None => json!({"items": [{"fields": {"served": false, "reason": "no such"}}]}),
                }
            };
            Ok(Reply {
                body,
                is_error: false,
            })
        }

        fn read_blob(&mut self, hex: &str) -> Result<Vec<u8>, DoorError> {
            self.blobs
                .get(hex)
                .cloned()
                .ok_or(DoorError::Protocol("no such blob"))
        }
    }

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fc-plugin-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn tree_on_disk(root: &Path) -> BTreeMap<String, Vec<u8>> {
        fn go(d: &Path, base: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
            for e in std::fs::read_dir(d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    go(&p, base, out);
                } else {
                    let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
                    out.insert(rel, std::fs::read(&p).unwrap());
                }
            }
        }
        let mut m = BTreeMap::new();
        go(root, root, &mut m);
        m
    }

    #[test]
    fn an_unconfirmed_procedure_is_not_rendered() {
        let mut door = Fake::default();
        door.add("good-one", &[]);
        // the server listed it but it is only proposed
        door.add("proposed-one", &[])["served"] = json!(false);
        // live, but no owner confirmation on the record
        door.add("unsigned-one", &[])["confirmed_by"] = Value::Null;
        // retired, not current
        let r = door.add("retired-one", &[]);
        r["state"] = json!("retired");
        r["current"] = json!(false);
        let got = fetch(&mut door, &[]).unwrap();
        let names: Vec<&str> = got.procs.iter().map(|(p, _)| p.name.as_str()).collect();
        assert_eq!(names, ["good-one"]);
        assert_eq!(got.skipped.len(), 3);
        let tree = render(&got.procs, URL).unwrap();
        assert!(tree.files.keys().any(|k| k == "skills/good-one/SKILL.md"));
        assert!(!tree.files.keys().any(|k| k.contains("proposed-one")));
        assert!(!tree.files.keys().any(|k| k.contains("unsigned-one")));
        assert!(!tree.files.keys().any(|k| k.contains("retired-one")));
        // naming one that is not renderable is an error, not a quiet skip
        let e = fetch(&mut door, &["proposed-one".into()]).unwrap_err();
        assert!(e.contains("not rendered"), "{e}");
        // only unconfirmed ones: nothing to render
        let mut none = Fake::default();
        none.add("only-proposed", &[])["served"] = json!(false);
        assert!(fetch(&mut none, &[]).is_err());
    }

    #[test]
    fn a_procedure_outside_the_desk_catalogue_needs_its_name() {
        let mut door = Fake::default();
        door.add("desk-one", &[]);
        door.add("worker-one", &[])["catalogues"] = json!(["worker"]);
        let got = fetch(&mut door, &[]).unwrap();
        assert_eq!(got.procs.len(), 1);
        assert!(got.skipped[0].1.contains("desk catalogue"));
        let got = fetch(&mut door, &["worker-one".into()]).unwrap();
        assert_eq!(got.procs[0].0.name, "worker-one");
    }

    #[test]
    fn a_digest_mismatch_is_refused() {
        // a blob whose bytes are not the manifest's
        let mut door = Fake::default();
        door.add("good-one", &[("notes.md", "notes\n")]);
        let h = file("notes.md", "notes\n").sha256;
        door.blobs.insert(h, b"changed bytes\n".to_vec());
        assert!(fetch(&mut door, &[]).is_err());
        // a manifest digest that is not the manifest's
        let mut door = Fake::default();
        door.add("good-one", &[])["digest"] = json!(format!("sha256:{}", "0".repeat(64)));
        assert!(
            fetch(&mut door, &[])
                .unwrap_err()
                .contains("manifest gives")
        );
        // a size that is not the file's
        let mut door = Fake::default();
        door.add("good-one", &[])["files"][0]["size"] = json!(5);
        assert!(fetch(&mut door, &[]).is_err());
        // render itself checks the bytes against the manifest again
        let mut ok = Fake::default();
        ok.add("good-one", &[]);
        let mut got = fetch(&mut ok, &[]).unwrap();
        got.procs[0].1[0].push_str("tampered\n");
        assert!(
            render(&got.procs, URL)
                .unwrap_err()
                .contains("not the manifest's")
        );
    }

    #[test]
    fn a_path_that_climbs_or_is_odd_is_refused() {
        for bad in [
            "../evil.md",
            "a/../../evil.md",
            "/etc/evil.md",
            "a//b.md",
            "./a.md",
            "a b.md",
            "a\\b.md",
            "a\u{202e}b.md",
            ".git/config",
            ".gitattributes",
            "sub/.Git/hooks",
        ] {
            let mut door = Fake::default();
            let files = vec![
                (SKILL_FILE.to_owned(), skill("good-one", Some("desk"))),
                (bad.to_owned(), "x\n".to_owned()),
            ];
            door.add_files("good-one", &files);
            // the record check, and failing that the render's own
            match fetch(&mut door, &[]) {
                Err(_) => {}
                Ok(got) => assert!(render(&got.procs, URL).is_err(), "{bad:?} was rendered"),
            }
        }
        // a name that is a path
        let mut door = Fake::default();
        door.add("good-one", &[]);
        assert!(fetch(&mut door, &["../x".into()]).is_err());
        // render alone refuses a hand-built procedure with a bad path
        let text = skill("good-one", Some("desk"));
        let f = vec![file("SKILL.md", &text), file(".git/config", "x")];
        let p = Pinned {
            name: "good-one".into(),
            version: 1,
            id: "PRC-1".into(),
            digest: Manifest::new("good-one", 1, &[], &f).digest(),
            focus_on: Vec::new(),
            files: f,
        };
        assert!(render(&[(p, vec![text, "x".into()])], URL).is_err());
    }

    #[test]
    fn a_skill_that_breaks_the_skill_check_rules_is_refused() {
        let mut door = Fake::default();
        let bad = "---\nname: good-one\ndescription: d\nmetadata:\n  flynnos-catalogue: desk\n---\n# x\n\n[gone](missing.md)\n";
        door.add_files("good-one", &[(SKILL_FILE.to_owned(), bad.to_owned())]);
        let e = fetch(&mut door, &[]).unwrap_err();
        assert!(e.contains("good-one"), "{e}");
        // a secret-shaped line
        let mut door = Fake::default();
        // a synthetic token shape, joined at run time so no literal here
        // looks like a token to a scanner
        let pat = ["ghp", "_Ab12Cd34Ef56Gh78Ij90Kl12Mn34Op56Qr78"].concat();
        let t = format!(
            "{}\nkey: {pat}\n",
            skill("good-one", Some("desk")).trim_end()
        );
        door.add_files("good-one", &[(SKILL_FILE.to_owned(), t)]);
        assert!(fetch(&mut door, &[]).is_err());
    }

    #[test]
    fn the_output_is_deterministic_and_sorted() {
        let mut a = Fake::default();
        a.add(
            "zeta-one",
            &[("references/b.md", "b\n"), ("references/a.md", "a\n")],
        );
        a.add("alpha-one", &[]);
        let mut b = Fake::default();
        b.add("alpha-one", &[]);
        b.add(
            "zeta-one",
            &[("references/a.md", "a\n"), ("references/b.md", "b\n")],
        );
        let ga = fetch(&mut a, &[]).unwrap();
        let gb = fetch(&mut b, &[]).unwrap();
        let ta = render(&ga.procs, URL).unwrap();
        let tb = render(&gb.procs, URL).unwrap();
        assert_eq!(ta, tb);
        assert_eq!(ta, render(&ga.procs, URL).unwrap());
        let keys: Vec<&String> = ta.files.keys().collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
        // on disk too: byte for byte, and a second write over the first
        let (d1, d2) = (dir("det-1"), dir("det-2"));
        write(&d1, &ta).unwrap();
        write(&d2, &tb).unwrap();
        write(&d2, &tb).unwrap();
        assert_eq!(tree_on_disk(&d1), tree_on_disk(&d2));
        assert_eq!(tree_on_disk(&d1), ta.files);
        // the version follows the content
        let mut c = Fake::default();
        c.add("alpha-one", &[]);
        let tc = render(&fetch(&mut c, &[]).unwrap().procs, URL).unwrap();
        assert_ne!(tc.version, ta.version);
        let plugin: Value =
            serde_json::from_slice(&ta.files[".claude-plugin/plugin.json"]).unwrap();
        assert_eq!(plugin["version"], json!(ta.version));
        assert_eq!(plugin["name"], json!("flynnos"));
        let _ = std::fs::remove_dir_all(&d1);
        let _ = std::fs::remove_dir_all(&d2);
    }

    #[test]
    fn the_connector_url_is_the_one_given_and_is_never_in_code() {
        let mut door = Fake::default();
        door.add("good-one", &[]);
        let got = fetch(&mut door, &[]).unwrap();
        // not set: refused
        let e = render(&got.procs, "").unwrap_err();
        assert!(e.contains("not set"), "{e}");
        // set: it is exactly what .mcp.json holds, whatever it is
        for url in [
            "https://mcp.example.test/mcp",
            "https://other.example.test:8443",
        ] {
            let t = render(&got.procs, url).unwrap();
            let mcp: Value = serde_json::from_slice(&t.files[".mcp.json"]).unwrap();
            assert_eq!(mcp["mcpServers"]["flynnos"]["url"], json!(url));
            assert_eq!(mcp["mcpServers"]["flynnos"]["type"], json!("http"));
        }
        // not a plain https URL: refused
        for bad in [
            "http://mcp.example.test",
            "https://u@mcp.example.test",
            "mcp.example.test",
        ] {
            assert!(render(&got.procs, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn allowed_tools_is_refused_for_the_whole_render() {
        let mut door = Fake::default();
        let with = "---\nname: tool-one\ndescription: d\nallowed-tools: Bash(git status) Read\nmetadata:\n  flynnos-catalogue: desk\n---\n# t\n";
        door.add_files("tool-one", &[(SKILL_FILE.to_owned(), with.to_owned())]);
        door.add("plain-one", &[]);
        let got = fetch(&mut door, &[]).unwrap();
        let e = render(&got.procs, URL).unwrap_err();
        assert!(e.contains("tool-one") && e.contains("allowed-tools"), "{e}");
        assert!(!e.contains("plain-one"), "{e}");
        // render is the step before any delete or write, and it failed whole:
        // a folder a render filled is exactly as it was after the refusal
        let mut good = Fake::default();
        good.add("plain-one", &[]);
        let t = render(&fetch(&mut good, &[]).unwrap().procs, URL).unwrap();
        let d = dir("refused-render");
        write(&d, &t).unwrap();
        let before = tree_on_disk(&d);
        assert!(render(&got.procs, URL).is_err());
        assert_eq!(tree_on_disk(&d), before, "the folder was not touched");
        let _ = std::fs::remove_dir_all(&d);
        // a list form, a quoted key and CRLF line ends are refused too; a
        // body line is not a key, and `...` closes the front matter too
        for text in [
            "---\nname: a\nallowed-tools:\n  - Read\nlicense: x\n---\n",
            "---\nname: a\n\"allowed-tools\": Bash\n---\n",
            "---\r\nname: a\r\nallowed-tools: Bash\r\n---\r\n",
        ] {
            assert!(sets_allowed_tools(text), "{text:?}");
        }
        for text in [
            "---\nname: a\n---\nallowed-tools: Bash\n",
            "---\nname: a\n...\nallowed-tools: Bash\n",
        ] {
            assert!(!sets_allowed_tools(text), "{text:?}");
        }
    }

    /// A hand-built procedure with this one `SKILL.md`, as `render` is
    /// public and takes what it is given.
    fn hand_built(text: &str) -> (Pinned, Vec<String>) {
        let f = vec![file(SKILL_FILE, text)];
        let p = Pinned {
            name: "good-one".into(),
            version: 1,
            id: "PRC-1".into(),
            digest: Manifest::new("good-one", 1, &[], &f).digest(),
            focus_on: Vec::new(),
            files: f,
        };
        (p, vec![text.to_owned()])
    }

    #[test]
    fn allowed_tools_in_a_form_the_quick_check_misses_is_still_refused() {
        // capitals and an all-indented front matter: the quick check does
        // not see them, the record's parser refuses them, and `render` and
        // `fetch` both say no
        for bad in [
            "---\nname: good-one\ndescription: d\nAllowed-Tools: Bash\n---\n# x\n",
            "---\n  name: good-one\n  description: d\n  allowed-tools: Bash\n---\n# x\n",
        ] {
            assert!(!sets_allowed_tools(bad), "{bad:?}");
            assert!(render(&[hand_built(bad)], URL).is_err(), "{bad:?}");
            let mut door = Fake::default();
            door.add_files("good-one", &[(SKILL_FILE.to_owned(), bad.to_owned())]);
            assert!(fetch(&mut door, &[]).is_err(), "{bad:?}");
        }
        // a good one through the same path renders
        let ok = skill("good-one", Some("desk"));
        assert!(render(&[hand_built(&ok)], URL).is_ok());
    }

    #[test]
    fn a_procedure_without_allowed_tools_still_renders() {
        let mut door = Fake::default();
        door.add("plain-one", &[]);
        let got = fetch(&mut door, &[]).unwrap();
        let t = render(&got.procs, URL).unwrap();
        assert!(t.files.contains_key("skills/plain-one/SKILL.md"));
        let m: Value = serde_json::from_slice(&t.files[RENDER_FILE]).unwrap();
        assert!(m["procedures"][0].get("allowed_tools").is_none());
    }

    #[test]
    fn a_write_stays_inside_out_and_refuses_links_and_strangers() {
        let mut door = Fake::default();
        door.add("good-one", &[]);
        let t = render(&fetch(&mut door, &[]).unwrap().procs, URL).unwrap();
        // a folder holding something a render did not write
        let d = dir("stranger");
        std::fs::write(d.join("mine.txt"), "mine").unwrap();
        assert!(write(&d, &t).unwrap_err().contains("did not write"));
        assert_eq!(std::fs::read_to_string(d.join("mine.txt")).unwrap(), "mine");
        assert!(!d.join("skills").exists());
        // only README.md and a .git: not a render's folder
        let r = dir("readme");
        std::fs::create_dir_all(r.join(".git")).unwrap();
        std::fs::write(r.join("README.md"), "mine").unwrap();
        let e = write(&r, &t).unwrap_err();
        assert!(e.contains("nothing was deleted"), "{e}");
        assert_eq!(
            std::fs::read_to_string(r.join("README.md")).unwrap(),
            "mine"
        );
        assert!(!r.join("skills").exists() && !r.join(RENDER_FILE).exists());
        // a render's folder with something added, changed or missing
        let h = dir("hand");
        write(&h, &t).unwrap();
        let before = tree_on_disk(&h);
        std::fs::write(h.join("skills/good-one/extra.md"), "added").unwrap();
        let e = write(&h, &t).unwrap_err();
        assert!(
            e.contains("was added") && e.contains("nothing was deleted"),
            "{e}"
        );
        assert_eq!(
            std::fs::read_to_string(h.join("skills/good-one/extra.md")).unwrap(),
            "added"
        );
        std::fs::remove_file(h.join("skills/good-one/extra.md")).unwrap();
        std::fs::write(h.join("skills/good-one/SKILL.md"), "edited").unwrap();
        assert!(write(&h, &t).unwrap_err().contains("was changed"));
        assert_eq!(
            std::fs::read_to_string(h.join("skills/good-one/SKILL.md")).unwrap(),
            "edited"
        );
        std::fs::write(
            h.join("skills/good-one/SKILL.md"),
            &before["skills/good-one/SKILL.md"],
        )
        .unwrap();
        std::fs::remove_file(h.join(".mcp.json")).unwrap();
        assert!(write(&h, &t).unwrap_err().contains("is missing"));
        std::fs::write(h.join(".mcp.json"), &before[".mcp.json"]).unwrap();
        // back to what the render wrote: it is accepted again
        write(&h, &t).unwrap();
        assert_eq!(tree_on_disk(&h), before);
        // rendered content with a manifest of another format, or none
        std::fs::write(h.join(RENDER_FILE), "{\"format\":\"other/1\"}").unwrap();
        assert!(
            write(&h, &t)
                .unwrap_err()
                .contains("is not plugin-render/1")
        );
        std::fs::remove_file(h.join(RENDER_FILE)).unwrap();
        assert!(
            write(&h, &t)
                .unwrap_err()
                .contains("no flynnos-render.json")
        );
        assert!(h.join("skills/good-one/SKILL.md").exists());
        // a .git is left alone
        let g = dir("git");
        std::fs::create_dir_all(g.join(".git")).unwrap();
        std::fs::write(g.join(".git/HEAD"), "ref").unwrap();
        write(&g, &t).unwrap();
        assert_eq!(std::fs::read_to_string(g.join(".git/HEAD")).unwrap(), "ref");
        // a procedure that disappears takes its folder with it
        let mut two = Fake::default();
        two.add("good-one", &[]);
        two.add("other-one", &[]);
        write(
            &g,
            &render(&fetch(&mut two, &[]).unwrap().procs, URL).unwrap(),
        )
        .unwrap();
        assert!(g.join("skills/other-one/SKILL.md").exists());
        write(&g, &t).unwrap();
        assert!(!g.join("skills/other-one").exists());
        assert_eq!(std::fs::read_to_string(g.join(".git/HEAD")).unwrap(), "ref");
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let elsewhere = dir("elsewhere");
            // out is a link
            let l = dir("link-parent").join("out");
            symlink(&elsewhere, &l).unwrap();
            assert!(write(&l, &t).unwrap_err().contains("is a link"));
            // a managed entry is a link
            let m = dir("link-skills");
            symlink(&elsewhere, m.join("skills")).unwrap();
            assert!(write(&m, &t).unwrap_err().contains("is a link"));
            // the staging folder is a link
            let s = dir("link-stage");
            symlink(&elsewhere, s.join(STAGING)).unwrap();
            assert!(write(&s, &t).unwrap_err().contains("is a link"));
            assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());
            let _ = std::fs::remove_dir_all(&elsewhere);
            // a link below the top level: a file in a render's own folder
            // swapped for a link to a file outside
            let outside = dir("deep-outside");
            let target = outside.join("keep.txt");
            std::fs::write(&target, "keep").unwrap();
            let deep = dir("link-deep");
            write(&deep, &t).unwrap();
            let skill_md = deep.join("skills/good-one/SKILL.md");
            std::fs::remove_file(&skill_md).unwrap();
            symlink(&target, &skill_md).unwrap();
            let e = write(&deep, &t).unwrap_err();
            assert!(e.contains("is a link"), "{e}");
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
            assert!(
                std::fs::symlink_metadata(&skill_md)
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "the link was left as it was"
            );
            assert!(deep.join(".mcp.json").exists(), "nothing was deleted");
        }
        // a tree with a climbing path never reaches the disk
        let mut evil = t.clone();
        evil.files.insert("../escape.txt".into(), b"x".to_vec());
        let e = dir("escape");
        let out = e.join("out");
        assert!(write(&out, &evil).is_err());
        assert!(!e.join("escape.txt").exists());
        for x in [
            "stranger",
            "readme",
            "hand",
            "git",
            "link-parent",
            "link-skills",
            "link-stage",
            "link-deep",
            "deep-outside",
            "refused-render",
            "escape",
        ] {
            let _ = std::fs::remove_dir_all(
                std::env::temp_dir().join(format!("fc-plugin-{x}-{}", std::process::id())),
            );
        }
    }
}

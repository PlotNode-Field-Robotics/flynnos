//! An article's files: `attachment` links from the article to a blob. The same
//! filename again is a new version of that file; the newest is current.
//! Large files keep [`KEEP_VERSIONS`]; older versions are `prunable` and the
//! `prune_files` op detaches them. The bytes stay stored: nothing is deleted
//! automatically (F-104); only Flynn forgets a file (FT-1554).

use crate::kinds::{KEEP_VERSIONS, LARGE_FILE};
use flynnos_items::model::{ATTACHMENT, View};
use flynnos_links::Ref;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// One stored version of a file.
pub struct Version {
    pub link: u64,
    pub blob: String,
    pub caption: Option<String>,
    pub size: u64,
    pub mime: String,
    pub at: i64,
    pub by: String,
    /// When the owner had the file forgotten, if he did.
    pub forgotten: Option<i64>,
}

/// The files of article `id`: filename -> versions, newest first.
pub fn files(view: &View, id: u64) -> BTreeMap<String, Vec<Version>> {
    let mut m: BTreeMap<String, Vec<Version>> = BTreeMap::new();
    for l in view.links_out(id) {
        let Ref::Blob(h) = &l.to else { continue };
        if l.ty != ATTACHMENT || !l.live() {
            continue;
        }
        let name = l
            .meta
            .as_ref()
            .and_then(|x| x.get("filename"))
            .and_then(Value::as_str)
            .unwrap_or("file")
            .to_owned();
        let b = view.blobs.get(h);
        m.entry(name).or_default().push(Version {
            link: l.no,
            blob: format!("blob:sha256:{h}"),
            caption: l
                .meta
                .as_ref()
                .and_then(|x| x.get("caption"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            size: b.map_or(0, |b| b.size),
            mime: b.map(|b| b.mime.clone()).unwrap_or_default(),
            at: l.at,
            by: l.by.clone(),
            forgotten: view.forgotten_at(h),
        });
    }
    for v in m.values_mut() {
        v.sort_by_key(|a| std::cmp::Reverse(a.link));
    }
    m
}

/// The links of a file's versions that are past the keep limit (a large file
/// keeps its newest [`KEEP_VERSIONS`]; a small one keeps all).
pub fn prunable(versions: &[Version]) -> Vec<u64> {
    if versions.first().is_none_or(|v| v.size < LARGE_FILE) {
        return Vec::new();
    }
    versions
        .iter()
        .skip(KEEP_VERSIONS)
        .map(|v| v.link)
        .collect()
}

pub fn version_json(v: &Version) -> Value {
    let mut j = json!({"link": format!("LK-{}", v.link), "blob": v.blob, "size": v.size,
        "mime": v.mime, "at": v.at, "by": v.by});
    if let Some(c) = &v.caption {
        j["caption"] = json!(c);
    }
    if let Some(t) = v.forgotten {
        j["forgotten"] = json!({"at": t});
    }
    j
}

/// The most files, and older versions per file, the computed `files` lists.
const MAX_FILES_SHOWN: usize = 100;
const MAX_OLDER_SHOWN: usize = 20;

/// The computed `files` of an article.
pub fn files_json(view: &View, id: u64) -> Value {
    Value::Array(
        files(view, id)
            .into_iter()
            .take(MAX_FILES_SHOWN)
            .map(|(name, vs)| {
                let p = prunable(&vs);
                let mut j = json!({"filename": name, "current": version_json(&vs[0]),
                    "versions": vs.len()});
                if vs.len() > 1 {
                    j["older"] = Value::Array(
                        vs[1..]
                            .iter()
                            .take(MAX_OLDER_SHOWN)
                            .map(version_json)
                            .collect(),
                    );
                }
                if !p.is_empty() {
                    j["prunable"] = json!(p.iter().map(|n| format!("LK-{n}")).collect::<Vec<_>>());
                }
                j
            })
            .collect(),
    )
}

/// Blobs stored and never used: files waiting for an article (F-034: a
/// file always comes with an article). Not waiting (FT-963): an empty
/// blob, one that was ever attached (a voided ticket's log stays its
/// own), and one a record names in its fields (a procedure's SKILL.md).
pub fn waiting(view: &View) -> Vec<(String, u64)> {
    let mut used = std::collections::BTreeSet::new();
    for l in view.links.records() {
        if let Ref::Blob(h) = &l.to {
            used.insert(h.clone());
        }
    }
    for it in view.items.values() {
        for v in it.fields.values() {
            named_hashes(v, &mut used);
        }
    }
    view.blobs
        .values()
        .filter(|b| b.size > 0 && !used.contains(&b.hash))
        .filter(|b| view.forgotten_at(&b.hash).is_none())
        .map(|b| (format!("blob:sha256:{}", b.hash), b.size))
        .collect()
}

/// Every `sha256:<64 hex>` named anywhere in a field value.
fn named_hashes(v: &Value, out: &mut std::collections::BTreeSet<String>) {
    match v {
        Value::String(s) => {
            let mut rest = s.as_str();
            while let Some(i) = rest.find("sha256:") {
                rest = &rest[i + 7..];
                let hex: String = rest.chars().take(64).collect();
                if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    out.insert(hex.to_ascii_lowercase());
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| named_hashes(x, out)),
        Value::Object(m) => m.values().for_each(|x| named_hashes(x, out)),
        _ => {}
    }
}

/// The links of an article other than files, both ways: `{type, to}` for one
/// it made, `{type, from}` for one made to it (a symmetric `relates` is
/// stored with the lower id first, so it may sit either way).
pub fn links_json(view: &View, id: u64) -> Value {
    let mut v: Vec<Value> = view
        .links_out(id)
        .into_iter()
        .filter(|l| l.ty != ATTACHMENT && l.live())
        .map(|l| json!({"link": l.display(), "type": l.ty, "to": l.to.to_string()}))
        .collect();
    v.extend(
        view.backlinks(id)
            .into_iter()
            .filter(|l| l.ty != ATTACHMENT && l.live())
            .map(|l| json!({"link": l.display(), "type": l.ty, "from": l.from.to_string()})),
    );
    Value::Array(v)
}

pub fn link_ends(view: &View, id: u64) -> Vec<String> {
    let mut v: Vec<String> = view
        .links_out(id)
        .into_iter()
        .filter(|l| l.ty != ATTACHMENT && l.live())
        .map(|l| l.to.to_string())
        .collect();
    // links into the article count as shared ground too (a ticket about it)
    v.extend(
        view.backlinks(id)
            .into_iter()
            .filter(|l| l.ty != ATTACHMENT && l.live())
            .map(|l| l.from.to_string()),
    );
    v.sort();
    v.dedup();
    v
}

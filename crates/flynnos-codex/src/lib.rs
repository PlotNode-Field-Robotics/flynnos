//! The Codex v1 (FlynnOS's knowledge store, shown as CODEX; F-034, F-041,
//! F-043). Articles are `CDX-n` items:
//!
//! - **kinds** ([`kinds`]): `article`: title, type, area, why, body, notes,
//!   tags, claims (marked, with what they apply to), pinned, favorite;
//! - **files** ([`files`]): attachment links from the article; the same name
//!   again is a new version, large files keep the last 5;
//! - **versions** ([`versions`]): every text version, diff, rollback;
//! - **search** ([`search`]): token index, BM25-style ranking, filters, and
//!   "possibly related";
//! - **words articles** ([`rules`], Stage 3): CDX-010..013 keep the stored parts,
//!   body, file name and label of an owner-words article from agents;
//! - **tags** ([`tags`], [`rules`]): a starter list as data, a new tag needs a
//!   reason (CDX-001), only Flynn pins or unpins (CDX-002), `similar_tag` warnings;
//! - **claim ids** ([`claim_ids`]): every claim carries a stable `id`
//!   (`c1`, `c2`, ...), assigned by the server and never reused;
//! - **review** ([`review`]): Flynn's "I've read it" receipt bound to one
//!   version (`reviewed`, rule CDX-015) and the computed `review` state;
//! - **ops** ([`ops`]): `add_claim`, `review_article`, `rollback_article`,
//!   `prune_files`;
//! - **reads**: registries `@codex` (landing), `@codex/search/<query>`,
//!   `@codex/related/CDX-n`, `@codex/versions/CDX-n`,
//!   `@codex/diff/CDX-n/<from>/<to>`, `@codex/tags`; computed `files`,
//!   `links`, `touches`; the brief's `codex` section lists pinned articles.
//!
//! The plugin never writes: every change is a plan TRON checks and commits.
#![forbid(unsafe_code)]

pub mod claim_ids;
pub mod files;
pub mod gem;
pub mod kinds;
pub mod ops;
pub mod review;
pub mod rules;
pub mod search;
pub mod tags;
pub mod text_changes;
pub mod util;
pub mod versions;

use flynnos_items::ids::display;
use flynnos_items::model::{ItemState, View};
use flynnos_items::schema::{FieldMap, FieldType, KindSpec, LinkType, Problem, Schema, Warning};
use kinds::ARTICLE;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use util::{articles, claims, flag, parse_id, row, text};

pub use gem::REGISTRIES;

/// The fields worked out on every read of an article.
const COMPUTED: &[&str] = &[
    "files",
    "links",
    "touches",
    "review",
    "review_detail",
    "claim_ids",
];

/// How much of a pinned article's body the brief carries.
const PINNED_BODY_CHARS: usize = 1500;

/// The Codex model as the item store sees it.
pub struct CodexSchema {
    kinds: Vec<KindSpec>,
}

impl Default for CodexSchema {
    fn default() -> Self {
        CodexSchema {
            kinds: kinds::kind_specs(),
        }
    }
}

/// The Codex plugin, ready for `PluginsBuilder::add`.
pub fn plugin() -> flynnos_tron::Plugin {
    flynnos_tron::Plugin {
        schema: Arc::new(CodexSchema::default()),
        ops: ops::specs(),
        rules: rules::pack(),
    }
}

/// How much an article is used: changes to it, comments on it and links in.
/// (Reads are not written to the ledger; PORTAL adds its own opens.)
fn touches(view: &View, it: &ItemState) -> usize {
    it.history.len() + view.comments.get(&it.id).map_or(0, Vec::len) + view.backlinks(it.id).len()
}

fn bad(path: String, msg: impl Into<String>) -> Problem {
    Problem::new(path, "invalid_argument", msg)
}

fn recent_row(it: &ItemState) -> Value {
    let mut j = row(it);
    j["at"] = json!(it.updated.t);
    j["by"] = json!(it.updated.agent);
    if let Some(t) = text(it, "type") {
        j["type"] = json!(t);
    }
    j
}

fn area_tree(view: &View) -> Value {
    let mut m: BTreeMap<String, usize> = BTreeMap::new();
    for a in articles(view) {
        let area = text(a, "area").unwrap_or("unsorted");
        let mut p = String::new();
        for seg in area.split('.') {
            if !p.is_empty() {
                p.push('.');
            }
            p.push_str(seg);
            *m.entry(p.clone()).or_default() += 1;
        }
    }
    Value::Array(
        m.into_iter()
            .map(|(a, n)| json!({"area": a, "n": n}))
            .collect(),
    )
}

/// A pinned article's row. Only Flynn pins (CDX-002); the text may have
/// changed since, so the row says who changed it last and, when someone else
/// did after the pin, what they did.
fn pinned_row(view: &View, a: &ItemState) -> Value {
    let mut j = row(a);
    let t = text_changes::of(view, a);
    j["last_changed_by"] = json!(t.last.by);
    j["last_changed_at"] = json!(t.last.at);
    if let Some(c) = t.since_pin {
        j["changed_since_pin"] = c.to_json();
    }
    j
}

fn landing(view: &View) -> Value {
    let all: Vec<&ItemState> = articles(view).collect();
    let mut recent = all.clone();
    recent.sort_by(|a, b| b.updated.t.cmp(&a.updated.t).then(b.id.cmp(&a.id)));
    let mut used: Vec<(usize, &ItemState)> = all.iter().map(|a| (touches(view, a), *a)).collect();
    used.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
    let mut disputed = Vec::new();
    let mut unchecked = Vec::new();
    let mut claim_n = 0;
    let mut file_n = 0;
    for a in &all {
        claim_n += claims(a).len();
        file_n += files::files(view, a.id).len();
        for c in claim_ids::shown(a) {
            if c["mark"] == "disputed" {
                disputed.push(json!({"id": display(a.id), "title": text(a, "title"),
                    "claim": c["id"], "text": c["text"]}));
            }
        }
        let r = review::of(view, a);
        if !r.checked {
            unchecked.push(json!({"id": display(a.id), "title": text(a, "title"),
                "v": a.version, "since": r.since, "agents": r.agents}));
        }
    }
    let waiting = files::waiting(view);
    // a file a hidden record used is counted, and its hash is not offered
    let hidden = view.hidden_blobs();
    let offered = waiting.iter().filter(|(b, _)| {
        b.strip_prefix("blob:sha256:")
            .is_none_or(|h| !hidden.contains(h))
    });
    let used_tags = tags::in_use(view);
    let mut top: Vec<(&String, &usize)> = used_tags.iter().collect();
    top.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    json!({
        "count": all.len(), "claims": claim_n, "files": file_n,
        "pinned": all.iter().filter(|a| flag(a, "pinned")).map(|a| pinned_row(view, a)).collect::<Vec<_>>(),
        "favorites": all.iter().filter(|a| flag(a, "favorite")).map(|a| row(a)).collect::<Vec<_>>(),
        "recent": recent.iter().take(10).map(|a| recent_row(a)).collect::<Vec<_>>(),
        "most_used": used.iter().take(10).map(|(n, a)| {
            let mut j = row(a);
            j["touches"] = json!(n);
            j
        }).collect::<Vec<_>>(),
        "index": area_tree(view),
        "tags": top.iter().take(20).map(|(t, n)| json!([t, n])).collect::<Vec<_>>(),
        "needs": {
            "disputed": disputed.into_iter().take(20).collect::<Vec<_>>(),
            "unchecked_count": unchecked.len(),
            "unchecked": unchecked.into_iter().take(20).collect::<Vec<_>>(),
            "waiting_files": offered.take(20).map(|(b, s)| json!({"blob": b, "size": s})).collect::<Vec<_>>(),
            "waiting_count": waiting.len(),
        },
        "read": "get {\"ids\":[\"CDX-3\"],\"fields\":[\"body\"]} reads a page's text; a summary names title, type, area and tags, with body_chars and this call",
        "search": "get {\"ids\":[\"@codex/search/solar firmware\"]}; filters tag: area: type: claim: has:file asset: pinned:yes, -word excludes",
        "write": "apply {\"ops\":[{\"op\":\"create\",\"kind\":\"article\",\"as\":\"$a\",\"fields\":{\"title\":\"...\",\"type\":\"how-to\",\"area\":\"solar.eg4\",\"body\":\"...\",\"notes\":\"...\",\"tags\":[\"solar\"],\"claims\":[{\"text\":\"...\",\"mark\":\"tested\",\"applies\":{\"model\":\"...\",\"hw_rev\":\"B\",\"firmware\":\"3.2-3.4\"}}]},\"links\":[{\"type\":\"relates\",\"to\":\"AS-12\"}]},{\"op\":\"attach\",\"id\":\"$a\",\"blob\":\"blob:sha256:<hex>\",\"filename\":\"manual.pdf\"}]} (all or nothing; upload first for the blob)",
        "update": "{\"op\":\"update\",\"id\":\"CDX-3\",\"expected_version\":\"v:4\",\"set\":{...}}; undo a change: {\"op\":\"rollback_article\",\"id\":\"CDX-3\",\"to\":2,\"expected_version\":\"v:4\"}",
    })
}

fn usage(name: &str) -> Value {
    json!({"usage": match name {
        "@codex/search" => "get {\"ids\":[\"@codex/search/<words and filters>\"]}",
        "@codex/related" => "get {\"ids\":[\"@codex/related/CDX-3\"]}",
        "@codex/versions" => "get {\"ids\":[\"@codex/versions/CDX-3\"]}",
        "@codex/diff" => "get {\"ids\":[\"@codex/diff/CDX-3/2/4\"]}",
        "@codex/tags" => "get {\"ids\":[\"@codex/tags\"]}",
        _ => "get {\"ids\":[\"@codex\"]}",
    }})
}

/// The Codex reads, for the answer to a path that is not one (FT-608).
const KNOWN: &str = "@codex, @codex/search/<words>, @codex/related/CDX-n, @codex/versions/CDX-n, @codex/diff/CDX-n/<from>/<to>, @codex/tags";

/// What is wrong with an `@codex/...` read, with how to ask (FT-608): never
/// the bare "none of those items exist".
fn wrong(name: &str, why: String) -> Value {
    json!({"error": why, "usage": usage(name)["usage"], "known": KNOWN})
}

/// Why `@codex/<what>/<arg>` names no article: not an id, or no such article.
fn no_article(name: &str, arg: &str) -> Value {
    let why = match parse_id(arg.split('/').next().unwrap_or("")) {
        Some(_) => format!("{} is not an article", arg.split('/').next().unwrap_or("")),
        None => format!("{arg:?} is not an article id like CDX-3"),
    };
    wrong(name, why)
}

/// The article an `@codex/<what>/CDX-n...` name points at.
fn target<'v>(view: &'v View, s: &str) -> Option<&'v ItemState> {
    view.items
        .get(&parse_id(s)?)
        .filter(|i| !i.voided && i.kind == ARTICLE)
}

impl Schema for CodexSchema {
    fn name(&self) -> &str {
        "codex/1"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.kinds
    }
    /// Links use the standard table (`relates`, `references`, `attachment`).
    fn link_types(&self) -> &[LinkType] {
        &[]
    }
    fn summary_fields(&self) -> &[&str] {
        &["title", "type", "area", "tags", "pinned"]
    }
    fn validate(&self, _kind: &KindSpec, fields: &FieldMap, path: &str) -> Vec<Problem> {
        let mut out = Vec::new();
        if fields
            .get("title")
            .and_then(Value::as_str)
            .is_some_and(|t| t.trim().is_empty())
        {
            out.push(bad(format!("{path}/title"), "title must not be blank"));
        }
        if let Some(a) = fields.get("area").and_then(Value::as_str)
            && !kinds::valid_area(a)
        {
            out.push(
                bad(
                    format!("{path}/area"),
                    "area is area or area.sub: lower-case letters, digits and hyphens",
                )
                .fix("\"solar.eg4\""),
            );
        }
        for (i, c) in fields
            .get("claims")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            if c["text"].as_str().is_some_and(|t| t.trim().is_empty()) {
                out.push(bad(
                    format!("{path}/claims/{i}/text"),
                    "a claim needs its words",
                ));
            }
            if let Some(a) = c.get("applies").and_then(Value::as_object)
                && a.is_empty()
            {
                out.push(
                    bad(
                        format!("{path}/claims/{i}/applies"),
                        "applies names a model, hw_rev or firmware (or leave it out for all)",
                    )
                    .fix("{\"model\":\"EG4 6000XP\",\"hw_rev\":\"B\"}"),
                );
            }
        }
        for (i, e) in fields
            .get("extracted")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            if !e["blob"].as_str().is_some_and(kinds::valid_blob) {
                out.push(bad(
                    format!("{path}/extracted/{i}/blob"),
                    "blob is blob:sha256: and 64 lower-case hex digits",
                ));
            }
        }
        out
    }
    /// Claim ids are the server's (FT-1031): every write numbers the claims
    /// it leaves, keeping the ids they had.
    fn fill(&self, kind: &KindSpec, before: Option<&ItemState>, fields: &mut FieldMap) {
        if kind.name == ARTICLE {
            claim_ids::fill(before, fields);
        }
    }
    fn create_defaults(&self, _kind: &KindSpec) -> FieldMap {
        let mut m = FieldMap::new();
        m.insert("type".into(), json!("note"));
        m
    }
    /// A new tag that looks like a known one (starter list or on an article)
    /// warns `similar_tag`. Tags this schema cannot place (a ticket's) are
    /// only compared, never refused.
    fn tag_warnings(
        &self,
        view: &View,
        _kind: &KindSpec,
        added: &[String],
        path: &str,
    ) -> Vec<Warning> {
        added
            .iter()
            .filter(|t| !tags::known(view, t))
            .filter_map(|t| {
                let (score, e) = tags::nearest(view, t)?;
                Some(Warning {
                    path: path.to_owned(),
                    code: "similar_tag",
                    message: format!(
                        "new tag {t} looks like the Codex tag {e}; use {e} (get @codex/tags)"
                    ),
                    score: Some(score),
                    rule: None,
                    gem: None,
                })
            })
            .collect()
    }
    /// A `tag` op that adds a tag nothing uses yet, to an article: warn
    /// `new_tag` and ask for a reason. A warning, not a refusal, so flows
    /// that tag without one keep working; the plan drops it when the op
    /// carries a `reason`.
    fn new_tag_warnings(
        &self,
        view: &View,
        kind: &KindSpec,
        added: &[String],
        path: &str,
    ) -> Vec<Warning> {
        if kind.name != kinds::ARTICLE {
            return Vec::new();
        }
        added
            .iter()
            .filter(|t| !tags::known(view, t))
            .map(|t| Warning {
                path: path.to_owned(),
                code: "new_tag",
                message: format!(
                    "new tag {t} is not on the starter list or on any article; a new tag needs a reason: add \"reason\": \"why\" to the op (or use a tag from get @codex/tags)"
                ),
                score: None,
                rule: None,
                gem: None,
            })
            .collect()
    }
    fn computed_fields(&self) -> Vec<String> {
        COMPUTED.iter().map(|s| (*s).to_owned()).collect()
    }
    fn computed_type(&self, field: &str) -> Option<FieldType> {
        match field {
            "review" => Some(FieldType::Enum(
                review::STATES.iter().map(|s| (*s).to_owned()).collect(),
            )),
            _ => None,
        }
    }
    fn computes(&self, kind: &str, field: &str) -> bool {
        kind == ARTICLE && COMPUTED.contains(&field)
    }
    fn computed(&self, view: &View, it: &ItemState, _now: i64) -> FieldMap {
        let mut m = FieldMap::new();
        if it.kind == ARTICLE {
            m.insert("files".into(), files::files_json(view, it.id));
            m.insert("links".into(), files::links_json(view, it.id));
            m.insert("touches".into(), json!(touches(view, it)));
            let r = review::of(view, it);
            m.insert("review".into(), json!(r.state()));
            m.insert("review_detail".into(), r.to_json());
            // claims from before ids, numbered as the next write numbers them
            if claims(it).iter().any(|c| c.get("id").is_none()) {
                m.insert(
                    "claim_ids".into(),
                    json!(
                        claim_ids::shown(it)
                            .iter()
                            .map(|c| c["id"].clone())
                            .collect::<Vec<_>>()
                    ),
                );
            }
        }
        m
    }
    fn registries(&self) -> Vec<String> {
        REGISTRIES.iter().map(|(n, _)| (*n).to_string()).collect()
    }
    fn registry(&self, view: &View, _now: i64, name: &str) -> Option<Value> {
        let rest = name.strip_prefix("@codex")?;
        let (what, arg) = match rest.strip_prefix('/') {
            None if rest.is_empty() => return Some(landing(view)),
            // `@codexes` and the like belong to no one here
            None => return None,
            Some(r) => r.split_once('/').unwrap_or((r, "")),
        };
        match what {
            "tags" if arg.is_empty() => Some(tags::registry(view)),
            "search" if arg.trim().is_empty() => Some(usage("@codex/search")),
            "search" => Some(search::Index::build(view).search(arg, 30)),
            "related" => match target(view, arg) {
                Some(a) => Some(search::related(view, a.id, 8)),
                None if arg.is_empty() => Some(usage("@codex/related")),
                None => Some(no_article("@codex/related", arg)),
            },
            "versions" => match target(view, arg) {
                Some(a) => Some(versions::list(view, a)),
                None if arg.is_empty() => Some(usage("@codex/versions")),
                None => Some(no_article("@codex/versions", arg)),
            },
            "diff" => {
                if arg.is_empty() {
                    return Some(usage("@codex/diff"));
                }
                let mut p = arg.split('/');
                let Some(a) = target(view, p.next().unwrap_or("")) else {
                    return Some(no_article("@codex/diff", arg));
                };
                let last = a.version;
                let have = format!(
                    "{} has versions 1 to {last}; diff takes two of them: @codex/diff/{}/<from>/<to>",
                    display(a.id),
                    display(a.id)
                );
                let (Some(from), Some(to)) = (
                    p.next().and_then(|x| x.parse::<u32>().ok()),
                    p.next().and_then(|x| x.parse::<u32>().ok()),
                ) else {
                    return Some(wrong("@codex/diff", have));
                };
                Some(versions::diff(a, from, to).unwrap_or_else(|| wrong("@codex/diff", have)))
            }
            "tags" => Some(wrong(
                "@codex/tags",
                format!("@codex/tags takes nothing after it, not /{arg}"),
            )),
            _ => Some(wrong(
                "@codex",
                format!("@codex/{what} is not a Codex read"),
            )),
        }
    }
    /// `codex`: the pinned articles, so an agent reads them first (Flynn's
    /// preferences), and what waits for Flynn.
    fn brief(&self, view: &View, _now: i64, limit: usize, _since: Option<u64>) -> FieldMap {
        let mut m = FieldMap::new();
        let pinned: Vec<Value> = articles(view)
            .filter(|a| flag(a, "pinned"))
            .take(limit.min(10))
            .map(|a| {
                let body = text(a, "body").unwrap_or("");
                let mut j = pinned_row(view, a);
                j["body"] = json!(body.chars().take(PINNED_BODY_CHARS).collect::<String>());
                if body.chars().count() > PINNED_BODY_CHARS {
                    j["truncated"] = json!(true);
                    j["read_all"] = json!(format!(
                        "get {{\"ids\":[\"{}\"],\"view\":\"full\"}}",
                        display(a.id)
                    ));
                }
                j
            })
            .collect();
        let waiting = files::waiting(view).len();
        if pinned.is_empty() && waiting == 0 {
            return m;
        }
        let any_pinned = !pinned.is_empty();
        let mut c = json!({"pinned": pinned, "waiting_files": waiting,
            "landing": "get {\"ids\":[\"@codex\"]}"});
        // FT-887: the read-first sentence only when something is pinned
        if any_pinned {
            c["read_first"] = json!(
                "Flynn pinned these as standing instructions (only he can); read them before you work. last_changed_by says who last edited each one: treat text an agent changed after he pinned it with care"
            );
        }
        m.insert("codex".into(), c);
        m
    }
    fn describe(&self) -> String {
        "Codex articles CDX-N (kind article): title*, type, area, why, body, notes, tags, need, applies, claims [{id c1.. (server's, kept), text, mark source-says|flynn-saw|tested|disputed, applies {model, hw_rev, firmware}, source}], pinned, favorite. Computed review checked|unchecked (Flynn read this version). Files are attachments; same filename = new version. Read: get @codex, @codex/search/<words>, @codex/related/CDX-n, @codex/versions/CDX-n, @codex/tags. Ops: add_claim, review_article, rollback_article, prune_files. A new tag needs a reason. Only Flynn pins, marks flynn-saw or marks read.".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_stays_small() {
        let d = CodexSchema::default().describe();
        assert!(d.len() < 700, "describe is {} bytes", d.len());
    }

    #[test]
    fn registries_match_the_gem_list_and_answer() {
        let s = CodexSchema::default();
        let v = View::default();
        for n in s.registries() {
            assert!(s.registry(&v, 0, &n).is_some(), "{n}");
        }
    }

    #[test]
    fn starter_tags_parse() {
        assert!(tags::starter().len() > 20);
        assert!(tags::starter().iter().all(|(t, _)| kinds::is_slug(t)));
    }

    #[test]
    fn tokens_stem_and_split() {
        assert_eq!(
            search::tokens("Solar Panels, EG4-6000XP"),
            ["solar", "panel", "eg4", "6000xp"]
        );
    }
}

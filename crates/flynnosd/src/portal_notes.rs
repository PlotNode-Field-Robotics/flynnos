//! Notes for the Portal (FT-862, F-085): the daemon's side of
//! `GET /api/v1/notes` and `GET /api/v1/notes/{id}`.
//!
//! Read from the item store's read model. A list row says who wrote the note
//! (`author`, worked out from the ledger, never from a field; `mine` is true
//! when that is Flynn), its title or, when it has none, its first line, a
//! short preview, its tags, whether it is pinned or archived, whom an agent
//! wrote it for, how many tick boxes are ticked, how many photos it has, and
//! what it is about. One note adds its whole body, its files, the links that
//! can be taken away, how many versions it has, and the notes written about
//! it (an agent's note about Flynn's note is shown under his words), and the
//! tickets made from its lines (`sparked` links, with the quoted line).
//!
//! The same limits as the item page: an `about` end is listed only when the
//! Portal may show it (it exists, is not voided, is not a hidden kind), and a
//! file only when the download route would serve it. Notes are Flynn's own
//! words or written for him, and go only to his own signed-in session.

use crate::portal_find::{HIDDEN_KINDS, TITLE_FIELDS, clip, plain_str};
use crate::portal_item::attachments_of;
use flynnos_items::ids::{MAX_NUM, display, make_id};
use flynnos_items::model::{ItemState, View};
use flynnos_items::plan::parse_id;
use flynnos_items::schema::Schema;
use flynnos_items::store::ItemReader;
use flynnos_portal_api::{MAX_NOTES, NoteQuery, NoteSource};
use flynnos_records::kinds::{NOTE, NOTE_PREFIX};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const MAX_TITLE: usize = 200;
const MAX_LINE: usize = 120;
const MAX_PREVIEW: usize = 300;
const MAX_ABOUT: usize = 50;
const MAX_TAGS: usize = 20;
const MAX_TAG: usize = 60;
/// The link type a note uses for what it is about.
const ABOUT: &str = "about";
/// The link type from a note to a ticket made from one of its lines (FT-866).
const SPARKED: &str = "sparked";
/// The longest quoted line a `sparked` link's anchor is shown with.
const MAX_QUOTE: usize = 2_000;

/// The notes over the store's read model.
pub struct StoreNotes<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
}

impl<S: disc::Store> StoreNotes<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>) -> Self {
        StoreNotes { reader }
    }
}

impl<S: disc::Store + Send + Sync + 'static> NoteSource for StoreNotes<S>
where
    S::Error: std::fmt::Debug,
{
    fn list(&self, q: &NoteQuery) -> Value {
        let schema = self.reader.schema().clone();
        self.reader.read(|v, _| list_of(v, &*schema, q))
    }

    fn note(&self, id: &str) -> Option<Value> {
        let schema = self.reader.schema().clone();
        let n = parse_id(&*schema, id).ok()?;
        self.reader.read(|v, _| one(v, &*schema, n))
    }
}

/// The live notes, newest number first.
fn notes(v: &View) -> impl Iterator<Item = &ItemState> {
    let id = |n: u64| make_id(NOTE_PREFIX, n);
    id(1)
        .zip(id(MAX_NUM))
        .into_iter()
        .flat_map(|(lo, hi)| v.items.range(lo..=hi).rev())
        .map(|(_, it)| it)
        .filter(|it| it.kind == NOTE && !it.voided)
}

fn text<'a>(it: &'a ItemState, f: &str) -> Option<&'a str> {
    it.fields.get(f).and_then(Value::as_str)
}

fn flag(it: &ItemState, f: &str) -> bool {
    it.fields.get(f).and_then(Value::as_bool).unwrap_or(false)
}

fn tags(it: &ItemState) -> Vec<String> {
    it.fields
        .get("tags")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(MAX_TAGS)
        .map(|t| clip(t, MAX_TAG))
        .collect()
}

/// The first line of the body with any list or heading marks taken off: what
/// stands for the title when there is none (as in Apple Notes).
fn first_line(body: &str) -> String {
    let line = body.lines().map(str::trim).find(|l| !l.is_empty());
    let line = line.unwrap_or("");
    let line = line.trim_start_matches('#').trim_start();
    let line = ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "- ", "* "]
        .iter()
        .find_map(|p| line.strip_prefix(p))
        .unwrap_or(line);
    clip(line.trim(), MAX_LINE)
}

/// Tick boxes in the body: `(ticked, all)`.
fn ticks(body: &str) -> (usize, usize) {
    let mut done = 0;
    let mut all = 0;
    for l in body.lines() {
        let l = l.trim_start();
        let rest = l.strip_prefix("- ").or_else(|| l.strip_prefix("* "));
        match rest.and_then(|r| r.get(..3)) {
            Some("[ ]") => all += 1,
            Some("[x]" | "[X]") => {
                all += 1;
                done += 1;
            }
            _ => {}
        }
    }
    (done, all)
}

/// The title an item shows in a note's About strip.
fn title_of(schema: &dyn Schema, it: &ItemState) -> Option<String> {
    if it.kind == NOTE {
        let t = text(it, "title").filter(|t| !t.trim().is_empty());
        return Some(t.map_or_else(
            || first_line(text(it, "body").unwrap_or("")),
            |t| clip(t, MAX_TITLE),
        ));
    }
    let spec = schema.kind(&it.kind)?;
    TITLE_FIELDS
        .iter()
        .find_map(|f| plain_str(spec, it, f))
        .map(|t| clip(t, MAX_TITLE))
}

/// The items a note is about that the Portal may show, with the link record.
fn about_of(v: &View, schema: &dyn Schema, n: u64) -> Vec<Value> {
    v.links_out(n)
        .into_iter()
        .filter(|r| r.live() && r.ty == ABOUT)
        .filter_map(|r| {
            let id = flynnos_items::model::id_of_ref(&r.to)?;
            let it = v.items.get(&id)?;
            if it.voided || HIDDEN_KINDS.contains(&it.kind.as_str()) {
                return None;
            }
            Some(json!({
                "id": display(id),
                "kind": it.kind,
                "title": title_of(schema, it),
                "link": r.display(),
            }))
        })
        .take(MAX_ABOUT)
        .collect()
}

/// The tickets made from note `n` (live `sparked` links to items the Portal
/// may show), each with the line it quotes when the link's anchor has one,
/// so the Notes screen can mark the line "→ FT-n" without touching the note.
fn sparked_of(v: &View, schema: &dyn Schema, n: u64) -> Vec<Value> {
    v.links_out(n)
        .into_iter()
        .filter(|r| r.live() && r.ty == SPARKED)
        .filter_map(|r| {
            let id = flynnos_items::model::id_of_ref(&r.to)?;
            let it = v.items.get(&id)?;
            if it.voided || HIDDEN_KINDS.contains(&it.kind.as_str()) {
                return None;
            }
            let quote = r
                .anchor
                .as_ref()
                .and_then(|a| a.get("quote"))
                .and_then(Value::as_str)
                .filter(|q| q.chars().count() <= MAX_QUOTE);
            Some(json!({
                "id": display(id),
                "kind": it.kind,
                "title": title_of(schema, it),
                "status": text(it, "status"),
                "quote": quote,
                "link": r.display(),
            }))
        })
        .take(MAX_ABOUT)
        .collect()
}

/// Is note `n` about item `about` (a live `about` link)?
fn is_about(v: &View, n: u64, about: u64) -> bool {
    v.links_out(n)
        .into_iter()
        .any(|r| r.live() && r.ty == ABOUT && flynnos_items::model::id_of_ref(&r.to) == Some(about))
}

fn row(v: &View, schema: &dyn Schema, it: &ItemState) -> Value {
    let body = text(it, "body").unwrap_or("");
    let (done, all) = ticks(body);
    let photos = attachments_of(v, it.id)
        .iter()
        .filter(|a| a["mime"].as_str().is_some_and(|m| m.starts_with("image/")))
        .filter(|a| a["forgotten"].is_null())
        .count();
    let mine = flynnos_records::note_by_flynn(v, it);
    json!({
        "id": display(it.id),
        "v": flynnos_items::engine::version_token(it.version),
        "title": text(it, "title").filter(|t| !t.trim().is_empty()).map(|t| clip(t, MAX_TITLE)),
        "first_line": first_line(body),
        "preview": clip(body, MAX_PREVIEW),
        "tags": tags(it),
        "pinned": flag(it, "pinned"),
        "archived": flag(it, "archived"),
        "for": text(it, "for"),
        "label": text(it, "label"),
        "source": text(it, "source"),
        "author": flynnos_records::note_author(v, it),
        "mine": mine,
        "ticks": {"done": done, "all": all},
        "photos": photos,
        "about": about_of(v, schema, it.id),
        "created_ms": it.created.t,
        "updated_ms": it.updated.t,
    })
}

/// Does the note have every word of `q` (any case) in its title, body or tags?
fn matches(it: &ItemState, words: &[String]) -> bool {
    if words.is_empty() {
        return true;
    }
    let mut hay = String::new();
    for f in ["title", "body"] {
        hay.push_str(text(it, f).unwrap_or(""));
        hay.push('\n');
    }
    hay.push_str(&tags(it).join(" "));
    let hay = hay.to_lowercase();
    words.iter().all(|w| hay.contains(w.as_str()))
}

fn list_of(v: &View, schema: &dyn Schema, q: &NoteQuery) -> Value {
    let about = match q.about.as_deref().map(|a| parse_id(schema, a)) {
        None => None,
        Some(Ok(n)) => Some(n),
        // an id of a kind the model does not know: no note is about it
        Some(Err(_)) => return json!({"count": 0, "notes": [], "truncated": false, "tags": []}),
    };
    // notes about a hidden kind are never listed by it (RL-53), nor by a voided item
    if let Some(a) = about
        && v.items
            .get(&a)
            .is_none_or(|it| it.voided || HIDDEN_KINDS.contains(&it.kind.as_str()))
    {
        return json!({"count": 0, "notes": [], "truncated": false, "tags": []});
    }
    let words: Vec<String> =
        q.q.as_deref()
            .unwrap_or("")
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
    let who = q.who.as_deref().unwrap_or("all");
    let mut tag_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut picked: Vec<&ItemState> = Vec::new();
    for it in notes(v) {
        if flag(it, "archived") != q.archived {
            continue;
        }
        let mine = flynnos_records::note_by_flynn(v, it);
        let keep = match who {
            "mine" => mine,
            "agents" => !mine,
            "for_me" => !mine && text(it, "for") == Some("flynn"),
            _ => true,
        };
        if !keep || about.is_some_and(|a| !is_about(v, it.id, a)) {
            continue;
        }
        // the tag chips count what the other filters leave
        for t in tags(it) {
            *tag_counts.entry(t).or_default() += 1;
        }
        if q.tag.as_ref().is_some_and(|t| !tags(it).contains(t)) || !matches(it, &words) {
            continue;
        }
        picked.push(it);
    }
    // pinned first, then the most recently changed
    picked.sort_by(|a, b| {
        flag(b, "pinned")
            .cmp(&flag(a, "pinned"))
            .then(b.updated.t.cmp(&a.updated.t))
            .then(b.id.cmp(&a.id))
    });
    let truncated = picked.len() > MAX_NOTES;
    let rows: Vec<Value> = picked
        .into_iter()
        .take(MAX_NOTES)
        .map(|it| row(v, schema, it))
        .collect();
    let tags: Vec<Value> = tag_counts
        .into_iter()
        .map(|(tag, count)| json!({"tag": tag, "count": count}))
        .collect();
    json!({"count": rows.len(), "notes": rows, "truncated": truncated, "tags": tags})
}

fn one(v: &View, schema: &dyn Schema, n: u64) -> Option<Value> {
    let it = v.items.get(&n).filter(|it| it.kind == NOTE && !it.voided)?;
    let mut out = row(v, schema, it);
    let about_me: Vec<Value> = notes(v)
        .filter(|o| o.id != n && is_about(v, o.id, n))
        .take(MAX_ABOUT)
        .map(|o| row(v, schema, o))
        .collect();
    let o = out.as_object_mut()?;
    o.insert("body".into(), json!(text(it, "body").unwrap_or("")));
    o.insert("attachments".into(), json!(attachments_of(v, n)));
    o.insert("versions".into(), json!(it.version));
    o.insert("notes_about".into(), json!(about_me));
    o.insert("sparked".into(), json!(sparked_of(v, schema, n)));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_line_drops_list_and_heading_marks() {
        assert_eq!(first_line("\n\n# Shed ideas\nmore"), "Shed ideas");
        assert_eq!(first_line("- [ ] measure the wall"), "measure the wall");
        assert_eq!(first_line("  * hooks"), "hooks");
        assert_eq!(first_line(""), "");
    }

    #[test]
    fn tick_boxes_are_counted() {
        let body = "Buy\n- [ ] hooks\n- [x] screws\n  * [X] glue\n- plain\n[ ] not a box";
        assert_eq!(ticks(body), (2, 3));
    }
}

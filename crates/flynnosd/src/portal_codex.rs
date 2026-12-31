//! The Codex landing for the Portal (Codex C3, FT-1030): the daemon's side of
//! `GET /api/v1/codex`.
//!
//! One card per live article, cut from the item page's own article view
//! ([`render_card`]): so a card carries nothing the article's page would not show
//! (no sensitive field, no hidden-kind id, only files the download route
//! serves), and the same clipping. A card holds the title, type, area, tags,
//! pinned and favourite, when and by whom it last changed, the main picture
//! (the first picture attached, as the reader picks it), how many photos,
//! PDFs and other files it has, its claims (words, mark, what they apply to,
//! source: the page works out "sources differ" from them, as the reader
//! does), and whether Flynn has read this version (`review`, the Codex's
//! computed state).
//!
//! With words, `search` is the Codex search (`@codex/search`): the hit ids in
//! rank order, each with its snippet, scrubbed like the page's text. A hit
//! the page may not show is left out. `waiting_files` is how many uploaded
//! files wait for an article (`@codex`); `removed_files` how many stored files
//! are on nothing because they were taken off something (FT-1554).

use crate::portal_find::clip;
use crate::portal_item::{hidden_prefixes, render_card, scrub};
use flynnos_items::model::View;
use flynnos_items::schema::Schema;
use flynnos_items::store::ItemReader;
use flynnos_portal_api::CodexSource;
use serde_json::{Value, json};

/// The Codex article kind.
const ARTICLE: &str = "article";
/// The most cards in one answer (the Codex holds tens to hundreds).
const MAX_CARDS: usize = 2000;
/// The most claims a card carries (the page counts marks and differences).
const MAX_CARD_CLAIMS: usize = 60;
/// The media types the page draws in place (the reader's own list).
const PICTURE: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];
const PDF: &str = "application/pdf";
const MAX_SNIPPET: usize = 200;

/// The landing over the store's read model.
pub struct StoreCodex<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
}

impl<S: disc::Store> StoreCodex<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>) -> Self {
        StoreCodex { reader }
    }
}

impl<S: disc::Store + Send + Sync + 'static> CodexSource for StoreCodex<S>
where
    S::Error: std::fmt::Debug,
{
    fn landing(&self, q: Option<&str>) -> Value {
        let schema = self.reader.schema().clone();
        self.reader.read(|v, now| landing(&*schema, v, now, q))
    }
}

/// The media type without parameters, lower case.
fn mime_of(f: &Value) -> String {
    f["mime"]
        .as_str()
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn is_picture(f: &Value) -> bool {
    PICTURE.contains(&mime_of(f).as_str())
}

/// The 64 hex digits of `blob:sha256:<hex>`.
fn hex_of(blob: &str) -> Option<&str> {
    let h = blob.strip_prefix("blob:sha256:")?;
    (h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then_some(h)
}

/// One card, cut from the article's page answer. `review` is the article's
/// computed review state, `by` who changed it last.
pub(crate) fn card(page: &Value, review: Option<&str>, by: &str) -> Value {
    let a = &page["article"];
    let files: &[Value] = a["files"].as_array().map_or(&[], Vec::as_slice);
    // a forgotten file is no picture and no PDF any more
    let files: Vec<&Value> = files.iter().filter(|f| f["forgotten"].is_null()).collect();
    // the main picture: the one `cover` names; without it (or when no such
    // picture is attached) the first picture attached
    let key = |n: &str| n.trim().to_lowercase();
    let order: Vec<String> = page["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x["filename"].as_str())
        .map(key)
        .collect();
    let rank = |name: &str| {
        order
            .iter()
            .position(|n| *n == key(name))
            .unwrap_or(usize::MAX)
    };
    let cover = a["cover"].as_str().map(key);
    let hero = files
        .iter()
        .copied()
        .filter(|f| is_picture(f))
        .filter(|f| f["blob"].as_str().and_then(hex_of).is_some())
        .min_by_key(|f| {
            let name = f["name"].as_str().unwrap_or("");
            (cover.as_deref() != Some(key(name).as_str()), rank(name))
        })
        .map(|f| {
            json!({
                "hex": f["blob"].as_str().and_then(hex_of),
                "name": f["name"],
                "caption": f["caption"],
            })
        });
    let photos = files.iter().filter(|f| is_picture(f)).count();
    let pdfs = files.iter().filter(|f| mime_of(f) == PDF).count();
    let claims: Vec<Value> = a["claims"]
        .as_array()
        .into_iter()
        .flatten()
        .take(MAX_CARD_CLAIMS)
        .map(|c| {
            json!({
                "text": c["text"],
                "mark": c["mark"],
                "applies": c["applies"],
                "source": c["source"],
            })
        })
        .collect();
    json!({
        "id": page["id"],
        "v": page["v"],
        "title": page["title"],
        "type": a["type"],
        "area": a["area"],
        "why": a["why"],
        "tags": a["tags"],
        "pinned": a["pinned"],
        "favorite": a["favorite"],
        "changed_since_pin": a["changed_since_pin"],
        "updated": page["updated"],
        "by": by,
        "hero": hero,
        "photos": photos,
        "pdfs": pdfs,
        "files": files.len(),
        "claims": claims,
        "review": review,
    })
}

fn landing(schema: &dyn Schema, v: &View, now: i64, q: Option<&str>) -> Value {
    let mut cards: Vec<Value> = Vec::new();
    let mut articles: Vec<_> = v
        .items
        .values()
        .filter(|it| it.kind == ARTICLE && !it.voided)
        .collect();
    // newest change first
    articles.sort_by(|a, b| b.updated.t.cmp(&a.updated.t).then(b.id.cmp(&a.id)));
    for it in articles.into_iter().take(MAX_CARDS) {
        let Some(page) = render_card(schema, v, it.id) else {
            continue;
        };
        let review = flynnos_codex::review::of(v, it).state();
        cards.push(card(&page, Some(review), &it.updated.agent));
    }
    let waiting = schema
        .registry(v, now, "@codex")
        .and_then(|l| l["needs"]["waiting_count"].as_u64())
        .unwrap_or(0);
    let removed = v.unused_blobs().len() - v.never_used_blobs().len();
    let mut out = json!({
        "count": cards.len(),
        "waiting_files": waiting,
        "removed_files": removed,
    });
    if let Some(q) = q.map(str::trim).filter(|q| !q.is_empty()) {
        out["search"] = search(schema, v, now, q, &cards);
    }
    out["cards"] = Value::Array(cards);
    out
}

/// The Codex search over `q`: hit ids in rank order with snippets, only for
/// articles that have a card.
fn search(schema: &dyn Schema, v: &View, now: i64, q: &str, cards: &[Value]) -> Value {
    let Some(r) = schema.registry(v, now, &format!("@codex/search/{q}")) else {
        return json!({"query": q, "count": 0, "hits": []});
    };
    let hidden = hidden_prefixes(schema);
    let hits: Vec<Value> = r["hits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|h| {
            h["id"]
                .as_str()
                .is_some_and(|id| cards.iter().any(|c| c["id"] == id))
        })
        .map(|h| {
            json!({
                "id": h["id"],
                "snippet": h["snippet"].as_str().map(|s| scrub(&clip(s, MAX_SNIPPET), &hidden)),
            })
        })
        .collect();
    let words = |k: &str| -> Value {
        r.get(k)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .take(12)
                    .map(|s| json!(clip(s, 60)))
                    .collect::<Vec<_>>()
            })
            .map_or(Value::Null, Value::Array)
    };
    json!({
        "query": clip(q, 300),
        "count": r["count"].as_u64().unwrap_or(hits.len() as u64),
        "hits": hits,
        "partial": r["partial"].as_bool().unwrap_or(false),
        "ignored": words("ignored"),
        "searched_as_words": words("searched_as_words"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Value {
        let pic = |name: &str, h: char, mime: &str| {
            json!({"name": name, "blob": format!("blob:sha256:{}", h.to_string().repeat(64)),
                   "mime": mime, "size": 10, "caption": null})
        };
        json!({
            "id": "CDX-4", "v": "v:3", "title": "Synthetic meter", "updated": 5,
            "attachments": [
                {"filename": "manual.pdf"}, {"filename": "back.jpg"}, {"filename": "front.png"}
            ],
            "article": {
                "type": "device", "area": "lab.meters", "why": "why text", "tags": ["lab"],
                "pinned": false, "favorite": true,
                // the server lists files by name; the hero is by attach order
                "files": [
                    pic("back.jpg", 'b', "image/jpeg"),
                    pic("front.png", 'f', "image/png; x=1"),
                    pic("manual.pdf", 'a', "application/pdf"),
                    pic("notes.txt", 'c', "text/plain"),
                ],
                "claims": [
                    {"text": "Reads 5 per s", "mark": "source-says", "applies": {}, "source": "manual", "at": 1},
                    {"text": "Reads 3 per s", "mark": null, "applies": {"model": "X"}, "source": null, "at": 2},
                ],
            }
        })
    }

    #[test]
    fn a_card_takes_the_first_attached_picture_and_counts_files() {
        let c = card(&page(), Some("unchecked"), "helper-a");
        assert_eq!(c["id"], "CDX-4");
        assert_eq!(c["hero"]["name"], "back.jpg");
        assert_eq!(c["hero"]["hex"], "b".repeat(64));
        assert_eq!(c["photos"], 2);
        assert_eq!(c["pdfs"], 1);
        assert_eq!(c["files"], 4);
        assert_eq!(c["review"], "unchecked");
        assert_eq!(c["by"], "helper-a");
        assert_eq!(c["area"], "lab.meters");
        assert_eq!(c["claims"].as_array().unwrap().len(), 2);
        // a claim keeps only what the page uses
        assert!(c["claims"][0].get("at").is_none());
        assert_eq!(c["claims"][1]["applies"]["model"], "X");
    }

    #[test]
    fn the_chosen_cover_wins_and_a_missing_one_falls_back() {
        let mut p = page();
        p["article"]["cover"] = json!(" Front.PNG ");
        assert_eq!(card(&p, None, "a")["hero"]["name"], "front.png");
        // gone, or not a picture: the first picture attached
        for name in ["gone.jpg", "manual.pdf"] {
            p["article"]["cover"] = json!(name);
            assert_eq!(card(&p, None, "a")["hero"]["name"], "back.jpg", "{name}");
        }
    }

    #[test]
    fn a_forgotten_cover_falls_back_and_a_newer_version_is_followed() {
        let mut p = page();
        p["article"]["cover"] = json!("front.png");
        // the server groups a name's versions: the row holds the newest
        p["attachments"]
            .as_array_mut()
            .unwrap()
            .push(json!({"filename": "front.png"}));
        p["article"]["files"][1]["blob"] = json!(format!("blob:sha256:{}", "e".repeat(64)));
        assert_eq!(card(&p, None, "a")["hero"]["hex"], "e".repeat(64));
        p["article"]["files"][1]["forgotten"] = json!({"at": 1});
        assert_eq!(card(&p, None, "a")["hero"]["name"], "back.jpg");
    }

    #[test]
    fn no_picture_means_no_hero() {
        let mut p = page();
        p["article"]["files"] =
            json!([{"name": "manual.pdf", "blob": "blob:sha256:x", "mime": "application/pdf"}]);
        let c = card(&p, None, "a");
        assert_eq!(c["hero"], Value::Null);
        assert_eq!(c["photos"], 0);
        assert_eq!(c["review"], Value::Null);
    }
}

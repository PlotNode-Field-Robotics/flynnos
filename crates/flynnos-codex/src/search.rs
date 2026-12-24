//! Search and "possibly related" over the articles.
//!
//! The item store has no SQL, so this is the equivalent of an FTS5 index built
//! in memory from the view: a token index over title, tags, body, notes,
//! claims, file names and the text pulled out of files, ranked with a
//! BM25-style score (title and tags count more). Words are lower-cased and
//! lightly stemmed (`panels` = `panel`); the last word also matches as a
//! prefix. All words must match; if none do together, any-word matches are
//! returned and marked `partial`. Filters in the query: `tag:x area:x type:x
//! claim:tested has:file asset:AS-3 pinned:yes -word`. Embeddings: not now.

use crate::files;
use crate::kinds::MARKS;
use crate::util::{articles, claims, flag, tags, text};
use flynnos_items::ids::display;
use flynnos_items::model::{ItemState, View};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Weights of where a word is found.
const W_TITLE: f64 = 5.0;
const W_TAG: f64 = 4.0;
const W_FILE: f64 = 3.0;
const W_BODY: f64 = 2.0;
const W_EXTRACT: f64 = 1.0;

/// Words too common to say anything.
const STOP: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "are", "was", "not", "but", "you", "your",
    "has", "have", "its", "into", "then", "when", "will", "can", "all", "any",
];

/// Words every page has, left out when pages are matched by their words
/// (`@codex/related`, FT-996); search still finds them.
const RELATED_STOP: &[&str] = &[
    "article", "note", "body", "first", "one", "two", "page", "also", "see", "use", "used", "new",
    "flynno", "flynnos",
];

/// Lower-cased, lightly stemmed words of `s`.
pub fn tokens(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| stem(&w.to_lowercase()))
        .collect()
}

fn stem(w: &str) -> String {
    if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") {
        w[..w.len() - 1].to_owned()
    } else {
        w.to_owned()
    }
}

struct Doc {
    id: u64,
    /// weighted term frequency
    tf: BTreeMap<String, f64>,
    len: f64,
}

/// The index of every live article.
pub struct Index<'v> {
    view: &'v View,
    docs: Vec<Doc>,
    df: BTreeMap<String, usize>,
    avg: f64,
}

fn add(tf: &mut BTreeMap<String, f64>, s: &str, w: f64) {
    for t in tokens(s) {
        if t.len() > 1 && !STOP.contains(&t.as_str()) {
            *tf.entry(t).or_default() += w;
        }
    }
}

fn doc(view: &View, it: &ItemState) -> Doc {
    let mut tf = BTreeMap::new();
    for f in ["title", "why"] {
        add(&mut tf, text(it, f).unwrap_or(""), W_TITLE);
    }
    for t in tags(it) {
        add(&mut tf, &t.replace('-', " "), W_TAG);
        add(&mut tf, t, W_TAG);
    }
    for f in ["body", "notes", "area"] {
        add(&mut tf, text(it, f).unwrap_or(""), W_BODY);
    }
    for n in it
        .fields
        .get("need")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        add(&mut tf, n, W_BODY);
    }
    for c in claims(it) {
        add(&mut tf, c["text"].as_str().unwrap_or(""), W_BODY);
        add(&mut tf, c["source"].as_str().unwrap_or(""), W_EXTRACT);
        if let Some(a) = c.get("applies") {
            for k in ["model", "hw_rev", "firmware"] {
                add(&mut tf, a[k].as_str().unwrap_or(""), W_EXTRACT);
            }
        }
    }
    let mut live = std::collections::BTreeSet::new();
    for (name, vs) in files::files(view, it.id) {
        add(&mut tf, &name, W_FILE);
        for v in vs {
            add(&mut tf, v.caption.as_deref().unwrap_or(""), W_FILE);
            // a forgotten file's extracted text leaves the index too
            if v.forgotten.is_none() {
                live.insert(v.blob.clone());
            }
        }
    }
    // an extract counts only while its file is still attached: when the
    // file is pruned or detached its text leaves the index with it
    for e in it
        .fields
        .get("extracted")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|e| e["blob"].as_str().is_some_and(|b| live.contains(b)))
    {
        add(&mut tf, e["text"].as_str().unwrap_or(""), W_EXTRACT);
    }
    let len = tf.values().sum();
    Doc { id: it.id, tf, len }
}

impl<'v> Index<'v> {
    pub fn build(view: &'v View) -> Self {
        let docs: Vec<Doc> = articles(view).map(|a| doc(view, a)).collect();
        let mut df: BTreeMap<String, usize> = BTreeMap::new();
        for d in &docs {
            for t in d.tf.keys() {
                *df.entry(t.clone()).or_default() += 1;
            }
        }
        let avg = if docs.is_empty() {
            1.0
        } else {
            (docs.iter().map(|d| d.len).sum::<f64>() / docs.len() as f64).max(1.0)
        };
        Index {
            view,
            docs,
            df,
            avg,
        }
    }

    fn idf(&self, term: &str) -> f64 {
        let n = self.docs.len() as f64;
        let df = self.df.get(term).copied().unwrap_or(0) as f64;
        ((n - df + 0.5) / (df + 0.5) + 1.0).ln()
    }

    /// The index terms a query word stands for: itself, and as the last word
    /// every term that starts with it.
    fn expand(&self, w: &str, prefix: bool) -> Vec<&str> {
        self.df
            .keys()
            .filter(|t| t.as_str() == w || (prefix && w.len() >= 3 && t.starts_with(w)))
            .map(String::as_str)
            .collect()
    }

    fn weight(&self, d: &Doc, terms: &[&str]) -> Option<f64> {
        let mut s = 0.0;
        let mut hit = false;
        for t in terms {
            if let Some(f) = d.tf.get(*t) {
                hit = true;
                s += self.idf(t) * f * 2.2 / (f + 1.2 * (0.25 + 0.75 * d.len / self.avg));
            }
        }
        hit.then_some(s)
    }

    /// Search with the query language in the module docs.
    pub fn search(&self, query: &str, limit: usize) -> Value {
        // a query is a few words, not a document
        let query: String = query.chars().take(300).collect();
        let mut q = Query::parse(&query);
        if q.words.len() > 12 {
            let extra = q.words.split_off(12);
            q.dropped.extend(extra);
        }
        q.not.truncate(12);
        // only dropped words and no filter: nothing to match, so no hits
        // (not every page at score 0)
        let nothing = q.words.is_empty()
            && (!q.dropped.is_empty() || !q.unknown.is_empty())
            && !q.has_filter();
        let last = q.words.len().saturating_sub(1);
        let groups: Vec<Vec<&str>> = q
            .words
            .iter()
            .enumerate()
            .map(|(i, w)| self.expand(w, i == last))
            .collect();
        let excluded: Vec<Vec<&str>> = q.not.iter().map(|w| self.expand(w, false)).collect();
        let mut hits: Vec<(f64, &Doc, bool)> = Vec::new();
        let mut partial = false;
        for pass in 0..2 {
            for d in &self.docs {
                let Some(it) = self.view.items.get(&d.id) else {
                    continue;
                };
                if !q.passes(self.view, it) || excluded.iter().any(|g| self.weight(d, g).is_some())
                {
                    continue;
                }
                if nothing {
                    continue;
                }
                if q.words.is_empty() {
                    hits.push((0.0, d, true));
                    continue;
                }
                let scores: Vec<Option<f64>> = groups.iter().map(|g| self.weight(d, g)).collect();
                let all = scores.iter().all(Option::is_some);
                if pass == 0 && all || pass == 1 && scores.iter().any(Option::is_some) {
                    hits.push((scores.iter().flatten().sum(), d, all));
                }
            }
            if !hits.is_empty() {
                partial = pass == 1;
                break;
            }
        }
        hits.sort_by(|a, b| {
            let (ia, ib) = (&self.view.items[&a.1.id], &self.view.items[&b.1.id]);
            b.0.total_cmp(&a.0)
                .then(flag(ib, "pinned").cmp(&flag(ia, "pinned")))
                .then(ib.updated.t.cmp(&ia.updated.t))
                .then(a.1.id.cmp(&b.1.id))
        });
        let total = hits.len();
        let rows: Vec<Value> = hits
            .into_iter()
            .take(limit)
            .map(|(score, d, _)| {
                let it = &self.view.items[&d.id];
                let mut j = json!({"id": display(it.id), "title": text(it, "title"),
                    "v": format!("v:{}", it.version), "score": (score * 100.0).round() / 100.0});
                if let Some(a) = text(it, "area") {
                    j["area"] = json!(a);
                }
                if let Some(t) = text(it, "type") {
                    j["type"] = json!(t);
                }
                let tg = tags(it);
                if !tg.is_empty() {
                    j["tags"] = json!(tg);
                }
                if flag(it, "pinned") {
                    j["pinned"] = json!(true);
                }
                let marks: BTreeSet<&str> = claims(it)
                    .iter()
                    .filter_map(|c| c["mark"].as_str())
                    .collect();
                if !marks.is_empty() {
                    j["marks"] = json!(marks);
                }
                if let Some(s) = snippet(it, &q.words) {
                    j["snippet"] = json!(s);
                }
                j
            })
            .collect();
        let mut o = json!({"query": query, "count": total, "hits": rows});
        if !q.dropped.is_empty() {
            q.dropped.sort();
            q.dropped.dedup();
            o["dropped_words"] = json!(q.dropped);
            o["dropped_note"] =
                json!("these words were left out of the search: too short, too common, or past 12");
        }
        if partial {
            o["partial"] = json!("no article has every word; these have some of them");
        }
        if !q.ignored.is_empty() {
            o["ignored"] = json!(q.ignored);
            o["ignored_why"] = json!("a filter value not understood; left out of the search");
        }
        if !q.unknown.is_empty() {
            o["searched_as_words"] = json!(q.unknown);
        }
        if !q.ignored.is_empty() || !q.unknown.is_empty() {
            o["filters"] = json!(FILTERS);
        }
        o
    }
}

/// A parsed query: words, excluded words and filters.
struct Query {
    words: Vec<String>,
    not: Vec<String>,
    tag: Vec<String>,
    area: Vec<String>,
    ty: Vec<String>,
    claim: Vec<String>,
    asset: Vec<String>,
    ids: Vec<u64>,
    has_file: bool,
    /// `pinned:yes` (only pinned) or `pinned:no` (only unpinned)
    pinned: Option<bool>,
    /// filter terms whose value is not understood: left out (FT-607)
    ignored: Vec<String>,
    /// `key:value` terms of no known key: searched as words (FT-607)
    unknown: Vec<String>,
    /// Words left out of the match: too short, a stop word, or past the cap.
    dropped: Vec<String>,
}

/// The filters a search takes, for the warning on one it did not understand.
const FILTERS: &str = "tag:<t> area:<a> type:<t> claim:<mark> asset:<AS-n> has:file pinned:yes|no";

impl Query {
    /// True when the query carries a filter, not only words.
    fn has_filter(&self) -> bool {
        !(self.not.is_empty()
            && self.tag.is_empty()
            && self.area.is_empty()
            && self.ty.is_empty()
            && self.claim.is_empty()
            && self.asset.is_empty()
            && self.ids.is_empty()
            && !self.has_file
            && self.pinned.is_none())
    }

    fn parse(q: &str) -> Query {
        let mut o = Query {
            words: vec![],
            not: vec![],
            tag: vec![],
            area: vec![],
            ty: vec![],
            claim: vec![],
            asset: vec![],
            ids: vec![],
            has_file: false,
            pinned: None,
            ignored: vec![],
            unknown: vec![],
            dropped: vec![],
        };
        for w in q.split_whitespace() {
            if let Some((k, v)) = w
                .split_once(':')
                .filter(|(k, v)| !k.is_empty() && !v.is_empty())
            {
                let v = v.to_lowercase();
                match k.to_lowercase().as_str() {
                    "tag" => o.tag.push(v),
                    "area" => o.area.push(v),
                    "type" => o.ty.push(v),
                    "claim" if MARKS.contains(&v.as_str()) => o.claim.push(v),
                    "claim" => o.ignored.push(w.to_owned()),
                    "asset" | "link" => o.asset.push(v.to_uppercase()),
                    "has" if v == "file" || v == "files" => o.has_file = true,
                    "pinned" => match v.as_str() {
                        "yes" | "true" => o.pinned = Some(true),
                        "no" | "false" => o.pinned = Some(false),
                        _ => o.ignored.push(w.to_owned()),
                    },
                    "has" => o.ignored.push(w.to_owned()),
                    _ => {
                        o.unknown.push(w.to_owned());
                        o.words.extend(tokens(w));
                    }
                }
            } else if let Some(id) = crate::util::parse_id(w) {
                o.ids.push(id);
            } else if let Some(n) = w.strip_prefix('-').filter(|n| !n.is_empty()) {
                o.not.extend(tokens(n));
            } else {
                for t in tokens(w) {
                    if t.len() > 1 && !STOP.contains(&t.as_str()) {
                        o.words.push(t);
                    } else {
                        o.dropped.push(t);
                    }
                }
            }
        }
        o
    }

    fn passes(&self, view: &View, it: &ItemState) -> bool {
        let tg = tags(it);
        (self.ids.is_empty() || self.ids.contains(&it.id))
            && self.tag.iter().all(|t| tg.contains(&t.as_str()))
            && self.area.iter().all(|a| {
                text(it, "area").is_some_and(|x| x == a || x.starts_with(&format!("{a}.")))
            })
            && self.ty.iter().all(|t| text(it, "type") == Some(t))
            && self.claim.iter().all(|m| {
                claims(it)
                    .iter()
                    .any(|c| c["mark"].as_str() == Some(m) && MARKS.contains(&m.as_str()))
            })
            && self.pinned.is_none_or(|p| p == flag(it, "pinned"))
            && (!self.has_file
                || files::files(view, it.id)
                    .values()
                    .flatten()
                    .any(|v| v.forgotten.is_none()))
            && self
                .asset
                .iter()
                .all(|a| files::link_ends(view, it.id).iter().any(|e| e == a))
    }
}

fn snippet(it: &ItemState, words: &[String]) -> Option<String> {
    if words.is_empty() {
        return text(it, "why").map(|s| s.chars().take(160).collect());
    }
    for f in ["body", "notes", "why"] {
        let Some(t) = text(it, f) else { continue };
        // match on the original's characters: lower-casing the string can
        // change its byte offsets (the Kelvin sign, a dotted capital I)
        let chars: Vec<char> = t.chars().collect();
        let low: Vec<char> = chars
            .iter()
            .map(|c| c.to_lowercase().next().unwrap_or(*c))
            .collect();
        let Some(pos) = words
            .iter()
            .filter_map(|w| {
                let w: Vec<char> = w.chars().collect();
                (!w.is_empty() && w.len() <= low.len())
                    .then(|| low.windows(w.len()).position(|x| x == w.as_slice()))
                    .flatten()
            })
            .min()
        else {
            continue;
        };
        let mut start = pos.saturating_sub(50);
        // FT-953: begin at a word, not in the middle of one
        if start > 0 && chars[start - 1].is_alphanumeric() {
            let ahead = chars[start..]
                .iter()
                .take(20)
                .position(|c| !c.is_alphanumeric());
            if let Some(a) = ahead
                && start + a < pos
            {
                start += a;
                while start < pos && !chars[start].is_alphanumeric() {
                    start += 1;
                }
            }
        }
        let s: String = chars[start..]
            .iter()
            .take(160)
            .map(|c| if *c == '\n' { ' ' } else { *c })
            .collect();
        return Some(s);
    }
    None
}

/// Articles possibly related to `id`, best first: shared tags, shared words
/// and shared assets or links (F-041 #2). Each row says why.
pub fn related(view: &View, id: u64, limit: usize) -> Value {
    let idx = Index::build(view);
    let Some(me) = idx.docs.iter().find(|d| d.id == id) else {
        return json!({"id": display(id), "count": 0, "related": []});
    };
    let me_it = &view.items[&id];
    let my_tags = tags(me_it);
    let my_ends = files::link_ends(view, id);
    // my most telling words: the rarest ones I carry a real weight of
    let mut mine: Vec<(&String, f64)> = me
        .tf
        .iter()
        .map(|(t, f)| (t, idx.idf(t) * f.min(8.0)))
        .collect();
    mine.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
    let key_words: Vec<&String> = mine
        .iter()
        .map(|(t, _)| *t)
        .filter(|t| !RELATED_STOP.contains(&t.as_str()))
        .take(25)
        .collect();
    let mut out: Vec<(f64, Value)> = Vec::new();
    for d in idx.docs.iter().filter(|d| d.id != id) {
        let it = &view.items[&d.id];
        let tg = tags(it);
        let shared_tags: Vec<&str> = my_tags.iter().copied().filter(|t| tg.contains(t)).collect();
        let ends = files::link_ends(view, d.id);
        let shared_ends: Vec<&String> = my_ends
            .iter()
            .filter(|e| ends.contains(e) && **e != display(d.id) && **e != display(id))
            .collect();
        let direct = my_ends.contains(&display(d.id));
        let shared_words: Vec<&&String> = key_words
            .iter()
            .filter(|w| d.tf.contains_key(w.as_str()))
            .collect();
        let word_score: f64 = shared_words.iter().map(|w| idx.idf(w)).sum::<f64>() / 2.0;
        let score = shared_tags.len() as f64 * 3.0
            + shared_ends.len() as f64 * 3.0
            + if direct { 4.0 } else { 0.0 }
            + if shared_words.len() >= 3 {
                word_score
            } else {
                0.0
            };
        if score < 2.0 {
            continue;
        }
        let mut why = json!({});
        if !shared_tags.is_empty() {
            why["tags"] = json!(shared_tags);
        }
        if !shared_words.is_empty() && shared_words.len() >= 3 {
            why["words"] = json!(shared_words.iter().take(6).collect::<Vec<_>>());
        }
        if !shared_ends.is_empty() {
            why["links"] = json!(shared_ends);
        }
        if direct {
            why["linked"] = json!(true);
        }
        out.push((
            score,
            json!({"id": display(d.id), "title": text(it, "title"), "v": format!("v:{}", it.version),
                "score": (score * 100.0).round() / 100.0, "why": why}),
        ));
    }
    out.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then(a.1["id"].as_str().cmp(&b.1["id"].as_str()))
    });
    let rows: Vec<Value> = out.into_iter().take(limit).map(|(_, v)| v).collect();
    json!({"id": display(id), "count": rows.len(), "related": rows})
}

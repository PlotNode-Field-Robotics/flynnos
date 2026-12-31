//! `recall` (FT-854, build step 1 of the recall brief): one call that finds
//! where an answer lives, in a Codex page, a ticket, a comment, a decision,
//! a rule or a status update, and says how sure and how current it is.
//!
//! **Staying current:** the index is built on the first call. A later call
//! compares the ledger position with the cached one, and when the ledger has
//! moved copies the text of what changed inside that read and indexes it
//! after, so writes never wait for indexing (FT-1485). Every answer is
//! therefore built from the ledger head it read; `coverage` says so. One
//! cache is shared by every client of a service.

mod day;
mod hidden;
pub mod index;
pub mod matching;
mod parts;
mod portal;
pub mod text;
pub mod words;

use crate::core::Core;
use crate::result::{error, read_ok};
use crate::validate::ArgError;
use flynnos_items::model::View;
use index::{Class, Index, Passage, Source, Target};
use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Watch `cache` from its own thread and drop the index once it has been idle
/// for `idle`. The thread ends with that, or with the core.
fn free_when_idle(cache: &Cache, look: Duration, idle: Duration) {
    let cache = Arc::downgrade(cache);
    // no thread: the index stays, as it always did
    let _ = std::thread::Builder::new()
        .name("search-idle".into())
        .spawn(move || {
            loop {
                std::thread::sleep(look);
                let Some(cache) = cache.upgrade() else { break };
                let mut ix = cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if ix.as_ref().is_none_or(|i| i.used.elapsed() >= idle) {
                    *ix = None;
                    // glibc keeps freed pages until asked (FT-1913)
                    drop(ix);
                    recognizer::alloc::give_back();
                    break;
                }
            }
        });
}

/// `text` with the ids of people records and marks read as `[hidden]`, for
/// every screen that shows a title.
pub fn mask_hidden_ids(text: &str) -> std::borrow::Cow<'_, str> {
    hidden::mask(text)
}

/// The shared index, built on first use and then kept up to date.
pub type Cache = Arc<Mutex<Option<Index>>>;

pub const DEFAULT_LIMIT: usize = 8;
/// What a search says when the index reached its memory limit.
const TITLES_ONLY: &str = "Only titles were searched: the search index reached its memory limit.";
pub const DEFAULT_BUDGET: usize = 1200;
/// Characters per token for the budget of an answer (JSON with prose).
const CHARS_PER_TOKEN: usize = 3;
/// The most related ids shown on one hit.
const RELATED_MAX: usize = 5;
/// How many times an answer is ranked again because a shown item was written
/// while it was made, before the last try holds the ledger.
const RETRIES: usize = 2;
/// The most words of a question that are looked for: each one costs a pass
/// over the word list and every passage.
const MOST_WORDS: usize = 32;
const MOST_PORTAL_WORDS: usize = 8;
/// An index nobody has searched for this long is let go (FT-1913), and built
/// again by the next search.
const IDLE: Duration = Duration::from_secs(30 * 60);
const IDLE_LOOK: Duration = Duration::from_secs(60);
/// Intents that are part of the design but not built yet.
const LATER_INTENTS: [&str; 3] = ["decision", "precedent", "current"];
/// Words that ask for a way of doing something.
const PROCEDURE_CUES: [&str; 12] = [
    "how to",
    "how do",
    "how did",
    "steps",
    "procedure",
    "method",
    "like we did",
    "like before",
    "like last time",
    "set up",
    "setup",
    "do it again",
];

fn aerr(p: &str, m: impl Into<String>) -> ArgError {
    ArgError {
        argument: p.into(),
        code: "invalid_argument",
        message: m.into(),
    }
}

/// Which kinds of record to search: a class, or one item kind.
#[derive(Default)]
struct Kinds {
    classes: BTreeSet<Class>,
    kinds: BTreeSet<String>,
    /// the Portal's search, which also reads records' fields and files
    portal: bool,
}

impl Kinds {
    fn parse(v: Option<&Value>) -> Result<Kinds, ArgError> {
        let mut k = Kinds::default();
        let list = v.and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        for (i, x) in list.iter().enumerate() {
            let s = x.as_str().unwrap_or("");
            match s {
                "codex" | "article" => {
                    k.classes.insert(Class::Codex);
                }
                "decision" | "legacy_decision" => {
                    k.classes.insert(Class::Decision);
                }
                "rule" | "instruction" => {
                    k.classes.insert(Class::Rule);
                }
                "ticket" => {
                    k.classes.insert(Class::Ticket);
                }
                "comment" => {
                    k.classes.insert(Class::Comment);
                }
                "status_update" => {
                    k.classes.insert(Class::Status);
                }
                "note" => {
                    k.classes.insert(Class::Note);
                }
                t if flynnos_tickets::kinds::is_ticket(t) => {
                    k.kinds.insert(t.to_owned());
                }
                _ => {
                    // FT-1078: a kind sent with a capital or a stray space
                    // names the one it meant
                    let norm = s.trim().to_lowercase();
                    if norm != s && Kinds::parse(Some(&json!([norm]))).is_ok() {
                        return Err(aerr(
                            &format!("/kinds/{i}"),
                            format!(
                                "{s:?} is not a kind recall searches; did you mean {norm:?}? (kinds are lower case, with no spaces)"
                            ),
                        ));
                    }
                    return Err(aerr(
                        &format!("/kinds/{i}"),
                        format!(
                            "{s:?} is not a kind recall searches: codex, decision, rule, ticket (or one ticket kind such as task), comment, status_update, note"
                        ),
                    ));
                }
            }
        }
        Ok(k)
    }

    fn all(&self) -> bool {
        self.classes.is_empty() && self.kinds.is_empty()
    }

    fn takes(&self, p: &Passage) -> bool {
        if p.class.portal_only() {
            return self.portal;
        }
        self.all()
            || self.classes.contains(&p.class)
            || (p.class == Class::Ticket && self.kinds.contains(&p.kind))
    }

    fn searched(&self) -> Vec<String> {
        if self.all() {
            return Class::ALL.iter().map(|c| c.name().to_owned()).collect();
        }
        self.classes
            .iter()
            .map(|c| c.name().to_owned())
            .chain(self.kinds.iter().cloned())
            .collect()
    }
}

/// A date bound: `2026-12-14`, or the date part of a longer time.
fn date_arg(args: &Value, name: &str) -> Result<Option<String>, ArgError> {
    let Some(s) = args.get(name).and_then(Value::as_str) else {
        return Ok(None);
    };
    let d = s.get(..10).unwrap_or("");
    let ok = d.len() == 10
        && d.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    if ok {
        Ok(Some(d.to_owned()))
    } else {
        Err(aerr(
            &format!("/{name}"),
            format!("{s:?} is not a date; send one like \"2026-12-14\""),
        ))
    }
}

/// One resolved (or guessed) name of the question.
struct Resolved {
    name: String,
    id: Option<String>,
    kind: &'static str,
    method: &'static str,
    candidates: Vec<String>,
    retired: bool,
}

impl Resolved {
    fn to_json(&self) -> Value {
        let mut o = Map::new();
        o.insert("name".into(), json!(self.name));
        if let Some(id) = &self.id {
            o.insert("id".into(), json!(id));
        }
        o.insert("kind".into(), json!(self.kind));
        o.insert("method".into(), json!(self.method));
        if self.candidates.len() > 1 {
            o.insert("ambiguous".into(), json!(true));
        }
        if !self.candidates.is_empty() {
            o.insert("candidates".into(), json!(self.candidates));
        }
        if self.method == "guess" {
            o.insert("used".into(), json!(false));
            o.insert(
                "note".into(),
                json!("written in another case than the name; write it as the name or the id to use it"),
            );
        }
        if self.retired {
            o.insert("retired".into(), json!(true));
        }
        Value::Object(o)
    }
}

/// The question, worked out: terms for BM25, targets for the entity bonus.
struct Asked {
    terms: Vec<String>,
    /// for each term, the word as it was written
    words: Vec<String>,
    targets: Vec<Target>,
    resolved: Vec<Resolved>,
}

fn ask(
    ix: &Index,
    query: &str,
    named: &[String],
    view_has: &dyn Fn(u64) -> Option<&'static str>,
    portal: bool,
) -> Asked {
    let mut resolved = Vec::new();
    let mut targets: Vec<Target> = Vec::new();
    let words = text::raw_words(query);
    let mut taken: BTreeSet<usize> = BTreeSet::new();
    // item ids written in the question (`DV-4`): two raw words, `DV` and `4`
    for i in 0..words.len().saturating_sub(1) {
        let (a, w) = words[i];
        let (b, n) = words[i + 1];
        // `FT-12` anywhere, `ft-12` too; `ft 12` only as the whole question
        let dashed = a + w.len() + 1 == b && query.as_bytes().get(a + w.len()) == Some(&b'-');
        if !(dashed || words.len() == 2) || taken.contains(&i) {
            continue;
        }
        // the Portal neither looks for a hidden record's id nor says whether
        // there is one: its words are left out, the same either way
        if portal && hidden::is_prefix(w) && n.bytes().all(|b| b.is_ascii_digit()) {
            taken.extend([i, i + 1]);
            continue;
        }
        let Some(id) = index::parse_ref(&format!("{}-{n}", w.to_ascii_uppercase())) else {
            continue;
        };
        let Some(kind) = view_has(id) else { continue };
        taken.extend([i, i + 1]);
        let ent = ix.entities.iter().position(|e| e.item == Some(id));
        let mut ids: BTreeSet<u64> = BTreeSet::from([id]);
        if let Some(e) = ent {
            ids.extend(ix.entities[e].also.iter().copied());
        }
        targets.push(Target {
            key: flynnos_items::ids::display(id),
            entity: ent,
            ids,
            tag: None,
            weight: 1.0,
        });
        resolved.push(Resolved {
            name: format!("{w}-{n}"),
            id: Some(flynnos_items::ids::display(id)),
            kind,
            method: "id",
            candidates: Vec::new(),
            retired: ent.is_some_and(|e| ix.entities[e].retired),
        });
    }
    // names and aliases, longest first; the same words naming several
    // entities are shown as ambiguous and each counts less (never merged)
    let found = ix.names_in(query);
    let mut by_span: BTreeMap<(usize, usize), Vec<(usize, usize)>> = BTreeMap::new();
    for (e, n, a, b) in found {
        if (a..b).any(|i| taken.contains(&i)) {
            continue;
        }
        by_span.entry((a, b)).or_default().push((e, n));
    }
    // other entities with the very same name at that span
    for list in by_span.values_mut() {
        let (e0, n0) = list[0];
        let text0 = ix.entities[e0].names[n0].text.to_lowercase();
        for (e, ent) in ix.entities.iter().enumerate() {
            if e == e0 {
                continue;
            }
            for (n, name) in ent.names.iter().enumerate() {
                let same = name.text.to_lowercase() == text0;
                let fits = name.exact_case == ix.entities[e0].names[n0].exact_case;
                if same && fits && !list.contains(&(e, n)) {
                    list.push((e, n));
                }
            }
        }
    }
    for ((a, b), list) in by_span {
        let shown = query[words[a].0..words[b - 1].0 + words[b - 1].1.len()].to_owned();
        let w = 1.0 / list.len() as f64;
        let mut candidates = Vec::new();
        for &(e, _) in &list {
            let ent = &ix.entities[e];
            let mut ids: BTreeSet<u64> = ent.item.into_iter().collect();
            ids.extend(ent.also.iter().copied());
            targets.push(Target {
                key: ent.key.clone(),
                entity: Some(e),
                ids,
                tag: ent.tag.clone(),
                weight: w,
            });
            candidates.push(ent.key.clone());
        }
        let (e0, n0) = list[0];
        let ent = &ix.entities[e0];
        // a tag only adds its articles; its word still counts as a word
        if ent.tag.is_none() {
            taken.extend(a..b);
        }
        resolved.push(Resolved {
            name: shown,
            id: (list.len() == 1).then(|| ent.key.clone()),
            kind: ent.kind,
            method: ent.names[n0].how,
            candidates: if list.len() > 1 {
                candidates
            } else {
                Vec::new()
            },
            retired: ent.retired,
        });
    }
    for (w, e) in ix.guesses_in(query, &taken) {
        if resolved.iter().any(|r| r.name == w) {
            continue;
        }
        resolved.push(Resolved {
            name: w,
            id: None,
            kind: ix.entities[e].kind,
            method: "guess",
            candidates: vec![ix.entities[e].key.clone()],
            retired: false,
        });
    }
    // names given in `entities` count like names in the question
    for name in named {
        let sub = ask(ix, name, &[], view_has, portal);
        if sub.targets.is_empty() {
            resolved.push(Resolved {
                name: name.clone(),
                id: None,
                kind: "unknown",
                method: "none",
                candidates: Vec::new(),
                retired: false,
            });
        }
        targets.extend(sub.targets);
        resolved.extend(sub.resolved.into_iter().filter(|r| r.method != "guess"));
    }
    let mut terms = Vec::new();
    let mut shown_words = Vec::new();
    for (i, (_, w)) in words.iter().enumerate() {
        if taken.contains(&i) {
            continue;
        }
        if let Some(t) = text::term(w)
            && !terms.contains(&t)
        {
            terms.push(t);
            shown_words.push((*w).to_owned());
        }
    }
    let most = if portal {
        MOST_PORTAL_WORDS
    } else {
        MOST_WORDS
    };
    terms.truncate(most);
    shown_words.truncate(most);
    Asked {
        terms,
        words: shown_words,
        targets,
        resolved,
    }
}

/// One ranked passage.
struct Scored {
    p: usize,
    score: f64,
    matched: Vec<usize>,
    /// (target key, relation)
    rel: Vec<(String, &'static str)>,
}

/// The bonus a relation earns, as a share of the target's idf.
fn rel_share(r: &str, include_related: bool) -> f64 {
    match (r, include_related) {
        ("is", _) => 1.6,
        ("mentions", _) => 1.0,
        ("links", true) => 1.3,
        ("item_mentions", true) => 0.5,
        _ => 0.0,
    }
}

struct Ranked {
    hits: Vec<Scored>,
    status_updates_matched: usize,
    /// the indexed words each typed term stood for
    wanted: Vec<Vec<matching::Match>>,
}

#[allow(clippy::too_many_arguments)]
fn rank(
    ix: &Index,
    asked: &Asked,
    kinds: &Kinds,
    procedure: bool,
    include_related: bool,
    since: Option<&str>,
    until: Option<&str>,
    date_of: &dyn Fn(i64) -> String,
) -> Ranked {
    let portal = kinds.portal;
    // each target's idf: how rare a relation to it is
    let target_idf: Vec<f64> = asked
        .targets
        .iter()
        .map(|t| {
            let n = ix
                .passages
                .iter()
                .filter(|p| (portal || !p.class.portal_only()) && ix.relation(p, t).is_some())
                .count();
            ix.idf_of_count(n, portal)
        })
        .collect();
    let wanted = ix.wanted(&asked.terms, portal);
    let mut titles: BTreeMap<u64, (f64, Vec<usize>)> = BTreeMap::new();
    let mut best: BTreeMap<u64, Scored> = BTreeMap::new();
    let mut status: BTreeSet<u64> = BTreeSet::new();
    for (i, p) in ix.passages.iter().enumerate() {
        if !kinds.takes(p) {
            continue;
        }
        if since.is_some() || until.is_some() {
            let d = date_of(p.recorded_ms);
            if since.is_some_and(|s| d.as_str() < s) || until.is_some_and(|u| d.as_str() > u) {
                continue;
            }
        }
        let (mut bm, mut matched) = ix.bm25(p, &wanted, portal);
        let title = || ix.items.get(&p.item).map_or("", |i| i.title.as_str());
        // a section's heading is its title too: a typed word there counts as
        // one in the item's title, once
        let (in_title, title_words) = match p.heading.as_deref() {
            Some(h) => ix.title_score(&format!("{}\n{h}", title()), &wanted, portal),
            None => titles
                .entry(p.item)
                .or_insert_with(|| ix.title_score(title(), &wanted, portal))
                .clone(),
        };
        bm += in_title;
        for &i in title_words.iter() {
            if !matched.contains(&i) {
                matched.push(i);
            }
        }
        matched.sort_unstable();
        let mut ent = 0.0;
        let mut rel = Vec::new();
        for (t, idf) in asked.targets.iter().zip(&target_idf) {
            if let Some(r) = ix.relation(p, t) {
                let share = rel_share(r, include_related);
                if share > 0.0 {
                    ent += idf * share * t.weight;
                    rel.push((t.key.clone(), r));
                }
            }
        }
        if bm <= 0.0 && ent <= 0.0 {
            continue;
        }
        // with words to match, a passage tied only by an entity counts less
        // than one that also has the words
        if !asked.terms.is_empty() && matched.is_empty() {
            ent *= 0.5;
        }
        let score = (bm + ent)
            * p.class.weight(procedure)
            * if matches!(p.state, "closed" | "archived") {
                0.85
            } else {
                1.0
            };
        if p.class == Class::Status {
            status.insert(p.item);
        }
        let s = Scored {
            p: i,
            score,
            matched,
            rel,
        };
        match best.get(&p.item) {
            Some(b) if b.score >= s.score => {}
            _ => {
                best.insert(p.item, s);
            }
        }
    }
    let mut hits: Vec<Scored> = best.into_values().collect();
    let newer = |a: &Scored, b: &Scored| {
        ix.passages[b.p]
            .recorded_ms
            .cmp(&ix.passages[a.p].recorded_ms)
    };
    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| newer(a, b)));
    if procedure {
        // authority order among the hits that are clearly relevant
        let top = hits.first().map_or(0.0, |h| h.score);
        let (mut strong, weak): (Vec<Scored>, Vec<Scored>) =
            hits.into_iter().partition(|h| h.score >= 0.4 * top);
        strong.sort_by(|a, b| {
            ix.passages[a.p]
                .class
                .tier()
                .cmp(&ix.passages[b.p].class.tier())
                .then(b.score.total_cmp(&a.score))
        });
        strong.extend(weak);
        hits = strong;
    }
    // an item asked for by its id is the first answer
    let named: BTreeSet<u64> = asked
        .resolved
        .iter()
        .filter(|r| r.method == "id")
        .filter_map(|r| r.id.as_deref().and_then(index::parse_ref))
        .collect();
    hits.sort_by_key(|h| !named.contains(&ix.passages[h.p].item));
    Ranked {
        wanted,
        hits,
        status_updates_matched: status.len(),
    }
}

fn class_label(c: Class) -> &'static str {
    match c {
        Class::Codex => "Codex page",
        Class::Decision => "decision",
        Class::Rule => "rule",
        Class::Ticket => "ticket",
        Class::Comment => "comment",
        Class::Status => "status update",
        Class::Note => "note",
        Class::Thing => "record",
        Class::File => "file",
    }
}

fn reason(ix: &Index, s: &Scored, asked: &Asked) -> String {
    let p = &ix.passages[s.p];
    let mut parts = vec![class_label(p.class).to_owned()];
    for (key, r) in &s.rel {
        let verb = match *r {
            "is" => "is",
            "links" => "linked to",
            "mentions" => "names",
            _ => "its item names",
        };
        parts.push(format!("{verb} {key}"));
    }
    if !s.matched.is_empty() {
        let w: Vec<&str> = s.matched.iter().map(|i| asked.words[*i].as_str()).collect();
        let place = p
            .heading
            .as_deref()
            .map(|h| format!(" in \"{h}\""))
            .unwrap_or_default();
        parts.push(format!("matches {}{place}", w.join(", ")));
    }
    parts.join("; ")
}

/// Where the excerpt starts: the first matched word, else the first name.
fn first_match(ix: &Index, passage: &str, wanted: &[Vec<matching::Match>]) -> usize {
    let mut at = usize::MAX;
    for (off, w) in text::raw_words(passage) {
        if let Some(t) = text::term(w)
            && ix.is_wanted(wanted, &t)
        {
            at = off;
            break;
        }
    }
    if at == usize::MAX
        && let Some(&(_, _, a, _)) = ix.names_in(passage).first()
    {
        at = text::raw_words(passage)[a].0;
    }
    if at == usize::MAX { 0 } else { at }
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// The `recall` tool.
    pub(crate) fn recall(&self, args: &Value) -> CallToolResult {
        self.recall_with(args, || {})
    }

    /// `recall`, with a look for the test between ranking and reading the
    /// text of what is shown.
    fn recall_with(&self, args: &Value, mut ranked_now: impl FnMut()) -> CallToolResult {
        let query = args["query"].as_str().unwrap_or("").trim().to_owned();
        if query.is_empty() {
            return error(
                "invalid_argument",
                "query is empty",
                json!({}),
                &[aerr(
                    "/query",
                    "say what to look for, like \"TABLE SD card\"",
                )],
            );
        }
        let kinds = match Kinds::parse(args.get("kinds")) {
            Ok(k) => k,
            Err(e) => return error("invalid_argument", e.message.clone(), json!({}), &[e]),
        };
        let (since, until) = match (date_arg(args, "since"), date_arg(args, "until")) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                return error("invalid_argument", e.message.clone(), json!({}), &[e]);
            }
        };
        let offset = match args.get("cursor").and_then(Value::as_str) {
            None => 0,
            Some(c) => match c.strip_prefix("rc:").and_then(|n| n.parse::<usize>().ok()) {
                Some(n) => n,
                None => {
                    return error(
                        "invalid_argument",
                        format!("{c:?} is not a recall cursor"),
                        json!({}),
                        &[aerr(
                            "/cursor",
                            "send next_cursor from an earlier answer, like \"rc:8\"",
                        )],
                    );
                }
            },
        };
        let asked_intent = args["intent"].as_str().unwrap_or("auto");
        if asked_intent == "timeline" {
            return self.day_view(args, &query, since, until, offset);
        }
        let lower = query.to_lowercase();
        let (intent, note) = match asked_intent {
            "procedure" => ("procedure", None),
            "general" => ("general", None),
            "auto" => {
                if PROCEDURE_CUES.iter().any(|c| lower.contains(c)) {
                    ("procedure", None)
                } else {
                    ("general", None)
                }
            }
            other if LATER_INTENTS.contains(&other) => (
                "general",
                Some(format!(
                    "intent {other} is not built yet; ranked as general (auto, general and procedure work now)"
                )),
            ),
            _ => ("general", None),
        };
        let procedure = intent == "procedure";
        let include_related = args["include_related"].as_bool().unwrap_or(true);
        let limit = args["limit"].as_u64().map_or(DEFAULT_LIMIT, |n| n as usize);
        let budget = args["budget_tokens"]
            .as_u64()
            .map_or(DEFAULT_BUDGET, |n| n as usize);
        let named: Vec<String> = args["entities"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let zone = self.cfg.time_zone.clone();
        let select = |ix: &Index| {
            let has = |id: u64| ix.live.get(&id).copied();
            let asked = ask(ix, &query, &named, &has, false);
            let date_of = |ms: i64| zone.date(ms);
            let ranked = rank(
                ix,
                &asked,
                &kinds,
                procedure,
                include_related,
                since.as_deref(),
                until.as_deref(),
                &date_of,
            );
            (asked, ranked)
        };
        // the index holds no text: it is read again for the passages shown.
        // None when one of them was written after the index was made
        let shown = |v: &View, ix: &Index, ranked: &Ranked| -> Option<Vec<String>> {
            ranked
                .hits
                .iter()
                .skip(offset)
                .take(limit)
                .map(|s| index::text_of(v, &*ix.schema, ix.seq, &ix.passages[s.p]))
                .collect()
        };
        let render = |ix: &Index, asked: Asked, ranked: Ranked, texts: Vec<String>| {
            let total = ranked.hits.len();
            let page: Vec<&Scored> = ranked.hits.iter().skip(offset).take(limit).collect();
            let mut hits = Vec::new();
            let mut more = Vec::new();
            let mut used = 0usize;
            for (s, passage) in page.iter().zip(&texts) {
                let p = &ix.passages[s.p];
                let info = ix.items.get(&p.item);
                let mut h = Map::new();
                h.insert("ref".into(), json!(flynnos_items::ids::display(p.item)));
                h.insert("kind".into(), json!(p.kind));
                h.insert("title".into(), json!(info.map_or("", |i| i.title.as_str())));
                // who wrote a note: flynn for his own words (FT-867)
                if let Some(a) = info.and_then(|i| i.author.as_ref()) {
                    h.insert("author".into(), json!(a));
                }
                h.insert("anchor".into(), json!(p.anchor));
                h.insert(
                    "excerpt".into(),
                    json!(text::excerpt(
                        passage,
                        first_match(ix, passage, &ranked.wanted)
                    )),
                );
                h.insert("recorded".into(), json!(zone.date(p.recorded_ms)));
                h.insert("state".into(), json!(p.state));
                h.insert("reason".into(), json!(reason(ix, s, &asked)));
                if include_related {
                    let rel: Vec<String> = info
                        .into_iter()
                        .flat_map(|i| i.linked.iter())
                        .take(RELATED_MAX)
                        .map(|i| flynnos_items::ids::display(*i))
                        .collect();
                    if !rel.is_empty() {
                        h.insert("related".into(), json!(rel));
                    }
                }
                h.insert("outside_data".into(), json!(p.outside));
                let h = Value::Object(h);
                let cost = h.to_string().chars().count().div_ceil(CHARS_PER_TOKEN);
                // the first hit always comes whole; later ones while they fit
                if hits.is_empty() || used + cost <= budget {
                    used += cost;
                    hits.push(h);
                } else {
                    more.push(
                        json!({"ref": flynnos_items::ids::display(p.item), "anchor": p.anchor}),
                    );
                }
            }
            let end = offset + page.len();
            let truncated = end < total || !more.is_empty();
            let mut coverage = Map::new();
            coverage.insert("kinds".into(), json!(kinds.searched()));
            let searched = ix
                .passages
                .iter()
                .filter(|p| !p.class.portal_only())
                .count();
            coverage.insert("passages".into(), json!(searched));
            coverage.insert("matched".into(), json!(total));
            coverage.insert(
                "status_updates_matched".into(),
                json!(ranked.status_updates_matched),
            );
            coverage.insert("index_seq".into(), json!(ix.seq));
            coverage.insert("ledger_head".into(), json!(ix.seq));
            coverage.insert("index_current".into(), json!(true));
            coverage.insert("truncated".into(), json!(truncated));
            if end < total {
                coverage.insert("next_cursor".into(), json!(format!("rc:{end}")));
            }
            let mut out = Map::new();
            out.insert("query".into(), json!(query));
            out.insert("intent".into(), json!(intent));
            let full = ix.titles_only.then_some(TITLES_ONLY);
            if let Some(n) = note.as_deref().into_iter().chain(full).next() {
                out.insert("note".into(), json!(n));
            }
            out.insert(
                "resolved".into(),
                Value::Array(asked.resolved.iter().map(Resolved::to_json).collect()),
            );
            out.insert("hits".into(), Value::Array(hits));
            if !more.is_empty() {
                out.insert("more".into(), Value::Array(more));
            }
            out.insert("coverage".into(), Value::Object(coverage));
            if let Some(s) = page.first() {
                let id = flynnos_items::ids::display(ix.passages[s.p].item);
                out.insert(
                    "next".into(),
                    json!({"tool": "get", "arguments": {"ids": [id], "view": "full"}}),
                );
            }
            read_ok(Value::Object(out))
        };
        // the ledger is not held while the index is built or ranked, unless
        // writes keep changing what is shown
        for _ in 0..RETRIES {
            let answer = self.with_index(
                || {},
                |ix: &Index| -> Option<CallToolResult> {
                    let (asked, ranked) = select(ix);
                    ranked_now();
                    let texts = self.store.read(|v, _| shown(v, ix, &ranked))?;
                    Some(render(ix, asked, ranked, texts))
                },
            );
            if let Some(answer) = answer {
                return answer;
            }
        }
        ranked_now();
        self.with_index_held(|v, ix| {
            let (asked, ranked) = select(ix);
            // the index is at this very view, so every text is there
            let texts = shown(v, ix, &ranked).unwrap_or_default();
            render(ix, asked, ranked, texts)
        })
    }

    /// Whether a write came from an outside source (RL-52).
    fn is_outside(&self, v: &View, m: &flynnos_items::model::Meta) -> bool {
        let role = v
            .journal
            .get(&m.rc)
            .and_then(|j| j.blob.get("role"))
            .and_then(Value::as_str);
        self.brief_cfg.prov_of(role, &m.agent) == "outside"
    }

    /// Copy what a whole build of the index reads out of `v`.
    fn recall_source(&self, v: &View) -> Source {
        Source::gather(v, self.store.schema(), &|m: &flynnos_items::model::Meta| {
            self.is_outside(v, m)
        })
    }

    /// Bring the cached index to the ledger head and run `f` on both while
    /// the ledger is held, for when writes keep changing what is shown. It
    /// is the one index: a second would double the memory (FT-1913).
    fn with_index_held<R>(&self, f: impl FnOnce(&View, &Index) -> R) -> R {
        let mut cache = self
            .recall
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let new = cache.is_none();
        let out = self.store.read(|v, _| {
            let mut ix = match cache.take() {
                Some(mut ix) => {
                    if ix.seq != v.last_seq {
                        let outside = |m: &flynnos_items::model::Meta| self.is_outside(v, m);
                        ix.apply(Source::gather_since(v, &outside, &ix));
                    }
                    ix
                }
                None => Index::from_source(self.recall_source(v)),
            };
            ix.used = Instant::now();
            f(v, cache.insert(ix))
        });
        if new {
            free_when_idle(&self.recall, IDLE_LOOK, IDLE);
        }
        out
    }

    /// The index's size for `@system`: null before the first search, and
    /// while one is using it.
    pub(crate) fn search_index_figures(&self) -> Value {
        let Ok(cache) = self.recall.try_lock() else {
            return Value::Null;
        };
        cache.as_ref().map_or(Value::Null, |ix| {
            json!({"index_bytes": ix.bytes(), "limit_bytes": index::MAX_BYTES,
                "passages": ix.passages.len(), "titles_only": ix.titles_only})
        })
    }

    /// Run `f` on the index at the ledger head. The cached one serves as it
    /// is when the ledger has not moved; else only what changed is indexed
    /// again (the first call builds it all). Only the copy of the source text
    /// is made under the ledger read; the indexing runs after it
    /// (`before_build` is the test's look at that point). The cache stays
    /// locked while `f` runs, so callers never see it half updated.
    fn with_index<R>(&self, before_build: impl FnOnce(), f: impl FnOnce(&Index) -> R) -> R {
        let mut cache = self
            .recall
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let source = self.store.read(|v, _| {
            let outside = |m: &flynnos_items::model::Meta| self.is_outside(v, m);
            match cache.as_ref() {
                Some(ix) if ix.seq == v.last_seq => None,
                Some(ix) => Some(Source::gather_since(v, &outside, ix)),
                None => Some(Source::gather(v, self.store.schema(), &outside)),
            }
        });
        let new = cache.is_none();
        if let Some(source) = source {
            before_build();
            // taken out while it changes: a panic leaves no half of an index
            let old = cache.take();
            *cache = Some(match old {
                Some(mut ix) => {
                    ix.apply(source);
                    ix
                }
                None => Index::from_source(source),
            });
        }
        // there is always one here; the build is only for the type
        let ix = cache.get_or_insert_with(|| {
            Index::from_source(self.store.read(|v, _| self.recall_source(v)))
        });
        ix.used = Instant::now();
        if new {
            free_when_idle(&self.recall, IDLE_LOOK, IDLE);
        }
        f(ix)
    }
}

#[cfg(test)]
mod tests {
    use super::index::{Index, Source};
    use crate::{Config, Core, Ident};
    use disc_store_file::MemStore;
    use flynnos_items::TestSchema;
    use flynnos_items::model::Actor;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_platform::HomeZone;
    use flynnos_sextant::Door;
    use flynnos_tron::{Plugins, Tron, TronConfig};
    use serde_json::json;
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    #[test]
    fn a_write_does_not_wait_for_recall_to_build_its_index() {
        let tron = Tron::boot(
            MemStore::new(),
            Plugins::schema_only(Arc::new(TestSchema::default().with_capture())),
            TronConfig::default(),
            Arc::new(ManualClock::new(10_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        let core = Core::new(
            Arc::new(tron),
            Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: HomeZone::default(),
            },
        );
        let who = Ident {
            actor: Some(Actor {
                agent: "desk".into(),
                session: "desk-conn".into(),
            }),
            door: Door::Local,
            scopes: None,
        };
        let (done, wrote) = mpsc::channel();
        std::thread::scope(|s| {
            let build = || {
                s.spawn(|| {
                    let args = json!({"ops":[{"op":"capture","title":"written mid-build"}],
                        "idempotency_key":"k-recall-build-1"});
                    let r = core.call("apply", args.as_object().cloned(), &who);
                    done.send(r.is_error.unwrap_or(false)).ok();
                });
                assert_eq!(
                    wrote.recv_timeout(Duration::from_secs(30)),
                    Ok(false),
                    "the write waited for the index build"
                );
            };
            core.with_index(build, |_| {});
        });
        // the write moved the ledger, so the next call builds again and sees it
        assert_eq!(core.with_index(|| {}, |ix| ix.live.len()), 1);
    }

    /// A write between ranking and reading the text: the answer is ranked
    /// again, so excerpt, anchor and score are of one ledger position.
    #[test]
    fn a_write_while_an_answer_is_made_never_mixes_two_texts() {
        let zone = HomeZone::default();
        let tron = Tron::boot(
            MemStore::new(),
            crate::default_plugins(&zone).expect("the plugins load"),
            TronConfig::default(),
            Arc::new(ManualClock::new(1_796_472_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        let core = Core::new(
            Arc::new(tron),
            Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: zone,
            },
        );
        let who = Ident {
            actor: Some(Actor {
                agent: "desk".into(),
                session: "desk-conn".into(),
            }),
            door: Door::Local,
            scopes: None,
        };
        let n = std::cell::Cell::new(0);
        let write = |op: serde_json::Value| {
            let call = |name: &str, args: serde_json::Value| {
                let r = core.call(name, args.as_object().cloned(), &who);
                let v = r.structured_content.unwrap_or_default();
                assert!(!r.is_error.unwrap_or(false), "{name}: {v}");
                v
            };
            n.set(n.get() + 1);
            let p = call("plan", json!({"ops": [op]}));
            call(
                "apply",
                json!({"plan_id": p["plan_id"], "idempotency_key": format!("k-mix-{:05}", n.get())}),
            );
        };
        let task = |subject: &str, body: &str| {
            write(
                json!({"op": "create", "kind": "task", "reason": "synthetic tag",
                "fields": {"subject": subject, "body": body, "category": "unsorted",
                    "tags": ["synthetic", "test"], "priority": "low"}}),
            );
            core.store.read(|v, _| {
                v.items
                    .values()
                    .filter(|i| i.kind == "task")
                    .map(|i| {
                        (
                            flynnos_items::ids::display(i.id),
                            flynnos_items::engine::version_token(i.version),
                        )
                    })
                    .next_back()
                    .unwrap()
            })
        };
        let (pump, pump_v) = task("synthetic pump", "## Seal\nThe gasket leaks.");
        let (valve, valve_v) = task("synthetic valve", "The gasket is new.");
        let ask = json!({"query": "gasket"});
        let answer = |seam: &mut dyn FnMut()| {
            core.recall_with(&ask, seam)
                .structured_content
                .unwrap_or_default()
        };
        let mut once = false;
        let out = answer(&mut || {
            if !std::mem::replace(&mut once, true) {
                write(
                    json!({"op": "update", "id": pump, "expected_version": pump_v,
                    "set": {"body": "## New first\nSomething else.\n## Seal\nThe gasket was changed."}}),
                );
                write(
                    json!({"op": "void", "id": valve, "expected_version": valve_v,
                    "reason": "synthetic"}),
                );
            }
        });
        let hits = out["hits"].as_array().cloned().unwrap_or_default();
        assert_eq!(hits.len(), 1, "{out}");
        assert_eq!(hits[0]["ref"], pump.as_str());
        assert_eq!(hits[0]["anchor"], "seal");
        assert_eq!(hits[0]["excerpt"], "The gasket was changed.", "{out}");
        assert!(!out.to_string().contains(&valve), "{out}");

        // writes that never stop: the last try holds the ledger and answers
        let mut turn = 0;
        let out = answer(&mut || {
            if turn < super::RETRIES {
                turn += 1;
                let v = core.store.read(|v, _| {
                    v.items
                        .values()
                        .find(|i| flynnos_items::ids::display(i.id) == pump)
                        .map(|i| flynnos_items::engine::version_token(i.version))
                });
                write(json!({"op": "update", "id": pump, "expected_version": v,
                    "set": {"body": format!("## Seal\nThe gasket, round {turn}.")}}));
            }
        });
        assert_eq!(out["hits"][0]["excerpt"], "The gasket, round 2.", "{out}");
    }

    #[test]
    fn an_updated_index_equals_a_whole_build() {
        let zone = HomeZone::default();
        let tron = Tron::boot(
            MemStore::new(),
            crate::default_plugins(&zone).expect("the plugins load"),
            TronConfig::default(),
            Arc::new(ManualClock::new(1_796_472_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        let core = Core::new(
            Arc::new(tron),
            Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: zone,
            },
        );
        let who = Ident {
            actor: Some(Actor {
                agent: "desk".into(),
                session: "desk-conn".into(),
            }),
            door: Door::Local,
            scopes: None,
        };
        let n = std::cell::Cell::new(0);
        let write = |op: serde_json::Value| {
            let call = |name: &str, args: serde_json::Value| {
                let r = core.call(name, args.as_object().cloned(), &who);
                let v = r.structured_content.unwrap_or_default();
                assert!(!r.is_error.unwrap_or(false), "{name}: {v}");
                v
            };
            n.set(n.get() + 1);
            let p = call("plan", json!({"ops": [op]}));
            call(
                "apply",
                json!({"plan_id": p["plan_id"], "idempotency_key": format!("k-upd-{:05}", n.get())}),
            );
        };
        let task = |subject: &str, body: &str| {
            json!({"op": "create", "kind": "task", "reason": "synthetic tag",
                "fields": {"subject": subject, "body": body, "category": "unsorted",
                    "tags": ["synthetic", "test"], "priority": "low"}})
        };
        let ids = || {
            core.store.read(|v, _| {
                v.items
                    .values()
                    .filter(|i| i.kind == "task")
                    .map(|i| flynnos_items::ids::display(i.id))
                    .collect::<Vec<_>>()
            })
        };
        write(task("synthetic pump", "## Seal\nThe seal leaks."));
        write(task("synthetic valve", "Turns stiffly."));
        let (a, b) = (ids()[0].clone(), ids()[1].clone());
        core.with_index(|| {}, |_| {});

        let check = |what: &str| {
            let updated = core.with_index(|| {}, |ix| core.store.read(|v, _| ix.dump(v)));
            let whole = core.store.read(|v, _| {
                Index::from_source(Source::gather(
                    v,
                    core.store.schema(),
                    &|_: &flynnos_items::model::Meta| false,
                ))
                .dump(v)
            });
            assert_eq!(updated, whole, "after {what}");
        };
        // one comment indexes one item again
        write(json!({"op": "comment", "id": a, "body": "Ordered a gasket."}));
        check("a comment");
        write(json!({"op": "link", "from": a, "type": "relates", "to": b}));
        check("a link");
        write(json!({"op": "comment", "id": b, "body": "Greased."}));
        let count = core.store.read(|v, _| {
            let cache = core.recall.lock().unwrap();
            Source::gather_since(v, &|_| false, cache.as_ref().unwrap()).changed()
        });
        assert_eq!(count, Some(1), "one comment, one item");
        check("a second comment");
        let v_b = core.store.read(|v, _| {
            v.items
                .values()
                .find(|i| flynnos_items::ids::display(i.id) == b)
                .map(|i| flynnos_items::engine::version_token(i.version))
        });
        write(json!({"op": "void", "id": b, "expected_version": v_b, "reason": "synthetic"}));
        check("a void");
        write(task("synthetic tank", "Holds water."));
        check("a new ticket");
    }
}

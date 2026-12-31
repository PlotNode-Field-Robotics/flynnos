//! The `recall` index (FT-854): passages and the entity directory, built in
//! memory from the ledger view. Pure Rust, `std` and `serde_json` only; at
//! about a thousand items a build takes milliseconds, so there is no SQLite.
//!
//! **Passages** are the searchable units: a ticket's subject and body (cut at
//! its headings), each comment, each Codex section, each decision or rule,
//! each status-update item. Each keeps its parent id, kind, anchor and the
//! time its text was recorded.
//!
//! After the first build only what changed is indexed again
//! ([`Source::gather_since`], [`Index::apply`]). A change to the entity
//! directory (a new device or article title) builds the whole index anew,
//! because every passage's mentions depend on it.
//!
//! A passage keeps no copy of its text: the ledger view already holds it, so
//! [`text_of`] reads it again for the few passages an answer shows. Words are
//! numbers into one shared list ([`super::words`]).
//!
//! **Entities** are the names a question can use: devices (and the asset a
//! device is), assets, Codex titles and tags, and aliases (a device's config
//! id, an asset's handle). An all-capitals name such as `TABLE` matches only
//! as written, so `table` in prose is not the device. Any item id (`DV-4`,
//! `FT-12`) is an entity too.
//!
//! Ranking is BM25 over the remaining words, plus a bonus per resolved entity
//! (a link to it, then a mention of it), times a weight for the kind of record
//! (Codex first, status updates last).

use super::hidden;
use super::matching::{self, Match};
use super::text::{self, Section};
use super::words::{Counts, Lexicon};
use flynnos_items::ids::{display, make_id};
use flynnos_items::model::{Event, HIDDEN_KINDS, ItemState, Meta, View, id_of_ref};
use flynnos_items::schema::{FieldType, Schema};
use flynnos_links::Ref;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Instant;

/// What a passage is, for ranking by authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    Codex,
    Decision,
    Rule,
    Ticket,
    Comment,
    Status,
    /// a note (FT-867): Flynn's own words or an agent's, labelled by author
    Note,
    /// the named fields of an asset, a project, a service and so on: for the
    /// Portal's search only (FT-2011)
    Thing,
    /// an attached file's name and caption: for the Portal's search only
    File,
}

impl Class {
    pub const ALL: [Class; 7] = [
        Class::Codex,
        Class::Decision,
        Class::Rule,
        Class::Ticket,
        Class::Comment,
        Class::Status,
        Class::Note,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Class::Codex => "codex",
            Class::Decision => "decision",
            Class::Rule => "rule",
            Class::Ticket => "ticket",
            Class::Comment => "comment",
            Class::Status => "status_update",
            Class::Note => "note",
            Class::Thing => "thing",
            Class::File => "file",
        }
    }

    /// Searched by the Portal and not by `recall`. These are not in
    /// [`Class::ALL`], the kinds a question may name.
    pub fn portal_only(self) -> bool {
        matches!(self, Class::Thing | Class::File)
    }

    /// Authority order for `procedure`: Codex, then decisions and rules,
    /// tickets, comments, status updates.
    pub fn tier(self) -> u8 {
        match self {
            Class::Codex => 0,
            Class::Decision | Class::Rule => 1,
            Class::Ticket | Class::Note | Class::Thing => 2,
            Class::Comment | Class::File => 3,
            Class::Status => 4,
        }
    }

    /// The score multiplier of this kind of record. Status updates are
    /// timeline anchors, not the source of truth, so they weigh least.
    pub fn weight(self, procedure: bool) -> f64 {
        match (self, procedure) {
            (Class::Codex, false) => 1.4,
            (Class::Decision | Class::Rule, false) => 1.2,
            (Class::Ticket | Class::Note | Class::Thing, false) => 1.0,
            (Class::Comment, false) => 0.85,
            (Class::File, false) => 0.7,
            (Class::Status, false) => 0.6,
            (Class::Codex, true) => 2.0,
            (Class::Decision | Class::Rule, true) => 1.5,
            (Class::Ticket | Class::Note | Class::Thing, true) => 1.0,
            (Class::Comment, true) => 0.8,
            (Class::File, true) => 0.6,
            (Class::Status, true) => 0.5,
        }
    }
}

/// The most memory the index may take. The service has a hard limit
/// (FT-1913), so past this it holds titles only and says so.
pub const MAX_BYTES: usize = 48 << 20;
/// The word list is compacted once at least this many of its words are dead.
const COMPACT_AT: usize = 1_000;

/// One searchable unit.
#[derive(Clone, Debug)]
pub struct Passage {
    /// The item it belongs to (a comment's item, too).
    pub item: u64,
    /// The item's kind, or `comment`.
    pub kind: String,
    pub class: Class,
    /// Where in the item: a heading slug, `c<no>` for a comment, ...
    pub anchor: String,
    pub heading: Option<String>,
    /// Which of the item's own passages this is (a comment: its number),
    /// so [`text_of`] can find the text again.
    pub part: u64,
    pub recorded_ms: i64,
    /// current, closed or historical
    pub state: &'static str,
    /// written by an outside source (a connector, a device), RL-52
    pub outside: bool,
    terms: Counts,
    /// only the item's title was indexed: the index reached its limit
    pub(super) title_only: bool,
    len: u32,
    /// entities named in it (by name or alias, case rules applied)
    mentions: BTreeSet<usize>,
    /// item ids written in it (`DV-4`)
    ids: BTreeSet<u64>,
}

/// What the index knows about one item with passages.
#[derive(Clone, Debug, Default)]
pub struct ItemInfo {
    pub title: String,
    /// items it links to or that link to it (attachments left out), and a
    /// status update's `items`
    pub linked: BTreeSet<u64>,
    pub tags: Vec<String>,
    /// a note's author: flynn (his own words) or the agent (FT-867)
    pub author: Option<String>,
    mentions: BTreeSet<usize>,
    ids: BTreeSet<u64>,
}

/// A name an entity answers to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    pub text: String,
    words: Vec<String>,
    /// all capitals: matches only as written
    pub exact_case: bool,
    /// `name` or `alias`
    pub how: &'static str,
}

impl Name {
    fn new(text: &str, how: &'static str) -> Option<Name> {
        let words: Vec<String> = text::raw_words(text)
            .into_iter()
            .map(|(_, w)| w.to_owned())
            .collect();
        if words.is_empty() {
            return None;
        }
        let exact_case = text.chars().any(char::is_alphabetic)
            && !text.chars().any(char::is_lowercase)
            && words.len() == 1;
        let words = if exact_case {
            words
        } else {
            words.iter().map(|w| w.to_lowercase()).collect()
        };
        Some(Name {
            text: text.trim().to_owned(),
            words,
            exact_case,
            how,
        })
    }

    fn word_eq(&self, i: usize, w: &str) -> bool {
        if self.exact_case {
            self.words[i] == w
        } else {
            self.words[i].eq_ignore_ascii_case(w) || self.words[i] == w.to_lowercase()
        }
    }
}

/// A thing a question can name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entity {
    /// `DV-4`, or `tag:devices`
    pub key: String,
    pub item: Option<u64>,
    /// device, asset, article or tag
    pub kind: &'static str,
    pub names: Vec<Name>,
    /// other items that are the same thing (a device's asset)
    pub also: Vec<u64>,
    pub tag: Option<String>,
    pub retired: bool,
}

/// The whole index, as of one ledger position.
pub struct Index {
    /// The ledger position it was built at.
    pub seq: u64,
    pub passages: Vec<Passage>,
    pub items: BTreeMap<u64, ItemInfo>,
    pub entities: Vec<Entity>,
    words: Lexicon,
    /// the words of all passages together
    total_len: u64,
    /// the passages only the Portal searches, and their words together
    portal_passages: usize,
    portal_len: u64,
    /// which fields are sensitive is its to say
    pub schema: Arc<dyn Schema>,
    /// when a search last used it: an idle index is let go
    pub used: Instant,
    /// first lower-case word of a name -> (entity, name)
    by_word: HashMap<String, Vec<(usize, usize)>>,
    /// every item that is not voided, with the kind a question sees it as
    pub live: BTreeMap<u64, &'static str>,
    /// how many files had been forgotten
    forgotten: usize,
    /// about the memory behind the passages and items
    held: usize,
    /// the limit, [`MAX_BYTES`] except in tests
    cap: usize,
    /// past the limit: titles only
    pub titles_only: bool,
}

/// What a build needs from the ledger, copied out so the build itself can
/// run after the ledger is let go (FT-1485).
pub struct Source {
    schema: Arc<dyn Schema>,
    seq: u64,
    entities: Vec<Entity>,
    live: BTreeMap<u64, &'static str>,
    forgotten: usize,
    /// the items gathered again; None for a whole build
    changed: Option<BTreeSet<u64>>,
    items: Vec<SourceItem>,
}

struct SourceItem {
    id: u64,
    info: ItemInfo,
    passages: Vec<SourcePassage>,
}

struct SourcePassage {
    kind: String,
    class: Class,
    raw: Raw,
    state: &'static str,
    outside: bool,
    part: u64,
    /// the title, on the item's first own passage
    head: String,
}

fn s<'a>(it: &'a ItemState, f: &str) -> Option<&'a str> {
    it.fields
        .get(f)
        .and_then(Value::as_str)
        .filter(|x| !x.trim().is_empty())
}

fn strs(it: &ItemState, f: &str) -> Vec<String> {
    it.fields
        .get(f)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// `DV-4` (or `F-006`) to its item id.
pub fn parse_ref(s: &str) -> Option<u64> {
    let (p, n) = s.trim().rsplit_once('-')?;
    if p.is_empty() || !p.bytes().all(|b| b.is_ascii_uppercase()) || p.len() > 4 {
        return None;
    }
    let n: u64 = n.parse().ok()?;
    make_id(p, n)
}

/// Every item id written in `s` (`DV-4`, `CDX-85`, `F-006`).
fn ids_in(s: &str) -> BTreeSet<u64> {
    let b = s.as_bytes();
    let mut out = BTreeSet::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_uppercase() && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) {
            let p_end = i + b[i..].iter().take_while(|c| c.is_ascii_uppercase()).count();
            if p_end < b.len() && b[p_end] == b'-' {
                let n_end = p_end
                    + 1
                    + b[p_end + 1..]
                        .iter()
                        .take_while(|c| c.is_ascii_digit())
                        .count();
                let boundary = n_end >= b.len() || !b[n_end].is_ascii_alphanumeric();
                if n_end > p_end + 1
                    && boundary
                    && let Some(id) = parse_ref(&s[i..n_end])
                {
                    out.insert(id);
                }
                i = n_end.max(i + 1);
                continue;
            }
            i = p_end;
            continue;
        }
        i += 1;
    }
    out
}

/// Does this type hold anything sensitive, however deep?
fn holds_sensitive(ty: &FieldType) -> bool {
    match ty {
        FieldType::Sensitive(_) => true,
        FieldType::Object { fields } => fields.iter().any(|f| holds_sensitive(&f.ty)),
        FieldType::List { item, .. } => holds_sensitive(item),
        FieldType::OneOf(options) => options.iter().any(holds_sensitive),
        _ => false,
    }
}

/// `it` without the fields its kind marks sensitive: nothing the index reads,
/// names or shows comes from one.
pub(super) fn plain<'a>(schema: &dyn Schema, it: &'a ItemState) -> Cow<'a, ItemState> {
    let Some(spec) = schema.kind(&it.kind) else {
        return Cow::Borrowed(it);
    };
    let hide = |name: &str| spec.field(name).is_some_and(|f| holds_sensitive(&f.ty));
    if !it.fields.keys().any(|k| hide(k)) {
        return Cow::Borrowed(it);
    }
    let mut out = it.clone();
    out.fields.retain(|k, _| !hide(k));
    Cow::Owned(out)
}

/// The time field `f` of `it` was last written.
fn written_at(it: &ItemState, f: &str) -> i64 {
    it.history
        .iter()
        .rev()
        .find_map(|h| match &h.ev {
            Event::Patched { set, .. } | Event::KindChanged { set, .. } if set.contains_key(f) => {
                Some(h.meta.t)
            }
            _ => None,
        })
        .unwrap_or(it.created.t)
}

/// The class of an item's own passages, or None when it has none.
fn class_of(kind: &str) -> Option<Class> {
    Some(match kind {
        "article" => Class::Codex,
        "decision" | "legacy_decision" => Class::Decision,
        "rule" | "instruction" => Class::Rule,
        "status_update" => Class::Status,
        "note" => Class::Note,
        k if flynnos_tickets::kinds::is_ticket(k) => Class::Ticket,
        _ => return None,
    })
}

/// Kinds recall never reads, their comments included: people (RL-53) and
/// Flynn's own marks. The search and the day view both ask here.
pub(super) fn private_kind(kind: &str) -> bool {
    HIDDEN_KINDS.contains(&kind)
}

fn state_of(it: &ItemState, class: Class) -> &'static str {
    if class == Class::Status {
        return "historical";
    }
    // an archived note is still searched, and marked as such (FT-867)
    if class == Class::Note && it.fields.get("archived").and_then(Value::as_bool) == Some(true) {
        return "archived";
    }
    let gone = it.closed.is_some()
        || matches!(s(it, "status"), Some("rejected" | "withdrawn"))
        || s(it, "state") == Some("retired")
        || (it.kind == "asset"
            && (matches!(s(it, "lifecycle"), Some("retired" | "sold"))
                || s(it, "confirm") == Some("ignored")))
        || (it.kind == "open_loop" && s(it, "state").is_some_and(|x| x != "open"));
    if gone { "closed" } else { "current" }
}

/// One raw passage before its words are counted.
struct Raw {
    anchor: String,
    heading: Option<String>,
    text: String,
    recorded_ms: i64,
}

fn raw_sections(md: &str, first: &str, at: i64) -> Vec<Raw> {
    text::sections(md, first)
        .into_iter()
        .map(
            |Section {
                 heading,
                 anchor,
                 text,
             }| Raw {
                anchor,
                heading,
                text,
                recorded_ms: at,
            },
        )
        .collect()
}

/// About the memory a passage takes beyond its own slot in the list.
fn passage_bytes(p: &Passage) -> usize {
    let text = |s: &str| s.len() + 16;
    text(&p.kind)
        + text(&p.anchor)
        + p.heading.as_deref().map_or(0, text)
        + p.terms.bytes()
        + (p.mentions.len() + p.ids.len()) * 16
}

/// About the memory one item's entry takes.
fn item_bytes(i: &ItemInfo) -> usize {
    160 + i.title.len()
        + i.tags.iter().map(|t| t.len() + 40).sum::<usize>()
        + (i.linked.len() + i.mentions.len() + i.ids.len()) * 16
}

/// The fields of a kind that are searched as one passage, by name. Nothing
/// else of it is read, so a serial, a plate, a VIN, a position, an address or
/// a price is never in the index. A person has no list here (RL-53).
fn thing_fields(kind: &str) -> &'static [&'static str] {
    match kind {
        "asset" => &[
            "handle",
            "type",
            "make",
            "model",
            "lifecycle",
            "notes",
            "tire_size",
            "fuel",
            "battery_profile",
            "tags",
        ],
        "place" => &["type"],
        "device" => &["job", "system"],
        "project" => &["body"],
        "stage" => &["goal", "exit", "blocked_note"],
        "step" => &["note"],
        "service" => &["provider", "plan", "limit_note"],
        "open_loop" => &["closed_note"],
        "checkpoint" => &["done", "next"],
        _ => &[],
    }
}

/// The text of an item's [`Class::Thing`] passage, or None when it has none.
/// Empty when only its name is searched.
fn thing_text(it: &ItemState) -> Option<String> {
    let mut lines = Vec::new();
    match it.kind.as_str() {
        "article" => {
            let claims = it.fields.get("claims").and_then(Value::as_array);
            lines.extend(
                claims
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c.get("text").and_then(Value::as_str))
                    .map(str::to_owned),
            );
            if lines.is_empty() {
                return None;
            }
        }
        "asset" | "place" | "device" | "project" | "stage" | "step" | "service" | "procedure"
        | "open_loop" | "checkpoint" => {
            for f in thing_fields(&it.kind) {
                match it.fields.get(*f) {
                    Some(Value::String(x)) => lines.push(x.clone()),
                    Some(Value::Array(_)) => lines.extend(strs(it, f)),
                    _ => {}
                }
            }
        }
        _ => return None,
    }
    Some(lines.join("\n"))
}

fn thing_anchor(it: &ItemState) -> &'static str {
    if it.kind == "article" {
        "claims"
    } else {
        "about"
    }
}

/// One passage for each file on the item, by the number of its link: its name
/// and caption. A forgotten file is left out.
fn file_raws(view: &View, it: &ItemState) -> Vec<(u64, Raw)> {
    view.attachments_of(it.id)
        .into_iter()
        .filter(|l| match &l.to {
            // nor one a hidden record has too: no page lists it
            Ref::Blob(hash) => !view.forgotten.contains_key(hash) && !hidden::blob(view, hash),
            _ => false,
        })
        .filter_map(|l| {
            let meta = |k: &str| l.meta.as_ref()?.get(k)?.as_str();
            let text = [meta("filename"), meta("caption")]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ");
            (!text.is_empty()).then(|| {
                let raw = Raw {
                    anchor: format!("file-{}", l.no),
                    heading: None,
                    text,
                    recorded_ms: l.at,
                };
                (l.no, raw)
            })
        })
        .collect()
}

/// The passages of one item's own fields.
fn item_raws(it: &ItemState, class: Class) -> Vec<Raw> {
    let one = |anchor: &str, text: String, at: i64| Raw {
        anchor: anchor.into(),
        heading: None,
        text,
        recorded_ms: at,
    };
    let mut out = Vec::new();
    match class {
        Class::Codex => {
            if let Some(b) = s(it, "body") {
                out.extend(raw_sections(b, "top", written_at(it, "body")));
            }
            if let Some(n) = s(it, "notes") {
                out.extend(raw_sections(n, "notes", written_at(it, "notes")));
            }
            let mut sum = String::new();
            for f in ["why", "area"] {
                if let Some(x) = s(it, f) {
                    sum.push_str(x);
                    sum.push('\n');
                }
            }
            for x in strs(it, "need") {
                sum.push_str(&x);
                sum.push('\n');
            }
            if out.is_empty() || !sum.trim().is_empty() {
                out.push(one("about", sum.trim().to_owned(), it.updated.t));
            }
        }
        Class::Decision => {
            let mut sum = String::new();
            for f in ["question", "outcome"] {
                if let Some(x) = s(it, f) {
                    sum.push_str(x);
                    sum.push('\n');
                }
            }
            out.push(one("summary", sum.trim().to_owned(), it.created.t));
            for f in ["body", "md"] {
                if let Some(b) = s(it, f) {
                    out.extend(raw_sections(b, "body", written_at(it, f)));
                }
            }
            for f in ["reading", "words"] {
                if let Some(b) = s(it, f) {
                    out.push(one(f, b.trim().to_owned(), written_at(it, f)));
                }
            }
        }
        Class::Rule => {
            let mut t = String::new();
            for f in ["text", "md", "gotcha"] {
                if let Some(x) = s(it, f) {
                    t.push_str(x);
                    t.push('\n');
                }
            }
            out.push(one("text", t.trim().to_owned(), it.updated.t));
        }
        Class::Ticket | Class::Note => {
            let body = s(it, "body").unwrap_or("");
            let mut parts = raw_sections(body, "body", written_at(it, "body"));
            if parts.is_empty() {
                parts.push(one("body", String::new(), it.created.t));
            }
            out.extend(parts);
        }
        Class::Status => {
            let at = written_at(it, "body");
            for sec in text::sections(s(it, "body").unwrap_or(""), "top") {
                let base = sec.anchor.clone();
                for (n, item) in text::items(&sec.text).into_iter().enumerate() {
                    out.push(Raw {
                        anchor: format!("{base}-{}", n + 1),
                        heading: sec.heading.clone(),
                        text: item,
                        recorded_ms: at,
                    });
                }
            }
            if out.is_empty() {
                out.push(one("top", String::new(), it.created.t));
            }
        }
        Class::Comment | Class::Thing | Class::File => {}
    }
    out
}

/// The text of one passage, read again from `view`: what an excerpt is cut
/// from. A passage with no text of its own (a ticket with no body) shows its
/// title.
///
/// None when the view no longer says what was indexed at ledger position
/// `seq`: the item was voided, or, for its own passages, written since. The
/// caller then indexes again, so an excerpt never comes from a newer text
/// than the score and the anchor. Comments are only ever added, so a write to
/// their item does not change them.
pub fn text_of(view: &View, schema: &dyn Schema, seq: u64, p: &Passage) -> Option<String> {
    let it = view.items.get(&p.item).filter(|it| !it.voided)?;
    let it = plain(schema, it);
    let it = &*it;
    if p.title_only {
        let written = it.history.last().is_some_and(|h| h.seq > seq);
        return (!written).then(|| title_of(it));
    }
    if p.class == Class::Comment {
        let body = &view
            .comments
            .get(&p.item)?
            .iter()
            .find(|c| c.no == p.part)?
            .body;
        let shown = if body.trim().is_empty() { "" } else { body };
        return Some(shown.to_owned());
    }
    if p.class == Class::File {
        // the link may have been removed, or the file forgotten
        let raw = file_raws(view, it).into_iter().find(|f| f.0 == p.part)?;
        return Some(raw.1.text);
    }
    if it.history.last().is_some_and(|h| h.seq > seq) {
        return None;
    }
    if p.class == Class::Thing {
        let text = thing_text(it)?;
        return Some(if text.trim().is_empty() {
            title_of(it)
        } else {
            text
        });
    }
    let n = usize::try_from(p.part).ok()?;
    let text = item_raws(it, p.class).into_iter().nth(n)?.text;
    Some(if !text.trim().is_empty() {
        text
    } else if p.part == 0 {
        title_of(it)
    } else {
        String::new()
    })
}

/// The title an item shows under (a note with no title: its first line).
pub(super) fn title_of(it: &ItemState) -> String {
    if it.kind == flynnos_records::kinds::NOTE {
        return flynnos_records::note_title(it, 120);
    }
    // the kinds whose one line is in another field
    let own = match it.kind.as_str() {
        "open_loop" | "step" => Some("text"),
        "checkpoint" => Some("summary"),
        _ => None,
    };
    ["title", "subject", "name", "code"]
        .into_iter()
        .chain(own)
        .find_map(|f| s(it, f))
        .unwrap_or("")
        .to_owned()
}

impl Source {
    /// Copy what the index is built from out of `view`. `outside` says
    /// whether a write (an item's creation, a comment) came from an outside
    /// source.
    pub fn gather(
        view: &View,
        schema: &Arc<dyn Schema>,
        outside: &dyn Fn(&Meta) -> bool,
    ) -> Source {
        Self::collect(view, schema, outside, entities(view, &**schema), None)
    }

    /// Copy only what changed since `ix` was built. When the entity directory
    /// changed, or the ledger went back, this is a whole build again.
    pub fn gather_since(view: &View, outside: &dyn Fn(&Meta) -> bool, ix: &Index) -> Source {
        let entities = entities(view, &*ix.schema);
        // forgetting a file writes no item's history, so it is a whole build
        let same = view.last_seq >= ix.seq
            && entities == ix.entities
            && view.forgotten.len() == ix.forgotten;
        let changed = same.then(|| changed_since(view, ix));
        Self::collect(view, &ix.schema, outside, entities, changed)
    }

    /// How many items are indexed again; None for a whole build.
    pub fn changed(&self) -> Option<usize> {
        self.changed.as_ref().map(BTreeSet::len)
    }

    fn collect(
        view: &View,
        schema: &Arc<dyn Schema>,
        outside: &dyn Fn(&Meta) -> bool,
        entities: Vec<Entity>,
        changed: Option<BTreeSet<u64>>,
    ) -> Source {
        let mut source = Source {
            schema: Arc::clone(schema),
            seq: view.last_seq,
            entities,
            live: BTreeMap::new(),
            forgotten: view.forgotten.len(),
            changed: None,
            items: Vec::new(),
        };
        for it in view.items.values() {
            if it.voided {
                continue;
            }
            let seen_as = match it.kind.as_str() {
                "device" => "device",
                "asset" => "asset",
                "article" => "article",
                _ => "item",
            };
            source.live.insert(it.id, seen_as);
            if changed.as_ref().is_some_and(|c| !c.contains(&it.id)) {
                continue;
            }
            if private_kind(&it.kind) {
                continue;
            }
            let it = plain(&**schema, it);
            let it = &*it;
            let own = class_of(&it.kind);
            let comments = view.comments.get(&it.id).map_or(&[][..], Vec::as_slice);
            let thing = thing_text(it);
            let files = file_raws(view, it);
            if own.is_none() && comments.is_empty() && thing.is_none() && files.is_empty() {
                continue;
            }
            let title = title_of(it);
            let mut info = ItemInfo {
                title: title.clone(),
                tags: strs(it, "tags"),
                author: (it.kind == flynnos_records::kinds::NOTE)
                    .then(|| flynnos_records::note_author(view, it)),
                ..ItemInfo::default()
            };
            let outs = view.links_out(it.id).into_iter().map(|l| id_of_ref(&l.to));
            let ins = view
                .backlinks(it.id)
                .into_iter()
                .map(|l| id_of_ref(&l.from));
            let named = strs(it, "items").into_iter().map(|x| parse_ref(&x));
            // only live items that may be shown: no voided ones, no people
            // (RL-53) and no marks
            info.linked
                .extend(outs.chain(ins).chain(named).flatten().filter(|id| {
                    view.items
                        .get(id)
                        .is_some_and(|o| !o.voided && !private_kind(&o.kind))
                }));
            let item_outside = it.history.first().is_none_or(|h| outside(&h.meta));
            let mut passages = Vec::new();
            if let Some(class) = own {
                let state = state_of(it, class);
                for (n, raw) in item_raws(it, class).into_iter().enumerate() {
                    // the title rides on the first passage only, so a long
                    // ticket's title does not count once per section
                    let head = if n == 0 { title.clone() } else { String::new() };
                    passages.push(SourcePassage {
                        kind: it.kind.clone(),
                        class,
                        raw,
                        state,
                        outside: item_outside,
                        part: n as u64,
                        head,
                    });
                }
            }
            if let Some(text) = thing {
                // an article's claims: its title is on its first page passage
                let head = if own.is_none() {
                    title.clone()
                } else {
                    String::new()
                };
                passages.push(SourcePassage {
                    kind: it.kind.clone(),
                    class: Class::Thing,
                    raw: Raw {
                        anchor: thing_anchor(it).into(),
                        heading: None,
                        text,
                        recorded_ms: it.updated.t,
                    },
                    state: state_of(it, Class::Thing),
                    outside: item_outside,
                    part: 0,
                    head,
                });
            }
            let state = match state_of(it, own.unwrap_or(Class::Thing)) {
                "closed" => "closed",
                _ => "current",
            };
            for (part, raw) in files {
                passages.push(SourcePassage {
                    kind: it.kind.clone(),
                    class: Class::File,
                    raw,
                    state,
                    outside: item_outside,
                    part,
                    head: String::new(),
                });
            }
            for c in comments {
                passages.push(SourcePassage {
                    kind: "comment".into(),
                    class: Class::Comment,
                    raw: Raw {
                        anchor: format!("c{}", c.no),
                        heading: None,
                        text: c.body.clone(),
                        recorded_ms: c.meta.t,
                    },
                    state,
                    outside: outside(&c.meta),
                    part: c.no,
                    head: String::new(),
                });
            }
            source.items.push(SourceItem {
                id: it.id,
                info,
                passages,
            });
        }
        source.changed = changed;
        source
    }
}

/// The items whose passages or links may differ from what `ix` holds: those
/// written or commented on since, both ends of a link added or removed, and,
/// for an item that was voided or brought back, whatever names or links it.
fn changed_since(view: &View, ix: &Index) -> BTreeSet<u64> {
    let since = ix.seq;
    let mut out: BTreeSet<u64> = view
        .items
        .values()
        .filter(|it| it.history.last().is_some_and(|h| h.seq > since))
        .map(|it| it.id)
        .collect();
    out.extend(
        view.comments
            .iter()
            .filter(|(_, list)| list.last().is_some_and(|c| c.seq > since))
            .map(|(id, _)| *id),
    );
    for r in view.links.records() {
        if r.seq > since || r.removed.as_ref().is_some_and(|x| x.seq > since) {
            out.extend([id_of_ref(&r.from), id_of_ref(&r.to)].into_iter().flatten());
        }
    }
    // a file is hidden while a hidden record has it too, so whoever else has
    // a file of a changed item, or one attached or detached, is read again
    let mut files: BTreeSet<&str> = BTreeSet::new();
    for r in view.links.records() {
        if let Ref::Blob(hash) = &r.to
            && (r.seq > since
                || r.removed.as_ref().is_some_and(|x| x.seq > since)
                || id_of_ref(&r.from).is_some_and(|id| out.contains(&id)))
        {
            files.insert(hash);
        }
    }
    for hash in files {
        out.extend(
            view.blob_attachments(hash)
                .into_iter()
                .filter_map(|r| id_of_ref(&r.from)),
        );
    }
    let came_or_went: BTreeSet<u64> = out
        .iter()
        .copied()
        .filter(|id| view.items.get(id).is_some_and(|it| !it.voided) != ix.live.contains_key(id))
        .collect();
    if !came_or_went.is_empty() {
        for &id in &came_or_went {
            out.extend(view.links_out(id).iter().filter_map(|l| id_of_ref(&l.to)));
            out.extend(view.backlinks(id).iter().filter_map(|l| id_of_ref(&l.from)));
        }
        // a status update names items without a link
        out.extend(
            view.items
                .values()
                .filter(|it| {
                    strs(it, "items")
                        .iter()
                        .filter_map(|x| parse_ref(x))
                        .any(|x| came_or_went.contains(&x))
                })
                .map(|it| it.id),
        );
    }
    out
}

impl Index {
    /// Build the index from what [`Source::gather`] copied.
    pub fn from_source(source: Source) -> Index {
        Index::capped(source, MAX_BYTES)
    }

    fn capped(source: Source, cap: usize) -> Index {
        let entities = source.entities;
        let schema = source.schema;
        let mut by_word: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
        for (e, ent) in entities.iter().enumerate() {
            for (n, name) in ent.names.iter().enumerate() {
                by_word
                    .entry(name.words[0].to_lowercase())
                    .or_default()
                    .push((e, n));
            }
        }
        // longest names first, so `MacBook Pro 2` wins over `MacBook Pro`
        for v in by_word.values_mut() {
            v.sort_by_key(|(e, n)| std::cmp::Reverse(entities[*e].names[*n].words.len()));
        }
        let mut ix = Index {
            seq: source.seq,
            passages: Vec::new(),
            items: BTreeMap::new(),
            entities,
            words: Lexicon::default(),
            total_len: 0,
            portal_passages: 0,
            portal_len: 0,
            schema,
            used: Instant::now(),
            by_word,
            live: source.live,
            forgotten: source.forgotten,
            held: 0,
            cap,
            titles_only: false,
        };
        ix.add(source.items);
        ix
    }

    /// Bring the index to the position of `source`: the changed items' old
    /// passages go and their new ones come. A whole build replaces it all.
    pub fn apply(&mut self, source: Source) {
        let Some(changed) = &source.changed else {
            // the old one is let go first, so there are never two in memory
            let cap = self.cap;
            self.passages = Vec::new();
            self.words = Lexicon::default();
            self.items = BTreeMap::new();
            self.by_word = HashMap::new();
            *self = Index::capped(source, cap);
            return;
        };
        let (words, total_len) = (&mut self.words, &mut self.total_len);
        let (portal_passages, portal_len) = (&mut self.portal_passages, &mut self.portal_len);
        let held = &mut self.held;
        self.passages.retain(|p| {
            let gone = changed.contains(&p.item);
            if gone {
                let portal = p.class.portal_only();
                words.remove(&p.terms, portal);
                if portal {
                    *portal_passages -= 1;
                    *portal_len -= u64::from(p.len);
                }
                *total_len -= u64::from(p.len);
                *held = held.saturating_sub(passage_bytes(p));
            }
            !gone
        });
        self.items.retain(|id, info| {
            let gone = changed.contains(id);
            if gone {
                *held = held.saturating_sub(item_bytes(info));
            }
            !gone
        });
        self.seq = source.seq;
        self.live = source.live;
        self.forgotten = source.forgotten;
        self.add(source.items);
        self.compact(COMPACT_AT);
    }

    /// Let go of the words edits left behind (see [`Lexicon::compact`]).
    fn compact(&mut self, least: usize) {
        if let Some(new) = self.words.compact(least) {
            for p in &mut self.passages {
                p.terms.renumber(&new);
            }
        }
    }

    fn add(&mut self, items: Vec<SourceItem>) {
        for mut item in items {
            if self.titles_only {
                item.passages.truncate(1);
                for p in &mut item.passages {
                    p.head = item.info.title.clone();
                    p.raw.text = String::new();
                    p.raw.heading = None;
                    p.raw.anchor = String::new();
                }
            }
            for p in item.passages {
                self.push(item.id, p, &mut item.info);
            }
            self.held += item_bytes(&item.info);
            self.items.insert(item.id, item.info);
            if !self.titles_only && self.bytes() > self.cap {
                self.keep_titles_only();
            }
        }
        // growing doubles the list; do not keep the spare half
        if self.passages.capacity() > self.passages.len() + self.passages.len() / 8 {
            self.passages.shrink_to_fit();
        }
    }

    /// About how much memory the index takes: what it holds and the spare
    /// room of its lists, not what the allocator has set aside.
    pub fn bytes(&self) -> usize {
        let names: usize = self
            .entities
            .iter()
            .map(|e| 160 + e.names.iter().map(|n| 2 * n.text.len() + 96).sum::<usize>())
            .sum();
        self.passages.capacity() * std::mem::size_of::<Passage>()
            + self.held
            + self.words.bytes()
            + names
            + self.live.len() * 40
            + self.items.len() * 32
    }

    /// Drop everything but each item's title: the index reached its limit.
    fn keep_titles_only(&mut self) {
        eprintln!(
            "flynnos-mcp: the search index passed {} MB; only titles are indexed now",
            self.cap >> 20
        );
        self.titles_only = true;
        let old = std::mem::take(&mut self.passages);
        self.words = Lexicon::default();
        self.total_len = 0;
        self.portal_passages = 0;
        self.portal_len = 0;
        self.held = 0;
        for info in self.items.values_mut() {
            info.mentions.clear();
            info.ids.clear();
            self.held += item_bytes(info);
        }
        let mut seen = BTreeSet::new();
        for mut p in old {
            if !seen.insert(p.item) {
                continue;
            }
            let title = self.items.get(&p.item).map_or("", |i| i.title.as_str());
            let portal = p.class.portal_only();
            let (terms, len) = self.words.add(text::terms(&hidden::strip(title)), portal);
            p.terms = terms;
            p.len = len.max(1);
            p.title_only = true;
            p.anchor = String::new();
            p.heading = None;
            p.mentions = BTreeSet::new();
            p.ids = BTreeSet::new();
            self.total_len += u64::from(p.len);
            if portal {
                self.portal_passages += 1;
                self.portal_len += u64::from(p.len);
            }
            self.held += passage_bytes(&p);
            self.passages.push(p);
        }
    }

    /// Everything a question can see, in a fixed order, to compare an updated
    /// index with a whole build.
    #[cfg(test)]
    pub fn dump(&self, view: &View) -> String {
        let mut p: Vec<String> = self
            .passages
            .iter()
            .map(|p| {
                format!(
                    "{:?} {:?}",
                    (
                        p.item,
                        p.class,
                        p.part,
                        &p.anchor,
                        &p.heading,
                        p.recorded_ms
                    ),
                    (
                        p.state,
                        p.outside,
                        p.len,
                        &p.mentions,
                        &p.ids,
                        self.words.spelled(&p.terms),
                        text_of(view, &*self.schema, self.seq, p)
                    ),
                )
            })
            .collect();
        p.sort();
        format!(
            "{} {} {:?} {:?}\n{}",
            self.seq,
            self.avg_len(true),
            self.items,
            self.live,
            p.join("\n")
        )
    }

    fn push(&mut self, item: u64, passage: SourcePassage, info: &mut ItemInfo) {
        let SourcePassage {
            kind,
            class,
            raw: r,
            state,
            outside,
            part,
            head,
        } = passage;
        let head = head.as_str();
        let mut indexed = String::with_capacity(head.len() + r.text.len() + 40);
        indexed.push_str(head);
        indexed.push('\n');
        if let Some(h) = &r.heading {
            indexed.push_str(h);
            indexed.push('\n');
        }
        indexed.push_str(&r.text);
        let portal = class.portal_only();
        // the words and names leave hidden ids out; `ids` keeps them, for
        // `recall`, which may be asked about one
        let found = hidden::strip(&indexed);
        let (terms, len) = self.words.add(text::terms(&found), portal);
        self.total_len += u64::from(len.max(1));
        if portal {
            self.portal_passages += 1;
            self.portal_len += u64::from(len.max(1));
        }
        let mentions: BTreeSet<usize> = self.names_in(&found).into_iter().map(|m| m.0).collect();
        let mut ids = ids_in(&indexed);
        ids.remove(&item);
        // what the whole item names counts for `recall` too, so only from
        // what `recall` reads
        if !portal {
            info.mentions.extend(mentions.iter().copied());
            info.ids.extend(ids.iter().copied());
        }
        let passage = Passage {
            item,
            kind,
            class,
            anchor: r.anchor,
            heading: r.heading,
            part,
            recorded_ms: r.recorded_ms,
            state,
            outside,
            terms,
            title_only: self.titles_only,
            len: len.max(1),
            mentions,
            ids,
        };
        self.held += passage_bytes(&passage);
        self.passages.push(passage);
    }

    /// The entity names in `s`: (entity, name, first word, past last word),
    /// longest first, never overlapping.
    pub fn names_in(&self, s: &str) -> Vec<(usize, usize, usize, usize)> {
        let words = text::raw_words(s);
        let mut out = Vec::new();
        let mut i = 0;
        while i < words.len() {
            let key = words[i].1.to_lowercase();
            let hit = self.by_word.get(&key).and_then(|cands| {
                cands.iter().find(|(e, n)| {
                    let name = &self.entities[*e].names[*n];
                    let k = name.words.len();
                    i + k <= words.len() && (0..k).all(|j| name.word_eq(j, words[i + j].1))
                })
            });
            match hit {
                Some(&(e, n)) => {
                    let k = self.entities[e].names[n].words.len();
                    out.push((e, n, i, i + k));
                    i += k;
                }
                None => i += 1,
            }
        }
        out
    }

    /// Case-insensitive name matches that are not exact: `table` for the
    /// all-capitals `TABLE` (shown as a guess, never used).
    pub fn guesses_in(&self, s: &str, taken: &BTreeSet<usize>) -> Vec<(String, usize)> {
        let mut out = Vec::new();
        for (i, (_, w)) in text::raw_words(s).into_iter().enumerate() {
            if taken.contains(&i) {
                continue;
            }
            for &(e, n) in self.by_word.get(&w.to_lowercase()).into_iter().flatten() {
                let name = &self.entities[e].names[n];
                if name.exact_case && name.words.len() == 1 && name.words[0] != w {
                    out.push((w.to_owned(), e));
                }
            }
        }
        out
    }

    /// How many passages a search sees: `recall` does not see the Portal's.
    pub fn seen(&self, portal: bool) -> usize {
        self.passages.len() - if portal { 0 } else { self.portal_passages }
    }

    fn avg_len(&self, portal: bool) -> f64 {
        let len = self.total_len - if portal { 0 } else { self.portal_len };
        (len as f64 / self.seen(portal).max(1) as f64).max(1.0)
    }

    fn idf(&self, df: u32, portal: bool) -> f64 {
        let n = self.seen(portal) as f64;
        let df = f64::from(df);
        (1.0 + (n - df + 0.5) / (df + 0.5)).ln()
    }

    /// How rare the match `m` is, one of the matches `list` of a typed word:
    /// never rarer than that word itself, so a rare longer word (`writer`
    /// for `write`) cannot count for more than the word typed.
    fn match_idf(&self, list: &[Match], m: &Match, portal: bool) -> f64 {
        let typed = list
            .first()
            .filter(|f| f.worth >= 1.0)
            .map_or(0, |f| self.words.passages_with(f.word, portal));
        self.idf(self.words.passages_with(m.word, portal).max(typed), portal)
    }

    /// The indexed words each typed term stands for.
    pub fn wanted(&self, terms: &[String], portal: bool) -> Vec<Vec<Match>> {
        terms
            .iter()
            .map(|t| matching::matches(&self.words, t, portal))
            .collect()
    }

    /// Is `term` one of the words `wanted` stands for?
    pub fn is_wanted(&self, wanted: &[Vec<Match>], term: &str) -> bool {
        self.words
            .get(term)
            .is_some_and(|id| wanted.iter().flatten().any(|m| m.word == id))
    }

    /// What `title` adds to every passage of its item: a typed word in the
    /// title counts far more than one in the text.
    pub fn title_score(
        &self,
        title: &str,
        wanted: &[Vec<Match>],
        portal: bool,
    ) -> (f64, Vec<usize>) {
        const TITLE: f64 = 2.5;
        let held: Vec<u32> = text::terms(&hidden::strip(title))
            .into_iter()
            .filter_map(|t| self.words.get(&t))
            .collect();
        let mut score = 0.0;
        let mut matched = Vec::new();
        for (i, list) in wanted.iter().enumerate() {
            let best = list
                .iter()
                .filter(|m| held.contains(&m.word))
                .map(|m| TITLE * m.worth * self.match_idf(list, m, portal))
                .max_by(f64::total_cmp);
            if let Some(b) = best {
                score += b;
                matched.push(i);
            }
        }
        (score, matched)
    }

    /// BM25 of passage `p` for the `wanted` words, and which terms matched.
    pub fn bm25(&self, p: &Passage, wanted: &[Vec<Match>], portal: bool) -> (f64, Vec<usize>) {
        const K1: f64 = 1.2;
        const B: f64 = 0.75;
        let mut score = 0.0;
        let mut matched = Vec::new();
        let norm = K1 * (1.0 - B + B * f64::from(p.len) / self.avg_len(portal));
        for (i, list) in wanted.iter().enumerate() {
            // the best word this passage holds for the typed one
            let best = list
                .iter()
                .filter_map(|m| {
                    let tf = f64::from(p.terms.times(m.word)?);
                    Some(m.worth * self.match_idf(list, m, portal) * tf * (K1 + 1.0) / (tf + norm))
                })
                .max_by(f64::total_cmp);
            if let Some(b) = best {
                score += b;
                matched.push(i);
            }
        }
        (score, matched)
    }

    /// The idf of a set of related passages (for an entity's bonus).
    pub fn idf_of_count(&self, n: usize, portal: bool) -> f64 {
        self.idf(u32::try_from(n).unwrap_or(u32::MAX), portal)
    }

    /// How passage `p` relates to a target (an entity or an item id):
    /// `Some("is")` for the item itself, `links`, `mentions` (in this
    /// passage) or `item_mentions` (elsewhere in its item).
    pub fn relation(&self, p: &Passage, t: &Target) -> Option<&'static str> {
        if t.ids.contains(&p.item) {
            return Some("is");
        }
        let info = self.items.get(&p.item)?;
        if t.ids.iter().any(|i| info.linked.contains(i))
            || t.tag.as_ref().is_some_and(|g| info.tags.contains(g))
        {
            return Some("links");
        }
        if t.entity.is_some_and(|e| p.mentions.contains(&e))
            || t.ids.iter().any(|i| p.ids.contains(i))
        {
            return Some("mentions");
        }
        if t.entity.is_some_and(|e| info.mentions.contains(&e))
            || t.ids.iter().any(|i| info.ids.contains(i))
        {
            return Some("item_mentions");
        }
        None
    }
}

/// A resolved name, as ranking uses it.
#[derive(Clone, Debug)]
pub struct Target {
    pub key: String,
    pub entity: Option<usize>,
    pub ids: BTreeSet<u64>,
    pub tag: Option<String>,
    /// 1 for a clear name, less when it was one of several
    pub weight: f64,
}

/// The entity directory of `view`.
fn entities(view: &View, schema: &dyn Schema) -> Vec<Entity> {
    let mut out = Vec::new();
    let mut device_assets: BTreeMap<u64, usize> = BTreeMap::new();
    let mut tags: BTreeSet<String> = BTreeSet::new();
    for it in view.items.values().filter(|i| !i.voided) {
        let it = plain(schema, it);
        let it = &*it;
        match it.kind.as_str() {
            "device" => {
                let Some(name) = s(it, "name").and_then(|n| Name::new(n, "name")) else {
                    continue;
                };
                let mut names = vec![name];
                if let Some(c) = s(it, "config_id")
                    && !names.iter().any(|n| n.text.eq_ignore_ascii_case(c))
                {
                    names.extend(Name::new(c, "alias"));
                }
                let also: Vec<u64> = s(it, "asset").and_then(parse_ref).into_iter().collect();
                for a in &also {
                    device_assets.insert(*a, out.len());
                }
                out.push(Entity {
                    key: display(it.id),
                    item: Some(it.id),
                    kind: "device",
                    names,
                    also,
                    tag: None,
                    retired: s(it, "state") == Some("retired"),
                });
            }
            "article" => {
                tags.extend(strs(it, "tags"));
                let Some(t) = s(it, "title") else { continue };
                // a one-word title would match plain prose
                if let Some(n) = Name::new(t, "name").filter(|n| n.words.len() >= 2 || n.exact_case)
                {
                    out.push(Entity {
                        key: display(it.id),
                        item: Some(it.id),
                        kind: "article",
                        names: vec![n],
                        also: Vec::new(),
                        tag: None,
                        retired: false,
                    });
                }
            }
            _ => {}
        }
    }
    for it in view
        .items
        .values()
        .filter(|i| !i.voided && i.kind == "asset")
    {
        let it = plain(schema, it);
        let it = &*it;
        // like find: an asset counts once it is confirmed (absent means
        // unconfirmed; ignored never counts)
        if s(it, "confirm") != Some("confirmed") {
            continue;
        }
        let mut names: Vec<Name> = s(it, "name")
            .and_then(|n| Name::new(n, "name"))
            .into_iter()
            .collect();
        if let Some(h) = s(it, "handle")
            && !names.iter().any(|n| n.text.eq_ignore_ascii_case(h))
        {
            names.extend(Name::new(h, "alias"));
        }
        if let Some(&d) = device_assets.get(&it.id) {
            // the same thing as a device: its names are the device's aliases
            for mut n in names {
                if !out[d].names.iter().any(|m| m.text == n.text) {
                    n.how = "alias";
                    out[d].names.push(n);
                }
            }
            continue;
        }
        if names.is_empty() {
            continue;
        }
        out.push(Entity {
            key: display(it.id),
            item: Some(it.id),
            kind: "asset",
            names,
            also: Vec::new(),
            tag: None,
            retired: matches!(s(it, "lifecycle"), Some("retired" | "sold" | "disposed")),
        });
    }
    for t in tags.into_iter().filter(|t| t.len() >= 4) {
        if let Some(n) = Name::new(&t.replace('-', " "), "name") {
            out.push(Entity {
                key: format!("tag:{t}"),
                item: None,
                kind: "tag",
                names: vec![n],
                also: Vec::new(),
                tag: Some(t),
                retired: false,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema() -> Arc<dyn Schema> {
        Arc::new(flynnos_items::TestSchema::default())
    }

    /// An item written at ledger position 1.
    fn item(id: u64, kind: &str, fields: Value) -> ItemState {
        let meta = Meta {
            rc: 1,
            t: 10,
            agent: "desk".into(),
            session: "s".into(),
            wv: 0,
        };
        ItemState {
            id,
            kind: kind.into(),
            fields: fields.as_object().cloned().unwrap_or_default(),
            parent: None,
            links: Vec::new(),
            closed: None,
            voided: false,
            version: 1,
            created: meta.clone(),
            updated: meta,
            history: Vec::new(),
        }
    }

    #[test]
    fn a_passage_text_read_again_is_the_text_that_was_indexed() {
        let long = format!(
            "## Long\n\n{}\n\n{}",
            "alpha ".repeat(300),
            "omega ".repeat(300)
        );
        let made = [
            ("FT-1", "task", json!({"subject": "empty body"})),
            ("FT-2", "task", json!({"subject": "long one", "body": long})),
            (
                "FT-3",
                "task",
                json!({"subject": "accents", "body": "Caf\u{e9} na\u{ef}ve \u{65e5}\u{672c}"}),
            ),
            (
                "F-1",
                "decision",
                json!({"question": "which pump", "outcome": "the small one",
                    "body": "## Why\nIt is quiet.", "reading": "as heard"}),
            ),
            (
                "SU-1",
                "status_update",
                json!({"title": "week", "body": "- first bullet\n- second bullet"}),
            ),
            ("NT-1", "note", json!({"body": "a note to keep"})),
        ];
        let mut view = View {
            last_seq: 5,
            ..View::default()
        };
        for (name, kind, fields) in made {
            let id = parse_ref(name).unwrap_or_else(|| panic!("{name}"));
            view.items.insert(id, item(id, kind, fields));
        }
        let first = parse_ref("FT-1").unwrap_or_default();
        view.comments.insert(
            first,
            vec![flynnos_items::model::Comment {
                no: 7,
                seq: 4,
                item: first,
                body: "a comment".into(),
                meta: view.items[&first].created.clone(),
            }],
        );
        let ix = Index::from_source(Source::gather(&view, &schema(), &|_| false));
        let shown: Vec<String> = ix
            .passages
            .iter()
            .map(|p| {
                text_of(&view, &*ix.schema, ix.seq, p).unwrap_or_else(|| panic!("{}", p.anchor))
            })
            .collect();
        for want in [
            "empty body",
            "a comment",
            "which pump\nthe small one",
            "It is quiet.",
            "as heard",
            "- first bullet",
            "- second bullet",
            "a note to keep",
            "Caf\u{e9} na\u{ef}ve \u{65e5}\u{672c}",
        ] {
            assert!(
                shown.iter().any(|t| t == want),
                "{want:?} not in {shown:#?}"
            );
        }
        // the long section is two parts, each with its own half
        let parts: Vec<&String> = ix
            .passages
            .iter()
            .zip(&shown)
            .filter(|(p, _)| p.anchor.starts_with("long"))
            .map(|(_, t)| t)
            .collect();
        assert_eq!(parts.len(), 2, "{shown:#?}");
        assert!(parts[0].starts_with("alpha") && parts[1].starts_with("omega"));

        // written or voided since: no text rather than another one
        let p = ix
            .passages
            .iter()
            .find(|p| p.item == first && p.class == Class::Ticket)
            .unwrap_or_else(|| panic!("FT-1"));
        let c = ix
            .passages
            .iter()
            .find(|p| p.class == Class::Comment)
            .unwrap_or_else(|| panic!("comment"));
        let mut later = item(first, "task", json!({"subject": "new"}));
        later.history.push(flynnos_items::model::HistEntry {
            version: 2,
            seq: 6,
            meta: later.created.clone(),
            ev: Event::Voided {},
        });
        view.items.insert(first, later.clone());
        assert_eq!(text_of(&view, &*ix.schema, ix.seq, p), None);
        assert_eq!(
            text_of(&view, &*ix.schema, ix.seq, c).as_deref(),
            Some("a comment")
        );
        later.voided = true;
        view.items.insert(first, later);
        assert_eq!(text_of(&view, &*ix.schema, ix.seq, c), None);
    }

    #[test]
    fn ids_are_found_on_word_bounds() {
        let got = ids_in("see DV-4, CDX-85 and F-006; not xDV-5 or DV-6a");
        let want: BTreeSet<u64> = ["DV-4", "CDX-85", "F-6"]
            .iter()
            .filter_map(|s| parse_ref(s))
            .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn all_caps_names_match_as_written() {
        let n = Name::new("TABLE", "name").unwrap();
        assert!(n.exact_case && n.word_eq(0, "TABLE") && !n.word_eq(0, "table"));
        let m = Name::new("MacBook Pro", "name").unwrap();
        assert!(!m.exact_case && m.word_eq(0, "macbook"));
    }

    /// A made-up ledger's worth of text, at about the size of the real one.
    /// Words are drawn so that a few are common and most are rare.
    struct Made(u64);

    impl Made {
        fn below(&mut self, n: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (self.0 >> 33) % n
        }

        fn words(&mut self, n: usize) -> String {
            let mut out = String::new();
            for _ in 0..n {
                let a = self.below(40_000);
                let w = a * self.below(40_000) / 40_000;
                out.push_str(&format!("w{w:x}q "));
            }
            out
        }

        fn item(&mut self, id: u64, kind: &str, class: Class, each: &[usize]) -> SourceItem {
            let title = self.words(8);
            let passages = each
                .iter()
                .enumerate()
                .map(|(n, &words)| SourcePassage {
                    kind: kind.into(),
                    class,
                    raw: Raw {
                        anchor: format!("section-{n}"),
                        heading: Some("synthetic heading".into()),
                        text: self.words(words),
                        recorded_ms: 1,
                    },
                    state: "current",
                    outside: false,
                    part: n as u64,
                    head: if n == 0 { title.clone() } else { String::new() },
                })
                .collect();
            SourceItem {
                id,
                info: ItemInfo {
                    title,
                    tags: vec!["synthetic".into(), "scale".into()],
                    ..ItemInfo::default()
                },
                passages,
            }
        }
    }

    /// 2,000 items, 6,800 comments, 250 status updates, 1,200 readings (which
    /// have no text) and the records and files of the Portal's search.
    fn todays_scale() -> Source {
        let mut made = Made(7);
        let mut items = Vec::new();
        for id in 1..=1_700 {
            // four comments to a ticket
            let mut t = made.item(id, "task", Class::Ticket, &[60, 60, 60, 60]);
            let comments = made.item(id, "comment", Class::Comment, &[150, 150, 150, 150]);
            t.passages.extend(comments.passages);
            items.push(t);
        }
        for id in 1_701..=1_740 {
            items.push(made.item(id, "article", Class::Codex, &[150; 10]));
        }
        for id in 1_741..=1_990 {
            items.push(made.item(id, "status_update", Class::Status, &[25; 25]));
        }
        for id in 1_991..=2_500 {
            items.push(made.item(id, "asset", Class::Thing, &[30]));
        }
        for id in 2_501..=2_800 {
            items.push(made.item(id, "task", Class::File, &[6]));
        }
        Source {
            schema: schema(),
            seq: 146_000,
            entities: Vec::new(),
            live: (1..=4_000).map(|id| (id, "item")).collect(),
            forgotten: 0,
            changed: None,
            items,
        }
    }

    /// Resident memory of this process, on Linux.
    fn resident() -> Option<usize> {
        let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
        let pages: usize = statm.split(' ').nth(1)?.parse().ok()?;
        Some(pages * 4096)
    }

    #[test]
    fn index_at_todays_scale_stays_under_its_limit() {
        let empty = resident();
        let source = todays_scale();
        let ix = Index::from_source(source);
        let built = resident();
        let (passages, counted, titles_only) = (ix.passages.len(), ix.bytes(), ix.titles_only);
        drop(ix);
        let dropped = resident();
        recognizer::alloc::give_back();
        // CI shows this line (.config/nextest.toml). Resident memory is of the
        // whole test process, which runs this one test.
        println!(
            "index at today's scale: {passages} passages, {counted} bytes counted; resident \
             {empty:?} empty, {built:?} with the index, {dropped:?} after it is dropped, {:?} \
             after the freed pages are given back",
            resident()
        );
        assert!(!titles_only, "{counted} bytes");
    }

    #[test]
    fn past_its_limit_the_index_keeps_titles_only() {
        let full = Index::from_source(todays_scale());
        let small = Index::capped(todays_scale(), 4 << 20);
        assert!(small.titles_only);
        // one passage an item, and far less memory
        assert_eq!(small.passages.len(), small.items.len());
        assert!(small.bytes() < full.bytes() / 4, "{}", small.bytes());
        let (&id, info) = small.items.iter().next().expect("an item");
        let word = text::terms(&info.title).into_iter().next().expect("a word");
        let number = small.words.get(&word).expect("the title is indexed");
        assert!(
            small
                .passages
                .iter()
                .any(|p| p.item == id && p.terms.times(number).is_some())
        );
    }
}

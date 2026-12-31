//! The Portal's search (FT-2011): the same index and ranking as `recall`,
//! answered as groups of hits for a person, with a short piece of the text
//! and where in it the typed words are.

use super::index::{self, Class, Index, Passage};
use super::{Asked, Cache, Kinds, RETRIES, Ranked, ask, hidden, rank, text};
use crate::core::Core;
use flynnos_items::ids::display;
use flynnos_items::model::{ItemState, View};
use flynnos_items::schema::Schema;
use flynnos_links::Ref;
use serde_json::{Value, json};

/// Hits shown per group, and when one group alone is asked for.
const PER_GROUP: usize = 8;
const ONE_GROUP: usize = 40;
/// Characters of a snippet, and of it before the first found word.
const SNIPPET: usize = 180;
const LEAD: usize = 50;

/// The group a kind of item is listed under.
fn group_of(kind: &str) -> &'static str {
    match kind {
        "article" => "codex",
        "decision" | "legacy_decision" | "rule" | "instruction" => "decisions",
        "note" => "notes",
        "status_update" => "status",
        "asset" => "assets",
        "device" => "devices",
        "project" | "stage" | "step" => "projects",
        k if flynnos_tickets::kinds::is_ticket(k) => "tickets",
        _ => "other",
    }
}

fn field<'a>(it: &'a ItemState, name: &str) -> Option<&'a str> {
    it.fields.get(name).and_then(Value::as_str)
}

/// Markdown as the words it shows: a snippet draws no marks. Line by line,
/// before the lines are joined.
fn plain(src: &str) -> String {
    // a table's rule line says nothing
    let rule = |l: &str| l.len() >= 3 && l.contains("--") && l.chars().all(|c| "|:- ".contains(c));
    let cells_of = |l: &str| -> Vec<String> {
        // one pipe a side, so an empty first cell stays; `\|` is in a cell
        let l = l.strip_prefix('|').unwrap_or(l);
        let l = l.strip_suffix('|').unwrap_or(l).replace("\\|", "\u{1}");
        let inner = l.split('|');
        inner.map(|c| c.trim().replace('\u{1}', "|")).collect()
    };
    let mut out = Vec::new();
    // the column names of the table being read, said again with each cell
    let mut head: Vec<String> = Vec::new();
    let mut lines = src.lines().map(str::trim).peekable();
    while let Some(mut l) = lines.next() {
        if rule(l) {
            continue;
        }
        if !l.starts_with('|') {
            head.clear();
        } else if lines.peek().is_some_and(|n| rule(n)) {
            head = cells_of(l);
            lines.next();
            // a table with no row still says its names
            if lines.peek().is_some_and(|n| n.starts_with('|')) {
                continue;
            }
            head.clear();
        }
        let marker = l.trim_start_matches('#');
        if marker.len() < l.len() && marker.starts_with(' ') {
            l = marker.trim_start();
        }
        while let Some(rest) = ["> ", "- ", "* ", "+ ", "[ ] ", "[x] ", "[X] "]
            .iter()
            .find_map(|m| l.strip_prefix(m))
        {
            l = rest.trim_start();
        }
        let cells = if l.starts_with('|') {
            // a row ends with a mark, or it runs into the next one
            let row = cells_of(l);
            let named: Vec<String> = row
                .iter()
                .enumerate()
                .map(|(i, c)| match head.get(i).filter(|h| !h.is_empty()) {
                    Some(h) => format!("{h}: {c}"),
                    None => c.clone(),
                })
                .collect();
            let between = if head.is_empty() { " \u{b7} " } else { ", " };
            named.join(between) + ";"
        } else {
            l.replace(" | ", " \u{b7} ")
        };
        let mut words = unlinked(&cells.replace("**", "").replace("__", "").replace('`', ""));
        // "Caveats::" is one colon too many; `a::b` is a name and stays
        if words.ends_with("::") {
            words.pop();
        }
        out.push(words.replace(":: ", ": "));
    }
    out.join("\n")
}

/// `[words](address)` as `words`.
fn unlinked(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(mid) = rest.find("](") {
        let Some(open) = rest[..mid].rfind('[') else {
            break;
        };
        let Some(end) = rest[mid + 2..].find(')') else {
            break;
        };
        let before = &rest[..open];
        out.push_str(before.strip_suffix('!').unwrap_or(before));
        out.push_str(&rest[open + 1..mid]);
        rest = &rest[mid + 3 + end..];
    }
    out.push_str(rest);
    out
}

/// A piece of `passage` around the first found word, on one line, and the
/// found words in it as `[from, to]` counted as a browser counts (UTF-16).
/// Empty when the passage says no more than the title.
fn snippet(passage: &str, title: &str, found: &dyn Fn(&str) -> bool) -> (String, Vec<[usize; 2]>) {
    let flat = plain(passage)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if flat.is_empty() || flat == title {
        return (String::new(), Vec::new());
    }
    let wanted = |w: &str| text::term(w).is_some_and(|t| found(&t));
    let first = text::raw_words(&flat)
        .into_iter()
        .find(|(_, w)| wanted(w))
        .map_or(0, |(at, _)| at);
    let mut start = flat[..first]
        .char_indices()
        .rev()
        .nth(LEAD - 1)
        .map_or(0, |(i, _)| i);
    if start > 0 {
        // on to the next word, unless that would pass the found one
        start += flat[start..first].find(' ').map_or(0, |i| i + 1);
    }
    let mut end = flat[start..]
        .char_indices()
        .nth(SNIPPET)
        .map_or(flat.len(), |(i, _)| start + i);
    if end < flat.len()
        && let Some(space) = flat[start..end].rfind(' ')
        && start + space > first
    {
        end = start + space;
    }
    let cut = &flat[start..end];
    let lead = if start > 0 { "\u{2026}" } else { "" };
    let tail = if end < flat.len() { "\u{2026}" } else { "" };
    let units = |s: &str| s.encode_utf16().count();
    let marks = text::raw_words(cut)
        .into_iter()
        .filter(|(_, w)| wanted(w))
        .map(|(at, w)| {
            let from = units(lead) + units(&cut[..at]);
            [from, from + units(w)]
        })
        .collect();
    (format!("{lead}{cut}{tail}"), marks)
}

/// May `it` be a result at all? Not a voided item, a hidden kind, or an asset
/// Flynn said to ignore.
fn listed(it: &ItemState) -> bool {
    !it.voided
        && !index::private_kind(&it.kind)
        && !(it.kind == "asset" && field(it, "confirm") == Some("ignored"))
}

/// Is the file of attachment `no` on item `id` still one that may be searched?
fn file_listed(v: &View, id: u64, no: u64) -> bool {
    v.attachments_of(id)
        .into_iter()
        .any(|l| l.no == no && matches!(&l.to, Ref::Blob(h) if !hidden::blob(v, h)))
}

/// The item the text names by its id, if it may be shown.
fn jump(v: &View, schema: &dyn Schema, asked: &Asked) -> Option<Value> {
    let id = asked
        .resolved
        .iter()
        .filter(|r| r.method == "id")
        .find_map(|r| r.id.as_deref().and_then(index::parse_ref))?;
    let it = v.items.get(&id).filter(|it| listed(it))?;
    let it = index::plain(schema, it);
    Some(json!({
        "id": display(id),
        "kind": it.kind,
        "title": hidden::mask(&index::title_of(&it)),
        "status": field(&it, "status").map(hidden::mask),
    }))
}

/// One group being filled.
struct Group {
    name: &'static str,
    count: usize,
    hits: Vec<Value>,
}

/// The answer from what was ranked. None when a shown item was written after
/// the index was made; with `skip`, such a hit is left out instead.
fn answer(
    v: &View,
    ix: &Index,
    asked: &Asked,
    ranked: &Ranked,
    types: &[String],
    open: Option<bool>,
    skip: bool,
) -> Option<Value> {
    let room = if types.len() == 1 {
        ONE_GROUP
    } else {
        PER_GROUP
    };
    let found = |term: &str| ix.is_wanted(&ranked.wanted, term);
    let mut groups: Vec<Group> = Vec::new();
    for s in &ranked.hits {
        let p: &Passage = &ix.passages[s.p];
        let Some(it) = v.items.get(&p.item).filter(|it| listed(it)) else {
            continue;
        };
        // whatever the index holds, the view as it is now says what is shown
        if p.class == Class::File && !p.title_only && !file_listed(v, p.item, p.part) {
            continue;
        }
        let it = index::plain(&*ix.schema, it);
        let is_open = !matches!(p.state, "closed" | "archived");
        let name = group_of(&it.kind);
        if open.is_some_and(|o| o != is_open)
            || (!types.is_empty() && !types.iter().any(|t| t == name))
        {
            continue;
        }
        let full = groups
            .iter()
            .any(|g| g.name == name && g.hits.len() >= room);
        let passage = if full {
            None
        } else {
            match index::text_of(v, &*ix.schema, ix.seq, p) {
                Some(text) => Some(text),
                None if skip => continue,
                None => return None,
            }
        };
        let at = match groups.iter().position(|g| g.name == name) {
            Some(at) => at,
            None => {
                groups.push(Group {
                    name,
                    count: 0,
                    hits: Vec::new(),
                });
                groups.len() - 1
            }
        };
        let group = &mut groups[at];
        group.count += 1;
        let Some(passage) = passage else {
            continue;
        };
        let title = hidden::mask(ix.items.get(&p.item).map_or("", |i| i.title.as_str()));
        let (snippet, marks) = snippet(&hidden::mask(&passage), &title, &found);
        let place = match p.class {
            Class::Comment => Some("comment"),
            Class::File => Some("file"),
            _ => p.heading.as_deref(),
        };
        let place = place.map(hidden::mask);
        // the page's anchor for a masked heading is made from the masked text
        let anchor = hidden::replace(&p.anchor, "hidden");
        // an asset nobody has confirmed yet says so (F-008)
        let unconfirmed =
            it.kind == "asset" && field(&it, "confirm").unwrap_or("unconfirmed") == "unconfirmed";
        group.hits.push(json!({
            "unconfirmed": unconfirmed,
            "id": display(p.item),
            "kind": it.kind,
            "title": title,
            "status": field(&it, "status").map(hidden::mask),
            "open": is_open,
            "updated": it.updated.t,
            "where": place,
            "anchor": anchor,
            "snippet": snippet,
            "marks": marks,
        }));
    }
    Some(json!({
        "titles_only": ix.titles_only,
        "jump": jump(v, &*ix.schema, asked),
        "groups": groups
            .into_iter()
            .map(|g| json!({"type": g.name, "count": g.count, "hits": g.hits}))
            .collect::<Vec<_>>(),
    }))
}

/// Add the help (GEM) pages with these words. They are part of the program
/// and searched where they are, so the index holds none of them.
fn add_help(answer: &mut Value, query: &str, types: &[String], open: Option<bool>) {
    // a page is neither open nor closed
    if open.is_some() || (!types.is_empty() && !types.iter().any(|t| t == "gem")) {
        return;
    }
    let room = if types.len() == 1 {
        ONE_GROUP
    } else {
        PER_GROUP
    };
    let found = crate::gem_search::search(query);
    let words = text::raw_words(query)
        .into_iter()
        .filter_map(|(_, w)| text::term(w))
        .collect::<Vec<_>>();
    let typed = |t: &str| words.iter().any(|w| w == t);
    let hits: Vec<Value> = found["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .take(room)
        .filter_map(|p| {
            let (kind, slug) = (p["kind"].as_str()?, p["slug"].as_str()?);
            let title = slug.replace(['_', '-'], " ");
            let line = p["line"].as_str().unwrap_or("");
            let (snippet, marks) = snippet(line, &title, &typed);
            Some(json!({
                "id": format!("{kind}/{slug}"),
                "kind": "gem",
                "title": title,
                "status": null,
                "open": true,
                "href": format!("/help?p={kind}/{slug}"),
                "snippet": snippet,
                "marks": marks,
            }))
        })
        .collect();
    if hits.is_empty() {
        return;
    }
    if let Some(groups) = answer["groups"].as_array_mut() {
        groups.push(json!({"type": "gem", "count": found["count"], "hits": hits}));
    }
}

/// The question worked out and ranked over `ix`.
fn find(ix: &Index, query: &str) -> (Asked, Ranked) {
    let has = |id: u64| ix.live.get(&id).copied();
    let asked = ask(ix, query, &[], &has, true);
    let ranked = rank(
        ix,
        &asked,
        &Kinds {
            portal: true,
            ..Kinds::default()
        },
        false,
        true,
        None,
        None,
        &|_| String::new(),
    );
    (asked, ranked)
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// Use `cache` as this core's index, so one process holds one index
    /// however many cores it has (FT-1913: memory is short).
    pub fn with_recall_cache(mut self, cache: Cache) -> Self {
        self.recall = cache;
        self
    }

    /// The Portal's search for a signed-in person: `{jump, groups: [{type,
    /// count, hits}]}`. `types` keeps only those groups (empty: all); `open`
    /// keeps only open or only closed items. People records and Flynn's marks
    /// are never in the index, and their ids are neither shown nor found.
    pub fn portal_search(&self, query: &str, types: &[String], open: Option<bool>) -> Value {
        let mut out = self.portal_records(query, types, open);
        add_help(&mut out, &hidden::strip(query), types, open);
        out
    }

    /// The groups found in the ledger.
    fn portal_records(&self, query: &str, types: &[String], open: Option<bool>) -> Value {
        for _ in 0..RETRIES {
            let out = self.with_index(
                || {},
                |ix: &Index| -> Option<Value> {
                    let (asked, ranked) = find(ix, query);
                    self.store
                        .read(|v, _| answer(v, ix, &asked, &ranked, types, open, false))
                },
            );
            if let Some(out) = out {
                return out;
            }
        }
        // writes keep changing what is shown: leave out what changed. Ranking
        // stays outside the ledger lock, so no write waits for it
        self.with_index(
            || {},
            |ix: &Index| {
                let (asked, ranked) = find(ix, query);
                self.store
                    .read(|v, _| answer(v, ix, &asked, &ranked, types, open, true))
                    .unwrap_or_else(|| json!({"jump": null, "groups": []}))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, Ident};
    use disc_store_file::MemStore;
    use flynnos_items::model::Actor;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_platform::HomeZone;
    use flynnos_sextant::Door;
    use flynnos_tron::{Done, Principal};
    use flynnos_tron::{Tron, TronConfig};
    use std::sync::Arc;

    #[test]
    fn a_snippet_is_cut_around_the_word_and_marks_it() {
        let found = |t: &str| t == "gasket";
        let long = format!(
            "{}the gasket\nleaks {}",
            "word ".repeat(40),
            "more ".repeat(60)
        );
        let (s, marks) = snippet(&long, "title", &found);
        assert!(s.starts_with('\u{2026}') && s.ends_with('\u{2026}'), "{s}");
        assert!(s.chars().count() <= SNIPPET + 2, "{s}");
        let units: Vec<u16> = s.encode_utf16().collect();
        assert_eq!(marks.len(), 1);
        let [from, to] = marks[0];
        assert_eq!(String::from_utf16_lossy(&units[from..to]), "gasket");
        // a letter outside the basic plane counts two, as in a browser
        let (s, marks) = snippet("\u{1f600} gasket", "title", &found);
        assert_eq!((s.as_str(), marks), ("\u{1f600} gasket", vec![[3, 9]]));
        assert_eq!(snippet("title", "title", &found).0, "");
    }

    #[test]
    fn regression_2010_a_snippet_shows_words_not_markdown() {
        let found = |t: &str| t == "gasket";
        let md = "## Pump\n\n| Part | Size |\n|---|:--:|\n| **gasket** | `10 mm` |\n- [the maker](https://example.org/x) says so";
        let (s, marks) = snippet(md, "title", &found);
        assert_eq!(s, "Pump Part: gasket, Size: 10 mm; the maker says so");
        let units: Vec<u16> = s.encode_utf16().collect();
        let [from, to] = marks[0];
        assert_eq!(String::from_utf16_lossy(&units[from..to]), "gasket");
    }

    #[test]
    fn regression_2022_cells_and_colons_do_not_run_together() {
        let none = |_: &str| false;
        let md = "Caveats::\n| Tab | Path |\n|---|---|\n| Now | /now |\nstd::fs stays";
        assert_eq!(
            snippet(md, "title", &none).0,
            "Caveats: Tab: Now, Path: /now; std::fs stays"
        );
    }

    #[test]
    fn regression_2010_an_empty_or_piped_cell_keeps_its_column() {
        let none = |_: &str| false;
        let md = "| Part | Size | Use |\n|---|---|---|\n|| 5 | a \\| b |";
        assert_eq!(
            snippet(md, "title", &none).0,
            "Part: , Size: 5, Use: a | b;"
        );
    }

    #[test]
    fn a_word_in_a_body_is_found_grouped_and_filtered() {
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
        let call = |name: &str, args: Value| {
            let r = core.call(name, args.as_object().cloned(), &who);
            let v = r.structured_content.unwrap_or_default();
            assert!(!r.is_error.unwrap_or(false), "{name}: {v}");
            v
        };
        let p = call(
            "plan",
            json!({"ops": [{"op": "create", "kind": "task", "reason": "synthetic tag",
                "fields": {"subject": "synthetic pump", "body": "## Seal\nThe gasket leaks.",
                    "category": "unsorted", "tags": ["synthetic", "test"], "priority": "low"}}]}),
        );
        call(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": "k-portal-search-1"}),
        );
        let out = core.portal_search("gasket", &[], None);
        assert_eq!(out["groups"][0]["type"], "tickets", "{out}");
        assert_eq!(out["groups"][0]["count"], 1);
        let hit = &out["groups"][0]["hits"][0];
        assert_eq!(hit["title"], "synthetic pump");
        assert_eq!(hit["where"], "Seal");
        assert_eq!(hit["snippet"], "The gasket leaks.");
        assert_eq!(hit["marks"], json!([[4, 10]]));
        assert_eq!(out["jump"], Value::Null);

        let id = hit["id"].as_str().unwrap().to_owned();
        let out = core.portal_search(&id.to_lowercase(), &[], None);
        assert_eq!(out["jump"]["id"], id.as_str(), "{out}");
        assert_eq!(out["jump"]["title"], "synthetic pump");

        let codex = vec!["codex".to_owned()];
        assert_eq!(
            core.portal_search("gasket", &codex, None)["groups"],
            json!([])
        );
        assert_eq!(
            core.portal_search("gasket", &[], Some(false))["groups"],
            json!([])
        );
    }

    #[test]
    fn one_record_of_each_kind_is_found_and_private_fields_are_not() {
        let zone = HomeZone::default();
        let tron = Tron::boot(
            MemStore::new(),
            crate::default_plugins(&zone).expect("the plugins load"),
            TronConfig::default(),
            Arc::new(ManualClock::new(1_796_472_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        let dir = std::env::temp_dir().join(format!("fmpsearch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("root")).unwrap();
        let core = Core::new(
            Arc::new(tron),
            Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: zone,
            },
        )
        .with_uploads(
            crate::blobs::Uploads::new(
                dir.join("blobs"),
                &[dir.join("root")],
                None,
                crate::blobs::DEFAULT_QUOTA,
            )
            .unwrap(),
        );
        let who = Ident {
            actor: Some(Actor {
                agent: "desk".into(),
                session: "desk-conn".into(),
            }),
            door: Door::Local,
            scopes: None,
        };
        let call = |name: &str, args: Value| {
            let r = core.call(name, args.as_object().cloned(), &who);
            let v = r.structured_content.unwrap_or_default();
            assert!(!r.is_error.unwrap_or(false), "{name}: {v}");
            v
        };
        let up = call(
            "upload",
            json!({"files": [{"text": "synthetic", "filename": "a.txt"}],
                "idempotency_key": "k-each-upload"}),
        );
        let blob = up["data"]["blobs"][0]["blob"].clone();
        let p = call(
            "plan",
            json!({"ops": [
                {"op": "create", "kind": "asset", "as": "$a", "fields": {"name": "Zebrawood skiff",
                    "type": "generator", "make": "Quillfeather", "serial": "SERIALXQ7"}},
                {"op": "create", "kind": "place", "fields": {"name": "Marmalade shed", "type": "room"}},
                {"op": "create", "kind": "project", "fields": {"name": "synthetic project",
                    "body": "Grow persimmons."}},
                {"op": "create", "kind": "service", "fields": {"name": "Halibut hosting"}},
                {"op": "create", "kind": "open_loop", "fields": {"text": "return the sousaphone"}},
                {"op": "create", "kind": "person", "fields": {"full_name": "Ottoline Synthetic"}},
                {"op": "create", "kind": "article", "fields": {"title": "synthetic manual",
                    "claims": [{"text": "hold the kumquat button", "mark": "source-says",
                        "source": "p. 1"}]}},
                {"op": "attach", "id": "$a", "blob": blob, "filename": "xylophone-wiring.txt",
                    "caption": "synthetic drawing"},
            ]}),
        );
        call(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": "k-each-apply"}),
        );
        for (word, group) in [
            ("zebrawood", "assets"),
            ("quillfeather", "assets"),
            ("xylophone", "assets"),
            ("marmalade", "other"),
            ("persimmons", "projects"),
            ("halibut", "other"),
            ("sousaphone", "other"),
            ("kumquat", "codex"),
        ] {
            let out = core.portal_search(word, &[], None);
            assert_eq!(out["groups"][0]["type"], group, "{word}: {out}");
        }
        let out = core.portal_search("xylophone", &[], None);
        let hit = &out["groups"][0]["hits"][0];
        assert_eq!(hit["where"], "file", "{out}");
        assert_eq!(hit["unconfirmed"], true, "{out}");
        for word in ["SERIALXQ7", "Ottoline"] {
            let out = core.portal_search(word, &[], None);
            assert_eq!(out["groups"], json!([]), "{word}: {out}");
        }
        // recall, the agents' search, reads neither records' fields nor files
        for word in ["quillfeather", "xylophone", "kumquat"] {
            let out = call("recall", json!({"query": word}));
            let hits = out["hits"].as_array().map_or(0, Vec::len);
            assert_eq!(hits, 0, "{word}: {out}");
        }
        // the help pages are searched too
        let out = core.portal_search("passkey", &["gem".into()], None);
        assert_eq!(out["groups"][0]["type"], "gem", "{out}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A core with uploads, and a way to call it.
    struct Rig {
        core: Core<MemStore>,
        dir: std::path::PathBuf,
        n: std::cell::Cell<u32>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Rig {
        fn new(name: &str) -> Rig {
            let zone = HomeZone::default();
            let tron = Tron::boot(
                MemStore::new(),
                crate::default_plugins(&zone).expect("the plugins load"),
                TronConfig::default(),
                Arc::new(ManualClock::new(1_796_472_000_000)),
                Arc::new(CounterRng::default()),
            )
            .unwrap();
            let dir = std::env::temp_dir().join(format!("fmp-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("root")).unwrap();
            let uploads = crate::blobs::Uploads::new(
                dir.join("blobs"),
                &[dir.join("root")],
                None,
                crate::blobs::DEFAULT_QUOTA,
            )
            .unwrap();
            let core = Core::new(
                Arc::new(tron),
                Config {
                    read_only: false,
                    human: true,
                    default_actor: None,
                    time_zone: zone,
                },
            )
            .with_uploads(uploads);
            Rig {
                core,
                dir,
                n: std::cell::Cell::new(0),
            }
        }

        fn call(&self, name: &str, args: Value) -> Value {
            let who = Ident {
                actor: Some(Actor {
                    agent: "desk".into(),
                    session: "desk-conn".into(),
                }),
                door: Door::Local,
                scopes: None,
            };
            let r = self.core.call(name, args.as_object().cloned(), &who);
            let v = r.structured_content.unwrap_or_default();
            assert!(!r.is_error.unwrap_or(false), "{name}: {v}");
            v
        }

        /// Plan and apply one op.
        fn write(&self, op: Value) {
            self.n.set(self.n.get() + 1);
            let p = self.call("plan", json!({"ops": [op]}));
            self.call(
                "apply",
                json!({"plan_id": p["plan_id"], "idempotency_key": format!("k-hide-{:05}", self.n.get())}),
            );
        }

        /// The id and version of the newest item of `kind`.
        fn last(&self, kind: &str) -> (String, String) {
            self.core.store.read(|v, _| {
                let it = v.items.values().rfind(|i| i.kind == kind);
                let it = it.expect("one was made");
                (
                    display(it.id),
                    flynnos_items::engine::version_token(it.version),
                )
            })
        }

        fn create(&self, kind: &str, fields: Value) -> String {
            self.write(
                json!({"op": "create", "kind": kind, "fields": fields, "reason": "synthetic tag"}),
            );
            self.last(kind).0
        }

        fn task(&self, subject: &str, body: &str) -> String {
            self.create(
                "task",
                json!({"subject": subject, "body": body, "category": "unsorted",
                    "tags": ["synthetic", "test"], "priority": "low"}),
            )
        }

        fn search(&self, q: &str) -> Value {
            self.core.portal_search(q, &[], None)
        }

        /// Drop the index, so the next search builds all of it.
        fn forget(&self) {
            *self.core.recall.lock().unwrap() = None;
        }
    }

    /// The answer without the help pages, which are the program's own text and
    /// name made-up ids.
    fn ours(out: &Value) -> Value {
        let mut out = out.clone();
        let groups = out["groups"].as_array_mut().expect("groups");
        groups.retain(|g| g["type"] != "gem");
        out
    }

    /// The item page lists no file that a person record has too.
    #[test]
    fn a_file_also_on_a_person_is_never_searched() {
        let r = Rig::new("shared-file");
        let asset = r.create(
            "asset",
            json!({"name": "Zebrawood skiff", "type": "generator"}),
        );
        let person = r.create("person", json!({"full_name": "Ottoline Synthetic"}));
        let up = r.call(
            "upload",
            json!({"files": [{"text": "synthetic", "filename": "a.txt"}],
                "idempotency_key": "k-shared-upload"}),
        );
        let blob = up["data"]["blobs"][0]["blob"].clone();
        r.write(json!({"op": "attach", "id": asset, "blob": blob,
            "filename": "theodolite-notes.txt", "caption": "synthetic astrolabe"}));
        assert_eq!(r.search("theodolite")["groups"][0]["count"], 1);
        // the index is built: the update must take the file away at once
        r.write(json!({"op": "attach", "id": person, "blob": blob, "filename": "b.txt"}));
        for rebuilt in [false, true] {
            if rebuilt {
                r.forget();
            }
            for q in ["theodolite", "astrolabe"] {
                let out = r.search(q);
                assert_eq!(out["groups"], json!([]), "{q} {rebuilt}: {out}");
            }
            // the item itself is still found, by its own words
            let out = r.search("zebrawood");
            assert_eq!(out["groups"][0]["count"], 1, "{out}");
        }
    }

    /// A mark hides like a person record: its file and its id.
    #[test]
    fn a_file_also_on_a_mark_is_never_searched_nor_is_the_mark() {
        let r = Rig::new("marked-file");
        let asset = r.create(
            "asset",
            json!({"name": "Zebrawood skiff", "type": "generator"}),
        );
        let up = r.call(
            "upload",
            json!({"files": [{"text": "synthetic", "filename": "a.txt"}],
                "idempotency_key": "k-marked-upload"}),
        );
        let blob = up["data"]["blobs"][0]["blob"].clone();
        r.write(json!({"op": "attach", "id": asset, "blob": blob,
            "filename": "theodolite-notes.txt"}));
        assert_eq!(ours(&r.search("theodolite"))["groups"][0]["count"], 1);
        // only the owner's page makes a mark
        let owner = Principal::web_human("flynn", "portal:s-test-1");
        let by_owner = |ops: Value, key: &str| {
            let done = r.core.tron.apply_inline(&owner, &ops, key);
            assert!(matches!(done, Ok(Done::Applied(_))), "{ops}");
        };
        by_owner(
            json!([{"op": "create", "kind": "mark", "fields": {
                "target": "gem:item-kind/bug", "style": "yellow", "quote": "synthetic"}}]),
            "k-marked-create",
        );
        let mark = r.last("mark").0;
        by_owner(
            json!([{"op": "attach", "id": mark, "blob": blob, "filename": "b.txt"}]),
            "k-marked-attach",
        );
        let out = ours(&r.search("theodolite"));
        assert_eq!(out["groups"], json!([]), "{out}");
        r.task(&format!("see {mark} about the flange"), "synthetic");
        let out = ours(&r.search("flange"));
        let title = &out["groups"][0]["hits"][0]["title"];
        assert_eq!(title, "see [hidden] about the flange", "{out}");
        let none = ours(&r.search("MK-999"));
        assert_eq!(none["groups"], json!([]), "{none}");
        assert_eq!(ours(&r.search(&mark)), none);
    }

    #[test]
    fn hidden_ids_are_neither_shown_nor_found() {
        let r = Rig::new("hidden-ids");
        let person = r.create("person", json!({"full_name": "Ottoline Synthetic"}));
        r.task(
            &format!("call {person} about the pump"),
            &format!("## Ask {person}\nThe gasket, says {person}."),
        );
        let clean = |out: &Value| {
            let all = out.to_string().to_uppercase();
            assert!(!all.contains(&person), "{out}");
        };
        let out = r.search("gasket");
        clean(&out);
        let hit = &out["groups"][0]["hits"][0];
        assert_eq!(hit["title"], "call [hidden] about the pump", "{out}");
        assert_eq!(hit["where"], "Ask [hidden]", "{out}");
        assert_eq!(hit["anchor"], "ask-hidden", "{out}");
        // an id search says nothing, the same for a record that is not there
        let spaced = person.to_lowercase().replace('-', " ");
        let none = ours(&r.search("PE-999"));
        assert_eq!(none["groups"], json!([]), "{none}");
        assert_eq!(none["jump"], Value::Null, "{none}");
        for q in [person.as_str(), spaced.as_str()] {
            assert_eq!(ours(&r.search(q)), none, "{q}");
        }
        // written after the index was made
        let (task, _) = r.last("task");
        r.call(
            "comment",
            json!({"id": task, "body": format!("flange from {person}"), "idempotency_key": "k-hide-comment"}),
        );
        let out = r.search("flange");
        assert_eq!(out["groups"][0]["count"], 1, "{out}");
        clean(&out);
        assert_eq!(ours(&r.search(&person)), none);
    }

    #[test]
    fn an_ignored_asset_leaves_the_results_at_once() {
        let r = Rig::new("ignored");
        r.create("asset", json!({"name": "Marmalade lathe", "type": "tool"}));
        assert_eq!(r.search("marmalade")["groups"][0]["count"], 1);
        let (id, v) = r.last("asset");
        r.write(json!({"op": "update", "id": id, "expected_version": v,
            "set": {"confirm": "ignored"}, "reason": "synthetic check"}));
        let out = ours(&r.search("marmalade"));
        assert_eq!(out["groups"], json!([]), "{out}");
        let out = ours(&r.search(&id));
        assert_eq!((&out["groups"], &out["jump"]), (&json!([]), &Value::Null));
    }

    #[test]
    fn a_sensitive_field_is_not_read() {
        let r = Rig::new("sensitive");
        r.create(
            "asset",
            json!({"name": "Halibut skiff", "type": "generator", "serial": "SERIALXQ7"}),
        );
        let schema = r.core.store.schema().clone();
        r.core.store.read(|v, _| {
            let it = v.items.values().find(|i| i.kind == "asset").unwrap();
            assert!(it.fields.contains_key("serial"));
            let seen = index::plain(&*schema, it);
            assert!(!seen.fields.contains_key("serial"));
            assert!(seen.fields.contains_key("name"));
        });
    }

    /// `recall` weighs a word by how many of the passages it reads hold it.
    #[test]
    fn what_only_the_portal_reads_does_not_move_recall() {
        let r = Rig::new("stats");
        r.task("synthetic pump", "The gasket leaks.");
        let score = || {
            r.core.with_index(
                || {},
                |ix| {
                    let w = ix.wanted(&["gasket".to_owned()], false);
                    let p = ix.passages.iter().find(|p| !p.class.portal_only());
                    (w[0].len(), ix.bm25(p.unwrap(), &w, false).0)
                },
            )
        };
        let before = score();
        for name in ["gasket one", "gasket two", "gasketry three"] {
            r.create(
                "asset",
                json!({"name": name, "type": "tool", "notes": "gasket gasket"}),
            );
        }
        assert_eq!(score(), before);
    }

    #[test]
    fn an_idle_index_is_let_go() {
        use std::time::Duration;
        let r = Rig::new("idle");
        r.task("synthetic pump", "The gasket leaks.");
        r.search("gasket");
        crate::recall::free_when_idle(
            &r.core.recall,
            Duration::from_millis(5),
            Duration::from_millis(20),
        );
        for _ in 0..400 {
            if r.core.recall.lock().unwrap().is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(r.core.recall.lock().unwrap().is_none());
        // and built again when asked
        assert_eq!(r.search("gasket")["groups"][0]["count"], 1);
    }
}

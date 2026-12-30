//! The Portal's search (FT-2011): the same index and ranking as `recall`,
//! answered as groups of hits for a person, with a short piece of the text
//! and where in it the typed words are.

use super::index::{self, Class, Index, Passage};
use super::{Asked, Cache, Kinds, RETRIES, Ranked, ask, rank, text};
use crate::core::Core;
use flynnos_items::ids::display;
use flynnos_items::model::{HIDDEN_KINDS, ItemState, View};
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
        k if flynnos_tickets::kinds::is_ticket(k) => "tickets",
        _ => "other",
    }
}

fn field<'a>(it: &'a ItemState, name: &str) -> Option<&'a str> {
    it.fields.get(name).and_then(Value::as_str)
}

/// A piece of `passage` around the first found word, on one line, and the
/// found words in it as `[from, to]` counted as a browser counts (UTF-16).
/// Empty when the passage says no more than the title.
fn snippet(passage: &str, title: &str, found: &dyn Fn(&str) -> bool) -> (String, Vec<[usize; 2]>) {
    let flat = passage.split_whitespace().collect::<Vec<_>>().join(" ");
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

/// The item the text names by its id, if it may be shown.
fn jump(v: &View, asked: &Asked) -> Option<Value> {
    let id = asked
        .resolved
        .iter()
        .filter(|r| r.method == "id")
        .find_map(|r| r.id.as_deref().and_then(index::parse_ref))?;
    let it = v
        .items
        .get(&id)
        .filter(|it| !it.voided && !HIDDEN_KINDS.contains(&it.kind.as_str()))?;
    Some(json!({
        "id": display(id),
        "kind": it.kind,
        "title": index::title_of(it),
        "status": field(it, "status"),
    }))
}

/// One group being filled.
struct Group {
    name: &'static str,
    count: usize,
    hits: Vec<Value>,
}

/// The answer from what was ranked. None when a shown item was written after
/// the index was made.
fn answer(
    v: &View,
    ix: &Index,
    asked: &Asked,
    ranked: &Ranked,
    types: &[String],
    open: Option<bool>,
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
        let Some(it) = v.items.get(&p.item).filter(|it| !it.voided) else {
            continue;
        };
        let is_open = !matches!(p.state, "closed" | "archived");
        let name = group_of(&it.kind);
        if open.is_some_and(|o| o != is_open)
            || (!types.is_empty() && !types.iter().any(|t| t == name))
        {
            continue;
        }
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
        if group.hits.len() >= room {
            continue;
        }
        let title = ix.items.get(&p.item).map_or("", |i| i.title.as_str());
        let passage = index::text_of(v, ix.seq, p)?;
        let (snippet, marks) = snippet(&passage, title, &found);
        let place = if p.class == Class::Comment {
            Some("comment")
        } else {
            p.heading.as_deref()
        };
        group.hits.push(json!({
            "id": display(p.item),
            "kind": it.kind,
            "title": title,
            "status": field(it, "status"),
            "open": is_open,
            "updated": it.updated.t,
            "where": place,
            "anchor": p.anchor,
            "snippet": snippet,
            "marks": marks,
        }));
    }
    Some(json!({
        "jump": jump(v, asked),
        "groups": groups
            .into_iter()
            .map(|g| json!({"type": g.name, "count": g.count, "hits": g.hits}))
            .collect::<Vec<_>>(),
    }))
}

/// The question worked out and ranked over `ix`.
fn find(ix: &Index, query: &str) -> (Asked, Ranked) {
    let has = |id: u64| ix.live.get(&id).copied();
    let asked = ask(ix, query, &[], &has);
    let ranked = rank(
        ix,
        &asked,
        &Kinds::default(),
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
    /// are never in the index.
    pub fn portal_search(&self, query: &str, types: &[String], open: Option<bool>) -> Value {
        for _ in 0..RETRIES {
            let out = self.with_index(
                || {},
                |ix: &Index| -> Option<Value> {
                    let (asked, ranked) = find(ix, query);
                    self.store
                        .read(|v, _| answer(v, ix, &asked, &ranked, types, open))
                },
            );
            if let Some(out) = out {
                return out;
            }
        }
        // writes keep changing what is shown: hold the ledger throughout
        self.store.read(|v, _| {
            let ix = Index::from_source(self.recall_source(v));
            let (asked, ranked) = find(&ix, query);
            answer(v, &ix, &asked, &ranked, types, open)
                .unwrap_or_else(|| json!({"jump": null, "groups": []}))
        })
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
}

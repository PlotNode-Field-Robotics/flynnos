//! The mention index (lane 8B): which items' text names which items.
//!
//! A mention is a **guess**, never a recorded link: somebody wrote an id in
//! a field or a comment, and nothing says what they meant by it. A pair that
//! already has a recorded link (or is parent and child) is left to that link
//! and is never given here. Every answer says it is a guess and the ledger
//! position the index was built at.
//!
//! Ids are read by `flynnos_records::mentions`, the parser status updates
//! use, so code and addresses name nothing and only its prefixes count, with
//! comments (`cm-7`) and receipts (`rc-9`) beside them.
//!
//! Derived and held in memory: ids only, no text, at most [`PER_ITEM`] a
//! source and [`TOTAL`] in all. Over the total, the least lately written
//! sources give theirs up, and answers say they are partial.

// needs lane 8D: its impact list is the first reader
#![allow(dead_code)]

use flynnos_items::ids::make_id;
use flynnos_items::model::{ItemState, View};
use flynnos_records::mentions::{links, notes};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The most ids kept from one item's text. The first ones written are kept:
/// its fields, then its comments, oldest first.
pub(crate) const PER_ITEM: usize = 64;

/// The most ids kept in all (about 2 MB).
pub(crate) const TOTAL: usize = 100_000;

/// What a mention names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Target {
    Item(u64),
    Comment(u64),
    Receipt(u64),
}

impl Target {
    /// `FT-12`, `F-058`, `cm-7` or `rc-9`.
    pub(crate) fn parse(id: &str) -> Option<Target> {
        let (prefix, n) = id.split_once('-')?;
        let n: u64 = n.parse().ok()?;
        match prefix {
            "cm" => Some(Target::Comment(n)),
            "rc" => Some(Target::Receipt(n)),
            _ => make_id(prefix, n).map(Target::Item),
        }
    }

    /// The id as written, items shown by `show`.
    pub(crate) fn show(self, show: impl Fn(u64) -> String) -> String {
        match self {
            Target::Item(i) => show(i),
            Target::Comment(n) => format!("cm-{n}"),
            Target::Receipt(n) => format!("rc-{n}"),
        }
    }
}

/// What one item was read at; the same again means the same text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    version: u32,
    comments: usize,
    last_comment: u64,
}

#[derive(Debug)]
struct Row {
    stamp: Stamp,
    /// When the item or its newest comment was written.
    written: i64,
    names: Box<[Target]>,
    /// Some ids written here are not kept.
    cut: bool,
}

/// An answer from the index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Guess<T = u64> {
    /// The ledger position the index was built at; `None`: an empty ledger.
    pub at_seq: Option<u64>,
    pub ids: Vec<T>,
    /// Some text named more than the index keeps, so ids may be missing.
    pub partial: bool,
}

impl<T: Copy> Guess<T> {
    /// `{"guess":true,"at_seq":…,"ids":[…]}`, ids shown by `show`.
    pub(crate) fn json(&self, show: impl Fn(T) -> String) -> Value {
        let ids: Vec<String> = self.ids.iter().map(|i| show(*i)).collect();
        let mut out = json!({"guess": true, "at_seq": self.at_seq, "ids": ids});
        if self.partial {
            out["partial"] = Value::Bool(true);
        }
        out
    }
}

/// The index. Hold one and [`Mentions::refresh`] it: only items whose text
/// may have changed are read again.
#[derive(Debug)]
pub(crate) struct Mentions {
    at_seq: Option<u64>,
    rows: BTreeMap<u64, Row>,
    /// The ids held, and the most to hold.
    held: usize,
    total: usize,
}

impl Default for Mentions {
    fn default() -> Self {
        Mentions {
            at_seq: None,
            rows: BTreeMap::new(),
            held: 0,
            total: TOTAL,
        }
    }
}

impl Mentions {
    pub(crate) fn build(v: &View) -> Mentions {
        let mut m = Mentions::default();
        m.refresh(v);
        m
    }

    /// Bring the index up to `v`.
    pub(crate) fn refresh(&mut self, v: &View) {
        self.at_seq = v.any_entry.then_some(v.last_seq);
        self.rows
            .retain(|id, _| v.items.get(id).is_some_and(|it| !it.voided));
        for (id, it) in v.items.iter().filter(|(_, it)| !it.voided) {
            let comments = v.comments.get(id).map(Vec::as_slice).unwrap_or_default();
            let stamp = Stamp {
                version: it.version,
                comments: comments.len(),
                last_comment: comments.last().map_or(0, |c| c.seq),
            };
            if self.rows.get(id).is_some_and(|r| r.stamp == stamp) {
                continue;
            }
            let written = comments
                .last()
                .map_or(it.updated.t, |c| c.meta.t.max(it.updated.t));
            let (names, cut) = read(it, comments.iter().map(|c| c.body.as_str()));
            let row = Row {
                stamp,
                written,
                names,
                cut,
            };
            self.held += row.names.len();
            if let Some(old) = self.rows.insert(*id, row) {
                self.held -= old.names.len();
            }
            // a first build does not grow far past the total before trimming
            if self.held > self.total.saturating_mul(2) {
                self.trim();
            }
        }
        self.held = self.rows.values().map(|r| r.names.len()).sum();
        self.trim();
    }

    /// Back under the total: the least lately written rows give up their ids.
    fn trim(&mut self) {
        if self.held <= self.total {
            return;
        }
        let mut oldest: Vec<(i64, u64)> = self
            .rows
            .iter()
            .filter(|(_, r)| !r.names.is_empty())
            .map(|(id, r)| (r.written, *id))
            .collect();
        oldest.sort_unstable();
        for (_, id) in oldest {
            if self.held <= self.total {
                break;
            }
            if let Some(r) = self.rows.get_mut(&id) {
                self.held -= r.names.len();
                r.names = Box::default();
                r.cut = true;
            }
        }
    }

    /// What `source`'s text names.
    pub(crate) fn named_by(&self, v: &View, source: u64) -> Guess<Target> {
        let row = self.rows.get(&source);
        let names = row.map(|r| &r.names[..]).unwrap_or_default();
        // one walk over the comments for all that are named
        let wanted: BTreeSet<u64> = names
            .iter()
            .filter_map(|t| match t {
                Target::Comment(n) => Some(*n),
                _ => None,
            })
            .collect();
        let found: BTreeSet<u64> = if wanted.is_empty() {
            BTreeSet::new()
        } else {
            let all = v.comments.values().flatten();
            all.map(|c| c.no).filter(|n| wanted.contains(n)).collect()
        };
        let ids = names
            .iter()
            .copied()
            .filter(|t| match t {
                Target::Item(to) => is_shown(v, *to) && !recorded(v, source, *to),
                Target::Comment(n) => found.contains(n),
                Target::Receipt(n) => v.journal.contains_key(n),
            })
            .collect();
        Guess {
            at_seq: self.at_seq,
            ids,
            partial: row.is_some_and(|r| r.cut),
        }
    }

    /// The items whose text names `target` (`FT-12`, `cm-7`, `rc-9`), in id
    /// order. An id that is none of these names nothing.
    pub(crate) fn naming(&self, v: &View, target: &str) -> Guess {
        let target = Target::parse(target);
        let linked = |from: u64| match target {
            Some(Target::Item(to)) => recorded(v, from, to),
            _ => false,
        };
        let ids = self
            .rows
            .iter()
            .filter(|(from, r)| {
                target.is_some_and(|t| r.names.contains(&t))
                    && is_shown(v, **from)
                    && !linked(**from)
            })
            .map(|(from, _)| *from)
            .collect();
        Guess {
            at_seq: self.at_seq,
            ids,
            partial: self.rows.values().any(|r| r.cut),
        }
    }
}

fn is_shown(v: &View, id: u64) -> bool {
    v.items.get(&id).is_some_and(|it| !it.voided)
}

/// Do the two already have a recorded relation, either way round?
fn recorded(v: &View, a: u64, b: u64) -> bool {
    let linked = |to: u64, from: u64| {
        v.inbound
            .get(&to)
            .is_some_and(|s| s.iter().any(|(_, f)| *f == from))
    };
    let parent = |child: u64, of: u64| v.items.get(&child).is_some_and(|it| it.parent == Some(of));
    linked(a, b) || linked(b, a) || parent(a, b) || parent(b, a)
}

/// Every string inside `value`.
fn strings<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(s) => out.push(s),
        Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
        Value::Object(o) => o.values().for_each(|x| strings(x, out)),
        _ => {}
    }
}

/// The ids one item's text names, and whether some were left out. Each text
/// is read on its own, so an unclosed fence hides nothing in the next.
fn read<'a>(it: &'a ItemState, comments: impl Iterator<Item = &'a str>) -> (Box<[Target]>, bool) {
    let mut fields = Vec::new();
    it.fields.values().for_each(|x| strings(x, &mut fields));
    // a field that is one id and nothing else is a reference, not prose
    fields.retain(|s| Target::parse(s.trim()).is_none());
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for text in fields.into_iter().chain(comments) {
        let items = links([text]).into_iter().map(|l| l.1);
        for name in items.chain(notes(text)) {
            let Some(to) = Target::parse(&name) else {
                continue;
            };
            if to == Target::Item(it.id) || !seen.insert(to) {
                continue;
            }
            if out.len() == PER_ITEM {
                return (out.into(), true);
            }
            out.push(to);
        }
    }
    (out.into(), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_items::model::{Comment, Meta};

    fn meta() -> Meta {
        Meta {
            rc: 1,
            t: 0,
            agent: "desk-a".into(),
            session: "s-1-aaaa".into(),
            wv: 1,
        }
    }

    fn id(s: &str) -> u64 {
        match Target::parse(s) {
            Some(Target::Item(i)) => i,
            other => panic!("{s}: {other:?}"),
        }
    }

    fn put(v: &mut View, name: &str, fields: Value) {
        let Value::Object(fields) = fields else {
            panic!("fields are an object")
        };
        v.items.insert(
            id(name),
            ItemState {
                id: id(name),
                kind: "task".into(),
                fields,
                parent: None,
                links: Vec::new(),
                closed: None,
                voided: false,
                version: 1,
                created: meta(),
                updated: meta(),
                history: Vec::new(),
            },
        );
    }

    fn say(v: &mut View, on: &str, seq: u64, body: &str) {
        v.comments.entry(id(on)).or_default().push(Comment {
            no: seq,
            seq,
            item: id(on),
            body: body.into(),
            meta: meta(),
        });
    }

    /// Three tickets and a decision; FT-1's text names the others.
    fn view() -> View {
        let mut v = View {
            any_entry: true,
            last_seq: 40,
            ..View::default()
        };
        put(
            &mut v,
            "FT-1",
            json!({"subject": "Pump", "body": "Per F-002, after FT-2.\n```\nFT-3\n```\n`FT-3`"}),
        );
        put(&mut v, "FT-2", json!({"subject": "Tank"}));
        put(&mut v, "FT-3", json!({"subject": "Pipe"}));
        put(&mut v, "F-002", json!({"title": "Use one pump"}));
        v
    }

    fn named(m: &Mentions, v: &View, from: &str) -> Vec<String> {
        let ids = m.named_by(v, id(from)).ids;
        ids.iter()
            .map(|t| t.show(flynnos_items::ids::display))
            .collect()
    }

    #[test]
    fn ids_in_prose_are_mentions_and_code_is_not() {
        let v = view();
        let m = Mentions::build(&v);
        assert_eq!(named(&m, &v, "FT-1"), ["F-002", "FT-2"]);
        assert_eq!(m.naming(&v, "FT-2").ids, [id("FT-1")]);
        assert!(m.naming(&v, "FT-3").ids.is_empty());
    }

    #[test]
    fn comments_and_listed_text_count_and_self_and_unknown_do_not() {
        let mut v = view();
        put(
            &mut v,
            "FT-2",
            json!({"subject": "Tank", "acceptance": [{"text": "as FT-1 says", "done": false}],
                   "item": "FT-3"}),
        );
        say(&mut v, "FT-2", 41, "FT-2 waits on FT-3, not FT-99");
        let m = Mentions::build(&v);
        assert_eq!(named(&m, &v, "FT-2"), ["FT-1", "FT-3"]);
    }

    #[test]
    fn a_recorded_link_or_a_parent_is_never_also_a_guess() {
        let mut v = view();
        v.inbound
            .entry(id("FT-1"))
            .or_default()
            .insert(("corrects".into(), id("F-002")));
        v.items.get_mut(&id("FT-2")).unwrap().parent = Some(id("FT-1"));
        let m = Mentions::build(&v);
        assert!(named(&m, &v, "FT-1").is_empty());
        assert!(m.naming(&v, "F-002").ids.is_empty());
        assert!(m.naming(&v, "FT-2").ids.is_empty());
    }

    #[test]
    fn an_answer_says_it_is_a_guess_and_where_it_was_built() {
        let mut v = view();
        let mut m = Mentions::build(&v);
        assert_eq!(
            m.named_by(&v, id("FT-1"))
                .json(|t| t.show(flynnos_items::ids::display)),
            json!({"guess": true, "at_seq": 40, "ids": ["F-002", "FT-2"]})
        );
        // built at 40 until refreshed, whatever the ledger does meanwhile
        say(&mut v, "FT-3", 41, "see FT-2");
        v.last_seq = 41;
        assert_eq!(m.naming(&v, "FT-2").at_seq, Some(40));
        m.refresh(&v);
        let got = m.naming(&v, "FT-2");
        assert_eq!(
            (got.at_seq, got.ids),
            (Some(41), vec![id("FT-1"), id("FT-3")])
        );
        assert_eq!(
            Mentions::build(&View::default()).named_by(&v, 1).at_seq,
            None
        );
    }

    #[test]
    fn a_voided_item_leaves_and_an_edit_is_read_again() {
        let mut v = view();
        let mut m = Mentions::build(&v);
        v.items.get_mut(&id("FT-1")).unwrap().voided = true;
        m.refresh(&v);
        assert!(m.naming(&v, "FT-2").ids.is_empty());
        assert!(!m.rows.contains_key(&id("FT-1")));
        let it = v.items.get_mut(&id("FT-3")).unwrap();
        it.fields.insert("body".into(), json!("now FT-2"));
        it.version = 2;
        m.refresh(&v);
        assert_eq!(m.naming(&v, "FT-2").ids, [id("FT-3")]);
    }

    #[test]
    fn one_item_keeps_a_bounded_number_and_says_so() {
        let mut v = view();
        let text: String = (10..100).map(|n| format!("FT-{n} ")).collect();
        say(&mut v, "FT-3", 41, &text);
        let m = Mentions::build(&v);
        assert_eq!(m.rows[&id("FT-3")].names.len(), PER_ITEM);
        assert!(m.named_by(&v, id("FT-3")).partial);
        assert!(!m.named_by(&v, id("FT-1")).partial);
    }

    #[test]
    fn a_withdrawn_comment_or_receipt_finds_who_names_it() {
        let mut v = view();
        say(&mut v, "FT-2", 41, "the pump is north");
        say(&mut v, "FT-3", 42, "going by cm-41 and rc-9, not cm-99");
        let m = Mentions::build(&v);
        assert_eq!(m.naming(&v, "cm-41").ids, [id("FT-3")]);
        assert_eq!(m.naming(&v, "rc-9").ids, [id("FT-3")]);
        assert!(m.naming(&v, "cm-4").ids.is_empty());
        assert!(m.naming(&v, "nonsense").ids.is_empty());
        // cm-99 does not exist, and no receipt is in this view
        assert_eq!(named(&m, &v, "FT-3"), ["cm-41"]);
    }

    #[test]
    fn over_the_total_the_oldest_give_up_and_answers_say_partial() {
        let mut v = view();
        v.items.get_mut(&id("FT-1")).unwrap().updated.t = 1;
        let it = v.items.get_mut(&id("FT-3")).unwrap();
        it.updated.t = 2;
        it.fields.insert("body".into(), json!("see FT-2 and F-002"));
        let mut m = Mentions {
            total: 2,
            ..Mentions::default()
        };
        m.refresh(&v);
        assert_eq!(m.held, 2);
        let got = m.naming(&v, "FT-2");
        assert_eq!((got.ids, got.partial), (vec![id("FT-3")], true));
    }
}

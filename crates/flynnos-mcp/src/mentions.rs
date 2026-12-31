//! The mention index (lane 8B): which items' text names which items.
//!
//! A mention is a **guess**, never a recorded link: somebody wrote an id in
//! a field or a comment, and nothing says what they meant by it. A pair that
//! already has a recorded link (or is parent and child) is left to that link
//! and is never given here. Every answer says it is a guess and the ledger
//! position the index was built at.
//!
//! Ids are read by `flynnos_records::mentions`, the parser status updates
//! use, so code and addresses name nothing and only its prefixes count.
//!
//! Derived and held in memory: ids only, no text, at most [`PER_ITEM`] a
//! source, so its size follows the number of items.

// needs lane 8D: its impact list is the first reader
#![allow(dead_code)]

use flynnos_items::ids::make_id;
use flynnos_items::model::{ItemState, View};
use flynnos_records::mentions::links;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The most ids kept from one item's text. The first ones written are kept:
/// its fields, then its comments, oldest first.
pub(crate) const PER_ITEM: usize = 64;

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
    names: Box<[u64]>,
    /// More ids were written than [`PER_ITEM`].
    cut: bool,
}

/// An answer from the index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Guess {
    /// The ledger position the index was built at; `None`: an empty ledger.
    pub at_seq: Option<u64>,
    pub ids: Vec<u64>,
    /// Some text named more than the index keeps, so ids may be missing.
    pub partial: bool,
}

impl Guess {
    /// `{"guess":true,"at_seq":…,"ids":[…]}`, ids shown by `show`.
    pub(crate) fn json(&self, show: impl Fn(u64) -> String) -> Value {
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
#[derive(Debug, Default)]
pub(crate) struct Mentions {
    at_seq: Option<u64>,
    rows: BTreeMap<u64, Row>,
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
            let (names, cut) = read(it, comments.iter().map(|c| c.body.as_str()));
            self.rows.insert(*id, Row { stamp, names, cut });
        }
    }

    /// The items `source`'s text names.
    pub(crate) fn named_by(&self, v: &View, source: u64) -> Guess {
        let row = self.rows.get(&source);
        let ids = row
            .into_iter()
            .flat_map(|r| r.names.iter().copied())
            .filter(|to| is_shown(v, *to) && !recorded(v, source, *to))
            .collect();
        Guess {
            at_seq: self.at_seq,
            ids,
            partial: row.is_some_and(|r| r.cut),
        }
    }

    /// The items whose text names `target`, in id order.
    pub(crate) fn naming(&self, v: &View, target: u64) -> Guess {
        let ids = self
            .rows
            .iter()
            .filter(|(from, r)| {
                r.names.contains(&target) && is_shown(v, **from) && !recorded(v, **from, target)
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

/// The internal id of a display id (`F-058`).
fn internal(id: &str) -> Option<u64> {
    let (prefix, n) = id.split_once('-')?;
    make_id(prefix, n.parse().ok()?)
}

/// The ids one item's text names, and whether some were left out. Each text
/// is read on its own, so an unclosed fence hides nothing in the next.
fn read<'a>(it: &'a ItemState, comments: impl Iterator<Item = &'a str>) -> (Box<[u64]>, bool) {
    let mut fields = Vec::new();
    it.fields.values().for_each(|x| strings(x, &mut fields));
    // a field that is one id and nothing else is a reference, not prose
    fields.retain(|s| internal(s.trim()).is_none());
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for text in fields.into_iter().chain(comments) {
        for (_, name) in links([text]) {
            let Some(to) = internal(&name) else { continue };
            if to == it.id || !seen.insert(to) {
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
        internal(s).unwrap()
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

    fn named(m: &Mentions, v: &View, from: &str) -> Vec<u64> {
        m.named_by(v, id(from)).ids
    }

    #[test]
    fn ids_in_prose_are_mentions_and_code_is_not() {
        let v = view();
        let m = Mentions::build(&v);
        assert_eq!(named(&m, &v, "FT-1"), [id("F-002"), id("FT-2")]);
        assert_eq!(m.naming(&v, id("FT-2")).ids, [id("FT-1")]);
        assert!(m.naming(&v, id("FT-3")).ids.is_empty());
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
        assert_eq!(named(&m, &v, "FT-2"), [id("FT-1"), id("FT-3")]);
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
        assert!(m.naming(&v, id("F-002")).ids.is_empty());
        assert!(m.naming(&v, id("FT-2")).ids.is_empty());
    }

    #[test]
    fn an_answer_says_it_is_a_guess_and_where_it_was_built() {
        let mut v = view();
        let mut m = Mentions::build(&v);
        assert_eq!(
            m.named_by(&v, id("FT-1")).json(flynnos_items::ids::display),
            json!({"guess": true, "at_seq": 40, "ids": ["F-002", "FT-2"]})
        );
        // built at 40 until refreshed, whatever the ledger does meanwhile
        say(&mut v, "FT-3", 41, "see FT-2");
        v.last_seq = 41;
        assert_eq!(m.naming(&v, id("FT-2")).at_seq, Some(40));
        m.refresh(&v);
        let got = m.naming(&v, id("FT-2"));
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
        assert!(m.naming(&v, id("FT-2")).ids.is_empty());
        assert!(!m.rows.contains_key(&id("FT-1")));
        let it = v.items.get_mut(&id("FT-3")).unwrap();
        it.fields.insert("body".into(), json!("now FT-2"));
        it.version = 2;
        m.refresh(&v);
        assert_eq!(m.naming(&v, id("FT-2")).ids, [id("FT-3")]);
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
}

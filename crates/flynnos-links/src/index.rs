//! Link records and the derived backlink index.
//!
//! [`LinkIndex`] is a projection target: the store folds link events into it
//! in ledger order. The backlink side (`to -> links`) is built by the same
//! fold, never written, so it appears with the link and is rebuilt from
//! nothing by replaying the ledger.

use crate::refs::{Existence, Ref, Resolve};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Who removed a link, and when. A removed link stays stored: links are
/// immutable, so the record is the history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removal {
    pub by: String,
    pub at: i64,
    pub seq: u64,
}

/// The `meta` of a link made from an item's text (FT-2023): the only key
/// and its value.
pub const TEXT_LINK_KEY: &str = "made_from";
pub const TEXT_LINK_VALUE: &str = "text";

/// Is this the `meta` of a link made from an item's text?
pub fn is_text_link_meta(m: &Value) -> bool {
    m.as_object().is_some_and(|m| {
        m.len() == 1 && m.get(TEXT_LINK_KEY).and_then(Value::as_str) == Some(TEXT_LINK_VALUE)
    })
}

/// One link, `LK-n`. Wording in both directions comes from the type.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkRecord {
    pub no: u64,
    pub from: Ref,
    pub ty: String,
    pub to: Ref,
    pub note: Option<String>,
    pub anchor: Option<Value>,
    pub meta: Option<Value>,
    pub by: String,
    pub session: String,
    pub at: i64,
    /// ledger position of the record that made it
    pub seq: u64,
    pub removed: Option<Removal>,
    /// the far end is outside the store (`url:`, `gh:`): never checked
    pub unverified: bool,
}

impl LinkRecord {
    pub fn live(&self) -> bool {
        self.removed.is_none()
    }

    pub fn display(&self) -> String {
        format!("LK-{}", self.no)
    }

    /// Made from an item's text, not by a `link` somebody asked for.
    pub fn from_text(&self) -> bool {
        self.meta.as_ref().is_some_and(is_text_link_meta)
    }
}

/// A live link with an end that is voided or missing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dangling {
    pub no: u64,
    pub from: Ref,
    pub ty: String,
    pub to: Ref,
    /// the end that is gone, and how
    pub end: Ref,
    pub state: Existence,
}

/// All link records plus the live out and in sets.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinkIndex {
    records: BTreeMap<u64, LinkRecord>,
    out: BTreeMap<Ref, BTreeSet<u64>>,
    inn: BTreeMap<Ref, BTreeSet<u64>>,
}

impl LinkIndex {
    pub fn new() -> Self {
        LinkIndex::default()
    }

    /// Fold in a new link record. A record with a number already in use is
    /// refused (`false`) and changes nothing.
    pub fn add(&mut self, rec: LinkRecord) -> bool {
        if self.records.contains_key(&rec.no) {
            return false;
        }
        if rec.live() {
            self.out.entry(rec.from.clone()).or_default().insert(rec.no);
            self.inn.entry(rec.to.clone()).or_default().insert(rec.no);
        }
        self.records.insert(rec.no, rec);
        true
    }

    /// Mark a link removed. `false` when it is unknown or already removed.
    pub fn remove(&mut self, no: u64, removal: Removal) -> bool {
        let Some(rec) = self.records.get_mut(&no) else {
            return false;
        };
        if rec.removed.is_some() {
            return false;
        }
        rec.removed = Some(removal);
        if let Some(s) = self.out.get_mut(&rec.from) {
            s.remove(&no);
        }
        if let Some(s) = self.inn.get_mut(&rec.to) {
            s.remove(&no);
        }
        true
    }

    pub fn get(&self, no: u64) -> Option<&LinkRecord> {
        self.records.get(&no)
    }

    /// Every record, removed ones included, in number order.
    pub fn records(&self) -> impl Iterator<Item = &LinkRecord> {
        self.records.values()
    }

    pub fn live(&self) -> impl Iterator<Item = &LinkRecord> {
        self.records.values().filter(|r| r.live())
    }

    /// Live links out of `from`, in number order.
    pub fn out_of(&self, from: &Ref) -> Vec<&LinkRecord> {
        self.collect(self.out.get(from))
    }

    /// The backlinks of `to`: live links into it, in number order. Derived;
    /// there is no second record.
    pub fn backlinks(&self, to: &Ref) -> Vec<&LinkRecord> {
        self.collect(self.inn.get(to))
    }

    fn collect(&self, s: Option<&BTreeSet<u64>>) -> Vec<&LinkRecord> {
        s.map(|s| s.iter().filter_map(|n| self.records.get(n)).collect())
            .unwrap_or_default()
    }

    /// The live link `from --ty--> to`, if there is one.
    pub fn find(&self, from: &Ref, ty: &str, to: &Ref) -> Option<&LinkRecord> {
        self.out
            .get(from)?
            .iter()
            .filter_map(|n| self.records.get(n))
            .find(|r| r.ty == ty && r.to == *to)
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Live links with an end that `r` says is voided or missing, in link
    /// order. An external end (`url:`, `gh:`) is never dangling. A link made
    /// from an item's text is left out: it is derived, nothing for anyone to
    /// clear, and comes back into view if the end does.
    pub fn dangling(&self, r: &dyn Resolve) -> Vec<Dangling> {
        let mut out = Vec::new();
        for rec in self.live().filter(|r| !r.from_text()) {
            for end in [&rec.from, &rec.to] {
                if end.is_external() {
                    continue;
                }
                let st = r.resolve(end);
                if matches!(st, Existence::Voided | Existence::Missing) {
                    out.push(Dangling {
                        no: rec.no,
                        from: rec.from.clone(),
                        ty: rec.ty.clone(),
                        to: rec.to.clone(),
                        end: end.clone(),
                        state: st,
                    });
                    break;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(no: u64, from: &str, ty: &str, to: &str) -> LinkRecord {
        LinkRecord {
            no,
            from: Ref::parse(from).unwrap(),
            ty: ty.into(),
            to: Ref::parse(to).unwrap(),
            note: None,
            anchor: None,
            meta: None,
            by: "a".into(),
            session: "s".into(),
            at: 0,
            seq: no,
            removed: None,
            unverified: false,
        }
    }

    struct Voided(Vec<&'static str>);
    impl Resolve for Voided {
        fn resolve(&self, r: &Ref) -> Existence {
            if self.0.contains(&r.to_string().as_str()) {
                Existence::Voided
            } else {
                Existence::Exists
            }
        }
    }

    #[test]
    fn backlinks_come_from_the_same_record_and_follow_removal() {
        let mut ix = LinkIndex::new();
        assert!(ix.add(rec(1, "FT-1", "blocks", "FT-2")));
        assert!(!ix.add(rec(1, "FT-1", "blocks", "FT-3")), "number in use");
        assert!(ix.add(rec(2, "FT-3", "blocks", "FT-2")));
        let back: Vec<u64> = ix
            .backlinks(&Ref::item("FT", 2))
            .iter()
            .map(|r| r.no)
            .collect();
        assert_eq!(back, [1, 2]);
        assert_eq!(ix.out_of(&Ref::item("FT", 1)).len(), 1);
        assert!(
            ix.find(&Ref::item("FT", 1), "blocks", &Ref::item("FT", 2))
                .is_some()
        );
        assert!(ix.remove(
            1,
            Removal {
                by: "a".into(),
                at: 5,
                seq: 9
            }
        ));
        assert!(!ix.remove(
            1,
            Removal {
                by: "a".into(),
                at: 5,
                seq: 9
            }
        ));
        assert_eq!(ix.backlinks(&Ref::item("FT", 2)).len(), 1);
        assert_eq!(ix.len(), 2, "a removed link stays stored");
        assert!(!ix.get(1).unwrap().live());
    }

    #[test]
    fn dangling_lists_live_links_to_a_voided_end_once() {
        let mut ix = LinkIndex::new();
        ix.add(rec(1, "FT-1", "relates", "FT-2"));
        ix.add(rec(2, "FT-2", "blocks", "FT-3"));
        ix.add(rec(3, "FT-1", "references", "url:https://x.y"));
        ix.add(rec(4, "FT-3", "blocks", "FT-4"));
        ix.remove(
            4,
            Removal {
                by: "a".into(),
                at: 0,
                seq: 0,
            },
        );
        let d = ix.dangling(&Voided(vec!["FT-2"]));
        assert_eq!(d.iter().map(|d| d.no).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(d[0].end, Ref::item("FT", 2));
        assert_eq!(d[0].state, Existence::Voided);
    }
}

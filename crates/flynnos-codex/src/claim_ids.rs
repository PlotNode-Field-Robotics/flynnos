//! Stable claim ids (FT-1031). Every claim of an article carries an `id`,
//! `c1`, `c2`, ..., numbered per article by the server and never reused, so
//! an edit, a review or a link can name one claim however the list is
//! reordered.
//!
//! The server fills them in on every write ([`fill`], through the schema's
//! `fill` hook):
//!
//! - a claim that keeps an id this article has carried in any version keeps
//!   it (the first time; a repeat gets a new one);
//! - a claim with no id (or one this article never carried) takes the id of
//!   the claim with the same words it replaces, if there is one, so a list
//!   sent back without ids, a rollback to a version before ids, and the
//!   first write to an article from before ids all keep the numbering a read
//!   showed;
//! - anything else gets the next number after every id this article has
//!   ever had.
//!
//! Claims written before ids existed have none stored. [`shown`] numbers
//! them the way the next write will (in list order, after the stored ones),
//! so reads show an id for every claim before any write.

use flynnos_items::model::{Event, FieldMap, ItemState};
use serde_json::Value;
use std::collections::BTreeSet;

/// The number in a claim id, `c12` -> 12.
pub fn number(id: &str) -> Option<u32> {
    let d = id.strip_prefix('c')?;
    if d.is_empty() || d.len() > 9 || d.starts_with('0') || !d.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    d.parse().ok()
}

fn id_of(c: &Value) -> Option<&str> {
    c.get("id").and_then(Value::as_str)
}

fn words(c: &Value) -> &str {
    c.get("text").and_then(Value::as_str).unwrap_or("").trim()
}

fn claims_in(m: &FieldMap) -> &[Value] {
    m.get("claims")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// Every claim id this article has carried, in any version.
fn ever(it: &ItemState) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    let mut take = |m: &FieldMap| {
        out.extend(claims_in(m).iter().filter_map(id_of).filter_map(number));
    };
    take(&it.fields);
    for h in &it.history {
        match &h.ev {
            Event::Created { fields, .. } => take(fields),
            Event::Patched { set, before, .. } | Event::KindChanged { set, before, .. } => {
                take(set);
                take(before);
            }
            _ => {}
        }
    }
    out
}

/// The claims as a read shows them: the stored list, with an id on every
/// claim. Stored ids stay; a claim from before ids is numbered in list
/// order after the highest id the article has had, the way the next write
/// numbers it.
pub fn shown(it: &ItemState) -> Vec<Value> {
    let list = claims_in(&it.fields);
    if list.iter().all(|c| id_of(c).and_then(number).is_some()) {
        return list.to_vec();
    }
    let mut cur = FieldMap::new();
    cur.insert("claims".into(), Value::Array(list.to_vec()));
    // numbered as if this list were written now, over the article as it is
    fill(Some(it), &mut cur);
    claims_in(&cur).to_vec()
}

/// Give every claim in `fields` its id (see the module docs). `before` is
/// the article as it stands, `None` for one made in this plan.
pub fn fill(before: Option<&ItemState>, fields: &mut FieldMap) {
    let Some(Value::Array(list)) = fields.get("claims") else {
        return;
    };
    let ever = before.map(ever).unwrap_or_default();
    // the claims there now, with the ids a read shows for them
    let mut old: Vec<(u32, String)> = Vec::new();
    if let Some(b) = before {
        let mut next = ever.last().copied().unwrap_or(0);
        for c in claims_in(&b.fields) {
            let n = match id_of(c).and_then(number) {
                Some(n) => n,
                None => {
                    next += 1;
                    next
                }
            };
            old.push((n, words(c).to_owned()));
        }
    }
    let mut taken: BTreeSet<u32> = BTreeSet::new();
    let mut out: Vec<Option<u32>> = vec![None; list.len()];
    // 1. ids the article has carried keep their place, once
    for (i, c) in list.iter().enumerate() {
        if let Some(n) = id_of(c).and_then(number)
            && (ever.contains(&n) || old.iter().any(|(o, _)| *o == n) || before.is_none())
            && taken.insert(n)
        {
            out[i] = Some(n);
        }
    }
    // 2. the rest take the id of the claim with the same words, if free
    for (i, c) in list.iter().enumerate() {
        if out[i].is_some() {
            continue;
        }
        if let Some((n, _)) = old
            .iter()
            .find(|(n, w)| w == words(c) && !taken.contains(n))
        {
            taken.insert(*n);
            out[i] = Some(*n);
        }
    }
    // 3. anything else is new: after every id ever used, here or now
    let mut next = ever
        .iter()
        .chain(taken.iter())
        .chain(old.iter().map(|(n, _)| n))
        .max()
        .copied()
        .unwrap_or(0);
    let mut new_list = Vec::with_capacity(list.len());
    for (i, c) in list.iter().enumerate() {
        let n = out[i].unwrap_or_else(|| {
            next += 1;
            next
        });
        let mut c = c.clone();
        if let Some(o) = c.as_object_mut() {
            o.insert("id".into(), Value::String(format!("c{n}")));
        }
        new_list.push(c);
    }
    fields.insert("claims".into(), Value::Array(new_list));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ids(m: &FieldMap) -> Vec<String> {
        claims_in(m)
            .iter()
            .map(|c| id_of(c).unwrap_or("").to_owned())
            .collect()
    }

    fn with(claims: Value) -> FieldMap {
        let mut m = FieldMap::new();
        m.insert("claims".into(), claims);
        m
    }

    #[test]
    fn numbers_parse_strictly() {
        assert_eq!(number("c1"), Some(1));
        assert_eq!(number("c120"), Some(120));
        for bad in ["c", "c0", "c01", "C1", "1", "c1a", "c1234567890", "x1"] {
            assert_eq!(number(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_new_list_is_numbered_in_order() {
        let mut m = with(json!([{"text": "a", "mark": "tested"}, {"text": "b", "mark": "tested"}]));
        fill(None, &mut m);
        assert_eq!(ids(&m), ["c1", "c2"]);
        // nothing else changes
        assert_eq!(
            claims_in(&m)[0],
            json!({"id": "c1", "text": "a", "mark": "tested"})
        );
    }

    /// An article written before ids: three claims, none numbered.
    fn legacy() -> ItemState {
        use flynnos_items::model::{HistEntry, Meta};
        let fields = with(json!([{"text": "a"}, {"text": "b"}, {"text": "c"}]));
        let meta = Meta {
            rc: 1,
            t: 0,
            agent: "desk".into(),
            session: "s".into(),
            wv: 0,
        };
        ItemState {
            id: 1,
            kind: "article".into(),
            fields: fields.clone(),
            parent: None,
            links: Vec::new(),
            closed: None,
            voided: false,
            version: 1,
            created: meta.clone(),
            updated: meta.clone(),
            history: vec![HistEntry {
                version: 1,
                seq: 1,
                meta,
                ev: Event::Created {
                    kind: "article".into(),
                    prefix: "CDX".into(),
                    fields,
                    parent: None,
                    links: Vec::new(),
                },
            }],
        }
    }

    #[test]
    fn claims_from_before_ids_read_and_write_with_the_same_numbers() {
        let it = legacy();
        let shown: Vec<_> = shown(&it).iter().map(|c| c["id"].clone()).collect();
        assert_eq!(shown, [json!("c1"), json!("c2"), json!("c3")]);
        // the first write: reordered, one dropped, one new, sent without ids
        let mut m = with(json!([{"text": "c"}, {"text": "new"}, {"text": "a"}]));
        fill(Some(&it), &mut m);
        assert_eq!(ids(&m), ["c3", "c4", "c1"]);
        // an id sent back keeps its claim, whatever the words now say
        let mut m = with(json!([{"id": "c2", "text": "b, reworded"}]));
        fill(Some(&it), &mut m);
        assert_eq!(ids(&m), ["c2"]);
        // an id this article never had is not taken on trust
        let mut m = with(json!([{"id": "c90", "text": "z"}]));
        fill(Some(&it), &mut m);
        assert_eq!(ids(&m), ["c4"]);
    }

    #[test]
    fn duplicate_ids_in_one_list_are_split() {
        let mut m = with(json!([{"id": "c4", "text": "a"}, {"id": "c4", "text": "b"}]));
        fill(None, &mut m);
        assert_eq!(ids(&m), ["c4", "c5"]);
    }
}

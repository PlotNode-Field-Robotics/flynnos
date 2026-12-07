//! The starter tag list (data, `data/starter-tags.json`) and the tags in use.
//! Claude proposes a new tag with a reason instead of inventing one freely
//! (F-041 #1): rule CDX-001 asks for the reason, and a tag that looks like a
//! known one warns `similar_tag`, the same way the Sea does.

use crate::util::{articles, tags};
use flynnos_items::model::View;
use flynnos_tickets::tag_similarity;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::OnceLock;

const DATA: &str = include_str!("../data/starter-tags.json");

/// The starter list: tag and what it is for.
pub fn starter() -> &'static [(String, String)] {
    static S: OnceLock<Vec<(String, String)>> = OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(DATA).unwrap_or(Value::Null);
        v["tags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| {
                Some((
                    t["tag"].as_str()?.to_owned(),
                    t["about"].as_str().unwrap_or("").to_owned(),
                ))
            })
            .collect()
    })
}

pub fn is_starter(t: &str) -> bool {
    starter().iter().any(|(s, _)| s == t)
}

/// Tag -> how many live articles carry it.
pub fn in_use(view: &View) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    for a in articles(view) {
        for t in tags(a) {
            *m.entry(t.to_owned()).or_default() += 1;
        }
    }
    m
}

/// Is `t` known: on the starter list or on a live article?
pub fn known(view: &View, t: &str) -> bool {
    is_starter(t) || articles(view).any(|a| tags(a).contains(&t))
}

/// The closest known tag to `t`, with how alike (0.95 and under).
pub fn nearest(view: &View, t: &str) -> Option<(f64, String)> {
    let mut all: Vec<String> = starter().iter().map(|(s, _)| s.clone()).collect();
    all.extend(in_use(view).into_keys());
    all.sort();
    all.dedup();
    all.into_iter()
        .filter_map(|e| tag_similarity(t, &e).map(|s| (s, e)))
        .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)))
}

/// `get @codex/tags`.
pub fn registry(view: &View) -> Value {
    let used = in_use(view);
    let mut rows: Vec<Value> = starter()
        .iter()
        .map(|(t, about)| json!({"tag": t, "about": about, "n": used.get(t).copied().unwrap_or(0), "starter": true}))
        .collect();
    let mut extra: Vec<(&String, &usize)> = used.iter().filter(|(t, _)| !is_starter(t)).collect();
    extra.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    rows.extend(extra.into_iter().map(|(t, n)| json!({"tag": t, "n": n})));
    json!({"count": rows.len(), "tags": rows,
        "rule": "a tag not on this list and on no article needs a reason on the op that adds it (CDX-001); a tag like an existing one warns similar_tag",
        "propose": "{\"op\":\"tag\",\"id\":\"CDX-3\",\"tags\":[\"new-tag\"],\"reason\":\"why it is needed\"}"})
}

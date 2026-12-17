//! Small shared readers over the view.

use crate::kinds::{ARTICLE, PREFIX};
use flynnos_items::ids::{self, display};
use flynnos_items::model::{ItemState, View};
use serde_json::Value;

/// Every live article, in id order.
pub fn articles(view: &View) -> impl Iterator<Item = &ItemState> {
    let lo = ids::make_id(PREFIX, 1).unwrap_or(u64::MAX);
    let hi = ids::make_id(PREFIX, ids::MAX_NUM).unwrap_or(0);
    view.items
        .range(lo..=hi.max(lo))
        .map(|(_, i)| i)
        .filter(|i| !i.voided && i.kind == ARTICLE)
}

pub fn text<'a>(it: &'a ItemState, f: &str) -> Option<&'a str> {
    it.fields.get(f).and_then(Value::as_str)
}

pub fn flag(it: &ItemState, f: &str) -> bool {
    it.fields.get(f).and_then(Value::as_bool) == Some(true)
}

pub fn tags(it: &ItemState) -> Vec<&str> {
    it.fields
        .get("tags")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

pub fn claims(it: &ItemState) -> &[Value] {
    it.fields
        .get("claims")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// `CDX-12` from `cdx-12` or `CDX-12`.
pub fn parse_id(s: &str) -> Option<u64> {
    let (p, n) = s.trim().split_once('-')?;
    if !p.eq_ignore_ascii_case(PREFIX) {
        return None;
    }
    ids::make_id(PREFIX, n.parse().ok()?)
}

pub fn row(it: &ItemState) -> Value {
    serde_json::json!({
        "id": display(it.id),
        "title": text(it, "title"),
        "v": format!("v:{}", it.version),
    })
}

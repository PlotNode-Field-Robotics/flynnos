//! Every version of an article, kept in the item's own history: who, when,
//! what, a diff between any two, and the update that rolls back. A rollback
//! is a new version (history is never erased).

use flynnos_items::model::{Event, FieldMap, ItemState, View};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

/// The history rows, oldest first: one per change that touched fields.
pub fn list(view: &View, it: &ItemState) -> Value {
    let mut rows = Vec::new();
    let states = states(it);
    for h in &it.history {
        let fields: Vec<String> = match &h.ev {
            Event::Created { fields, .. } => fields.keys().cloned().collect(),
            Event::Patched { set, unset, .. } => set.keys().chain(unset.iter()).cloned().collect(),
            Event::Tagged { .. } => vec!["tags".into()],
            Event::KindChanged { .. } => vec!["kind".into()],
            _ => continue,
        };
        let mut j = json!({"v": format!("v:{}", h.version), "at": h.meta.t, "by": h.meta.agent,
            "what": h.ev.name(), "fields": fields});
        // one shape everywhere: `reasons`, a list, left out when empty
        let reasons = view
            .journal
            .get(&h.meta.rc)
            .map(|j| flynnos_items::store::reasons_of(&j.blob.parse(), it.id))
            .unwrap_or_default();
        if !reasons.is_empty() {
            j["reasons"] = json!(reasons);
        }
        // a change that puts back what an earlier version said is named
        // (FT-996): the rollback op is an update, so it is read from the text
        if let Some(w) = restores(&states, h) {
            j["restores"] = json!(format!("v:{w}"));
        }
        rows.push(j);
    }
    json!({"id": flynnos_items::ids::display(it.id), "current": it.version, "versions": rows})
}

/// One version's fields, each value as a number: equal values, equal numbers.
type State<'a> = BTreeMap<&'a str, u32>;

/// Every version's fields, version 1 first, from one walk back through the
/// history (FT-1556): comparing two versions never rebuilds or copies either.
fn states(it: &ItemState) -> Vec<State<'_>> {
    let mut seen: HashMap<Value, u32> = HashMap::new();
    let mut number = |v: &Value| match seen.get(v) {
        Some(n) => *n,
        None => {
            let n = seen.len() as u32;
            seen.insert(v.clone(), n);
            n
        }
    };
    let mut f = it.fields.clone();
    let mut cur: State<'_> = it
        .fields
        .iter()
        .map(|(k, v)| (k.as_str(), number(v)))
        .collect();
    let mut out = Vec::with_capacity(it.version as usize);
    let mut later = it.history.iter().rev().peekable();
    for v in (1..=it.version).rev() {
        while let Some(h) = later.next_if(|h| h.version > v) {
            undo(&mut f, &h.ev);
            let touched: Vec<&str> = match &h.ev {
                Event::Patched { set, unset, .. } => {
                    set.keys().chain(unset).map(String::as_str).collect()
                }
                Event::Tagged { .. } => vec!["tags"],
                _ => continue,
            };
            for k in touched {
                match f.get(k) {
                    Some(x) => {
                        cur.insert(k, number(x));
                    }
                    None => {
                        cur.remove(k);
                    }
                }
            }
        }
        out.push(cur.clone());
    }
    out.reverse();
    out
}

/// The newest earlier version (before the one just ahead of `h`) whose
/// fields are the ones `h` leaves, on every field `h` touched.
fn restores(states: &[State<'_>], h: &flynnos_items::model::HistEntry) -> Option<u32> {
    let Event::Patched { set, unset, .. } = &h.ev else {
        return None;
    };
    if h.version < 3 {
        return None;
    }
    let at = |v: u32| states.get(v as usize - 1);
    let now = at(h.version)?;
    let keys: Vec<&str> = set.keys().chain(unset).map(String::as_str).collect();
    (1..h.version - 1)
        .rev()
        .find(|w| at(*w).is_some_and(|then| keys.iter().all(|k| then.get(k) == now.get(k))))
}

/// Take one change back off the fields.
fn undo(f: &mut FieldMap, ev: &Event) {
    #[cfg(test)]
    tests::UNDONE.with(|n| n.set(n.get() + 1));
    match ev {
        Event::Patched { set, unset, before } => {
            for k in set.keys().chain(unset.iter()) {
                match before.get(k) {
                    Some(b) => {
                        f.insert(k.clone(), b.clone());
                    }
                    None => {
                        f.remove(k);
                    }
                }
            }
        }
        Event::Tagged { add, remove } => {
            let mut t: Vec<Value> = f
                .get("tags")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            t.retain(|x| !x.as_str().is_some_and(|s| add.iter().any(|a| a == s)));
            for r in remove {
                t.push(Value::String(r.clone()));
            }
            if t.is_empty() {
                f.remove("tags");
            } else {
                f.insert("tags".into(), Value::Array(t));
            }
        }
        _ => {}
    }
}

/// The fields as they stood at version `v`: later changes undone, newest first.
pub fn fields_at(it: &ItemState, v: u32) -> Option<FieldMap> {
    if v == 0 || v > it.version {
        return None;
    }
    let mut f = it.fields.clone();
    for h in it.history.iter().rev().filter(|h| h.version > v) {
        undo(&mut f, &h.ev);
    }
    Some(f)
}

/// A line diff of two texts, unified style with two lines of context.
pub fn line_diff(a: &str, b: &str) -> String {
    let (x, y): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    if x.len() * y.len() > 4_000_000 {
        return "(too large to diff line by line)".into();
    }
    let n = y.len();
    let mut l = vec![vec![0u32; n + 1]; x.len() + 1];
    for i in (0..x.len()).rev() {
        for j in (0..n).rev() {
            l[i][j] = if x[i] == y[j] {
                l[i + 1][j + 1] + 1
            } else {
                l[i + 1][j].max(l[i][j + 1])
            };
        }
    }
    let mut ops: Vec<(char, &str)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < x.len() && j < n {
        if x[i] == y[j] {
            ops.push((' ', x[i]));
            i += 1;
            j += 1;
        } else if l[i + 1][j] >= l[i][j + 1] {
            ops.push(('-', x[i]));
            i += 1;
        } else {
            ops.push(('+', y[j]));
            j += 1;
        }
    }
    ops.extend(x[i..].iter().map(|s| ('-', *s)));
    ops.extend(y[j..].iter().map(|s| ('+', *s)));
    let keep: Vec<bool> = (0..ops.len())
        .map(|k| {
            let lo = k.saturating_sub(2);
            let hi = (k + 2).min(ops.len().saturating_sub(1));
            ops[lo..=hi].iter().any(|o| o.0 != ' ')
        })
        .collect();
    let mut out = String::new();
    for (k, (c, s)) in ops.iter().enumerate() {
        if keep[k] {
            out.push(*c);
            out.push_str(s);
            out.push('\n');
        }
    }
    out
}

/// What changed from version `a` to `b`, field by field.
pub fn diff(it: &ItemState, a: u32, b: u32) -> Option<Value> {
    let (fa, fb) = (fields_at(it, a)?, fields_at(it, b)?);
    let mut keys: Vec<&String> = fa.keys().chain(fb.keys()).collect();
    keys.sort();
    keys.dedup();
    let mut changes = Vec::new();
    for k in keys {
        let (x, y) = (fa.get(k), fb.get(k));
        if x == y {
            continue;
        }
        let mut c = json!({"field": k});
        match (x.and_then(Value::as_str), y.and_then(Value::as_str)) {
            (xs, ys) if xs.is_some() || ys.is_some() => {
                c["diff"] = json!(line_diff(xs.unwrap_or(""), ys.unwrap_or("")));
            }
            _ => {
                c["from"] = x.cloned().unwrap_or(Value::Null);
                c["to"] = y.cloned().unwrap_or(Value::Null);
            }
        }
        changes.push(c);
    }
    Some(json!({"id": flynnos_items::ids::display(it.id), "from": a, "to": b, "changes": changes}))
}

/// Fields a rollback never touches, because they are not what the page says:
/// Flynn's own marks (his review receipt, his pin and his star; only he sets
/// them, CDX-002, CDX-015) and the chosen cover picture.
pub const KEEP_ON_ROLLBACK: &[&str] = &["reviewed", "pinned", "favorite", "cover"];

/// Is this a `words` article (Flynn's verbatim words, CDX-011)?
fn is_words(f: &FieldMap) -> bool {
    f.get("type").and_then(Value::as_str) == Some("words")
}

/// Did this change write what the page says (not only his own marks)?
fn writes_content(ev: &Event) -> bool {
    let kept = |k: &String| KEEP_ON_ROLLBACK.contains(&k.as_str());
    match ev {
        Event::Created { .. } | Event::Tagged { .. } | Event::KindChanged { .. } => true,
        Event::Patched { set, unset, .. } => set.keys().chain(unset.iter()).any(|k| !kept(k)),
        _ => false,
    }
}

/// The oldest version a rollback may go back to, so that it never undoes
/// Flynn's own words: the last version he wrote himself (the owner, or a
/// signed-in Portal person) that changed what the page says; 1 when he wrote
/// none. `None`: no rollback at all, for a `words` article (his verbatim
/// words are never edited, RL-18).
pub fn rollback_floor(view: &View, it: &ItemState) -> Option<u32> {
    if is_words(&it.fields) {
        return None;
    }
    let floor = it
        .history
        .iter()
        .filter(|h| writes_content(&h.ev) && crate::review::by_flynn(view, h))
        .map(|h| h.version)
        .max()
        .unwrap_or(1);
    Some(floor.max(1))
}

/// Why a rollback to `to` is refused before it is planned, in words.
pub fn rollback_refusal(view: &View, it: &ItemState, to: u32) -> Option<String> {
    let id = flynnos_items::ids::display(it.id);
    match rollback_floor(view, it) {
        None => Some(format!(
            "{id} is a words article: Flynn's own words are never rolled back"
        )),
        Some(f) if to < f => Some(format!(
            "version {f} of {id} is Flynn's own edit and a rollback never undoes his words: roll back to version {f} or later"
        )),
        Some(_) if fields_at(it, to).is_some_and(|f| is_words(&f)) => Some(format!(
            "version {to} of {id} was a words article: Flynn's own words are never rolled back"
        )),
        Some(_) => None,
    }
}

/// The claims a rollback writes: the old list, plus every claim marked
/// `flynn-saw` now that the old list lacks (only Flynn marks one, CDX-014;
/// a rollback never takes his mark away).
pub fn claims_on_rollback(old: Option<&Value>, now: Option<&Value>) -> Option<Value> {
    let saw = |c: &&Value| c.get("mark").and_then(Value::as_str) == Some("flynn-saw");
    let id = |c: &Value| c.get("id").and_then(Value::as_str).map(str::to_owned);
    let text = |c: &Value| {
        c.get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .map(str::to_owned)
    };
    let mut out: Vec<Value> = old.and_then(Value::as_array).cloned().unwrap_or_default();
    let mine: Vec<Value> = now
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(saw)
        .cloned()
        .collect();
    if mine.is_empty() {
        return old.cloned();
    }
    for c in mine {
        // the same claim (by id, or by its words) is put back as it stands now
        let at = out.iter().position(|o| {
            (id(o).is_some() && id(o) == id(&c)) || (text(o).is_some() && text(o) == text(&c))
        });
        match at {
            Some(i) => out[i] = c,
            None => out.push(c),
        }
    }
    Some(Value::Array(out))
}

/// The `update` that makes the article read as it did at version `to`.
pub fn rollback_update(it: &ItemState, to: u32, expected: &str) -> Option<Value> {
    let mut old = fields_at(it, to)?;
    match claims_on_rollback(old.get("claims"), it.fields.get("claims")) {
        Some(c) => {
            old.insert("claims".into(), c);
        }
        None => {
            old.remove("claims");
        }
    }
    let mut set = FieldMap::new();
    let mut unset = Vec::new();
    // Flynn's review receipt is not part of what the page says: a rollback
    // leaves it alone (only he writes it, CDX-015), and the rollback, a new
    // version, is judged like any other change
    let kept = |k: &str| KEEP_ON_ROLLBACK.contains(&k);
    for (k, v) in &old {
        if !kept(k) && it.fields.get(k) != Some(v) {
            set.insert(k.clone(), v.clone());
        }
    }
    for k in it.fields.keys() {
        if !kept(k) && !old.contains_key(k) {
            unset.push(k.clone());
        }
    }
    if set.is_empty() && unset.is_empty() {
        return None;
    }
    let mut op = json!({"op": "update", "id": flynnos_items::ids::display(it.id),
        "expected_version": expected, "set": set});
    if !unset.is_empty() {
        op["unset"] = json!(unset);
    }
    Some(op)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_items::model::{HistEntry, Meta};
    use std::cell::Cell;

    thread_local! {
        /// History entries taken back off a field map, on this thread.
        pub(super) static UNDONE: Cell<usize> = const { Cell::new(0) };
    }

    /// An article with `n` versions, made by going forward: edits that often
    /// put an old value back, a field set and unset, and tags on and off.
    fn article(n: u32) -> ItemState {
        let meta = Meta {
            rc: 1,
            t: 0,
            agent: "desk".into(),
            session: "s".into(),
            wv: 0,
        };
        let mut fields = FieldMap::new();
        fields.insert("body".into(), json!("text 0"));
        let mut history = vec![HistEntry {
            version: 1,
            seq: 1,
            meta: meta.clone(),
            ev: Event::Created {
                kind: "article".into(),
                prefix: "CDX".into(),
                fields: fields.clone(),
                parent: None,
                links: Vec::new(),
            },
        }];
        let mut tagged = false;
        for v in 2..=n {
            let ev = if v % 11 == 0 {
                tagged = !tagged;
                let tag = vec!["solar".to_string()];
                if tagged {
                    fields.insert("tags".into(), json!(["solar"]));
                } else {
                    fields.remove("tags");
                }
                let (add, remove) = if tagged {
                    (tag, Vec::new())
                } else {
                    (Vec::new(), tag)
                };
                Event::Tagged { add, remove }
            } else {
                let key = if v % 3 == 0 { "why" } else { "body" };
                let before: FieldMap = fields
                    .get(key)
                    .map(|x| (key.to_string(), x.clone()))
                    .into_iter()
                    .collect();
                let (mut set, mut unset) = (FieldMap::new(), Vec::new());
                if v % 21 == 0 && !before.is_empty() {
                    fields.remove(key);
                    unset.push(key.to_string());
                } else {
                    // a few values that come round again, and some that never do
                    let x = if v % 5 == 0 { 1000 + v } else { v % 7 };
                    set.insert(key.to_string(), json!(format!("text {x}")));
                    fields.insert(key.to_string(), set[key].clone());
                }
                Event::Patched { set, unset, before }
            };
            history.push(HistEntry {
                version: v,
                seq: u64::from(v),
                meta: meta.clone(),
                ev,
            });
        }
        ItemState {
            id: 1,
            kind: "article".into(),
            fields,
            parent: None,
            links: Vec::new(),
            closed: None,
            voided: false,
            version: n,
            created: meta.clone(),
            updated: meta,
            history,
        }
    }

    /// The answer worked out the slow way: each version rebuilt on its own.
    fn slow(it: &ItemState, h: &HistEntry) -> Option<u32> {
        let Event::Patched { set, unset, .. } = &h.ev else {
            return None;
        };
        if h.version < 3 {
            return None;
        }
        let now = fields_at(it, h.version)?;
        (1..h.version - 1).rev().find(|w| {
            fields_at(it, *w)
                .is_some_and(|then| set.keys().chain(unset).all(|k| then.get(k) == now.get(k)))
        })
    }

    /// FT-1556: the version list reads each history entry once, and names the
    /// same restored versions as rebuilding every version would.
    #[test]
    fn the_version_list_walks_history_once() {
        let n = 200;
        let it = article(n);
        UNDONE.with(|c| c.set(0));
        let got = list(&View::default(), &it);
        assert_eq!(UNDONE.with(Cell::get), n as usize - 1);
        let rows = got["versions"].as_array().unwrap();
        assert_eq!(rows.len(), n as usize);
        let mut restored = 0;
        for (row, h) in rows.iter().zip(&it.history) {
            let want = slow(&it, h).map(|w| json!(format!("v:{w}")));
            restored += usize::from(want.is_some());
            assert_eq!(row.get("restores"), want.as_ref(), "v:{}", h.version);
        }
        assert!(restored > 20, "{restored}");
    }
}

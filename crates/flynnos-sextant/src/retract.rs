//! Retractions computed from the read log (spec section 4).
//!
//! Everything here is a pure function over the item read model
//! ([`flynnos_items::model::ItemState`] / [`View`]) and the session's read log
//! ([`Shown`]). The only functions that touch state are [`deliver`] and
//! [`ack`], which go through [`Sextant`].

use crate::model::{RClass, RState, Retraction, Seq, Shown};
use crate::state::{AckResult, Sextant};
use flynnos_items::ids;
use flynnos_items::model::{Event, FieldMap, HistEntry, ItemState, View};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Fields whose change is never material.
///
/// `prevented` is a rule record's counter (any role may bump it); a bump is
/// not a change of the rule.
pub const IGNORED: [&str; 6] = [
    "category",
    "origin_note",
    "planned",
    "start",
    "tags",
    "prevented",
];

/// Longest `was` / `is` text.
pub const WAS_IS_MAX: usize = 120;

/// Link types whose change matters.
const LINK_TYPES: [&str; 2] = ["blocks", "duplicates"];

fn is_link_event(ev: &Event) -> bool {
    matches!(ev, Event::LinkAdded { .. } | Event::LinkRemoved { .. })
}

/// The labels a history event changes if it is material, else `None`.
///
/// Labels are field names, or `closed` `reopened` `voided` `kind` `parent`
/// `link:<type>`. Not material: tags, comments, claims, journal, device
/// actions, blob records, and patches touching only [`IGNORED`] fields.
pub fn material_changes(ev: &Event) -> Option<Vec<String>> {
    let labels: Vec<String> = match ev {
        Event::Patched { set, unset, .. } => {
            let mut keys: BTreeSet<String> = BTreeSet::new();
            for k in set.keys().chain(unset.iter()) {
                if !IGNORED.contains(&k.as_str()) {
                    keys.insert(k.clone());
                }
            }
            keys.into_iter().collect()
        }
        Event::Closed { .. } => vec!["closed".into()],
        Event::Reopened { .. } => vec!["reopened".into()],
        Event::Voided {} | Event::Unvoided {} => vec!["voided".into()],
        Event::KindChanged { .. } => vec!["kind".into()],
        Event::Moved { .. } => vec!["parent".into()],
        Event::LinkAdded { link } | Event::LinkRemoved { link } => {
            if LINK_TYPES.contains(&link.ty.as_str()) {
                vec![format!("link:{}", link.ty)]
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    };
    if labels.is_empty() {
        None
    } else {
        Some(labels)
    }
}

/// Retraction class: `safety` if the item carries the tag `safety` or is a
/// `rule` record of strength `safety`; `behavioural` for kinds `decision`,
/// `legacy_decision`, `rule`, `instruction` and `question`; else
/// `informational`.
pub fn classify(item: &ItemState) -> RClass {
    let safety = item
        .fields
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|t| t.iter().any(|x| x.as_str() == Some("safety")));
    let safety_rule = item.kind == "rule"
        && item.fields.get("strength").and_then(Value::as_str) == Some("safety");
    if safety || safety_rule {
        RClass::Safety
    } else if matches!(
        item.kind.as_str(),
        "decision" | "legacy_decision" | "rule" | "instruction" | "procedure" | "question"
    ) {
        RClass::Behavioural
    } else {
        RClass::Informational
    }
}

/// The item as it stood at some version, folded from its history.
#[derive(Clone, Debug, PartialEq)]
struct Folded {
    kind: String,
    fields: FieldMap,
    parent: Option<u64>,
    /// `open`, `closed` or `closed:<resolution>`, `voided`.
    state: String,
    /// `(type, far end)` of the blocks/duplicates links.
    links: BTreeSet<(String, String)>,
}

fn apply(f: &mut Folded, ev: &Event) {
    match ev {
        Event::Created {
            kind,
            fields,
            parent,
            links,
            ..
        } => {
            f.kind = kind.clone();
            f.fields = fields.clone();
            f.parent = *parent;
            f.state = "open".into();
            for l in links {
                if LINK_TYPES.contains(&l.ty.as_str()) {
                    f.links.insert((l.ty.clone(), ids::display(l.to)));
                }
            }
        }
        Event::Patched { set, unset, .. } => {
            for (k, v) in set {
                f.fields.insert(k.clone(), v.clone());
            }
            for k in unset {
                f.fields.remove(k);
            }
        }
        Event::KindChanged { to, set, unset, .. } => {
            f.kind = to.clone();
            for (k, v) in set {
                f.fields.insert(k.clone(), v.clone());
            }
            for k in unset {
                f.fields.remove(k);
            }
        }
        Event::Moved { to, .. } => f.parent = *to,
        Event::Closed { resolution } => {
            f.state = match resolution {
                Some(r) => format!("closed:{r}"),
                None => "closed".into(),
            }
        }
        Event::Reopened { .. } => f.state = "open".into(),
        Event::Voided {} => f.state = "voided".into(),
        Event::Unvoided {} => f.state = "open".into(),
        Event::LinkAdded { link } if LINK_TYPES.contains(&link.ty.as_str()) => {
            f.links.insert((link.ty.clone(), link.to.clone()));
        }
        Event::LinkRemoved { link } => {
            f.links.remove(&(link.ty.clone(), link.to.clone()));
        }
        _ => {}
    }
}

fn fold(history: &[HistEntry], keep: impl Fn(&HistEntry) -> bool) -> Folded {
    let mut f = Folded {
        kind: String::new(),
        fields: FieldMap::new(),
        parent: None,
        state: "open".into(),
        links: BTreeSet::new(),
    };
    for h in history.iter().filter(|h| keep(h)) {
        apply(&mut f, &h.ev);
    }
    f
}

fn show_value(v: Option<&Value>) -> String {
    match v {
        None => "none".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// The fewest characters a `name=value` part is cut to.
const PART_MIN: usize = 24;

/// Joins `name=value` parts, clipping per field so one long value cannot push
/// another field's out (FT-1705): short parts stay whole and the long ones
/// share what is left of [`WAS_IS_MAX`] (never under [`PART_MIN`] each).
fn join_clipped(parts: &[String]) -> String {
    let len: Vec<usize> = parts.iter().map(|p| p.chars().count()).collect();
    let mut short_first: Vec<usize> = (0..parts.len()).collect();
    short_first.sort_by_key(|&i| len[i]);
    let mut left = WAS_IS_MAX.saturating_sub(2 * parts.len().saturating_sub(1));
    let mut max = vec![0; parts.len()];
    for (done, &i) in short_first.iter().enumerate() {
        max[i] = len[i].min((left / (parts.len() - done)).max(PART_MIN));
        left = left.saturating_sub(max[i]);
    }
    let cut: Vec<String> = parts.iter().zip(max).map(|(p, m)| clip(p, m)).collect();
    cut.join("; ")
}

/// `name=value; name=value` for the changed labels of one folded state.
fn render(f: &Folded, labels: &[String]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut state_done = false;
    for l in labels {
        match l.as_str() {
            "closed" | "reopened" | "voided" => {
                if !state_done {
                    parts.push(format!("state={}", f.state));
                    state_done = true;
                }
            }
            "kind" => parts.push(format!("kind={}", f.kind)),
            "parent" => parts.push(match f.parent {
                Some(p) => format!("parent={}", ids::display(p)),
                None => "parent=none".into(),
            }),
            _ => {
                if let Some(ty) = l.strip_prefix("link:") {
                    let far: Vec<&str> = f
                        .links
                        .iter()
                        .filter(|(t, _)| t == ty)
                        .map(|(_, to)| to.as_str())
                        .collect();
                    let v = if far.is_empty() {
                        "none".to_string()
                    } else {
                        far.join(",")
                    };
                    parts.push(format!("{l}={v}"));
                } else {
                    parts.push(format!("{l}={}", show_value(f.fields.get(l))));
                }
            }
        }
    }
    join_clipped(&parts)
}

/// What the read log says about one item.
#[derive(Clone, Debug, PartialEq)]
pub enum Evaluation {
    /// Nothing happened since it was shown.
    Current,
    /// Changed, but only in ways that do not matter (or only by this
    /// session): silently advance the read log to `now_v`.
    Silent { now_v: u32 },
    /// Material change by someone else: tell the session.
    Retract(Box<Retraction>),
}

/// Compares one shown item with its current state (spec section 4, rules 1
/// to 5). `session` is the handle whose own writes never retract.
pub fn evaluate(session: &str, item: &ItemState, shown: Shown) -> Evaluation {
    // Link records do not bump the item version, so they are found by seq.
    let after = |h: &HistEntry| h.version > shown.v || (is_link_event(&h.ev) && h.seq > shown.m);
    let mut any = false;
    let mut labels: BTreeSet<String> = BTreeSet::new();
    let mut newest: Option<(&HistEntry, u64)> = None;
    for h in item.history.iter().rev() {
        if !after(h) {
            // history is in seq order; once both bounds are passed we are done
            if h.version <= shown.v && h.seq <= shown.m {
                break;
            }
            continue;
        }
        any = true;
        if h.meta.session == session {
            continue;
        }
        if let Some(ls) = material_changes(&h.ev) {
            labels.extend(ls);
            if newest.is_none_or(|(_, s)| h.seq > s) {
                newest = Some((h, h.seq));
            }
        }
    }
    let Some((last, seq)) = newest else {
        return if any || item.version > shown.v {
            Evaluation::Silent {
                now_v: item.version.max(shown.v),
            }
        } else {
            Evaluation::Current
        };
    };
    let changed: Vec<String> = labels.into_iter().collect();
    let was_f = fold(&item.history, |h| {
        if is_link_event(&h.ev) {
            h.seq <= shown.m
        } else {
            h.version <= shown.v
        }
    });
    let is_f = fold(&item.history, |_| true);
    Evaluation::Retract(Box::new(Retraction {
        id: format!("r:{}:{}", seq, ids::display(item.id)),
        session: session.to_string(),
        item: item.id,
        class: classify(item),
        seen_v: shown.v,
        seen_m: shown.m,
        now_v: item.version,
        seq,
        was: render(&was_f, &changed),
        is: render(&is_f, &changed),
        changed,
        by: last.meta.agent.clone(),
        state: RState::Undelivered,
        delivered_ms: None,
        acked_ms: None,
    }))
}

/// The result of comparing a whole read log with the current view.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Computed {
    /// Sorted class, seq, id.
    pub retractions: Vec<Retraction>,
    /// `(item, version)` pairs to advance silently.
    pub advances: Vec<(u64, u32)>,
}

/// Evaluates every item the session has seen. Items missing from the view are
/// skipped. Cost: one map lookup per shown item; history is walked from the
/// newest end only.
pub fn compute(session: &str, shown: &BTreeMap<u64, Shown>, view: &View) -> Computed {
    let mut out = Computed::default();
    for (id, s) in shown {
        let Some(item) = view.items.get(id) else {
            continue;
        };
        match evaluate(session, item, *s) {
            Evaluation::Current => {}
            Evaluation::Silent { now_v } => out.advances.push((*id, now_v)),
            Evaluation::Retract(r) => out.retractions.push(*r),
        }
    }
    out.retractions
        .sort_by(|a, b| (a.class, a.seq, &a.id).cmp(&(b.class, b.seq, &b.id)));
    out
}

/// The name a changed label has in the `was` / `is` text (see [`render`]).
fn text_key(label: &str) -> &str {
    match label {
        "closed" | "reopened" | "voided" => "state",
        other => other,
    }
}

/// `key -> value` of a `was` / `is` text, for the labels it was rendered
/// from. A text that does not start with its first key (a changed procedure
/// says its line in plain words) is that key's value as it stands. A key the
/// clip cut off is missing.
fn text_values<'a>(text: &'a str, labels: &'a [String]) -> BTreeMap<&'a str, &'a str> {
    let mut starts: Vec<(&str, usize, usize)> = Vec::new(); // key, piece start, value start
    let mut at = 0;
    for key in labels.iter().map(|l| text_key(l)) {
        if starts.iter().any(|(k, _, _)| *k == key) {
            continue;
        }
        if starts.is_empty() {
            let lead = format!("{key}=");
            at = if text.starts_with(&lead) {
                lead.len()
            } else {
                0
            };
            starts.push((key, 0, at));
        } else {
            let lead = format!("; {key}=");
            if let Some(i) = text[at..].find(&lead) {
                let from = at + i;
                at = from + lead.len();
                starts.push((key, from, at));
            }
        }
    }
    let ends = starts.iter().skip(1).map(|s| s.1).chain([text.len()]);
    starts
        .iter()
        .zip(ends)
        .map(|((key, _, from), to)| (*key, &text[*from..to]))
        .collect()
}

/// `new` replacing the still open `old` for the same item: the read log moved
/// on when `old` was delivered, so `new` alone says only what changed since.
/// The result keeps where the session last stood (`seen_v`, `seen_m` and the
/// older `was`), lists the changes of both with the newest `is`, and has the
/// stricter class, so nothing unacknowledged is lost (FT-1477).
pub(crate) fn merge_open(old: &Retraction, new: &Retraction) -> Retraction {
    let changed: Vec<String> = old
        .changed
        .iter()
        .chain(&new.changed)
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    // `first` wins where both have a value
    let join = |first: BTreeMap<&str, &str>, second: BTreeMap<&str, &str>| {
        let mut done: BTreeSet<&str> = BTreeSet::new();
        let mut parts: Vec<String> = Vec::new();
        for key in changed.iter().map(|l| text_key(l)) {
            if done.insert(key)
                && let Some(v) = first.get(key).or_else(|| second.get(key))
            {
                parts.push(format!("{key}={v}"));
            }
        }
        join_clipped(&parts)
    };
    let was = join(
        text_values(&old.was, &old.changed),
        text_values(&new.was, &new.changed),
    );
    let is = join(
        text_values(&new.is, &new.changed),
        text_values(&old.is, &old.changed),
    );
    Retraction {
        class: old.class.min(new.class),
        seen_v: old.seen_v,
        seen_m: old.seen_m,
        was,
        is,
        changed,
        ..new.clone()
    }
}

/// True when `new` replaces `old` (rule 6): same session and item, a different
/// id, and `old` still open. [`Sextant::deliver_retraction`] applies it.
pub fn supersedes(new: &Retraction, old: &Retraction) -> bool {
    new.session == old.session && new.item == old.item && new.id != old.id && old.state.is_open()
}

/// Delivers the computed retractions to the session and advances its read log
/// to the versions it has now been told about (rule 7). Returns how many
/// retractions were newly delivered.
pub fn deliver(sx: &Sextant, handle: &str, computed: &Computed, marker: Seq) -> usize {
    let mut n = 0;
    for r in &computed.retractions {
        let was_new = sx.retraction(handle, &r.id).is_none();
        if sx.deliver_retraction(r) && was_new {
            n += 1;
        }
    }
    let mut adv: Vec<(u64, u32)> = computed.advances.clone();
    adv.extend(computed.retractions.iter().map(|r| (r.item, r.now_v)));
    sx.advance_shown(handle, &adv, marker);
    n
}

/// `reconcile.ack`: acknowledges each id, in order.
pub fn ack(sx: &Sextant, handle: &str, ids: &[String]) -> Vec<(String, AckResult)> {
    ids.iter()
        .map(|id| (id.clone(), sx.ack_retraction(handle, id)))
        .collect()
}

/// Answer for one `reconcile.check` reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Current,
    /// The item is now at `now_v`, past the version named.
    Stale {
        now_v: u32,
    },
    Unknown,
    /// The reference does not have the `FT-12@v:3` shape (FT-643).
    Invalid,
    /// The item has not reached the version named; it is at `now_v`
    /// (FT-1079). Not current: the belief is about a version that never was.
    Ahead {
        now_v: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckRow {
    /// The reference as given.
    pub reference: String,
    pub state: CheckState,
}

impl CheckRow {
    pub fn as_str(&self) -> &'static str {
        match self.state {
            CheckState::Current => "current",
            CheckState::Stale { .. } => "stale",
            CheckState::Unknown => "unknown",
            CheckState::Invalid => "invalid",
            CheckState::Ahead { .. } => "ahead",
        }
    }

    /// `>v:5` for a stale row.
    pub fn newer_than(&self) -> Option<String> {
        match self.state {
            CheckState::Stale { now_v } => Some(format!(">v:{now_v}")),
            _ => None,
        }
    }
}

fn parse_ref(s: &str) -> Option<(u64, u32)> {
    let (id, v) = s.split_once('@')?;
    let v: u32 = v.strip_prefix("v:")?.parse().ok()?;
    let (prefix, num) = id.rsplit_once('-')?;
    let num: u64 = num.parse().ok()?;
    Some((ids::make_id(prefix, num)?, v))
}

/// `reconcile.check`: `FT-12@v:3` is `stale` when the item is past v:3,
/// `current` at exactly v:3, `ahead` when the item has not reached v:3
/// (FT-1079), `unknown` for an id the view does not hold, and
/// `invalid` for a reference that does not parse (FT-643). No read log is
/// involved.
pub fn check(view: &View, refs: &[String]) -> Vec<CheckRow> {
    refs.iter()
        .map(|r| {
            let state = match parse_ref(r) {
                None => CheckState::Invalid,
                Some((id, v)) => match view.items.get(&id) {
                    None => CheckState::Unknown,
                    Some(i) if i.version > v => CheckState::Stale { now_v: i.version },
                    Some(i) if i.version < v => CheckState::Ahead { now_v: i.version },
                    Some(_) => CheckState::Current,
                },
            };
            CheckRow {
                reference: r.clone(),
                state,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Door;
    use crate::state::SextantConfig;
    use crate::store::MemOpStore;
    use flynnos_items::model::Meta;
    use flynnos_items::store::{CounterRng, ManualClock};
    use serde_json::json;
    use std::sync::Arc;

    fn ev(v: Value) -> Event {
        serde_json::from_value(v).expect("event json")
    }

    fn meta(agent: &str, session: &str) -> Meta {
        Meta {
            rc: 1,
            t: 0,
            agent: agent.into(),
            session: session.into(),
            wv: 0,
        }
    }

    fn entry(version: u32, seq: u64, agent: &str, session: &str, e: Value) -> HistEntry {
        HistEntry {
            version,
            seq,
            meta: meta(agent, session),
            ev: ev(e),
        }
    }

    fn created(kind: &str, fields: Value) -> Value {
        json!({"e":"created","kind":kind,"prefix":"FT","fields":fields,"parent":null,"links":[]})
    }

    /// An item with FT-12 as its id; `rest` is `(version, seq, agent, session, event)`.
    fn item(kind: &str, fields: Value, rest: Vec<HistEntry>) -> ItemState {
        let id = ids::make_id("FT", 12).unwrap();
        let mut history = vec![entry(1, 10, "desk-a", "s-1-aaaa", created(kind, fields))];
        history.extend(rest);
        let mut it = ItemState {
            id,
            kind: kind.into(),
            fields: FieldMap::new(),
            parent: None,
            links: vec![],
            closed: None,
            voided: false,
            version: history.iter().map(|h| h.version).max().unwrap(),
            created: meta("desk-a", "s-1-aaaa"),
            updated: meta("desk-a", "s-1-aaaa"),
            history,
        };
        let f = fold(&it.history, |_| true);
        it.fields = f.fields;
        it
    }

    fn patched(set: Value) -> Value {
        json!({"e":"patched","set":set,"unset":[],"before":{}})
    }

    fn unwrap_r(e: Evaluation) -> Retraction {
        match e {
            Evaluation::Retract(r) => *r,
            other => panic!("expected a retraction, got {other:?}"),
        }
    }

    // ---------------------------------------------------- materiality (one per event)

    #[test]
    fn patched_material_field_is_material() {
        let e = ev(patched(json!({"status":"done","tags":["x"],"title":"t"})));
        assert_eq!(
            material_changes(&e),
            Some(vec!["status".to_string(), "title".to_string()])
        );
    }

    #[test]
    fn patched_unset_counts() {
        let e = ev(json!({"e":"patched","set":{},"unset":["due"],"before":{}}));
        assert_eq!(material_changes(&e), Some(vec!["due".to_string()]));
    }

    #[test]
    fn patched_only_ignored_fields_is_not_material() {
        for f in IGNORED {
            let e = ev(patched(json!({ f: "v" })));
            assert_eq!(material_changes(&e), None, "{f}");
        }
    }

    #[test]
    fn closed_reopened_voided_kind_moved_are_material() {
        let cases = [
            (json!({"e":"closed","resolution":"done"}), "closed"),
            (json!({"e":"reopened","was":null}), "reopened"),
            (json!({"e":"voided"}), "voided"),
            (
                json!({"e":"kind_changed","from":"task","to":"decision","set":{},"unset":[],"before":{}}),
                "kind",
            ),
            (json!({"e":"moved","from":null,"to":null}), "parent"),
        ];
        for (j, label) in cases {
            assert_eq!(material_changes(&ev(j)), Some(vec![label.to_string()]));
        }
    }

    #[test]
    fn blocks_and_duplicates_links_are_material_others_not() {
        for ty in ["blocks", "duplicates"] {
            for kind in ["link_added", "link_removed"] {
                let e = ev(json!({"e":kind,"link":{"ty":ty,"to":"FT-3"}}));
                assert_eq!(material_changes(&e), Some(vec![format!("link:{ty}")]));
            }
        }
        let e = ev(json!({"e":"link_added","link":{"ty":"relates","to":"FT-3"}}));
        assert_eq!(material_changes(&e), None);
    }

    #[test]
    fn tags_comments_claims_journal_blobs_are_not_material() {
        let none = [
            json!({"e":"tagged","add":["a"],"remove":[]}),
            json!({"e":"commented","item":1,"no":1,"body":"hi"}),
            json!({"e":"claim_released","claim":1}),
            json!({"e":"claim_renewed","claim":1,"expires_ms":5}),
            json!({"e":"journal","no":1,"blob":{},"touched":[],"first_seq":1,"count":1}),
            json!({"e":"blob_recorded","no":1,"hash":"00","size":1,"mime":"text/plain"}),
        ];
        for j in none {
            assert_eq!(material_changes(&ev(j.clone())), None, "{j}");
        }
    }

    // ---------------------------------------------------- class

    #[test]
    fn class_rules() {
        let safety = item("task", json!({"tags":["x","safety"]}), vec![]);
        assert_eq!(classify(&safety), RClass::Safety);
        // the safety tag wins over the kind
        let both = item("decision", json!({"tags":["safety"]}), vec![]);
        assert_eq!(classify(&both), RClass::Safety);
        assert_eq!(
            classify(&item("decision", json!({}), vec![])),
            RClass::Behavioural
        );
        assert_eq!(
            classify(&item("question", json!({}), vec![])),
            RClass::Behavioural
        );
        assert_eq!(
            classify(&item("task", json!({"tags":["a"]}), vec![])),
            RClass::Informational
        );
        // records: a safety rule is safety, the other rules and the decision
        // and instruction records are behavioural
        assert_eq!(
            classify(&item("rule", json!({"strength":"safety"}), vec![])),
            RClass::Safety
        );
        for k in [
            "rule",
            "instruction",
            "procedure",
            "decision",
            "legacy_decision",
        ] {
            assert_eq!(
                classify(&item(k, json!({"strength":"must"}), vec![])),
                RClass::Behavioural,
                "{k}"
            );
        }
        assert_eq!(
            classify(&item("checkpoint", json!({}), vec![])),
            RClass::Informational
        );
        assert!(RClass::Safety.ack_required() && RClass::Behavioural.ack_required());
        assert!(!RClass::Informational.ack_required());
    }

    // ---------------------------------------------------- evaluate

    #[test]
    fn unchanged_item_is_current() {
        let it = item("task", json!({"status":"todo"}), vec![]);
        assert_eq!(
            evaluate("s-2-bbbb", &it, Shown { v: 1, m: 50 }),
            Evaluation::Current
        );
    }

    #[test]
    fn nonmaterial_change_advances_silently() {
        let it = item(
            "task",
            json!({"status":"todo"}),
            vec![entry(
                2,
                20,
                "desk-b",
                "s-9-zzzz",
                json!({"e":"tagged","add":["a"],"remove":[]}),
            )],
        );
        assert_eq!(
            evaluate("s-2-bbbb", &it, Shown { v: 1, m: 15 }),
            Evaluation::Silent { now_v: 2 }
        );
    }

    #[test]
    fn own_writes_never_retract() {
        let it = item(
            "task",
            json!({"status":"todo"}),
            vec![entry(
                2,
                20,
                "desk-a",
                "s-2-bbbb",
                patched(json!({"status":"doing"})),
            )],
        );
        assert_eq!(
            evaluate("s-2-bbbb", &it, Shown { v: 1, m: 15 }),
            Evaluation::Silent { now_v: 2 }
        );
    }

    #[test]
    fn foreign_material_change_retracts_with_was_and_is() {
        let it = item(
            "decision",
            json!({"status":"discussing","title":"Pick a radio"}),
            vec![
                entry(
                    2,
                    20,
                    "desk-b",
                    "s-9-zzzz",
                    patched(json!({"status":"decided"})),
                ),
                entry(
                    3,
                    30,
                    "desk-c",
                    "s-8-yyyy",
                    patched(json!({"title":"Pick the radio","tags":["q"]})),
                ),
            ],
        );
        let r = unwrap_r(evaluate("s-2-bbbb", &it, Shown { v: 1, m: 15 }));
        assert_eq!(r.id, "r:30:FT-12");
        assert_eq!(r.seq, 30);
        assert_eq!(r.by, "desk-c");
        assert_eq!(r.changed, vec!["status".to_string(), "title".to_string()]);
        assert_eq!(r.was, "status=discussing; title=Pick a radio");
        assert_eq!(r.is, "status=decided; title=Pick the radio");
        assert_eq!((r.seen_v, r.seen_m, r.now_v), (1, 15, 3));
        assert_eq!(r.class, RClass::Behavioural);
        assert_eq!(r.state, RState::Undelivered);
        assert_eq!(r.session, "s-2-bbbb");
    }

    #[test]
    fn was_folds_only_up_to_the_shown_version() {
        let it = item(
            "task",
            json!({"status":"todo"}),
            vec![
                entry(
                    2,
                    20,
                    "desk-b",
                    "s-9-zzzz",
                    patched(json!({"status":"doing"})),
                ),
                entry(
                    3,
                    30,
                    "desk-b",
                    "s-9-zzzz",
                    patched(json!({"status":"blocked"})),
                ),
            ],
        );
        // shown at v:2: was is "doing", only the v:3 change is news
        let r = unwrap_r(evaluate("s-2-bbbb", &it, Shown { v: 2, m: 25 }));
        assert_eq!(r.was, "status=doing");
        assert_eq!(r.is, "status=blocked");
        assert_eq!(r.seq, 30);
    }

    #[test]
    fn own_change_among_foreign_ones_does_not_set_by_or_seq() {
        let it = item(
            "task",
            json!({"status":"todo"}),
            vec![
                entry(
                    2,
                    20,
                    "desk-b",
                    "s-9-zzzz",
                    patched(json!({"status":"doing"})),
                ),
                entry(
                    3,
                    30,
                    "desk-a",
                    "s-2-bbbb",
                    patched(json!({"status":"done"})),
                ),
            ],
        );
        let r = unwrap_r(evaluate("s-2-bbbb", &it, Shown { v: 1, m: 15 }));
        assert_eq!((r.seq, r.by.as_str()), (20, "desk-b"));
        assert_eq!(r.now_v, 3);
    }

    #[test]
    fn closed_and_kind_and_parent_render_state() {
        let it = item(
            "task",
            json!({}),
            vec![
                entry(
                    2,
                    20,
                    "desk-b",
                    "s-9-zzzz",
                    json!({"e":"closed","resolution":"done"}),
                ),
                entry(
                    3,
                    30,
                    "desk-b",
                    "s-9-zzzz",
                    json!({"e":"kind_changed","from":"task","to":"decision","set":{},"unset":[],"before":{}}),
                ),
            ],
        );
        let r = unwrap_r(evaluate("s-2-bbbb", &it, Shown { v: 1, m: 15 }));
        assert_eq!(r.changed, vec!["closed".to_string(), "kind".to_string()]);
        assert_eq!(r.was, "state=open; kind=task");
        assert_eq!(r.is, "state=closed:done; kind=decision");
    }

    #[test]
    fn link_records_found_by_seq_without_a_version_bump() {
        let it = item(
            "task",
            json!({}),
            vec![entry(
                1,
                40,
                "desk-b",
                "s-9-zzzz",
                json!({"e":"link_added","link":{"ty":"blocks","to":"FT-3"}}),
            )],
        );
        let r = unwrap_r(evaluate("s-2-bbbb", &it, Shown { v: 1, m: 35 }));
        assert_eq!(r.changed, vec!["link:blocks".to_string()]);
        assert_eq!(r.was, "link:blocks=none");
        assert_eq!(r.is, "link:blocks=FT-3");
        // shown after the link: nothing to say
        assert_eq!(
            evaluate("s-2-bbbb", &it, Shown { v: 1, m: 45 }),
            Evaluation::Current
        );
    }

    #[test]
    fn was_is_are_clipped_to_120_chars() {
        let long = "x".repeat(300);
        let it = item(
            "task",
            json!({"title":"short"}),
            vec![entry(
                2,
                20,
                "desk-b",
                "s-9-zzzz",
                patched(json!({"title":long})),
            )],
        );
        let r = unwrap_r(evaluate("s-2-bbbb", &it, Shown { v: 1, m: 15 }));
        assert_eq!(r.is.chars().count(), WAS_IS_MAX);
        assert!(r.is.ends_with('…'));
        assert_eq!(r.was, "title=short");
    }

    #[test]
    fn a_long_field_does_not_push_another_fields_values_out() {
        let it = item(
            "task",
            json!({"body":"b".repeat(300),"title":"old name"}),
            vec![entry(
                2,
                20,
                "desk-b",
                "s-9-zzzz",
                patched(json!({"body":"c".repeat(300),"title":"new name"})),
            )],
        );
        let r = unwrap_r(evaluate("s-2-bbbb", &it, Shown { v: 1, m: 15 }));
        assert!(r.was.ends_with("; title=old name"), "{}", r.was);
        assert!(r.is.ends_with("; title=new name"), "{}", r.is);
        assert!(
            r.is.starts_with("body=cccc") && r.is.contains('…'),
            "{}",
            r.is
        );
        assert_eq!(r.is.chars().count(), WAS_IS_MAX);
    }

    #[test]
    fn non_string_values_render_as_json_and_missing_as_none() {
        let it = item(
            "task",
            json!({}),
            vec![entry(
                2,
                20,
                "desk-b",
                "s-9-zzzz",
                patched(json!({"count":3,"due":"2026-12-09"})),
            )],
        );
        let r = unwrap_r(evaluate("s-2-bbbb", &it, Shown { v: 1, m: 15 }));
        assert_eq!(r.was, "count=none; due=none");
        assert_eq!(r.is, "count=3; due=2026-12-09");
    }

    // ---------------------------------------------------- compute / deliver / ack

    struct Rig {
        sx: Sextant,
        handle: String,
    }

    fn rig() -> Rig {
        let clock = Arc::new(ManualClock::new(1_800_000_000_000));
        let mem = MemOpStore::new(clock.clone());
        let sx = Sextant::open(
            Box::new(mem),
            clock,
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .expect("open");
        let s = sx.mint("desk-a", Door::Ssh, "stdio");
        Rig { handle: s.id, sx }
    }

    fn view_of(items: Vec<ItemState>) -> View {
        let mut v = View::default();
        for i in items {
            v.items.insert(i.id, i);
        }
        v
    }

    fn changed_item(handle_other: &str) -> ItemState {
        item(
            "decision",
            json!({"status":"discussing"}),
            vec![entry(
                2,
                20,
                "desk-b",
                handle_other,
                patched(json!({"status":"decided"})),
            )],
        )
    }

    #[test]
    fn compute_splits_retractions_and_silent_advances_sorted() {
        let a = changed_item("s-9-zzzz");
        let id_a = a.id;
        let mut b = item(
            "task",
            json!({}),
            vec![entry(
                2,
                25,
                "desk-b",
                "s-9-zzzz",
                json!({"e":"tagged","add":["x"],"remove":[]}),
            )],
        );
        b.id = ids::make_id("FT", 13).unwrap();
        let id_b = b.id;
        let mut c = item(
            "task",
            json!({"tags":["safety"]}),
            vec![entry(
                2,
                15,
                "desk-b",
                "s-9-zzzz",
                patched(json!({"status":"x"})),
            )],
        );
        c.id = ids::make_id("FT", 14).unwrap();
        let view = view_of(vec![a, b, c]);
        let mut shown = BTreeMap::new();
        shown.insert(id_a, Shown { v: 1, m: 12 });
        shown.insert(id_b, Shown { v: 1, m: 12 });
        shown.insert(ids::make_id("FT", 14).unwrap(), Shown { v: 1, m: 12 });
        shown.insert(ids::make_id("FT", 99).unwrap(), Shown { v: 1, m: 12 }); // not in the view
        let out = compute("s-2-bbbb", &shown, &view);
        assert_eq!(out.advances, vec![(id_b, 2)]);
        let classes: Vec<RClass> = out.retractions.iter().map(|r| r.class).collect();
        assert_eq!(classes, vec![RClass::Safety, RClass::Behavioural]);
    }

    #[test]
    fn deliver_marks_delivered_advances_read_log_and_is_idempotent() {
        let r = rig();
        let it = changed_item("s-9-zzzz");
        let id = it.id;
        r.sx.record_shown(&r.handle, &[(id, 1)], 12);
        let view = view_of(vec![it]);
        let comp = compute(&r.handle, &r.sx.shown(&r.handle), &view);
        assert_eq!(comp.retractions.len(), 1);
        assert_eq!(deliver(&r.sx, &r.handle, &comp, 30), 1);
        let open = r.sx.open_retractions(&r.handle);
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].state, RState::Delivered);
        assert_eq!(r.sx.shown_item(&r.handle, id).unwrap().v, 2);
        // second pass: the session has been told, nothing new
        let again = compute(&r.handle, &r.sx.shown(&r.handle), &view);
        assert!(again.retractions.is_empty() && again.advances.is_empty());
        // redelivering the same retraction is a no-op
        assert_eq!(deliver(&r.sx, &r.handle, &comp, 31), 0);
        assert_eq!(r.sx.open_retractions(&r.handle).len(), 1);
    }

    #[test]
    fn newer_change_supersedes_an_unacked_retraction() {
        let r = rig();
        let first = changed_item("s-9-zzzz");
        let id = first.id;
        r.sx.record_shown(&r.handle, &[(id, 1)], 12);
        let comp = compute(&r.handle, &r.sx.shown(&r.handle), &view_of(vec![first]));
        deliver(&r.sx, &r.handle, &comp, 30);
        let old = comp.retractions[0].clone();
        // someone changes it again
        let second = item(
            "decision",
            json!({"status":"discussing"}),
            vec![
                entry(
                    2,
                    20,
                    "desk-b",
                    "s-9-zzzz",
                    patched(json!({"status":"decided"})),
                ),
                entry(
                    3,
                    50,
                    "desk-c",
                    "s-8-yyyy",
                    patched(json!({"status":"reversed"})),
                ),
            ],
        );
        let comp2 = compute(&r.handle, &r.sx.shown(&r.handle), &view_of(vec![second]));
        let new = comp2.retractions[0].clone();
        assert_ne!(new.id, old.id);
        assert!(supersedes(&new, &old));
        assert!(!supersedes(&old, &old));
        deliver(&r.sx, &r.handle, &comp2, 60);
        // the old one is replaced in the session's one-per-item slot
        assert!(r.sx.retraction(&r.handle, &old.id).is_none());
        let open = r.sx.open_retractions(&r.handle);
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].id, new.id);
    }

    /// FT-1477: the text of a decision changes (not acknowledged), then its
    /// priority: the one open row says both, from where the session stood.
    #[test]
    fn newer_change_keeps_the_unacked_earlier_change() {
        let r = rig();
        let text = entry(
            2,
            20,
            "desk-b",
            "s-9-zzzz",
            patched(json!({"title":"Use a; b=c"})),
        );
        let prio = entry(
            3,
            50,
            "desk-c",
            "s-8-yyyy",
            patched(json!({"priority":"high"})),
        );
        let fields = json!({"title":"Use a","priority":"low"});
        let first = item("decision", fields.clone(), vec![text.clone()]);
        r.sx.record_shown(&r.handle, &[(first.id, 1)], 12);
        let comp = compute(&r.handle, &r.sx.shown(&r.handle), &view_of(vec![first]));
        deliver(&r.sx, &r.handle, &comp, 30);
        let second = item("decision", fields, vec![text, prio]);
        let comp = compute(&r.handle, &r.sx.shown(&r.handle), &view_of(vec![second]));
        assert_eq!(comp.retractions[0].changed, ["priority"]);
        deliver(&r.sx, &r.handle, &comp, 60);
        let open = r.sx.open_retractions(&r.handle);
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].id, "r:50:FT-12");
        assert_eq!(open[0].changed, ["priority", "title"]);
        assert_eq!(open[0].was, "priority=low; title=Use a");
        assert_eq!(open[0].is, "priority=high; title=Use a; b=c");
        assert_eq!((open[0].seen_v, open[0].seen_m, open[0].now_v), (1, 12, 3));
    }

    /// FT-1477: both rows change the same field and the state; a procedure's
    /// plain-words line survives being merged twice.
    #[test]
    fn merge_open_keeps_the_oldest_was_and_the_newest_is() {
        let row = |seq: u64, changed: &[&str], was: &str, is: &str| Retraction {
            id: format!("r:{seq}:FT-12"),
            session: "s-2-bbbb".into(),
            item: 12,
            class: RClass::Behavioural,
            seen_v: 1,
            seen_m: 12,
            now_v: 2,
            seq,
            changed: changed.iter().map(|c| (*c).to_string()).collect(),
            was: was.into(),
            is: is.into(),
            by: "desk-b".into(),
            state: RState::Delivered,
            delivered_ms: None,
            acked_ms: None,
        };
        let a = row(
            20,
            &["closed", "due"],
            "state=open; due=none",
            "state=closed; due=2026-12-09",
        );
        let b = row(
            30,
            &["due", "reopened"],
            "due=2026-12-09; state=closed",
            "due=2026-12-10; state=open",
        );
        let m = merge_open(&a, &b);
        assert_eq!(m.changed, ["closed", "due", "reopened"]);
        assert_eq!(m.was, "state=open; due=none");
        assert_eq!(m.is, "state=open; due=2026-12-10");
        assert_eq!(m.id, "r:30:FT-12");

        let p = row(40, &["current"], "tidy v1 (the version loaded)", "tidy v2");
        let m = merge_open(&merge_open(&a, &p), &b);
        assert_eq!(m.changed, ["closed", "current", "due", "reopened"]);
        assert_eq!(
            m.was,
            "state=open; current=tidy v1 (the version loaded); due=none"
        );
        assert_eq!(m.is, "state=open; current=tidy v2; due=2026-12-10");
    }

    /// FT-1480: a link change does not bump the item version. Once told and
    /// acknowledged it stays told, also after the acknowledged row is dropped.
    #[test]
    fn acked_link_retraction_does_not_come_back_after_a_day() {
        let clock = Arc::new(ManualClock::new(1_800_000_000_000));
        let sx = Sextant::open(
            Box::new(MemOpStore::new(clock.clone())),
            clock.clone(),
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .expect("open");
        let h = sx.mint("desk-a", Door::Ssh, "stdio").id;
        let link = |seq: u64, session: &str, to: &str| {
            entry(
                1,
                seq,
                "desk-b",
                session,
                json!({"e":"link_added","link":{"ty":"blocks","to":to}}),
            )
        };
        let foreign = link(40, "s-9-zzzz", "FT-3");
        let it = item("decision", json!({}), vec![foreign.clone()]);
        let id = it.id;
        let view = view_of(vec![it]);
        sx.record_brief(&h, 35, None, None);
        sx.record_shown(&h, &[(id, 1)], 35);

        let comp = compute(&h, &sx.shown(&h), &view);
        assert_eq!(deliver(&sx, &h, &comp, 45), 1);
        sx.record_brief(&h, 45, None, None);
        assert_eq!(
            sx.ack_retraction(&h, &comp.retractions[0].id),
            AckResult::Acked
        );

        clock.advance(25 * 3_600_000);
        sx.touch(&h, false); // the day roll drops the acknowledged row
        assert!(sx.retraction(&h, "r:40:FT-12").is_none());
        let comp = compute(&h, &sx.shown(&h), &view);
        assert_eq!(comp, Computed::default());

        // a later link is still news, and an own one is passed over once
        let own = link(50, &h, "FT-4");
        let view = view_of(vec![item(
            "decision",
            json!({}),
            vec![foreign.clone(), own.clone()],
        )]);
        let comp = compute(&h, &sx.shown(&h), &view);
        assert_eq!(comp.advances, vec![(id, 1)]);
        deliver(&sx, &h, &comp, 55);
        assert_eq!(compute(&h, &sx.shown(&h), &view), Computed::default());
        let later = link(60, "s-9-zzzz", "FT-5");
        let view = view_of(vec![item("decision", json!({}), vec![foreign, own, later])]);
        let comp = compute(&h, &sx.shown(&h), &view);
        assert_eq!(comp.retractions.len(), 1);
        assert_eq!(comp.retractions[0].was, "link:blocks=FT-3,FT-4");
    }

    #[test]
    fn ack_acknowledges_then_reports_already_then_unknown() {
        let r = rig();
        let it = changed_item("s-9-zzzz");
        r.sx.record_shown(&r.handle, &[(it.id, 1)], 12);
        let comp = compute(&r.handle, &r.sx.shown(&r.handle), &view_of(vec![it]));
        deliver(&r.sx, &r.handle, &comp, 30);
        let id = comp.retractions[0].id.clone();
        let out = ack(
            &r.sx,
            &r.handle,
            &[id.clone(), id.clone(), "r:1:FT-1".into()],
        );
        assert_eq!(
            out.iter().map(|(_, a)| *a).collect::<Vec<_>>(),
            vec![AckResult::Acked, AckResult::Already, AckResult::Unknown]
        );
        assert!(r.sx.open_retractions(&r.handle).is_empty());
    }

    // ---------------------------------------------------- reconcile.check

    #[test]
    fn check_stale_current_unknown() {
        let it = changed_item("s-9-zzzz"); // FT-12 at v:2
        let view = view_of(vec![it]);
        let rows = check(
            &view,
            &[
                "FT-12@v:1".into(),
                "FT-12@v:2".into(),
                "FT-12@v:7".into(),
                "FT-77@v:1".into(),
                "garbage".into(),
                "FT-12".into(),
            ],
        );
        let names: Vec<&str> = rows.iter().map(CheckRow::as_str).collect();
        assert_eq!(
            names,
            vec!["stale", "current", "ahead", "unknown", "invalid", "invalid"]
        );
        assert_eq!(rows[0].newer_than().as_deref(), Some(">v:2"));
        assert_eq!(rows[1].newer_than(), None);
        assert_eq!(rows[0].reference, "FT-12@v:1");
    }
}

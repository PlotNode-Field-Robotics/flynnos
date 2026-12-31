//! What Flynn reads before he confirms or rejects a proposed rule or
//! procedure in the Portal (FT-483): the whole text, what it replaces, and the
//! version his passkey check will name. Read only. A text with hidden
//! characters, or a procedure with a file that cannot be shown in full, is
//! sent as `blocked`, the same things `owner show` warns about.

use crate::owner::RECORD_FIELDS;
use flynnos_items::ids::display;
use flynnos_items::model::{Event, ItemState, View};
use flynnos_items::plan::parse_id;
use flynnos_items::schema::Schema;
use flynnos_records::procedure::visible;
use serde_json::{Value, json};
use std::path::Path;

const RULE: &str = "rule";
const PROCEDURE: &str = "procedure";
/// The most records the waiting list carries.
const MAX_WAITING: usize = 25;
const HIDDEN: &str = "It holds hidden characters, shown as <U+XXXX>. Do not confirm it.";

fn text<'a>(it: &'a ItemState, f: &str) -> Option<&'a str> {
    it.fields.get(f).and_then(Value::as_str)
}

fn is_proposed(it: &ItemState) -> bool {
    !it.voided && text(it, "state").is_none_or(|s| s == "proposed")
}

/// The ids after the word "replaces", up to the end of that sentence.
fn replaced_ids(said: &str) -> Vec<String> {
    let lower = said.to_ascii_lowercase();
    let Some(at) = lower.find("replaces ") else {
        return Vec::new();
    };
    let sentence = said[at..].split(". ").next().unwrap_or("");
    sentence
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|w| {
            w.strip_prefix("RL-")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .take(5)
        .map(str::to_owned)
        .collect()
}

/// The text the record had when it was last confirmed and then edited.
fn earlier_text(it: &ItemState) -> Option<String> {
    it.history.iter().rev().find_map(|h| match &h.ev {
        Event::Patched { before, .. }
            if matches!(
                before.get("state").and_then(Value::as_str),
                Some("live" | "confirmed")
            ) =>
        {
            let was = before.get("text").and_then(Value::as_str);
            Some(visible(was.or_else(|| text(it, "text")).unwrap_or("")).0)
        }
        _ => None,
    })
}

/// `text` with hidden characters written out, a leading byte-order mark too
/// (`visible` lets that one pass), and whether there was one.
fn seen(text: &str) -> (String, bool) {
    let (mut out, mut any) = visible(text);
    if text.starts_with('\u{feff}') {
        out.insert_str(0, "<U+FEFF>");
        any = true;
    }
    (out, any)
}

/// A field as it is read: a list joined, hidden characters written out.
fn read_as(value: &Value) -> (String, bool) {
    let one = |v: &Value| v.as_str().map_or_else(|| seen(&v.to_string()), seen);
    let Some(list) = value.as_array() else {
        return one(value);
    };
    let (parts, any): (Vec<String>, Vec<bool>) = list.iter().map(one).unzip();
    (parts.join(", "), any.contains(&true))
}

/// Every field `owner show` prints ([`RECORD_FIELDS`]) but the text, which
/// the card shows apart, and whether one holds a hidden character. A record
/// with no `goes_live` goes live on the confirm, and the card says so.
fn card_fields<'a>(get: impl Fn(&str) -> Option<&'a Value>) -> (Vec<Value>, bool) {
    let on_confirm = json!("on_confirm");
    let mut hidden = false;
    let fields = RECORD_FIELDS
        .iter()
        .filter(|f| **f != "text")
        .filter_map(|f| {
            let value = get(f).or((*f == "goes_live").then_some(&on_confirm))?;
            let (value, any) = read_as(value);
            hidden |= any;
            Some(json!({"name": f, "value": value}))
        })
        .collect();
    (fields, hidden)
}

/// A proposed rule as it is read before the yes.
fn rule(v: &View, schema: &dyn Schema, it: &ItemState) -> Value {
    let (fields, mut hidden) = card_fields(|f| it.fields.get(f));
    let mut shown = |f: &str| {
        let (s, any) = seen(text(it, f).unwrap_or(""));
        hidden |= any;
        s
    };
    let (code, said, sources) = (shown("code"), shown("text"), shown("sources"));
    let replaces: Vec<Value> = replaced_ids(&said)
        .iter()
        .filter_map(|id| parse_id(schema, id).ok())
        .filter_map(|n| v.items.get(&n))
        .filter(|o| !o.voided && o.kind == RULE)
        .map(|o| {
            json!({"id": display(o.id), "state": text(o, "state").unwrap_or("proposed"),
                "text": visible(text(o, "text").unwrap_or("")).0})
        })
        .collect();
    let confirmed_before = it.fields.contains_key("confirmed_hash");
    json!({
        "kind": RULE, "id": display(it.id), "v": format!("v:{}", it.version),
        "code": code, "text": said, "fields": fields, "sources": sources,
        "replaces": replaces,
        "earlier_text": earlier_text(it),
        "rejectable": !confirmed_before,
        "blocked": hidden.then_some(HIDDEN),
    })
}

/// A procedure version's files and whether all of them can be read here.
fn files_of(
    v: &View,
    schema: &dyn Schema,
    blobs: &Path,
    id: &str,
) -> (Value, Option<&'static str>) {
    const UNREAD: &str =
        "Not every file can be read in full here. Read it with owner show before any yes.";
    let Ok(shown) = flynnos_mcp::skills::show_procedure(v, schema, blobs, id, None) else {
        return (json!([]), Some(UNREAD));
    };
    let mut bad =
        shown["digest_matches_record"] != json!(true) || shown["front_matter"]["ok"] != json!(true);
    let files: Vec<Value> = shown["files"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| {
            bad |= f["kind"] != "text" || f["hidden"] == true || !f["problem"].is_null();
            json!({"path": visible(f["path"].as_str().unwrap_or("")).0,
                "text": f["text"].as_str().map(|t| visible(t).0),
                "problem": f["problem"]})
        })
        .collect();
    (Value::Array(files), bad.then_some(UNREAD))
}

/// A proposed procedure, with the live version of the same name it replaces.
fn procedure(v: &View, schema: &dyn Schema, blobs: &Path, it: &ItemState) -> Value {
    let name = text(it, "name").unwrap_or("");
    let (files, blocked) = files_of(v, schema, blobs, &display(it.id));
    let replaces: Vec<Value> = v
        .items
        .values()
        .filter(|o| !o.voided && o.id != it.id && o.kind == PROCEDURE)
        .filter(|o| text(o, "name") == Some(name) && text(o, "state") == Some("live"))
        .map(|o| {
            json!({"id": display(o.id), "state": "live",
                "files": files_of(v, schema, blobs, &display(o.id)).0})
        })
        .collect();
    // the digest covers the focus too, so he reads it before the yes
    let (focus_on, hidden): (Vec<String>, Vec<bool>) = it
        .fields
        .get("focus_on")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(read_as)
        .unzip();
    let blocked = blocked.or(hidden.contains(&true).then_some(HIDDEN));
    json!({
        "kind": PROCEDURE, "id": display(it.id), "v": format!("v:{}", it.version),
        "name": visible(name).0, "version": it.fields.get("version"),
        "digest": text(it, "digest"), "focus_on": focus_on,
        "files": files, "replaces": replaces,
        "rejectable": !it.fields.contains_key("confirmed_hash"),
        "blocked": blocked,
    })
}

/// The most decisions a retire card offers, newest first.
const MAX_DECISIONS: usize = 500;

fn live_rules(v: &View) -> impl Iterator<Item = &ItemState> {
    v.items
        .values()
        .filter(|o| !o.voided && o.kind == RULE && text(o, "state") == Some("live"))
}

/// Who wrote the record: the agent or person of its first write.
fn written_by(it: &ItemState) -> String {
    let first = it.history.first().map(|h| &h.meta).unwrap_or(&it.created);
    seen(&first.agent).0
}

/// A rule offered as a replacement, with how hard it binds, where, and who
/// wrote it.
fn offered_rule(o: &ItemState) -> Value {
    let field = |f: &str| seen(text(o, f).unwrap_or("")).0;
    json!({"id": display(o.id), "text": field("text"), "strength": field("strength"),
        "scope": field("scope"), "by": written_by(o),
        "confirmed": matches!(text(o, "label"), Some("owner" | "owner_confirmed"))})
}

/// What retiring live rule `it` needs (FT-483): the version his passkey check
/// will name, how hard it binds, what can replace it (live rules, and the
/// decisions he decided himself), and the newest live rule that says it
/// replaces this one.
fn retiring(v: &View, it: &ItemState) -> Value {
    let id = display(it.id);
    let others = || live_rules(v).filter(|o| o.id != it.id);
    let said_by = others()
        .filter(|o| replaced_ids(text(o, "text").unwrap_or("")).contains(&id))
        .map(|o| o.id)
        .max()
        .map(display);
    let rules: Vec<Value> = others().map(offered_rule).collect();
    let mut decisions: Vec<&ItemState> = v
        .items
        .values()
        .filter(|o| flynnos_tron::step_up::flynn_decided(v, o))
        .collect();
    decisions.sort_unstable_by_key(|o| std::cmp::Reverse(o.id));
    let decisions: Vec<Value> = decisions
        .into_iter()
        .take(MAX_DECISIONS)
        .map(|o| {
            json!({"id": display(o.id), "title": seen(text(o, "title").unwrap_or("")).0,
                "by": written_by(o)})
        })
        .collect();
    json!({"v": format!("v:{}", it.version), "safety": text(it, "strength") == Some("safety"),
        "scope": seen(text(it, "scope").unwrap_or("")).0,
        "by": said_by, "rules": rules, "decisions": decisions})
}

/// The rules a confirmed or live rule says it replaces that are still live,
/// and whether it is in effect itself. A confirm never retires them.
fn still_replaced(v: &View, schema: &dyn Schema, it: &ItemState) -> Option<Value> {
    let live = match text(it, "state") {
        Some("live") => true,
        Some("confirmed") => false,
        _ => return None,
    };
    let ids: Vec<String> = replaced_ids(text(it, "text").unwrap_or(""))
        .iter()
        .filter_map(|id| parse_id(schema, id).ok())
        .filter(|n| *n != it.id)
        .filter_map(|n| live_rules(v).find(|o| o.id == n))
        .map(|o| display(o.id))
        .collect();
    (!ids.is_empty()).then(|| json!({"ids": ids, "in_effect": live}))
}

/// Put what a confirmed or live rule's page offers on it: `retire` and
/// `replaces_live`.
pub(crate) fn add_rule_actions(page: &mut Value, v: &View, schema: &dyn Schema, n: u64) {
    let rule = v.items.get(&n).filter(|it| !it.voided && it.kind == RULE);
    let (Some(it), Some(page)) = (rule, page.as_object_mut()) else {
        return;
    };
    if text(it, "state") == Some("live") {
        page.insert("retire".into(), retiring(v, it));
    }
    if let Some(still) = still_replaced(v, schema, it) {
        page.insert("replaces_live".into(), still);
    }
}

/// The proposal of item `n`, when it is a proposed rule or procedure.
pub(crate) fn of_item(
    v: &View,
    schema: &dyn Schema,
    blobs: Option<&Path>,
    n: u64,
) -> Option<Value> {
    let it = v.items.get(&n).filter(|it| is_proposed(it))?;
    match (it.kind.as_str(), blobs) {
        (RULE, _) => Some(rule(v, schema, it)),
        (PROCEDURE, Some(b)) => Some(procedure(v, schema, b, it)),
        _ => None,
    }
}

/// Home's "Rules waiting for you": each proposed rule in full, and the
/// proposed procedures by name (each is read and confirmed on its page).
/// `None` when nothing waits.
pub(crate) fn waiting(v: &View, schema: &dyn Schema) -> Option<Value> {
    let of = |kind: &'static str| {
        v.items
            .values()
            .filter(move |it| it.kind == kind && is_proposed(it))
    };
    let total = of(RULE).count() + of(PROCEDURE).count();
    let rules: Vec<Value> = of(RULE)
        .take(MAX_WAITING)
        .map(|it| rule(v, schema, it))
        .collect();
    let procedures: Vec<Value> = of(PROCEDURE)
        .take(MAX_WAITING)
        .map(|it| {
            json!({"id": display(it.id), "name": visible(text(it, "name").unwrap_or("")).0,
                "version": it.fields.get("version")})
        })
        .collect();
    (total > 0).then(|| json!({"total": total, "rules": rules, "procedures": procedures}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaced_ids_are_those_of_the_sentence_that_says_replaces() {
        assert_eq!(replaced_ids("Do it so. Replaces RL-86."), ["RL-86"]);
        assert_eq!(
            replaced_ids("This replaces RL-1 and RL-2. See RL-3."),
            ["RL-1", "RL-2"]
        );
        assert!(replaced_ids("Keep RL-4 in mind.").is_empty());
    }

    /// A field added to what `owner show` prints is on the card too.
    #[test]
    fn every_field_owner_show_prints_is_on_the_card() {
        let record: serde_json::Map<String, Value> = RECORD_FIELDS
            .iter()
            .map(|f| ((*f).to_owned(), json!([format!("synthetic {f}"), "two"])))
            .collect();
        let (fields, hidden) = card_fields(|f| record.get(f));
        assert!(!hidden);
        for f in RECORD_FIELDS.iter().filter(|f| **f != "text") {
            let value = format!("synthetic {f}, two");
            assert!(
                fields.contains(&json!({"name": f, "value": value})),
                "{f} is not on the card: {fields:?}"
            );
        }
    }

    #[test]
    fn a_hidden_character_in_any_field_blocks_and_is_written_out() {
        for f in RECORD_FIELDS.iter().filter(|f| **f != "text") {
            for bad in ["F-1\u{e0041}", "\u{feff}F-1"] {
                let value = json!(["F-069", bad]);
                let (fields, hidden) = card_fields(|n| (n == *f).then_some(&value));
                assert!(hidden, "{f}");
                assert!(
                    fields.iter().any(|x| {
                        x["name"] == *f && x["value"].as_str().unwrap().contains("<U+")
                    })
                );
            }
        }
    }
}

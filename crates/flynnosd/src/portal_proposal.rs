//! What Flynn reads before he confirms or rejects a proposed rule or
//! procedure in the Portal (FT-483): the whole text, what it replaces, and the
//! version his passkey check will name. Read only. A text with hidden
//! characters, or a procedure with a file that cannot be shown in full, is
//! sent as `blocked`, the same things `owner show` warns about.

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

/// A proposed rule as it is read before the yes.
fn rule(v: &View, schema: &dyn Schema, it: &ItemState) -> Value {
    let mut hidden = false;
    let mut shown = |f: &str| {
        let (s, any) = visible(text(it, f).unwrap_or(""));
        hidden |= any;
        s
    };
    let (code, said, strength, scope, sources) = (
        shown("code"),
        shown("text"),
        shown("strength"),
        shown("scope"),
        shown("sources"),
    );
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
        "code": code, "text": said, "strength": strength, "scope": scope, "sources": sources,
        "decisions": it.fields.get("decisions"),
        "replaces": replaces,
        "earlier_text": earlier_text(it),
        "rejectable": !confirmed_before,
        "blocked": hidden.then_some("It holds hidden characters, shown as <U+XXXX>. Do not confirm it."),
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
    json!({
        "kind": PROCEDURE, "id": display(it.id), "v": format!("v:{}", it.version),
        "name": visible(name).0, "version": it.fields.get("version"),
        "digest": text(it, "digest"), "files": files, "replaces": replaces,
        "rejectable": !it.fields.contains_key("confirmed_hash"),
        "blocked": blocked,
    })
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
    use super::replaced_ids;

    #[test]
    fn replaced_ids_are_those_of_the_sentence_that_says_replaces() {
        assert_eq!(replaced_ids("Do it so. Replaces RL-86."), ["RL-86"]);
        assert_eq!(
            replaced_ids("This replaces RL-1 and RL-2. See RL-3."),
            ["RL-1", "RL-2"]
        );
        assert!(replaced_ids("Keep RL-4 in mind.").is_empty());
    }
}

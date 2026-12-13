//! Marks (FT-715, F-082): Flynn's highlights, notes and favourites on a page.
//!
//! The page itself is never changed. A mark is a record of its own that says
//! which page (`target`), what kind of mark (`style`), and for text marks the
//! marked words with a few words either side so the place can be found again
//! after the page moves. The web app draws them on top.
//!
//! Only Flynn writes a mark: TRON refuses any other caller (see
//! `flynnos_tron::rules::portal_only_kind_problems`). The checks here are the
//! shape of one mark; the rules that tie fields together run on a create, the
//! shape of each field on every write.

use crate::kinds::MARK_STYLES;
use flynnos_items::schema::FieldMap;
use serde_json::Value;

/// The styles that mark a piece of text, so they need the `quote`.
const TEXT_STYLES: &[&str] = &["yellow", "green", "blue", "bold", "underline", "note"];
/// The styles that carry Flynn's own words, so they need a `note`.
const NOTE_STYLES: &[&str] = &["note", "page_note"];
/// The styles that mark the whole page, so they take no `quote`.
const WHOLE_PAGE_STYLES: &[&str] = &["page_note", "star"];

/// Whether `s` names a GEM page: letters, digits, `.`, `_`, `-`, 1 to 100
/// long, and not `.` or `..` (the rule of the GEM routes).
fn gem_name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && s != "."
        && s != ".."
}

/// Whether `target` names something a mark may be put on. Today only a GEM
/// page, `gem:<kind>/<name>`. A Codex article (`CDX-<n>`) is the next one: add
/// its arm here and nowhere else.
pub fn target_ok(target: &str) -> Result<(), String> {
    if let Some(rest) = target.strip_prefix("gem:") {
        return match rest.split_once('/') {
            Some((kind, name)) if gem_name_ok(kind) && gem_name_ok(name) => Ok(()),
            _ => Err(
                "a GEM page target is gem:<kind>/<name>, letters, digits, . _ - only (for example gem:item-kind/bug)"
                    .into(),
            ),
        };
    }
    Err("a mark target is gem:<kind>/<name> for now (a GEM page)".into())
}

fn text<'a>(fields: &'a FieldMap, key: &str) -> Option<&'a str> {
    fields.get(key).and_then(Value::as_str)
}

/// The problems of one mark, as `(field, message)`, on whatever fields the
/// map holds. Types, lengths and the closed list of styles are the schema's.
pub fn check(fields: &FieldMap) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if let Some(t) = text(fields, "target")
        && let Err(m) = target_ok(t)
    {
        out.push(("target", m));
    }
    // The cross-field rules need the whole record: a create has `target`. An
    // update is checked on the fields it sets alone, so it is held to the
    // shape of each field and not to which fields go together.
    let style = text(fields, "style")
        .filter(|s| MARK_STYLES.contains(s))
        .filter(|_| fields.contains_key("target"));
    let quote = text(fields, "quote");
    let note = text(fields, "note");
    let blank = |s: Option<&str>| s.is_none_or(|s| s.trim().is_empty());
    if let Some(style) = style {
        if TEXT_STYLES.contains(&style) && blank(quote) {
            out.push((
                "quote",
                format!("a {style} mark needs the marked words in quote"),
            ));
        }
        if NOTE_STYLES.contains(&style) && blank(note) {
            out.push(("note", format!("a {style} mark needs its text in note")));
        }
        if WHOLE_PAGE_STYLES.contains(&style) && quote.is_some() {
            out.push((
                "quote",
                format!("a {style} mark is on the whole page and takes no quote"),
            ));
        }
    }
    if quote.is_some_and(|q| q.trim().is_empty()) {
        out.push(("quote", "quote must not be blank".into()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fields(v: Value) -> FieldMap {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn targets_are_gem_pages_only() {
        for ok in ["gem:item-kind/bug", "gem:mcp-tool/apply", "gem:a.b_c/x-1"] {
            assert!(target_ok(ok).is_ok(), "{ok}");
        }
        let long = format!("gem:a/{}", "x".repeat(101));
        for bad in [
            "",
            "gem:",
            "gem:item-kind",
            "gem:item-kind/",
            "gem:/bug",
            "gem:a/b/c",
            "gem:../bug",
            "gem:item-kind/..",
            "gem:item kind/bug",
            "gem:item-kind/b\u{fc}g",
            "CDX-12",
            "https://example.test/x",
            long.as_str(),
        ] {
            assert!(target_ok(bad).is_err(), "{bad}");
        }
        assert!("gem:".len() + 100 + 1 + 100 <= crate::kinds::MARK_TARGET_MAX);
    }

    #[test]
    fn each_style_needs_what_it_needs() {
        let t = "gem:item-kind/bug";
        let ok = |v: Value| check(&fields(v)).is_empty();
        assert!(ok(
            json!({"target": t, "style": "yellow", "quote": "words"})
        ));
        assert!(ok(
            json!({"target": t, "style": "underline", "quote": "w", "before": "a"})
        ));
        assert!(ok(
            json!({"target": t, "style": "note", "quote": "w", "note": "why"})
        ));
        assert!(ok(
            json!({"target": t, "style": "page_note", "note": "about all"})
        ));
        assert!(ok(json!({"target": t, "style": "star"})));
        // a text mark without its words, a note without text
        assert!(!ok(json!({"target": t, "style": "green"})));
        assert!(!ok(json!({"target": t, "style": "bold", "quote": "  "})));
        assert!(!ok(json!({"target": t, "style": "note", "quote": "w"})));
        assert!(!ok(
            json!({"target": t, "style": "note", "quote": "w", "note": " "})
        ));
        assert!(!ok(json!({"target": t, "style": "page_note"})));
        // a whole-page mark takes no quote
        assert!(!ok(json!({"target": t, "style": "star", "quote": "w"})));
        assert!(!ok(
            json!({"target": t, "style": "page_note", "note": "n", "quote": "w"})
        ));
        // a bad target
        assert!(!ok(json!({"target": "CDX-1", "style": "star"})));
    }
}

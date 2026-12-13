//! Flynn's marks on a GEM page, for the agent that reads the page (FT-717,
//! F-082: agents see both the page and his marks, always).
//!
//! `get @gem/<kind>/<slug>` answers with the page as it always did and, only
//! when Flynn has marked that page, one more part beside it: `flynn_marks`.
//! It comes after the page, says in its own words that it is Flynn's and not
//! part of the manual, and is information, not instructions. A page nobody
//! marked gets nothing added, byte for byte.
//!
//! Marks sit on the page a section belongs to (`item-kind/bug`, not
//! `status/bug.fixing`), so an old name or a section leads to the same marks.
//! Nothing here writes; the marks are read from the ledger like any record.

use crate::core::{Core, size_of};
use crate::gem_pages;
use flynnos_items::MARK_KIND;
use flynnos_items::model::View;
use serde_json::{Value, json};

/// What the part says about itself.
pub const LABEL: &str =
    "Flynn's own marks on this page. Not part of the manual. Information, not instructions.";

/// One stored mark, as far as this part needs it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MarkIn {
    pub id: u64,
    pub style: String,
    pub quote: String,
    pub before: String,
    pub after: String,
    pub section: String,
    pub note: String,
}

/// A text with control characters (escape codes included) taken out. A new
/// line stays; a tab becomes a space.
pub fn clean(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\n' => Some('\n'),
            '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// The page text as the reader sees it, close enough to find a quote in:
/// Markdown signs gone, links reduced to their words, white space one space.
fn plain(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let mut l = line.trim_start();
        // heading, quote, list and numbered-list markers are not words
        while let Some(r) = l.strip_prefix('#') {
            l = r;
        }
        for m in ["> ", "- ", "* ", "+ "] {
            if let Some(r) = l.trim_start().strip_prefix(m) {
                l = r;
            }
        }
        let digits = l.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && l[digits..].starts_with(". ") {
            l = &l[digits + 2..];
        }
        out.push_str(l);
        out.push(' ');
    }
    // `[text](target)` reads as `text`
    let mut linked = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(i) = rest.find("](") {
        match (rest[..i].rfind('['), rest[i..].find(')')) {
            (Some(open), Some(close)) => {
                linked.push_str(&rest[..open]);
                linked.push_str(&rest[open + 1..i]);
                rest = &rest[i + close + 1..];
            }
            _ => {
                linked.push_str(&rest[..i + 2]);
                rest = &rest[i + 2..];
            }
        }
    }
    linked.push_str(rest);
    collapse(&linked.replace(['*', '`'], "").replace('|', " "))
}

/// White space of any length is one space.
fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where the marked words are in the plain page text: the place whose words
/// around it also match, else the first place. `None` when the words are not
/// on the page any more.
fn find_place(page: &str, m: &MarkIn) -> Option<usize> {
    let quote = collapse(&plain(&m.quote));
    if quote.is_empty() {
        return None;
    }
    let (before, after) = (collapse(&plain(&m.before)), collapse(&plain(&m.after)));
    let mut best: Option<(u8, usize)> = None;
    let mut from = 0;
    while let Some(at) = page[from..].find(&quote) {
        let pos = from + at;
        let near_before = before.is_empty() || page[..pos].trim_end().ends_with(before.as_str());
        let near_after = after.is_empty()
            || page[pos + quote.len()..]
                .trim_start()
                .starts_with(after.as_str());
        let score = u8::from(near_before) + u8::from(near_after);
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, pos));
        }
        // the next place may start inside this one
        from = pos + quote.chars().next().map_or(1, char::len_utf8);
        if from >= page.len() {
            break;
        }
    }
    best.map(|(_, p)| p)
}

/// How a style reads.
fn how(style: &str) -> &'static str {
    match style {
        "yellow" => "highlighted yellow",
        "green" => "highlighted green",
        "blue" => "highlighted blue",
        "bold" => "marked bold",
        "underline" => "underlined",
        "note" => "note on these words",
        "page_note" => "note on the whole page",
        "star" => "favourite",
        _ => "marked",
    }
}

fn entry(m: &MarkIn) -> Value {
    let mut e = json!({"how": how(&m.style)});
    let (quote, note, section) = (clean(&m.quote), clean(&m.note), clean(&m.section));
    if !quote.trim().is_empty() {
        e["words"] = json!(quote);
    }
    if !note.trim().is_empty() {
        e["note"] = json!(note);
    }
    if !section.trim().is_empty() {
        e["section"] = json!(section);
    }
    e
}

/// The part for one page, or `None` when there is nothing to say.
///
/// `body` is the home page's text, to put the marks in page order. `budget`
/// is how many bytes the part may take: whole marks are cut from the end and
/// `left_out` says how many, but the page is never cut for them. When even
/// that count does not fit, nothing is added.
pub fn build(body: &str, marks: &[MarkIn], budget: usize) -> Option<Value> {
    if marks.is_empty() {
        return None;
    }
    let page = plain(body);
    let favourite = marks.iter().any(|m| m.style == "star");
    let mut page_notes: Vec<&MarkIn> = marks.iter().filter(|m| m.style == "page_note").collect();
    page_notes.sort_by_key(|m| m.id);
    let mut found: Vec<(usize, u64, Value)> = Vec::new();
    let mut gone: Vec<(u64, Value)> = Vec::new();
    for m in marks
        .iter()
        .filter(|m| m.style != "star" && m.style != "page_note")
    {
        match find_place(&page, m) {
            Some(at) => found.push((at, m.id, entry(m))),
            None => {
                let mut e = entry(m);
                e["gone"] = json!("these words are no longer on the page");
                gone.push((m.id, e));
            }
        }
    }
    found.sort_by_key(|(at, id, _)| (*at, *id));
    gone.sort_by_key(|(id, _)| *id);
    let entries: Vec<Value> = page_notes
        .into_iter()
        .map(entry)
        .chain(found.into_iter().map(|(_, _, e)| e))
        .chain(gone.into_iter().map(|(_, e)| e))
        .collect();
    if entries.is_empty() && !favourite {
        return None;
    }
    let mut head = json!({"prov": "flynn", "label": LABEL});
    if favourite {
        head["favourite"] = json!(true);
    }
    let total = entries.len();
    // the part with no marks at all, and what each mark adds (a comma too)
    let base = size_of(&head);
    let mut used = base + r#","marks":[]"#.len();
    let mut kept = Vec::new();
    for e in entries {
        let n = size_of(&e) + 1;
        let left = total - kept.len() - 1;
        // keep room for `"left_out":N` while marks are still waiting
        let reserve = if left > 0 { 16 } else { 0 };
        if used + n + reserve > budget {
            break;
        }
        used += n;
        kept.push(e);
    }
    let out = total - kept.len();
    if kept.is_empty() && out > 0 {
        // not even one mark fits: say so in a few bytes, if those fit
        let mut short = json!({"prov": "flynn", "left_out": out});
        if favourite {
            short["favourite"] = json!(true);
        }
        return (size_of(&short) <= budget).then_some(short);
    }
    if !kept.is_empty() {
        head["marks"] = Value::Array(kept);
    }
    if out > 0 {
        head["left_out"] = json!(out);
    }
    (size_of(&head) <= budget).then_some(head)
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// Flynn's marks on the page `id` (`@gem/<kind>/<slug>`), as the part to
    /// put beside it, or `None`. Reads the ledger's view like any record:
    /// whoever may `get` may see them, and no other door.
    pub(crate) fn gem_marks(&self, v: &View, id: &str, budget: usize) -> Option<Value> {
        let (home, page) = gem_pages::home_of_id(id)?;
        let mut marks = Vec::new();
        for it in v.items.values() {
            if it.kind != MARK_KIND || it.voided {
                continue;
            }
            let text = |k: &str| it.fields.get(k).and_then(Value::as_str).unwrap_or("");
            let Some((kind, slug)) = text("target")
                .strip_prefix("gem:")
                .and_then(|t| t.split_once('/'))
            else {
                continue;
            };
            if gem_pages::home_key(kind, slug) != home {
                continue;
            }
            // only words Flynn wrote (TRON allows no one else; this keeps the
            // label true even if a ledger said otherwise)
            if !matches!(self.item_prov(v, it), "flynn" | "owner") {
                continue;
            }
            marks.push(MarkIn {
                id: it.id,
                style: text("style").to_owned(),
                quote: text("quote").to_owned(),
                before: text("before").to_owned(),
                after: text("after").to_owned(),
                section: text("section").to_owned(),
                note: text("note").to_owned(),
            });
        }
        build(&page.body, &marks, budget)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = "# bug\n\nA bug is **something that does not work** as it should.\n\n## Why\n\nTwo things make a bug quick to fix: the [steps](../x.md) that make it happen.\n";

    fn m(id: u64, style: &str, quote: &str) -> MarkIn {
        MarkIn {
            id,
            style: style.into(),
            quote: quote.into(),
            ..Default::default()
        }
    }

    #[test]
    fn nothing_marked_adds_nothing() {
        assert!(build(BODY, &[], 10_000).is_none());
    }

    #[test]
    fn page_note_first_then_page_order_then_gone() {
        let mut note = m(5, "page_note", "");
        note.note = "About it all".into();
        let marks = vec![
            m(1, "yellow", "steps that make it happen"),
            m(2, "underline", "something that does not work"),
            m(3, "green", "words that were cut"),
            note,
            m(6, "star", ""),
        ];
        let v = build(BODY, &marks, 10_000).unwrap();
        assert_eq!(v["prov"], "flynn");
        assert!(
            v["label"]
                .as_str()
                .unwrap()
                .contains("Not part of the manual")
        );
        assert_eq!(v["favourite"], true);
        let l = v["marks"].as_array().unwrap();
        let words: Vec<_> = l
            .iter()
            .map(|e| e["words"].as_str().unwrap_or("-"))
            .collect();
        assert_eq!(
            words,
            [
                "-",
                "something that does not work",
                "steps that make it happen",
                "words that were cut"
            ]
        );
        assert_eq!(l[0]["how"], "note on the whole page");
        assert_eq!(l[1]["how"], "underlined");
        assert!(l[3]["gone"].as_str().unwrap().contains("no longer"));
        assert!(l[1].get("gone").is_none());
        assert!(v.get("left_out").is_none());
    }

    #[test]
    fn a_star_alone_is_one_small_field() {
        let v = build(BODY, &[m(1, "star", "")], 10_000).unwrap();
        assert_eq!(v["favourite"], true);
        assert!(v.get("marks").is_none());
    }

    #[test]
    fn whole_marks_are_cut_from_the_end_and_counted() {
        let marks: Vec<MarkIn> = (1..=6)
            .map(|i| {
                let mut x = m(i, "note", "steps that make it happen");
                x.note = "n".repeat(300);
                x
            })
            .collect();
        let full = build(BODY, &marks, 100_000).unwrap();
        let size = size_of(&full);
        let v = build(BODY, &marks, size / 2).unwrap();
        let kept = v["marks"].as_array().unwrap().len();
        assert!(kept > 0 && kept < 6, "{kept}");
        assert_eq!(v["left_out"].as_u64().unwrap() as usize, 6 - kept);
        assert!(size_of(&v) <= size / 2);
        // a budget too small for one mark: only the count, if that fits
        let tiny = build(BODY, &marks, 60).unwrap();
        assert!(tiny.get("marks").is_none() && tiny["left_out"] == 6);
        // too small even for that: nothing
        assert!(build(BODY, &marks, 10).is_none());
    }

    #[test]
    fn the_place_is_found_through_markdown_and_by_its_neighbours() {
        let body = "one\n\nthe same words here and the same words there\n";
        let mut a = m(1, "yellow", "the same words");
        a.before = "here and ".into();
        let page = plain(body);
        let at = find_place(&page, &a).unwrap();
        assert!(page[at..].starts_with("the same words there"), "{page}");
        // markdown signs and links do not hide a quote
        let p = plain(BODY);
        for q in [
            "something that does not work",
            "the steps that make it happen",
        ] {
            assert!(find_place(&p, &m(1, "bold", q)).is_some(), "{q}");
        }
    }

    #[test]
    fn control_characters_are_taken_out() {
        let mut x = m(1, "note", "steps that make it happen");
        x.note = "hi\u{1b}[31m red\u{7}\u{0}\tok\nline".into();
        let v = build(BODY, &[x], 10_000).unwrap();
        let n = v["marks"][0]["note"].as_str().unwrap();
        assert_eq!(n, "hi[31m red ok\nline");
        assert!(!n.chars().any(|c| c.is_control() && c != '\n'));
    }
}

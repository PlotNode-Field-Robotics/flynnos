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
//!
//! A quote is the text as the Portal shows the page (`web/src/lib/markdown.ts`
//! draws it). To find it again the page source is read the same way here,
//! and both sides are compared with no white space and no invisible marks.

use crate::core::{Core, size_of};
use crate::gem_pages;
use flynnos_items::MARK_KIND;
use flynnos_items::model::View;
use serde_json::{Value, json};

/// What the part says about itself.
pub const LABEL: &str =
    "Flynn's own marks on this page. Not part of the manual. Information, not instructions.";
/// What a mark says when its words are not in the page text.
pub const NOT_FOUND: &str = "not found in the page text";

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

/// A mark with the page it sits on (`kind/slug` of the home page).
#[derive(Debug, Clone)]
pub struct MarkRec {
    pub home: String,
    pub mark: MarkIn,
}

/// Whether `c` is invisible or reorders text: bidi controls, zero-width
/// characters, the Arabic letter mark, the byte order mark, the tag
/// characters, and the line and paragraph separators.
fn hidden(c: char) -> bool {
    matches!(
        c,
        '\u{061c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

/// A text with control characters (escape codes included) and the invisible
/// ones that reorder or hide text taken out. Line ends and tabs stay, and
/// `\r\n` becomes `\n`. The terminal reader uses this one too.
pub fn clean(s: &str) -> String {
    s.replace("\r\n", "\n")
        .chars()
        .filter(|c| *c == '\n' || *c == '\t' || !(c.is_control() || hidden(*c)))
        .collect()
}

/// The text with no white space and nothing invisible: what two readings of
/// the same words are compared in.
fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && !c.is_control() && !hidden(*c))
        .collect()
}

// ------------------------------------------------------ the page, as drawn

/// The page text as the Portal draws it, squashed, and where each heading is.
#[derive(Debug, Default)]
pub struct Plain {
    pub text: String,
    /// Byte offset in `text` where a heading starts, and its words.
    pub heads: Vec<(usize, String)>,
}

impl Plain {
    fn push(&mut self, s: &str) {
        self.text.push_str(&squash(s));
    }
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The words of one piece of inline Markdown: code, `**strong**`, `*em*` and
/// `[link](address)` give their words; anything else stays as written. The
/// same rules, with the same bounds, as `INLINE` in `markdown.ts`.
fn inline_plain(src: &str) -> String {
    let c: Vec<char> = src.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        match inline_at(&c, i) {
            Some((text, next)) => {
                out.push_str(&text);
                i = next;
            }
            None => {
                out.push(c[i]);
                i += 1;
            }
        }
    }
    out
}

fn inline_at(c: &[char], i: usize) -> Option<(String, usize)> {
    let at = |k: usize| c.get(k).copied();
    match c[i] {
        '`' => {
            let mut j = i + 1;
            while j < c.len() && c[j] != '`' && j - (i + 1) < 300 {
                j += 1;
            }
            (j > i + 1 && at(j) == Some('`')).then(|| (c[i + 1..j].iter().collect(), j + 1))
        }
        '*' if at(i + 1) == Some('*') => {
            let mut j = i + 2;
            while j < c.len() && c[j] != '*' && j - (i + 2) < 300 {
                j += 1;
            }
            (j > i + 2 && at(j) == Some('*') && at(j + 1) == Some('*'))
                .then(|| (c[i + 2..j].iter().collect(), j + 2))
        }
        '*' => {
            if i > 0 && (is_word(c[i - 1]) || c[i - 1] == '*') {
                return None;
            }
            let first = at(i + 1)?;
            if first.is_whitespace() || first == '*' {
                return None;
            }
            let mut j = i + 2;
            while j < c.len() && c[j] != '*' && j - (i + 2) < 299 {
                j += 1;
            }
            if at(j) != Some('*') || at(j + 1).is_some_and(|n| is_word(n) || n == '*') {
                return None;
            }
            Some((c[i + 1..j].iter().collect(), j + 1))
        }
        '[' => {
            let mut j = i + 1;
            while j < c.len() && c[j] != '[' && c[j] != ']' && j - (i + 1) < 300 {
                j += 1;
            }
            if j == i + 1 || at(j) != Some(']') || at(j + 1) != Some('(') {
                return None;
            }
            let mut k = j + 2;
            while k < c.len() && c[k] != ')' && !c[k].is_whitespace() && k - (j + 2) < 500 {
                k += 1;
            }
            (k > j + 2 && at(k) == Some(')')).then(|| (c[i + 1..j].iter().collect(), k + 1))
        }
        _ => None,
    }
}

/// The cells of one table line: split at each `|` with no backslash before it.
fn cells(line: &str) -> Vec<String> {
    let s = line.trim();
    let s = s.strip_prefix('|').unwrap_or(s);
    let c: Vec<char> = s.chars().collect();
    let (mut out, mut cell) = (Vec::new(), String::new());
    let mut i = 0;
    while i < c.len() {
        if c[i] == '\\' && c.get(i + 1) == Some(&'|') {
            cell.push('|');
            i += 1;
        } else if c[i] == '|' {
            out.push(cell.trim().to_owned());
            cell.clear();
        } else {
            cell.push(c[i]);
        }
        i += 1;
    }
    if !cell.trim().is_empty() {
        out.push(cell.trim().to_owned());
    }
    out
}

/// The words of a table cell: `<br>` is a break, and each part is inline text.
fn cell_text(cell: &str) -> String {
    let low = cell.to_ascii_lowercase();
    let mut parts = Vec::new();
    let mut from = 0;
    let mut i = 0;
    while i < low.len() {
        let rest = &low[i..];
        let hit = ["<br>", "<br/>", "<br />"]
            .iter()
            .find(|t| rest.starts_with(**t));
        match hit {
            Some(t) => {
                parts.push(&cell[from..i]);
                i += t.len();
                from = i;
            }
            None => i += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    parts.push(&cell[from..]);
    parts
        .iter()
        .map(|p| inline_plain(p.trim()))
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_rule(s: &str) -> bool {
    s.contains('-')
        && s.chars()
            .all(|c| c.is_whitespace() || matches!(c, '|' | ':' | '-'))
}

/// A line that begins another kind of block, so it ends a table.
fn other_block(line: &str) -> bool {
    let l = line.trim_start();
    let hashes = l.chars().take_while(|c| *c == '#').count();
    l.starts_with("```")
        || l.starts_with('>')
        || ((1..=3).contains(&hashes) && l[hashes..].starts_with(char::is_whitespace))
        || list_item(line).is_some()
}

/// The words of a list line (`- x`, `* x`, `+ x`, `1. x`, `1) x`).
fn list_item(line: &str) -> Option<&str> {
    let l = line.trim_start();
    let rest = if let Some(r) = l.strip_prefix(['-', '*', '+']) {
        r
    } else {
        let d = l.bytes().take_while(u8::is_ascii_digit).count();
        let r = l[d..].strip_prefix(['.', ')'])?;
        if d == 0 {
            return None;
        }
        r
    };
    rest.starts_with(char::is_whitespace)
        .then(|| rest.trim_start())
}

/// The page text as `markdown.ts` draws it: blocks one after another.
pub fn render(src: &str) -> Plain {
    let src = src.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = src.split('\n').collect();
    let mut out = Plain::default();
    let (mut para, mut quote): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    let flush = |out: &mut Plain, para: &mut Vec<String>, quote: &mut Vec<String>| {
        if !para.is_empty() {
            out.push(&inline_plain(&para.join(" ")));
        }
        if !quote.is_empty() {
            out.push(&inline_plain(&quote.join(" ")));
        }
        para.clear();
        quote.clear();
    };
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.trim_start().starts_with("```") {
            flush(&mut out, &mut para, &mut quote);
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with("```") {
                out.push(lines[i]);
                i += 1;
            }
            i += 1;
            continue;
        }
        if line.trim().is_empty() {
            flush(&mut out, &mut para, &mut quote);
            i += 1;
            continue;
        }
        let hashes = line.chars().take_while(|c| *c == '#').count();
        if (1..=3).contains(&hashes)
            && line[hashes..].starts_with(char::is_whitespace)
            && !line[hashes..].trim().is_empty()
        {
            flush(&mut out, &mut para, &mut quote);
            let title = inline_plain(line[hashes..].trim());
            out.heads.push((out.text.len(), title.clone()));
            out.push(&title);
            i += 1;
            continue;
        }
        if let Some(item) = list_item(line) {
            flush(&mut out, &mut para, &mut quote);
            out.push(&inline_plain(item));
            i += 1;
            continue;
        }
        let l = line.trim_start();
        if let Some(q) = l.strip_prefix('>') {
            if !para.is_empty() {
                flush(&mut out, &mut para, &mut quote);
            }
            quote.push(q.strip_prefix(char::is_whitespace).unwrap_or(q).to_owned());
            i += 1;
            continue;
        }
        let next = lines.get(i + 1).copied().unwrap_or("");
        if line.contains('|') && next.contains('|') && is_rule(next) {
            let marks = cells(next);
            let names = cells(line);
            let rule_ok = marks.len() <= 50
                && marks.iter().all(|m| {
                    let t = m.trim_matches(':');
                    !t.is_empty() && t.chars().all(|c| c == '-') && m.matches(':').count() <= 2
                });
            if rule_ok && names.len() == marks.len() {
                flush(&mut out, &mut para, &mut quote);
                let cols = marks.len();
                for n in &names {
                    out.push(&cell_text(n));
                }
                i += 2;
                while i < lines.len() && lines[i].contains('|') && !other_block(lines[i]) {
                    let got = cells(lines[i]);
                    for c in 0..cols {
                        out.push(&cell_text(got.get(c).map_or("", String::as_str)));
                    }
                    i += 1;
                }
                continue;
            }
        }
        if !quote.is_empty() {
            flush(&mut out, &mut para, &mut quote);
        }
        para.push(line.trim().to_owned());
        i += 1;
    }
    flush(&mut out, &mut para, &mut quote);
    out
}

/// Where the marked words are in the page text: the place whose words around
/// it also match, else the first place. `None` when they are not in it.
fn find_place(page: &Plain, m: &MarkIn) -> Option<usize> {
    let quote = squash(&m.quote);
    if quote.is_empty() {
        return None;
    }
    let (before, after) = (squash(&m.before), squash(&m.after));
    let text = page.text.as_str();
    let mut best: Option<(u8, usize)> = None;
    let mut from = 0;
    while let Some(at) = text[from..].find(&quote) {
        let pos = from + at;
        let score = u8::from(text[..pos].ends_with(&before))
            + u8::from(text[pos + quote.len()..].starts_with(&after));
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, pos));
        }
        from = pos + quote.chars().next().map_or(1, char::len_utf8);
        if from >= text.len() {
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

fn entry(m: &MarkIn, derived_section: Option<&str>) -> Value {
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
    } else if let Some(s) = derived_section {
        e["section"] = json!(clean(s));
    }
    e
}

/// The part for one page, or `None` when there is nothing to say.
///
/// `body` is the home page's text, to put the marks in page order.
/// `with_section` (a section was asked for) adds the heading each mark sits
/// under when the mark does not carry one. `budget` is how many bytes the
/// part may take: a mark that does not fit is left out (the later, smaller
/// ones still go in), `left_out` says how many, and the page is never cut for
/// them. When no mark fits, the count alone is given if even that fits.
pub fn build(body: &str, marks: &[MarkIn], budget: usize, with_section: bool) -> Option<Value> {
    if marks.is_empty() {
        return None;
    }
    let page = render(body);
    let favourite = marks.iter().any(|m| m.style == "star");
    let mut page_notes: Vec<&MarkIn> = marks.iter().filter(|m| m.style == "page_note").collect();
    page_notes.sort_by_key(|m| m.id);
    let mut found: Vec<(usize, u64, Value)> = Vec::new();
    let mut lost: Vec<(u64, Value)> = Vec::new();
    for m in marks
        .iter()
        .filter(|m| m.style != "star" && m.style != "page_note")
    {
        match find_place(&page, m) {
            Some(at) => {
                let head = with_section
                    .then(|| page.heads.iter().rev().find(|(o, _)| *o <= at))
                    .flatten()
                    .map(|(_, t)| t.as_str());
                found.push((at, m.id, entry(m, head)));
            }
            None => {
                let mut e = entry(m, None);
                e["place"] = json!(NOT_FOUND);
                lost.push((m.id, e));
            }
        }
    }
    found.sort_by_key(|(at, id, _)| (*at, *id));
    lost.sort_by_key(|(id, _)| *id);
    let entries: Vec<Value> = page_notes
        .into_iter()
        .map(|m| entry(m, None))
        .chain(found.into_iter().map(|(_, _, e)| e))
        .chain(lost.into_iter().map(|(_, e)| e))
        .collect();
    if entries.is_empty() && !favourite {
        return None;
    }
    let mut head = json!({"prov": "flynn", "label": LABEL});
    if favourite {
        head["favourite"] = json!(true);
    }
    let total = entries.len();
    let mut used = size_of(&head) + r#","marks":[]"#.len();
    let mut kept = Vec::new();
    for (i, e) in entries.into_iter().enumerate() {
        let n = size_of(&e) + 1;
        // room for `,"left_out":N` unless every mark so far and after is in
        let more = i + 1 < total || kept.len() < i;
        if used + n + if more { 16 } else { 0 } > budget {
            continue;
        }
        used += n;
        kept.push(e);
    }
    let out = total - kept.len();
    if !kept.is_empty() {
        head["marks"] = Value::Array(kept);
    }
    if out > 0 {
        head["left_out"] = json!(out);
    }
    if size_of(&head) <= budget {
        return Some(head);
    }
    // nothing fits with the label: the count, then the count alone
    let mut short = json!({"prov": "flynn"});
    let mut tiny = json!({});
    if favourite {
        short["favourite"] = json!(true);
        tiny["favourite"] = json!(true);
    }
    if out > 0 {
        short["left_out"] = json!(out);
        tiny["left_out"] = json!(out);
    }
    [short, tiny].into_iter().find(|v| size_of(v) <= budget)
}

/// Every live mark of Flynn's, with the page it sits on. One scan of the
/// ledger, for a whole call.
pub fn scan<S: disc::Store>(core: &Core<S>, v: &View) -> Vec<MarkRec>
where
    S::Error: std::fmt::Debug,
{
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
        // only words Flynn wrote, in every change the mark ever had (TRON
        // allows no one else; this keeps the label true even if a ledger
        // said otherwise)
        if it.history.is_empty()
            || !it
                .history
                .iter()
                .all(|h| matches!(core.entry_prov(v, h), "flynn" | "owner"))
        {
            continue;
        }
        marks.push(MarkRec {
            home: gem_pages::home_key(kind, slug),
            mark: MarkIn {
                id: it.id,
                style: text("style").to_owned(),
                quote: text("quote").to_owned(),
                before: text("before").to_owned(),
                after: text("after").to_owned(),
                section: text("section").to_owned(),
                note: text("note").to_owned(),
            },
        });
    }
    marks
}

/// The pages Flynn starred, as `kind/slug` of a page that exists, sorted.
/// `get {"ids":["@gem"],"fields":["favourites"]}` answers with this.
pub fn favourites(all: &[MarkRec]) -> Vec<String> {
    let mut v: Vec<String> = all
        .iter()
        .filter(|r| r.mark.style == "star")
        .filter(|r| {
            gem_pages::home_of_id(&format!("{}{}", gem_pages::PAGE_PREFIX, r.home)).is_some()
        })
        .map(|r| r.home.clone())
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Flynn's marks on the page `id` (`@gem/<kind>/<slug>`), from a [`scan`].
pub fn marks_on(all: &[MarkRec], id: &str, budget: usize) -> Option<Value> {
    let (home, page) = gem_pages::home_of_id(id)?;
    let mine: Vec<MarkIn> = all
        .iter()
        .filter(|r| r.home == home)
        .map(|r| r.mark.clone())
        .collect();
    let asked = id.strip_prefix(gem_pages::PAGE_PREFIX)?;
    build(&page.body, &mine, budget, asked != home)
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

    fn b(marks: &[MarkIn], budget: usize) -> Option<Value> {
        build(BODY, marks, budget, false)
    }

    #[test]
    fn nothing_marked_adds_nothing() {
        assert!(b(&[], 10_000).is_none());
    }

    #[test]
    fn page_note_first_then_page_order_then_not_found() {
        let mut note = m(5, "page_note", "");
        note.note = "About it all".into();
        let marks = vec![
            m(1, "yellow", "steps that make it happen"),
            m(2, "underline", "something that does not work"),
            m(3, "green", "words that were cut"),
            note,
            m(6, "star", ""),
        ];
        let v = b(&marks, 10_000).unwrap();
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
        assert_eq!(l[3]["place"], NOT_FOUND);
        assert!(l[1].get("place").is_none() && l[2].get("place").is_none());
        assert!(v.get("left_out").is_none());
    }

    #[test]
    fn a_star_alone_is_one_small_field() {
        let v = b(&[m(1, "star", "")], 10_000).unwrap();
        assert_eq!(v["favourite"], true);
        assert!(v.get("marks").is_none());
    }

    #[test]
    fn a_huge_note_is_skipped_and_the_small_marks_after_it_still_go_in() {
        let mut big = m(1, "note", "steps that make it happen");
        big.note = "n".repeat(3000);
        let small = m(2, "yellow", "something that does not work");
        let v = b(&[big, small], 700).unwrap();
        let l = v["marks"].as_array().unwrap();
        assert_eq!(l.len(), 1, "{v}");
        assert_eq!(l[0]["words"], "something that does not work");
        assert_eq!(v["left_out"], 1);
        assert!(size_of(&v) <= 700);
    }

    #[test]
    fn whole_marks_are_cut_and_the_count_stays_true() {
        let marks: Vec<MarkIn> = (1..=6)
            .map(|i| {
                let mut x = m(i, "note", "steps that make it happen");
                x.note = "n".repeat(300);
                x
            })
            .collect();
        let full = b(&marks, 100_000).unwrap();
        let size = size_of(&full);
        let v = b(&marks, size / 2).unwrap();
        let kept = v["marks"].as_array().unwrap().len();
        assert!(kept > 0 && kept < 6, "{kept}");
        assert_eq!(v["left_out"].as_u64().unwrap() as usize, 6 - kept);
        assert!(size_of(&v) <= size / 2);
        // no mark fits: the count with prov, then the count alone, then nothing
        let tiny = b(&marks, 60).unwrap();
        assert!(
            tiny.get("marks").is_none() && tiny["left_out"] == 6,
            "{tiny}"
        );
        let least = b(&marks, 14).unwrap();
        assert_eq!(least, json!({"left_out": 6}));
        assert!(b(&marks, 5).is_none());
    }

    #[test]
    fn quotes_are_found_through_the_way_the_portal_draws_the_page() {
        let body = "# t\n\nUse `waiting_on` and **bold words** or *em words* now, see [the page](/help?p=a/b) here.\n\n| name | what |\n|---|---|\n| `x_y` | it **does** things |\n| b | two |\n\n- first item\n- second item\n\n```\ncode  line\n  more\n```\n";
        let page = render(body);
        for q in [
            "Use waiting_on and",
            "bold words or em words now, see the page here",
            "name what x_y it does things b two",
            "does things",
            "first item second item",
            "code line more",
            "waiting_on",
        ] {
            assert!(find_place(&page, &m(1, "yellow", q)).is_some(), "{q}");
        }
        assert!(find_place(&page, &m(1, "yellow", "waiting on")).is_none());
        // neighbours choose between two places
        let two = render("the same words here and the same words there");
        let mut a = m(1, "yellow", "the same words");
        a.after = " there".into();
        let at = find_place(&two, &a).unwrap();
        assert!(two.text[at..].starts_with("thesamewordsthere"));
    }

    #[test]
    fn a_section_asked_for_says_which_section_each_mark_is_in() {
        let marks = vec![m(1, "yellow", "steps that make it happen")];
        let v = build(BODY, &marks, 10_000, true).unwrap();
        assert_eq!(v["marks"][0]["section"], "Why");
        let v = build(BODY, &marks, 10_000, false).unwrap();
        assert!(v["marks"][0].get("section").is_none());
        // a section Flynn's mark carries is kept
        let mut own = m(1, "yellow", "steps that make it happen");
        own.section = "His own".into();
        let v = build(BODY, &[own], 10_000, true).unwrap();
        assert_eq!(v["marks"][0]["section"], "His own");
    }

    #[test]
    fn control_and_invisible_characters_are_taken_out() {
        let mut x = m(1, "note", "steps that make it happen");
        x.note = "hi\u{1b}[31m red\u{7}\u{0}\tok\nline\u{202e}x\u{200b}y\u{2028}z\u{2029}\u{feff}\u{61c}\u{e0041}\u{e007f}"
            .into();
        let v = b(&[x], 10_000).unwrap();
        let n = v["marks"][0]["note"].as_str().unwrap();
        assert_eq!(n, "hi[31m red\tok\nlinexyz");
        assert_eq!(clean("a\r\nb\u{0}"), "a\nb");
    }

    /// The words of one source line as the Portal shows them, worked out the
    /// plain way (signs taken out), for lines where that is unambiguous.
    fn drawn(line: &str) -> Option<String> {
        // a doubled backtick is no code span for the Portal
        if line.contains("``") {
            return None;
        }
        let mut l = line.trim().to_owned();
        if l.starts_with('#') || l.starts_with("```") || l.starts_with('>') {
            return None;
        }
        if let Some(r) = list_item(&l) {
            l = r.to_owned();
        }
        if l.contains('\\') || l.contains("<br") || l.contains("](") && l.contains("http") {
            return None;
        }
        // the Portal shows the words of bold text and of a link as they are,
        // so markup inside them stays visible: not for this plain reading
        if l.split("**")
            .skip(1)
            .step_by(2)
            .any(|t| t.contains(['`', '[', '*']))
        {
            return None;
        }
        // links to their words
        let mut out = String::new();
        let mut rest = l.as_str();
        while let Some(i) = rest.find("](") {
            let (Some(open), Some(close)) = (rest[..i].rfind('['), rest[i..].find(')')) else {
                return None;
            };
            out.push_str(&rest[..open]);
            if rest[open + 1..i].contains(['`', '*']) {
                return None;
            }
            out.push_str(&rest[open + 1..i]);
            rest = &rest[i + close + 1..];
        }
        out.push_str(rest);
        let out = out.replace("**", "").replace('`', "");
        // a single * left is a bullet or an ambiguous em: not for this test
        if out.contains('*') {
            return None;
        }
        let out = out.trim();
        let out = if out.starts_with('|') {
            out.trim_matches('|').replace('|', " ")
        } else if out.contains('|') {
            return None;
        } else {
            out.to_owned()
        };
        (out.split_whitespace().count() >= 3).then_some(out)
    }

    #[test]
    fn every_embedded_page_finds_quotes_taken_across_its_markup() {
        let mut tested = 0;
        let mut misses: Vec<String> = Vec::new();
        let mut kinds = [0usize; 4];
        for p in gem_pages::all().iter().filter(|p| p.part_of.is_none()) {
            let page = render(&p.body);
            let mut fenced = false;
            for line in p.body.lines() {
                if line.trim_start().starts_with("```") {
                    fenced = !fenced;
                    continue;
                }
                if fenced || line.trim().starts_with('|') && is_rule(line) {
                    continue;
                }
                let Some(q) = drawn(line) else { continue };
                let mark = m(1, "yellow", &q);
                if find_place(&page, &mark).is_none() {
                    misses.push(format!("{}/{}: {line:?}", p.kind, p.slug));
                }
                tested += 1;
                kinds[0] += usize::from(line.contains('`'));
                kinds[1] += usize::from(line.contains("**"));
                kinds[2] += usize::from(line.contains("]("));
                kinds[3] += usize::from(line.trim().starts_with('|'));
            }
        }
        misses.truncate(25);
        assert!(misses.is_empty(), "not found:\n{}", misses.join("\n"));
        assert!(tested > 500, "{tested}");
        assert!(kinds.iter().all(|n| *n > 10), "{kinds:?}");
    }
}

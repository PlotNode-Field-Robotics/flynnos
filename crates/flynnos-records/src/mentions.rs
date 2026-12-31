//! The ids a status update's text names (FT-2023), so that saving one links
//! it to them. The text is only read, never changed.

use std::collections::BTreeSet;

/// The id prefixes a mention links to: tickets, Codex articles, status
/// updates, open loops and decisions.
const PREFIXES: [&str; 5] = ["FT", "CDX", "SU", "OL", "F"];

/// Comments and receipts. Only [`notes`] reads them: no link ends there.
const NOTES: [&str; 2] = ["cm", "rc"];

/// The words that make the status update named after them the one before.
const FOLLOWS: &str = "follows ";

/// `text` with everything an id is never read from blanked out, byte for
/// byte: fenced and indented code blocks, inline code and addresses. Read as
/// Markdown, near enough: a block is what inline code cannot run out of.
fn prose(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    // the open fence: its character and how many
    let mut fence: Option<(char, usize)> = None;
    // the lines of the block being read, inline code not yet taken out
    let mut block = String::new();
    // the column the current list item's text starts at, 0 outside a list
    let mut list = 0;
    // may an indented line start a code block: at the start, after a blank
    // line, after a heading or inside one
    let mut may_indent = true;
    for line in text.split_inclusive('\n') {
        let start = line.trim_start();
        let indent = indent_of(line);
        if let Some((mark, n)) = fence {
            // closed only by as many or more of the same, and nothing after
            let run = start.len() - start.trim_start_matches(mark).len();
            if run >= n && start[run..].trim().is_empty() {
                fence = None;
                may_indent = true;
            }
            blank(line, &mut out);
        } else if start.is_empty() {
            flush(&mut block, &mut out);
            out.push_str(line);
            may_indent = true;
        } else if may_indent && indent >= list + 4 {
            flush(&mut block, &mut out);
            blank(line, &mut out);
        } else if let Some(open) = fence_at(start) {
            flush(&mut block, &mut out);
            fence = Some(open);
            blank(line, &mut out);
        } else {
            let item = list_marker(start);
            let heading = start.starts_with('#');
            if let Some(width) = item {
                flush(&mut block, &mut out);
                list = indent + width;
            } else if heading {
                flush(&mut block, &mut out);
                list = 0;
            } else if may_indent && indent < list {
                list = 0;
            }
            block.push_str(line);
            if heading {
                flush(&mut block, &mut out);
            }
            may_indent = heading;
        }
    }
    flush(&mut block, &mut out);
    out
}

/// The column the line's text starts at; a tab goes to the next fourth.
fn indent_of(line: &str) -> usize {
    line.chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .fold(0, |n, c| if c == '\t' { n + 4 - n % 4 } else { n + 1 })
}

/// The fence `start` opens: three or more backticks or tildes. Backticks
/// with another backtick later on the line are inline code instead.
fn fence_at(start: &str) -> Option<(char, usize)> {
    let mark = start.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let n = start.len() - start.trim_start_matches(mark).len();
    (n >= 3 && !(mark == '`' && start[n..].contains('`'))).then_some((mark, n))
}

/// How wide the list marker `start` begins with is (`- `, `12. `).
fn list_marker(start: &str) -> Option<usize> {
    let digits = start.len() - start.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let marks: &[&str] = if digits == 0 {
        &["- ", "* ", "+ "]
    } else {
        &[". ", ") "]
    };
    marks
        .iter()
        .any(|m| start[digits..].starts_with(m))
        .then_some(digits + 2)
}

fn blank(s: &str, out: &mut String) {
    out.extend(std::iter::repeat_n(' ', s.len()));
}

/// Where the next run of backticks in `s` starts, and how long it is.
fn ticks(s: &str) -> Option<(usize, usize)> {
    let at = s.find('`')?;
    Some((at, s[at..].len() - s[at..].trim_start_matches('`').len()))
}

/// One block: inline code (a run of backticks up to the next run of the same
/// length, lines and all) and addresses blanked.
fn flush(block: &mut String, out: &mut String) {
    let mut rest = block.as_str();
    while let Some((open, n)) = ticks(rest) {
        let mut at = open + n;
        let close = loop {
            match ticks(&rest[at..]) {
                Some((i, m)) if m == n => break Some(at + i + m),
                Some((i, m)) => at += i + m,
                None => break None,
            }
        };
        match close {
            Some(end) => {
                addresses_blanked(&rest[..open], out);
                blank(&rest[open..end], out);
                rest = &rest[end..];
            }
            // never closed: only backticks
            None => {
                addresses_blanked(&rest[..open + n], out);
                rest = &rest[open + n..];
            }
        }
    }
    addresses_blanked(rest, out);
    block.clear();
}

/// `s` with each address blanked: `scheme://...`, `www.…` and a Portal
/// path, `…/i/FT-1`. It ends at a space, a bracket or a quote.
fn addresses_blanked(s: &str, out: &mut String) {
    let ends = |c: char| c.is_whitespace() || "<>()[]\"'".contains(c);
    for word in s.split_inclusive(ends) {
        let body = word.trim_end_matches(ends);
        if body.contains("://") || body.contains("/i/") || body.starts_with("www.") {
            blank(body, out);
            out.push_str(&word[body.len()..]);
        } else {
            out.push_str(word);
        }
    }
}

/// An id written at the start of `s` (`FT-12`, `F-058`), if it ends there
/// and `known` has its prefix: its text.
fn id_at<'a>(s: &'a str, known: &[&str]) -> Option<&'a str> {
    let (prefix, rest) = known
        .iter()
        .find_map(|p| Some((*p, s.strip_prefix(p)?.strip_prefix('-')?)))?;
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let mut after = rest[digits..].chars();
    let next = after.next();
    // a hyphen and more makes it the front of a longer name (a branch)
    if digits == 0
        || next.is_some_and(|c| c.is_alphanumeric() || c == '_')
        || (next == Some('-') && after.next().is_some_and(char::is_alphanumeric))
    {
        return None;
    }
    Some(&s[..prefix.len() + 1 + digits])
}

/// Every id written in `text`, in the order written, repeats and all, each
/// with whether the word "Follows" stands before it. An id inside a longer
/// word (`RL-49`, `claude/FT-1`, `FT-1-fix`) is not one; after a `/` it is
/// one only when another id stands before the slash (`SU-3/OL-4`).
fn scan(text: &str, known: &[&str]) -> Vec<(String, bool)> {
    let text = prose(text);
    let mut out = Vec::new();
    let mut before: Option<char> = None;
    // where the last id ended
    let mut last = None;
    for (i, c) in text.char_indices() {
        let starts = c.is_ascii_alphabetic()
            && !before.is_some_and(|b| b.is_alphanumeric() || b == '-' || b == '_')
            && (before != Some('/') || last.is_some_and(|end| after_id(&text, end, i)));
        before = Some(c);
        if !starts {
            continue;
        }
        if let Some(id) = id_at(&text[i..], known) {
            last = Some(i + id.len());
            let follows = i >= FOLLOWS.len()
                && text
                    .as_bytes()
                    .get(i - FOLLOWS.len()..i)
                    .is_some_and(|w| w.eq_ignore_ascii_case(FOLLOWS.as_bytes()));
            out.push((id.to_owned(), follows && id.starts_with("SU-")));
        }
    }
    out
}

/// Is `text[end..at]` just the slash after an id that ended at `end`, with
/// its `.1` part if it has one (`F-058.1/FT-2`)?
fn after_id(text: &str, end: usize, at: usize) -> bool {
    text[end..at]
        .strip_suffix('/')
        .is_some_and(|s| s.chars().all(|c| c == '.' || c.is_ascii_digit()))
}

/// The links the texts ask for, one per id named: `follows` for the status
/// update after "Follows", `references` for the rest. The followed ones come
/// first, the rest in the order written, so a cap keeps the sequence.
pub fn links<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<(&'static str, String)> {
    let found: Vec<(String, bool)> = texts.into_iter().flat_map(|t| scan(t, &PREFIXES)).collect();
    let followed: BTreeSet<&String> = found.iter().filter(|f| f.1).map(|f| &f.0).collect();
    let mut seen = BTreeSet::new();
    let mut out: Vec<(&'static str, String)> = found
        .iter()
        .filter(|(id, _)| seen.insert(id))
        .map(|(id, _)| {
            let ty = if followed.contains(id) {
                "follows"
            } else {
                "references"
            };
            (ty, id.clone())
        })
        .collect();
    out.sort_by_key(|l| l.0 != "follows");
    out
}

/// Every comment and receipt id written in `text` (`cm-7`, `rc-9`), in the
/// order written, repeats and all. Read by the same rules as [`links`].
pub fn notes(text: &str) -> Vec<String> {
    scan(text, &NOTES).into_iter().map(|f| f.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> Vec<(&'static str, String)> {
        links([text])
    }

    fn r(id: &str) -> (&'static str, String) {
        ("references", id.to_owned())
    }

    #[test]
    fn every_listed_prefix_is_a_mention_once() {
        assert_eq!(
            of("FT-1, (CDX-2) SU-3/OL-4 and F-058.1; FT-1 again"),
            ["FT-1", "CDX-2", "SU-3", "OL-4", "F-058"].map(r)
        );
    }

    #[test]
    fn comment_and_receipt_ids_are_read_apart_from_links() {
        let text = "cm-7, (rc-9) cm-1/cm-2 `cm-3` xcm-4 cm-5b CM-6 FT-1";
        assert_eq!(notes(text), ["cm-7", "rc-9", "cm-1", "cm-2"]);
        assert_eq!(of(text), [r("FT-1")]);
    }

    #[test]
    fn an_id_inside_a_longer_word_is_not_one() {
        assert!(of("RL-49 XFT-1 a-FT-2 x_FT-3 FT-4b FT- ft-5 éFT-6").is_empty());
        assert_eq!(of("FT-7..FT-9 é FT-8é"), ["FT-7", "FT-9"].map(r));
    }

    #[test]
    fn code_and_addresses_name_nothing() {
        let text = "FT-1 `FT-2` é\n```\nFT-3\n~~~\nFT-4\n```\nsee https://x.test/a/FT-5, \
                    portal.test/i/FT-6 www.x.test/FT-7\n[FT-8](https://x.test/FT-9) FT-10 ` FT-11";
        assert_eq!(of(text), ["FT-1", "FT-8", "FT-10", "FT-11"].map(r));
        // a fence that is never closed runs to the end
        assert!(of("~~~\nFT-1\nFT-2").is_empty());
    }

    #[test]
    fn markdown_code_names_nothing_and_ends_where_it_ends() {
        // (the text, the ids read from it)
        let table: &[(&str, &[&str])] = &[
            // a one-line triple-backtick span opens no fence
            ("```FT-1``` FT-2\nFT-3", &["FT-2", "FT-3"]),
            ("``` FT-1 ```\nFollows FT-2", &["FT-2"]),
            // double backticks, a single one inside them
            ("``FT-1`` FT-2 `` a ` FT-3 `` FT-4", &["FT-2", "FT-4"]),
            // inline code over two lines
            ("see `a\nFT-1 b` FT-2", &["FT-2"]),
            // but never over a blank line, a bullet or a heading
            ("a ` FT-1\n\nFT-2 `", &["FT-1", "FT-2"]),
            ("- a ` FT-1\n- FT-2 `", &["FT-1", "FT-2"]),
            ("# a ` FT-1\nFT-2 `", &["FT-1", "FT-2"]),
            // indented code blocks
            ("    FT-1\nFT-2", &["FT-2"]),
            ("a\n\n    FT-1\n\n    FT-2\nFT-3", &["FT-3"]),
            ("a\n\n\tFT-1", &[]),
            ("## h\n    FT-1", &[]),
            // an indented line that carries a paragraph or a list on is text
            ("a\n    FT-1", &["FT-1"]),
            ("- a\n    - FT-1\n\n    FT-2", &["FT-1", "FT-2"]),
            ("1. a\n\n    FT-1\n\n           FT-2", &["FT-1"]),
            ("- a\n\nb\n\n    FT-1", &[]),
            // a fence closes on its own kind alone
            ("```\nFT-1\n```rust\nFT-2\n```\nFT-3", &["FT-3"]),
            ("````\n```\nFT-1\n````\nFT-2", &["FT-2"]),
            ("~~~ a`b\nFT-1\n~~~\nFT-2", &["FT-2"]),
            ("- a\n  ```\n  FT-1\n  ```\n- FT-2", &["FT-2"]),
        ];
        for (text, ids) in table {
            let got: Vec<String> = of(text).into_iter().map(|l| l.1).collect();
            assert_eq!(got, *ids, "{text:?}");
        }
    }

    #[test]
    fn names_addresses_and_versions_are_not_mentions() {
        let table: &[(&str, &[&str])] = &[
            ("claude/FT-2023-status-links", &[]),
            ("branch claude/FT-2023", &[]),
            ("FT-1913-allocator OL-4-x", &[]),
            ("feature/F-1/FT-2", &[]),
            ("docs/FT-1.md", &[]),
            (
                "http://x.test/FT-1 ssh://x.test/SU-2 portal.test/i/CDX-3",
                &[],
            ),
            ("(https://x.test/?q=FT-1&r=F-2) FT-3", &["FT-3"]),
            ("v1.2.3-F-4 0.3.67 v2-FT-5", &[]),
            // ids beside punctuation, and slashed together
            (
                "FT-1/FT-2 F-058.1/SU-3, FT-4- FT-5.",
                &["FT-1", "FT-2", "F-058", "SU-3", "FT-4", "FT-5"],
            ),
        ];
        for (text, ids) in table {
            let got: Vec<String> = of(text).into_iter().map(|l| l.1).collect();
            assert_eq!(got, *ids, "{text:?}");
        }
    }

    #[test]
    fn the_update_after_follows_is_followed_and_comes_first() {
        assert_eq!(
            of("Epic FT-9. Follows SU-6. See SU-5, SU-6."),
            vec![("follows", "SU-6".to_owned()), r("FT-9"), r("SU-5")]
        );
        // named first without the word: still the one followed
        assert_eq!(
            links(["after SU-6", "follows SU-6"]),
            vec![("follows", "SU-6".to_owned())]
        );
        // only a status update is followed
        assert_eq!(of("Follows FT-2"), [r("FT-2")]);
    }
}

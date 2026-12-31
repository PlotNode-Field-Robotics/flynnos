//! The ids a status update's text names (FT-2023), so that saving one links
//! it to them. The text is only read, never changed.

use std::collections::BTreeSet;

/// The id prefixes a mention links to: tickets, Codex articles, status
/// updates, open loops and decisions.
const PREFIXES: [&str; 5] = ["FT", "CDX", "SU", "OL", "F"];

/// The words that make the status update named after them the one before.
const FOLLOWS: &str = "follows ";

/// `text` with everything an id is never read from blanked out, byte for
/// byte: fenced code blocks, inline code and addresses.
fn prose(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<&str> = None;
    for line in text.split_inclusive('\n') {
        let start = line.trim_start();
        let mark = ["```", "~~~"].into_iter().find(|m| start.starts_with(m));
        match (fence, mark) {
            (None, Some(m)) => fence = Some(m),
            (Some(open), Some(m)) if open == m => fence = None,
            (Some(_), _) => {}
            (None, None) => {
                prose_line(line, &mut out);
                continue;
            }
        }
        blank(line, &mut out);
    }
    out
}

fn blank(s: &str, out: &mut String) {
    out.extend(std::iter::repeat_n(' ', s.len()));
}

/// One line outside a fence: inline code (between two backticks) and
/// addresses blanked.
fn prose_line(line: &str, out: &mut String) {
    let mut rest = line;
    while let Some(open) = rest.find('`') {
        let Some(len) = rest[open + 1..].find('`') else {
            break;
        };
        addresses_blanked(&rest[..open], out);
        blank(&rest[open..open + len + 2], out);
        rest = &rest[open + len + 2..];
    }
    addresses_blanked(rest, out);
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

/// An id written at the start of `s` (`FT-12`, `F-058`), if it ends there:
/// its text.
fn id_at(s: &str) -> Option<&str> {
    let (prefix, rest) = s.split_once('-')?;
    if !PREFIXES.contains(&prefix) {
        return None;
    }
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let after = rest[digits..].chars().next();
    if digits == 0 || after.is_some_and(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    Some(&s[..prefix.len() + 1 + digits])
}

/// Every id written in `text`, in the order written, repeats and all, each
/// with whether the word "Follows" stands before it. An id inside a longer
/// word (`RL-49`, `claude/x-FT-1`) is not one.
fn scan(text: &str) -> Vec<(String, bool)> {
    let text = prose(text);
    let mut out = Vec::new();
    let mut before: Option<char> = None;
    for (i, c) in text.char_indices() {
        let starts = c.is_ascii_uppercase()
            && !before.is_some_and(|b| b.is_alphanumeric() || b == '-' || b == '_');
        before = Some(c);
        if !starts {
            continue;
        }
        if let Some(id) = id_at(&text[i..]) {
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

/// The links the texts ask for, one per id named: `follows` for the status
/// update after "Follows", `references` for the rest. The followed ones come
/// first, the rest in the order written, so a cap keeps the sequence.
pub(crate) fn links<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<(&'static str, String)> {
    let found: Vec<(String, bool)> = texts.into_iter().flat_map(scan).collect();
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

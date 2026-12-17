//! Search inside the GEM pages (FT-712): names, summaries and every line of
//! text. A word matches at its start ("port" finds "portal", not "support"),
//! and a few words also find another word for the same thing. All words must
//! be somewhere in a page. Nothing is indexed: the pages are part of this
//! binary and about half a megabyte.

use serde_json::{Value, json};

use crate::gem_pages::{Page, all};

/// The longest question, in characters, and the most words of it that count.
pub const MAX_QUERY: usize = 100;
const MAX_WORDS: usize = 8;
/// The most characters of a matching line that are sent.
const LINE: usize = 180;

/// Words people use for the same thing. A question with one finds the others.
const SAME: &[&[&str]] = &[
    &["passkey", "face id", "touch id"],
    &["photo", "picture", "image"],
    &["file", "attachment", "upload"],
    &["delete", "remove", "void"],
    &["setting", "config"],
    &["phone", "iphone"],
    &["alert", "notification"],
    &["password", "secret"],
    &["login", "signin", "sign in"],
    &["search", "find"],
    &["manual", "help", "gem"],
];

/// One word of the question: itself, then other words for it.
struct Word(Vec<String>);

impl Word {
    fn new(w: &str) -> Word {
        let mut v = vec![w.to_string()];
        let one = w.strip_suffix('s').filter(|s| s.len() > 2).unwrap_or(w);
        if one != w {
            v.push(one.to_string());
        }
        for group in SAME.iter().filter(|g| g.contains(&w) || g.contains(&one)) {
            v.extend(group.iter().filter(|o| **o != one).map(|o| o.to_string()));
        }
        Word(v)
    }

    /// Where the word is in `hay` (lower case), and whether it is the word
    /// that was typed.
    fn at(&self, hay: &str) -> Option<(usize, bool)> {
        self.0
            .iter()
            .enumerate()
            .find_map(|(n, w)| starts(hay, w).map(|i| (i, n == 0)))
    }
}

/// The first place where `w` starts a word of `hay`.
fn starts(hay: &str, w: &str) -> Option<usize> {
    hay.match_indices(w).map(|(i, _)| i).find(|i| {
        !hay[..*i]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric)
    })
}

/// A line as it reads on the page: no list number, no link addresses and no
/// Markdown signs. The terminal reader uses this to say where a hit is.
pub fn plain(line: &str) -> String {
    let mut l = line
        .trim()
        .trim_start_matches(['#', '>', '-', '+', '|'])
        .trim();
    let digits = l.len() - l.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0
        && let Some(rest) = l[digits..]
            .strip_prefix(". ")
            .or(l[digits..].strip_prefix(") "))
    {
        l = rest.trim();
    }
    let mut out = String::with_capacity(l.len());
    let mut rest = l;
    while let Some(mid) = rest.find("](") {
        let (text, link) = rest.split_at(mid);
        match (text.rfind('['), link.find(')')) {
            (Some(open), Some(close)) => {
                out.push_str(&text[..open]);
                out.push_str(&text[open + 1..]);
                rest = &link[close + 1..];
            }
            // not a link: kept as it is, and the next one is still looked at
            _ => {
                out.push_str(&rest[..mid + 2]);
                rest = &rest[mid + 2..];
            }
        }
    }
    out.push_str(rest);
    out.replace(['*', '`'], "")
}

/// At most [`LINE`] characters of `line`, with the byte `at` in it.
fn cut(line: &str, at: usize) -> String {
    let n = line.chars().count();
    if n <= LINE {
        return line.to_string();
    }
    let at = line
        .char_indices()
        .take_while(|(i, _)| *i < at)
        .count()
        .saturating_sub(LINE / 3);
    let from = at.min(n - LINE);
    let mid: String = line.chars().skip(from).take(LINE).collect();
    // not from the middle of a word
    let mid = match mid.split_once(' ') {
        Some((half, rest)) if from > 0 && half.chars().count() < 20 => rest,
        _ => &mid,
    };
    format!(
        "{}{}{}",
        if from > 0 { "…" } else { "" },
        mid.trim(),
        if from + LINE < n { "…" } else { "" }
    )
}

/// The line with the most of the words, the first such one; then how many.
fn best_line(body: &str, words: &[Word]) -> Option<(String, usize)> {
    let mut best: Option<((usize, usize), String)> = None;
    for l in body.lines().map(plain) {
        let low = l.to_lowercase();
        let hits: Vec<(usize, bool)> = words.iter().filter_map(|w| w.at(&low)).collect();
        // a typed word counts for more than another word for it
        let score = (hits.len(), hits.iter().filter(|h| h.1).count());
        if score.0 > 0 && best.as_ref().is_none_or(|(s, _)| score > *s) {
            let at = hits.iter().map(|h| h.0).min().unwrap_or(0);
            best = Some((score, cut(&l, at)));
        }
    }
    best.map(|((n, _), l)| (l, n))
}

/// How good a match is (0 is best) and the line to show, or `None`.
fn look(p: &Page, words: &[Word]) -> Option<(u8, Option<String>)> {
    let name = format!("{} {}", p.id, p.id.replace(['_', '-', '.'], " ")).to_lowercase();
    if words.iter().all(|w| w.at(&name).is_some_and(|h| h.1)) {
        return Some((0, None));
    }
    // a section is found by its name here, and by its text in its page
    if p.part_of.is_some() || p.stub {
        return None;
    }
    let head = format!("{name} {}", p.summary.to_lowercase());
    let typed = |hay: &str| words.iter().all(|w| w.at(hay).is_some_and(|h| h.1));
    if typed(&head) {
        return Some((1, None));
    }
    let text = format!("{head}\n{}", plain_all(&p.body));
    if !words.iter().all(|w| w.at(&text).is_some()) {
        return None;
    }
    let (line, n) = best_line(&p.body, words).unzip();
    let rank = match (typed(&text), n == Some(words.len())) {
        (true, true) => 2,
        (true, false) => 3,
        _ => 4,
    };
    Some((rank, line))
}

fn plain_all(body: &str) -> String {
    body.lines()
        .map(plain)
        .collect::<Vec<_>>()
        .join("\n")
        .to_lowercase()
}

/// `{count, pages: [{kind, slug, rank, line?}]}`, the best first. `line` is
/// the text that matched; without one the name or summary did.
pub fn search(q: &str) -> Value {
    let pages = find(all(), q);
    json!({"count": pages.len(), "pages": pages})
}

fn find(pages: &[Page], q: &str) -> Vec<Value> {
    let q: String = q.chars().take(MAX_QUERY).collect::<String>().to_lowercase();
    let words: Vec<Word> = q
        .split_whitespace()
        .take(MAX_WORDS)
        .map(Word::new)
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(u8, &Page, Option<String>)> = pages
        .iter()
        .filter_map(|p| look(p, &words).map(|(r, l)| (r, p, l)))
        .collect();
    hits.sort_by_key(|h| h.0); // stable: then by kind and slug
    hits.into_iter()
        .map(|(rank, p, line)| {
            let mut v = json!({"kind": p.kind, "slug": p.slug, "rank": rank});
            if let Some(l) = line {
                v["line"] = json!(l);
            }
            v
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gem_pages::parse;

    fn pages() -> Vec<Page> {
        let mut v = parse(
            "item-kind",
            "kettle",
            "---\nid: kettle\nkind: item-kind\nsummary: Boils water\n---\n\n# kettle\n\nUse the **red** [switch](../item-kind/switch.md) to start.\n\n## Statuses\n\n### hot\n<!-- gem: status/kettle.hot | d1 -->\n\nSign with Face ID before you pour.\n",
        );
        v.extend(parse(
            "web-screen",
            "switch",
            "---\nid: switch\nkind: web-screen\nsummary: Turns things on\n---\n\n# switch\n\nIt supports a kettle.\n",
        ));
        v.extend(parse(
            "cli",
            "blank",
            "---\nid: blank\nkind: cli\nsummary: x\n---\n# blank\n\nTODO: write about a kettle\n",
        ));
        v
    }

    fn got(q: &str) -> Vec<String> {
        find(&pages(), q)
            .iter()
            .map(|v| {
                format!(
                    "{}/{} {}",
                    v["kind"].as_str().unwrap(),
                    v["slug"].as_str().unwrap(),
                    v["line"].as_str().unwrap_or("-")
                )
            })
            .collect()
    }

    #[test]
    fn a_word_only_in_the_text_finds_the_page_and_its_line() {
        assert_eq!(
            got("red"),
            ["item-kind/kettle Use the red switch to start."]
        );
        assert_eq!(got("RED start"), got("red"));
        assert!(got("red zebra").is_empty());
        // at the start of a word only
        assert!(got("ports").is_empty());
    }

    #[test]
    fn names_come_first_and_unwritten_text_is_not_searched() {
        assert_eq!(
            got("kettle"),
            [
                "item-kind/kettle -",
                "status/kettle.hot -",
                "web-screen/switch It supports a kettle."
            ]
        );
        assert_eq!(got("water"), ["item-kind/kettle -"]);
        assert_eq!(got("blank"), ["cli/blank -"]);
    }

    #[test]
    fn another_word_for_the_same_thing_is_found() {
        for q in ["passkey", "passkeys"] {
            assert_eq!(
                got(q),
                ["item-kind/kettle Sign with Face ID before you pour."]
            );
        }
    }

    #[test]
    fn a_line_reads_as_it_does_on_the_page() {
        for (md, page) in [
            ("1. Write the [page](../a/b.md)", "Write the page"),
            ("  - a **b** `c_d`", "a b c_d"),
            (
                "odd](x) then [two](y) and [three](z)",
                "odd](x) then two and three",
            ),
            ("3 pages, 2.5 kB", "3 pages, 2.5 kB"),
            ("| a | [b](c) |", "a | b |"),
        ] {
            assert_eq!(plain(md), page, "{md}");
        }
        // one long word before the match does not take the match with it
        let l = format!("{}/needle and {}", "x".repeat(200), "y ".repeat(100));
        assert!(cut(&l, l.find("needle").unwrap()).contains("needle"));
    }

    #[test]
    fn odd_questions_do_no_harm() {
        for q in ["", "   ", "](", "[", "é", "…", "`", "\n", &"a ".repeat(500)] {
            let _ = got(q);
        }
        assert!(got("").is_empty());
        let long = format!("{} needle {}", "é ".repeat(300), "ü ".repeat(300));
        let line = cut(&long, long.find("needle").unwrap());
        assert!(line.contains("needle") && line.chars().count() <= LINE + 2);
    }

    #[test]
    fn the_real_pages_agents_included() {
        let v = search("waiting_on");
        let has = |k: &str, s: &str| {
            v["pages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["kind"] == k && p["slug"] == s && p["line"].is_string())
        };
        assert!(has("item-kind", "bug"), "{v}");
        let v = search("idempotency_key");
        assert!(
            v["pages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["kind"] == "mcp-tool"),
            "{v}"
        );
    }
}

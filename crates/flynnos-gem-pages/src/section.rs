//! Sections: a small thing (a status, a command, an option, a setting) that
//! is written inside a bigger page instead of having a page of its own.
//!
//! A section is a heading with a marker line straight under it:
//!
//! ```text
//! ### fixing
//! <!-- gem: status/bug.fixing | 122a83e8f3724659 -->
//!
//! Someone is working on the fix.
//! ```
//!
//! It runs to the next heading of the same or a higher level. The marker names
//! the thing (`kind/id`) and carries its `spec_hash`, like a page's front
//! matter does; a third part, `unchanged: <reason>`, is the one-time exception.
//! `gem-check` and the reader both use this file, so they cannot disagree.

/// How a marker line starts.
const OPEN: &str = "<!-- gem:";
const CLOSE: &str = "-->";

/// One section of a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub kind: String,
    pub id: String,
    pub hash: String,
    pub text_unchanged: Option<String>,
    /// The heading's text.
    pub title: String,
    /// The heading and everything under it, without the marker line.
    pub body: String,
    /// Which line of the text the marker is on, from 0.
    pub marker_line: usize,
}

impl Section {
    /// Nothing is written under the heading (more headings do not count).
    pub fn is_blank(&self) -> bool {
        !self
            .body
            .lines()
            .any(|l| !l.trim().is_empty() && heading(l).is_none())
    }
}

/// `text` with the marker of `kind/id` rewritten, or `None` when it has no
/// such section. Every other byte stays, the line's own ending too.
pub fn restamp(
    text: &str,
    kind: &str,
    id: &str,
    hash: &str,
    unchanged: Option<&str>,
) -> Option<String> {
    let at = split(text)
        .sections
        .iter()
        .find(|s| s.kind == kind && s.id == id)?
        .marker_line;
    let line = marker(kind, id, hash, unchanged);
    Some(
        text.split_inclusive('\n')
            .enumerate()
            .map(|(i, l)| {
                if i == at {
                    let end = &l[l.trim_end_matches(['\n', '\r']).len()..];
                    format!("{line}{end}")
                } else {
                    l.to_string()
                }
            })
            .collect(),
    )
}

/// A page's text taken apart.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Split {
    /// The page's own text: everything that is in no section.
    pub own: String,
    /// The whole text as a reader sees it: no marker lines.
    pub shown: String,
    pub sections: Vec<Section>,
    /// Markers that are wrong, in plain words.
    pub problems: Vec<String>,
}

/// A file-name-safe form of an id: `@system` is `system`, `[]` is dropped,
/// anything else outside `A-Za-z0-9._-` becomes `_`.
pub fn slug(id: &str) -> String {
    let s: String = id
        .replace("[]", "")
        .chars()
        .filter(|c| *c != '@')
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    s.trim_start_matches('_').to_string()
}

/// The marker line of a section.
pub fn marker(kind: &str, id: &str, hash: &str, unchanged: Option<&str>) -> String {
    let why = unchanged
        .map(|r| format!(" | unchanged: {r}"))
        .unwrap_or_default();
    format!("{OPEN} {kind}/{id} | {hash}{why} {CLOSE}")
}

struct Marker {
    kind: String,
    id: String,
    hash: String,
    unchanged: Option<String>,
}

/// `None`: not a marker line. `Some(Err)`: one that cannot be read.
fn read_marker(line: &str) -> Option<Result<Marker, String>> {
    let rest = line.trim().strip_prefix(OPEN)?;
    let bad = || Err(format!("cannot read the marker line `{}`", line.trim()));
    let Some(inner) = rest.strip_suffix(CLOSE) else {
        return Some(bad());
    };
    let mut parts = inner.splitn(3, '|').map(str::trim);
    let (key, hash) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let unchanged = match parts.next() {
        None => None,
        Some(p) => match p.strip_prefix("unchanged:").map(str::trim) {
            Some(r) if !r.is_empty() => Some(r.to_string()),
            _ => return Some(bad()),
        },
    };
    Some(match key.split_once('/') {
        Some((k, id)) if !k.is_empty() && !id.is_empty() && !hash.is_empty() => Ok(Marker {
            kind: k.into(),
            id: id.into(),
            hash: hash.into(),
            unchanged,
        }),
        _ => bad(),
    })
}

/// The level and text of a `#` heading.
fn heading(line: &str) -> Option<(usize, &str)> {
    let n = line.bytes().take_while(|b| *b == b'#').count();
    let rest = line.get(n..)?;
    ((1..=6).contains(&n) && rest.starts_with(' ')).then(|| (n, rest.trim()))
}

/// Opens or closes a fenced code block: the fence character and its length.
fn fence(line: &str) -> Option<(u8, usize)> {
    let t = line.trim_start();
    let c = *t.as_bytes().first()?;
    let n = t.bytes().take_while(|b| *b == c).count();
    (matches!(c, b'`' | b'~') && n >= 3).then_some((c, n))
}

/// Takes a page's text (under the front matter) apart. Headings and markers
/// inside a code block are only text.
pub fn split(text: &str) -> Split {
    let mut out = Split::default();
    let mut open: Option<(usize, Section)> = None;
    let mut code: Option<(u8, usize)> = None;
    let mut after_heading = false;
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    for (i, raw) in lines.iter().enumerate() {
        let line = raw.trim_end_matches(['\n', '\r']);
        let was_after = std::mem::take(&mut after_heading);
        if let Some((c, n)) = code {
            let closes = fence(line).is_some_and(|(d, m)| d == c && m >= n)
                && line.trim().bytes().all(|b| b == c);
            if closes {
                code = None;
            }
        } else if let Some(f) = fence(line) {
            code = Some(f);
        } else if let Some((level, title)) = heading(line) {
            after_heading = true;
            if open.as_ref().is_some_and(|(l, _)| level <= *l) {
                out.sections.extend(open.take().map(|(_, s)| s));
            }
            match lines.get(i + 1).and_then(|l| read_marker(l)) {
                Some(Ok(m)) if open.is_none() => {
                    open = Some((
                        level,
                        Section {
                            kind: m.kind,
                            id: m.id,
                            hash: m.hash,
                            text_unchanged: m.unchanged,
                            title: title.to_string(),
                            body: String::new(),
                            marker_line: i + 1,
                        },
                    ));
                }
                Some(Ok(m)) => out.problems.push(format!(
                    "the section {}/{} is inside another section; give it the same heading level",
                    m.kind, m.id
                )),
                _ => {}
            }
        } else if let Some(m) = read_marker(line) {
            match m {
                Err(e) => out.problems.push(e),
                Ok(m) if !was_after => out.problems.push(format!(
                    "the marker of {}/{} must be on the line straight under its heading",
                    m.kind, m.id
                )),
                Ok(_) => {}
            }
            continue;
        }
        out.shown.push_str(raw);
        match &mut open {
            Some((_, s)) => s.body.push_str(raw),
            None => out.own.push_str(raw),
        }
    }
    out.sections.extend(open.map(|(_, s)| s));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "# bug\n\nIntro.\n\n## Statuses\n\n### new\n<!-- gem: status/bug.new | aa -->\n\nJust in.\n\n#### More\n\nDeep.\n\n### fixing\n<!-- gem: status/bug.fixing | bb | unchanged: only a typo -->\n\nBusy.\n\n## See also\n\nOther.\n";

    #[test]
    fn sections_end_at_the_next_heading_of_their_level_or_higher() {
        let s = split(PAGE);
        assert!(s.problems.is_empty(), "{:?}", s.problems);
        assert_eq!(s.sections.len(), 2);
        assert_eq!(s.sections[0].id, "bug.new");
        assert_eq!(s.sections[0].title, "new");
        assert_eq!(
            s.sections[0].body,
            "### new\n\nJust in.\n\n#### More\n\nDeep.\n\n"
        );
        assert_eq!(s.sections[1].hash, "bb");
        assert_eq!(s.sections[1].text_unchanged.as_deref(), Some("only a typo"));
        assert_eq!(
            s.own,
            "# bug\n\nIntro.\n\n## Statuses\n\n## See also\n\nOther.\n"
        );
        assert!(!s.shown.contains("gem:") && s.shown.contains("Busy."));
    }

    #[test]
    fn a_marker_written_by_marker_is_read_back() {
        let line = marker("cli", "flynnosd secrets add", "ab12", Some("why | not"));
        let s = split(&format!("## Add\n{line}\nText.\n"));
        assert_eq!(s.sections[0].kind, "cli");
        assert_eq!(s.sections[0].id, "flynnosd secrets add");
        assert_eq!(s.sections[0].text_unchanged.as_deref(), Some("why | not"));
    }

    #[test]
    fn code_blocks_are_only_text() {
        let t = "# x\n\n````\n## not a heading\n<!-- gem: a/b | c -->\n```\n````\n\n## real\n<!-- gem: a/real | c -->\nYes.\n";
        let s = split(t);
        assert!(s.problems.is_empty(), "{:?}", s.problems);
        assert_eq!(s.sections.len(), 1);
        assert!(s.own.contains("<!-- gem: a/b | c -->"));
    }

    #[test]
    fn wrong_markers_are_named() {
        for (text, want) in [
            ("## a\n<!-- gem: nokey | h -->\n", "cannot read"),
            ("## a\n<!-- gem: k/a -->\n", "cannot read"),
            ("## a\n<!-- gem: k/a | h\n", "cannot read"),
            ("## a\n<!-- gem: k/a | h | because -->\n", "cannot read"),
            ("## a\n\n<!-- gem: k/a | h -->\n", "straight under"),
            (
                "## a\n<!-- gem: k/a | h -->\n### b\n<!-- gem: k/b | h -->\n",
                "inside another",
            ),
        ] {
            let s = split(text);
            assert_eq!(s.problems.len(), 1, "{text:?}: {:?}", s.problems);
            assert!(s.problems[0].contains(want), "{:?}", s.problems);
        }
        // an ordinary comment is not ours
        assert!(split("# a\n<!-- note -->\n").problems.is_empty());
    }

    #[test]
    fn restamp_changes_only_the_real_marker() {
        // a copy in a code block, odd spacing, and Windows line endings
        let t = "```\r\n<!-- gem: k/a | old -->\r\n```\r\n## a\r\n<!-- gem:  k/a| old | unchanged: x -->\r\nText.\r\n";
        let new = restamp(t, "k", "a", "new", None).unwrap();
        assert_eq!(
            new,
            "```\r\n<!-- gem: k/a | old -->\r\n```\r\n## a\r\n<!-- gem: k/a | new -->\r\nText.\r\n"
        );
        assert!(restamp(t, "k", "b", "new", None).is_none());
    }

    #[test]
    fn a_heading_with_nothing_under_it_is_blank() {
        let blank = |t: &str| split(t).sections[0].is_blank();
        assert!(blank("## a\n<!-- gem: k/a | h -->"));
        assert!(blank("## a\n<!-- gem: k/a | h -->\n\n### More\n\n"));
        assert!(!blank("## a\n<!-- gem: k/a | h -->\nText.\n"));
    }

    #[test]
    fn a_page_without_sections_is_unchanged() {
        let t = "\n# a\n\nText.\r\nMore\n";
        let s = split(t);
        assert_eq!((s.own.as_str(), s.shown.as_str()), (t, t));
        assert!(s.sections.is_empty());
    }
}

//! A GEM page (a small Markdown subset) laid out as styled, wrapped lines.
//!
//! Headings, paragraphs, lists, fenced code, tables (as rows), quotes,
//! `code`, `**bold**` and links. A link is `[text](gem://kind/slug)` (a page),
//! `[text](https://...)` (outside FlynnOS), or a `code` span that is exactly
//! the id of one page (so a page that mentions `get` links to it). The first
//! cell of every link is kept, so a viewer can label it for the `f` hints.

use crate::theme::Role;

/// What a link goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    /// `kind/slug` of a GEM page.
    Page(String),
    /// An address outside FlynnOS: shown, never opened.
    External(String),
    /// A heading of this same page (`#move`): the viewer scrolls to it.
    Anchor(String),
}

/// A run of text in one style; `link` is an index into [`Rendered::links`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seg {
    pub text: String,
    pub role: Role,
    pub bold: bool,
    pub link: Option<usize>,
}

/// A link and the cell where its first word starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub target: LinkTarget,
    pub line: usize,
    pub col: usize,
}

/// A laid-out page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rendered {
    pub lines: Vec<Vec<Seg>>,
    pub links: Vec<Link>,
    /// Each heading's anchor (as GitHub names it) and its line.
    pub anchors: Vec<(String, usize)>,
}

/// One word with its style, and whether a space goes before it.
struct Atom {
    text: String,
    role: Role,
    bold: bool,
    link: Option<usize>,
    space_before: bool,
}

const LINK_ROLE: Role = Role::AccentBright;
const CODE_ROLE: Role = Role::Accent;

fn emit(
    atoms: &mut Vec<Atom>,
    glue: &mut bool,
    text: &str,
    role: Role,
    bold: bool,
    link: Option<usize>,
) {
    for (i, piece) in text.split(char::is_whitespace).enumerate() {
        if i > 0 {
            *glue = false;
        }
        if piece.is_empty() {
            continue;
        }
        atoms.push(Atom {
            text: piece.to_string(),
            role,
            bold,
            link,
            space_before: !atoms.is_empty() && !*glue,
        });
        *glue = true;
    }
    // text that ends in whitespace separates from the next word
    if text.ends_with(char::is_whitespace) {
        *glue = false;
    }
}

/// The inline parts of one paragraph: words with their styles.
fn inline(
    text: &str,
    resolve: &dyn Fn(&str) -> Option<String>,
    targets: &mut Vec<LinkTarget>,
) -> Vec<Atom> {
    let ch: Vec<char> = text.chars().collect();
    let mut atoms = Vec::new();
    let mut glue = false;
    let mut plain = String::new();
    let mut i = 0;
    let flush = |plain: &mut String, atoms: &mut Vec<Atom>, glue: &mut bool| {
        if !plain.is_empty() {
            emit(atoms, glue, plain, Role::Text, false, None);
            plain.clear();
        }
    };
    while i < ch.len() {
        match ch[i] {
            '`' => {
                if let Some(end) = ch[i + 1..].iter().position(|c| *c == '`') {
                    flush(&mut plain, &mut atoms, &mut glue);
                    let inner: String = ch[i + 1..i + 1 + end].iter().collect();
                    let link = resolve(inner.trim()).map(|key| {
                        targets.push(LinkTarget::Page(key));
                        targets.len() - 1
                    });
                    let role = if link.is_some() { LINK_ROLE } else { CODE_ROLE };
                    emit(&mut atoms, &mut glue, &inner, role, false, link);
                    i += end + 2;
                    continue;
                }
            }
            '*' if ch.get(i + 1) == Some(&'*') => {
                if let Some(end) = find_pair(&ch[i + 2..], '*', '*') {
                    flush(&mut plain, &mut atoms, &mut glue);
                    let inner: String = ch[i + 2..i + 2 + end].iter().collect();
                    emit(&mut atoms, &mut glue, &inner, Role::Text, true, None);
                    i += end + 4;
                    continue;
                }
            }
            '[' => {
                if let Some((label, target, used)) = md_link(&ch[i..]) {
                    let t = if let Some(k) = target
                        .strip_prefix("gem://")
                        .or_else(|| target.strip_prefix("gem:"))
                    {
                        Some(LinkTarget::Page(k.trim_matches('/').to_string()))
                    } else if target.starts_with("http://") || target.starts_with("https://") {
                        Some(LinkTarget::External(target.clone()))
                    } else {
                        target
                            .strip_prefix('#')
                            .map(|a| LinkTarget::Anchor(a.to_string()))
                    };
                    if let Some(t) = t {
                        flush(&mut plain, &mut atoms, &mut glue);
                        targets.push(t);
                        let link = Some(targets.len() - 1);
                        emit(&mut atoms, &mut glue, &label, LINK_ROLE, false, link);
                        i += used;
                        continue;
                    }
                }
            }
            _ => {}
        }
        plain.push(ch[i]);
        i += 1;
    }
    flush(&mut plain, &mut atoms, &mut glue);
    atoms
}

/// The index of the first `a b` pair in `s`.
fn find_pair(s: &[char], a: char, b: char) -> Option<usize> {
    (0..s.len().saturating_sub(1)).find(|&k| s[k] == a && s[k + 1] == b)
}

/// `[label](target)` at the start of `s`: the label, the target and how many
/// characters it took.
fn md_link(s: &[char]) -> Option<(String, String, usize)> {
    let close = s.iter().position(|c| *c == ']')?;
    if s.get(close + 1) != Some(&'(') {
        return None;
    }
    let end = s[close + 2..].iter().position(|c| *c == ')')?;
    let label: String = s[1..close].iter().collect();
    let target: String = s[close + 2..close + 2 + end].iter().collect();
    if label.is_empty() || label.contains('[') || target.contains(char::is_whitespace) {
        return None;
    }
    Some((label, target, close + 3 + end))
}

struct Out<'a> {
    lines: Vec<Vec<Seg>>,
    /// Targets of the links, in the order they were met.
    targets: Vec<LinkTarget>,
    /// Where each link's first cell is (set when it is laid out).
    first: Vec<Option<(usize, usize)>>,
    anchors: Vec<(String, usize)>,
    width: usize,
    resolve: &'a dyn Fn(&str) -> Option<String>,
}

impl Out<'_> {
    fn blank(&mut self) {
        if self.lines.last().is_some_and(|l| !l.is_empty()) {
            self.lines.push(Vec::new());
        }
    }

    fn plain(&mut self, text: String, role: Role, bold: bool) {
        self.lines.push(vec![Seg {
            text,
            role,
            bold,
            link: None,
        }]);
    }

    /// Wraps `text` after `first` (and `rest` on the lines after it).
    fn para(&mut self, text: &str, first: &str, rest: &str, prefix_role: Role) {
        let mark = self.targets.len();
        let atoms = inline(text, self.resolve, &mut self.targets);
        self.first.resize(self.targets.len(), None);
        let width = self.width.max(8);
        let indent = first.chars().count().max(rest.chars().count());
        let room = width.saturating_sub(indent).max(4);
        let mut cur: Vec<Seg> = Vec::new();
        let mut col = 0usize;
        let mut started = false;
        let new_line =
            |this: &mut Self, cur: &mut Vec<Seg>, col: &mut usize, started: &mut bool| {
                let mut l = Vec::new();
                l.push(Seg {
                    text: if *started { rest } else { first }.to_string(),
                    role: prefix_role,
                    bold: false,
                    link: None,
                });
                l.append(cur);
                this.lines.push(l);
                *col = 0;
                *started = true;
            };
        for a in atoms {
            let mut word: Vec<char> = a.text.chars().collect();
            let mut need = usize::from(a.space_before && col > 0);
            while !word.is_empty() {
                let w = word.len();
                if col + need + w > room && col > 0 {
                    new_line(self, &mut cur, &mut col, &mut started);
                    need = 0;
                    continue;
                }
                // a word longer than a whole line is cut
                let take = w.min(room.saturating_sub(col + need)).max(1);
                let piece: String = word.drain(..take).collect();
                if need == 1 {
                    cur.push(Seg {
                        text: " ".into(),
                        role: Role::Text,
                        bold: false,
                        link: None,
                    });
                    col += 1;
                }
                if let Some(l) = a.link
                    && let Some(slot) = self.first.get_mut(l)
                    && slot.is_none()
                {
                    let prefix = if started { rest } else { first }.chars().count();
                    *slot = Some((self.lines.len(), prefix + col));
                }
                cur.push(Seg {
                    text: piece,
                    role: a.role,
                    bold: a.bold,
                    link: a.link,
                });
                col += take;
                need = 0;
                if !word.is_empty() {
                    new_line(self, &mut cur, &mut col, &mut started);
                }
            }
        }
        if !cur.is_empty() || !started {
            new_line(self, &mut cur, &mut col, &mut started);
        }
        let _ = mark;
    }
}

fn is_rule(row: &str) -> bool {
    let t = row.trim().trim_matches('|');
    !t.is_empty() && t.chars().all(|c| matches!(c, '-' | ':' | '|' | ' '))
}

fn list_marker(t: &str) -> Option<(String, &str)> {
    if let Some(r) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
        return Some(("• ".into(), r));
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if digits > 0
        && digits <= 3
        && let Some(r) = t[digits..].strip_prefix(". ")
    {
        return Some((format!("{}. ", &t[..digits]), r));
    }
    None
}

/// Lays `body` out for `width` cells. `resolve` maps the text of a `code`
/// span to the `kind/slug` of the one page whose id it is.
pub fn render(body: &str, width: usize, resolve: &dyn Fn(&str) -> Option<String>) -> Rendered {
    let mut o = Out {
        lines: Vec::new(),
        targets: Vec::new(),
        first: Vec::new(),
        anchors: Vec::new(),
        width,
        resolve,
    };
    let mut in_code = false;
    // a paragraph being gathered: (first prefix, rest prefix, role, text)
    let mut para: Option<(String, String, Role, String)> = None;
    macro_rules! flush {
        () => {
            if let Some((f, r, role, text)) = para.take() {
                let from = o.lines.len();
                o.para(&text, &f, &r, role);
                // the why is dimmed: it is the part you read last
                if text.starts_with("Why:") {
                    for seg in o.lines[from..].iter_mut().flatten() {
                        if seg.role == Role::Text {
                            seg.role = Role::TextDim;
                        }
                    }
                }
            }
        };
    }
    for raw in body.lines() {
        let t = raw.trim_end();
        if t.trim_start().starts_with("```") {
            flush!();
            in_code = !in_code;
            continue;
        }
        if in_code {
            let line: String = format!("  {}", t.replace('\t', "    "))
                .chars()
                .take(width.max(8))
                .collect();
            o.plain(line, Role::TextSoft, false);
            continue;
        }
        if t.trim().is_empty() {
            flush!();
            o.blank();
            continue;
        }
        let trimmed = t.trim_start();
        if let Some(h) = trimmed.strip_prefix('#') {
            flush!();
            let level = 1 + h.chars().take_while(|c| *c == '#').count();
            let text = h.trim_start_matches('#').trim();
            o.blank();
            o.anchors.push((super::groups::anchor(text), o.lines.len()));
            o.plain(
                text.to_string(),
                if level == 1 { Role::Accent } else { Role::Text },
                true,
            );
            continue;
        }
        if trimmed.starts_with('|') {
            flush!();
            if !is_rule(trimmed) {
                let cells: Vec<&str> = trimmed
                    .trim_matches('|')
                    .split('|')
                    .map(str::trim)
                    .collect();
                o.para(&cells.join("  ·  "), "", "    ", Role::Text);
            }
            continue;
        }
        if let Some((marker, rest)) = list_marker(trimmed) {
            flush!();
            let pad = " ".repeat(marker.chars().count());
            para = Some((marker, pad, Role::TextDim, rest.to_string()));
            continue;
        }
        if let Some(q) = trimmed.strip_prefix('>') {
            flush!();
            para = Some((
                "▎ ".into(),
                "▎ ".into(),
                Role::TextDim,
                q.trim().to_string(),
            ));
            continue;
        }
        match &mut para {
            Some((_, _, _, text)) => {
                text.push(' ');
                text.push_str(trimmed);
            }
            None => {
                para = Some((
                    String::new(),
                    String::new(),
                    Role::Text,
                    trimmed.to_string(),
                ))
            }
        }
    }
    flush!();
    while o.lines.last().is_some_and(Vec::is_empty) {
        o.lines.pop();
    }
    let links = o
        .targets
        .into_iter()
        .zip(o.first)
        .filter_map(|(target, at)| at.map(|(line, col)| Link { target, line, col }))
        .collect::<Vec<_>>();
    Rendered {
        lines: o.lines,
        links,
        anchors: o.anchors,
    }
}

/// One character with its style, for drawing over a line.
pub type Cell = (char, Role, bool, Option<usize>);

pub fn to_cells(line: &[Seg]) -> Vec<Cell> {
    line.iter()
        .flat_map(|s| s.text.chars().map(|c| (c, s.role, s.bold, s.link)))
        .collect()
}

pub fn from_cells(cells: &[Cell]) -> Vec<Seg> {
    let mut out: Vec<Seg> = Vec::new();
    for (c, role, bold, link) in cells {
        match out.last_mut() {
            Some(l) if l.role == *role && l.bold == *bold && l.link == *link => l.text.push(*c),
            _ => out.push(Seg {
                text: c.to_string(),
                role: *role,
                bold: *bold,
                link: *link,
            }),
        }
    }
    out
}

/// Marks every case-insensitive occurrence of a term in the line.
pub fn highlight(line: &[Seg], terms: &[String]) -> Vec<Seg> {
    if terms.is_empty() {
        return line.to_vec();
    }
    let mut cells = to_cells(line);
    let lower: Vec<char> = cells.iter().map(|c| c.0.to_ascii_lowercase()).collect();
    for t in terms {
        let t: Vec<char> = t.chars().map(|c| c.to_ascii_lowercase()).collect();
        if t.is_empty() || t.len() > lower.len() {
            continue;
        }
        for start in 0..=lower.len() - t.len() {
            if lower[start..start + t.len()] == t[..] {
                for c in &mut cells[start..start + t.len()] {
                    c.1 = Role::Warn;
                    c.2 = true;
                }
            }
        }
    }
    from_cells(&cells)
}

/// Writes `label` over the cells from `col` (a hint label on a link).
pub fn overlay_label(line: &[Seg], col: usize, label: &str, role: Role) -> Vec<Seg> {
    let mut cells = to_cells(line);
    for (k, c) in label.chars().enumerate() {
        match cells.get_mut(col + k) {
            Some(cell) => *cell = (c, role, true, cell.3),
            None => cells.push((c, role, true, None)),
        }
    }
    from_cells(&cells)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<String> {
        None
    }

    fn text(r: &Rendered) -> Vec<String> {
        r.lines
            .iter()
            .map(|l| l.iter().map(|s| s.text.as_str()).collect())
            .collect()
    }

    #[test]
    fn headings_paragraphs_and_wrapping() {
        let r = render(
            "---x\n# get\n\nReads items, registries and device state by id, several at once.\n",
            24,
            &none,
        );
        let t = text(&r);
        assert_eq!(t[0], "---x");
        assert_eq!(t[2], "get");
        assert!(t.iter().all(|l| l.chars().count() <= 24), "{t:?}");
        assert!(t.len() >= 5, "wrapped: {t:?}");
        assert_eq!(r.lines[2][0].role, Role::Accent);
        assert!(r.lines[2][0].bold);
    }

    #[test]
    fn lists_code_blocks_and_tables() {
        let md = "- one two three four five six seven eight\n- b\n\n```\nget {\"ids\": [\"T-1\"]}\n```\n\n| a | b |\n|---|---|\n| c | d |\n";
        let t = text(&render(md, 20, &none));
        assert_eq!(t[0], "• one two three four");
        assert_eq!(t[1], "  five six seven");
        assert_eq!(t[2], "  eight");
        assert_eq!(t[3], "• b");
        assert!(t.iter().any(|l| l.starts_with("  get {")), "{t:?}");
        assert!(t.contains(&"a · b".to_string()), "{t:?}");
        assert!(t.contains(&"c · d".to_string()), "{t:?}");
        assert!(!t.iter().any(|l| l.contains("---")), "{t:?}");
    }

    #[test]
    fn links_page_external_and_by_id() {
        let resolve = |s: &str| (s == "get").then(|| "mcp-tool/get".to_string());
        let r = render(
            "See `get`, the [pager](gem://ui-lens/gem) and [site](https://example.org/x). Not `put`.",
            80,
            &resolve,
        );
        assert_eq!(
            r.links.iter().map(|l| l.target.clone()).collect::<Vec<_>>(),
            [
                LinkTarget::Page("mcp-tool/get".into()),
                LinkTarget::Page("ui-lens/gem".into()),
                LinkTarget::External("https://example.org/x".into()),
            ]
        );
        assert_eq!((r.links[0].line, r.links[0].col), (0, 4));
        let line = text(&r)[0].clone();
        assert_eq!(&line[r.links[1].col..r.links[1].col + 5], "pager");
        // links are styled apart from code
        let seg = r.lines[0].iter().find(|s| s.link == Some(0)).unwrap();
        assert_eq!((seg.text.as_str(), seg.role), ("get", LINK_ROLE));
    }

    #[test]
    fn a_link_that_wraps_is_found_at_its_first_cell() {
        let r = render("aaaa bbbb cccc [one two three](gem://k/s) tail", 12, &none);
        let t = text(&r);
        let l = &r.links[0];
        assert_eq!(&t[l.line][l.col..l.col + 3], "one", "{t:?} {l:?}");
    }

    #[test]
    fn hostile_text_stays_inside_the_width() {
        let long = "x".repeat(200);
        let r = render(&format!("{long}\n\n```\n{long}\n```"), 30, &none);
        assert!(
            text(&r).iter().all(|l| l.chars().count() <= 30),
            "{:?}",
            text(&r)
        );
    }

    #[test]
    fn highlight_and_label_keep_the_text() {
        let r = render("Reads items by id", 40, &none);
        let h = highlight(&r.lines[0], &["items".into(), "ID".into()]);
        let joined: String = h.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(joined, "Reads items by id");
        assert!(h.iter().any(|s| s.text == "items" && s.role == Role::Warn));
        assert!(h.iter().any(|s| s.text == "id" && s.role == Role::Warn));
        let l = overlay_label(&r.lines[0], 6, "as", Role::Warn);
        let joined: String = l.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(joined, "Reads asems by id");
    }
}

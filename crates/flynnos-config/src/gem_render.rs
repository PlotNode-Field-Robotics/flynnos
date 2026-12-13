//! A GEM page's Markdown as plain terminal text, like an old man page (FT-710).
//!
//! Capital headings, text indented seven spaces, no Markdown signs left. Code
//! blocks keep their lines exactly (people copy them) and are never wrapped.
//! Tables become aligned columns, or a definition list when they do not fit.
//! Links become names, like `task(records)`. Nothing is dropped except the
//! signs themselves: every word of the page is in the output.

/// How far the text is indented.
pub const INDENT: usize = 7;

/// How a line is drawn when colour is on. Colour never changes the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Plain,
    /// A capital heading.
    Head,
    /// A smaller heading.
    Sub,
    Code,
    /// The head of a table.
    Label,
    /// The slim top and bottom lines.
    Bar,
    /// The diamond on the front page.
    Art,
    /// The letters beside it.
    Letters,
}

/// One line: pieces of text, each with a style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub spans: Vec<(Style, String)>,
}

impl Line {
    pub fn new(style: Style, text: impl Into<String>) -> Line {
        Line {
            spans: vec![(style, text.into())],
        }
    }

    pub fn blank() -> Line {
        Line::new(Style::Plain, "")
    }

    /// The text without any style.
    pub fn text(&self) -> String {
        self.spans.iter().map(|(_, t)| t.as_str()).collect()
    }
}

/// A heading found while drawing, so a part can be opened at its line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    /// The line of the source text (from 0) the heading is on.
    pub src_line: usize,
    /// The line of the output (from 0, counting from the start of `lines`).
    pub out_line: usize,
    /// 2 for `##`, 3 for `###`, and so on.
    pub level: usize,
    /// The heading as written, without Markdown signs.
    pub title: String,
}

/// A page body drawn.
#[derive(Debug, Default)]
pub struct Body {
    /// The text of the first `#` heading, which names the page.
    pub title: Option<String>,
    /// How many lines come before the first heading (they are the page's
    /// introduction, which the caller gives a heading of its own).
    pub intro: usize,
    pub lines: Vec<Line>,
    pub anchors: Vec<Anchor>,
}

/// Removes control characters (and the invisible ones that reorder text), keeps
/// line ends and tabs, and turns `\r\n` into `\n`.
pub fn clean(s: &str) -> String {
    s.replace("\r\n", "\n")
        .chars()
        .filter(|c| {
            *c == '\n'
                || *c == '\t'
                || !(c.is_control()
                    || matches!(*c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'))
        })
        .collect()
}

/// The four parts of the manual: name, what is in it, and the page folders
/// (`docs/gem/<folder>`) it holds. The same groups as the Portal's list.
pub const SECTIONS: &[(&str, &str, &[&str])] = &[
    ("screens", "what every Portal screen shows", &["web-screen"]),
    (
        "records",
        "bugs, tasks, assets and the rest",
        &["item-kind", "guide", "status", "link-type"],
    ),
    (
        "terminal",
        "commands and settings",
        &["command", "settings", "cli", "config-key"],
    ),
    (
        "agents",
        "tools and rules for AI agents",
        &[
            "mcp-tool",
            "plan-op",
            "registry",
            "mcp-prompt",
            "mcp-resource",
        ],
    ),
];

/// What a link to a page of this folder is called in brackets, so a link reads
/// `task(records)`.
pub fn section_of_kind(kind: &str) -> Option<&'static str> {
    SECTIONS
        .iter()
        .find(|(_, _, kinds)| kinds.contains(&kind))
        .map(|(name, _, _)| *name)
}

fn width_of(s: &str) -> usize {
    s.chars().count()
}

/// `text` wrapped to `width` columns. The first line starts with `first`, the
/// others with `rest` (spaces). A word longer than the line is kept whole.
pub fn wrap(text: &str, first: &str, rest: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = first.to_string();
    let mut empty = true;
    for w in text.split_whitespace() {
        let add = width_of(w) + usize::from(!empty);
        if !empty && width_of(&cur) + add > width {
            out.push(std::mem::replace(&mut cur, rest.to_string()));
            empty = true;
        }
        if !empty {
            cur.push(' ');
        }
        cur.push_str(w);
        empty = false;
    }
    if !empty || out.is_empty() {
        out.push(cur);
    }
    out
}

// ---------------------------------------------------------------- inline

fn is_punct(c: char) -> bool {
    !c.is_alphanumeric() && !c.is_whitespace()
}

/// The words of a link, as they read in the terminal.
fn link_name(text: &str, url: &str, home_kind: &str) -> String {
    let url = url.trim();
    let url = url.split('"').next().unwrap_or(url).trim();
    if text.is_empty() {
        return url.to_string();
    }
    if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") {
        return if text == url {
            text.to_string()
        } else {
            format!("{text} ({url})")
        };
    }
    let path = url.split('#').next().unwrap_or("");
    if let Some(stem) = path.strip_suffix(".md") {
        let mut parts = stem.rsplit('/');
        let _name = parts.next();
        let kind = match parts.next() {
            Some(k) if k != ".." && k != "." => k,
            _ => home_kind,
        };
        if let Some(sec) = section_of_kind(kind) {
            return format!("{text}({sec})");
        }
    }
    text.to_string()
}

/// Inline Markdown as plain text: no `**`, backticks or link addresses.
pub fn inline(s: &str, home_kind: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        match ch {
            '\\' if c.get(i + 1).is_some_and(|n| is_punct(*n)) => {
                out.push(c[i + 1]);
                i += 2;
            }
            '`' => {
                let n = c[i..].iter().take_while(|x| **x == '`').count();
                let close = (i + n..c.len()).find(|&j| {
                    c[j] == '`'
                        && c[j..].iter().take_while(|x| **x == '`').count() == n
                        && (j == 0 || c[j - 1] != '`')
                });
                match close {
                    Some(j) => {
                        let inner: String = c[i + n..j].iter().collect();
                        let inner = if inner.len() > 2
                            && inner.starts_with(' ')
                            && inner.ends_with(' ')
                            && inner.trim() != ""
                        {
                            inner[1..inner.len() - 1].to_string()
                        } else {
                            inner
                        };
                        out.push_str(&inner);
                        i = j + n;
                    }
                    None => {
                        out.extend(std::iter::repeat_n('`', n));
                        i += n;
                    }
                }
            }
            '!' | '[' => {
                let (bang, at) = if ch == '!' && c.get(i + 1) == Some(&'[') {
                    (true, i + 1)
                } else if ch == '[' {
                    (false, i)
                } else {
                    out.push(ch);
                    i += 1;
                    continue;
                };
                // the matching `]`, then `(...)`
                let mut depth = 0usize;
                let mut close = None;
                let mut j = at;
                while j < c.len() {
                    match c[j] {
                        '\\' => j += 1,
                        '`' => {
                            let n = c[j..].iter().take_while(|x| **x == '`').count();
                            j += n - 1;
                        }
                        '[' => depth += 1,
                        ']' => {
                            depth -= 1;
                            if depth == 0 {
                                close = Some(j);
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                let target = close.filter(|&j| c.get(j + 1) == Some(&'(')).and_then(|j| {
                    (j + 2..c.len())
                        .find(|&k| c[k] == ')')
                        .map(|k| (j, k, c[j + 2..k].iter().collect::<String>()))
                });
                match target {
                    Some((j, k, url)) => {
                        let text = inline(&c[at + 1..j].iter().collect::<String>(), home_kind);
                        if bang {
                            out.push_str(&text);
                        } else {
                            out.push_str(&link_name(&text, &url, home_kind));
                        }
                        i = k + 1;
                    }
                    None => {
                        out.push(ch);
                        i += 1;
                    }
                }
            }
            '*' | '_' => {
                let n = c[i..].iter().take_while(|x| **x == ch).count();
                let before = if i == 0 { None } else { Some(c[i - 1]) };
                let after = c.get(i + n).copied();
                let opens = after.is_some_and(|a| !a.is_whitespace())
                    && match ch {
                        '*' => true,
                        _ => before.is_none_or(|b| !b.is_alphanumeric()),
                    };
                if n <= 3 && opens {
                    // the closing run of the same length
                    let close = (i + n..c.len()).find(|&j| {
                        c[j] == ch
                            && c[j..].iter().take_while(|x| **x == ch).count() == n
                            && c[j - 1] != ch
                            && !c[j - 1].is_whitespace()
                            && (ch == '*' || c.get(j + n).is_none_or(|a| !a.is_alphanumeric()))
                    });
                    if let Some(j) = close {
                        out.push_str(&inline(&c[i + n..j].iter().collect::<String>(), home_kind));
                        i = j + n;
                        continue;
                    }
                }
                out.extend(std::iter::repeat_n(ch, n));
                i += n;
            }
            '<' => {
                let rest: String = c[i..].iter().collect();
                let end = rest.find('>');
                match end {
                    Some(e)
                        if rest[1..e].starts_with("http://")
                            || rest[1..e].starts_with("https://") =>
                    {
                        out.push_str(&rest[1..e]);
                        i += rest[..=e].chars().count();
                    }
                    Some(e) if is_known_tag(&rest[1..e]) => {
                        if rest[1..e].trim_start_matches('/').starts_with("br") {
                            out.push(' ');
                        }
                        i += rest[..=e].chars().count();
                    }
                    _ => {
                        out.push('<');
                        i += 1;
                    }
                }
            }
            _ => {
                out.push(ch);
                i += 1;
            }
        }
    }
    out
}

fn is_known_tag(t: &str) -> bool {
    if !t.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/') {
        return false;
    }
    let name = t
        .trim_start_matches('/')
        .trim_end_matches('/')
        .split_whitespace()
        .next()
        .unwrap_or("");
    matches!(
        name.to_ascii_lowercase().as_str(),
        "br" | "kbd" | "b" | "i" | "em" | "strong" | "code" | "sub" | "sup" | "p" | "span" | "u"
    )
}

// ---------------------------------------------------------------- blocks

/// The marker of a list item: its indent, the sign and the text after it.
fn item(line: &str) -> Option<(usize, String, &str)> {
    let n = line.len() - line.trim_start_matches(' ').len();
    let t = &line[n..];
    for b in ["- ", "* ", "+ "] {
        if let Some(rest) = t.strip_prefix(b) {
            return Some((n, "-".into(), rest));
        }
    }
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let after = &t[digits..];
        for d in [". ", ") "] {
            if let Some(rest) = after.strip_prefix(d) {
                return Some((n, format!("{}.", &t[..digits]), rest));
            }
        }
    }
    None
}

pub fn heading(line: &str) -> Option<(usize, &str)> {
    let n = line.bytes().take_while(|b| *b == b'#').count();
    let rest = line.get(n..)?;
    ((1..=6).contains(&n) && rest.starts_with(' '))
        .then(|| (n, rest.trim().trim_end_matches('#').trim()))
}

fn fence(line: &str) -> Option<(usize, char, usize)> {
    let t = line.trim_start();
    let indent = line.len() - t.len();
    let c = t.chars().next()?;
    let n = t.chars().take_while(|x| *x == c).count();
    (matches!(c, '`' | '~') && n >= 3).then_some((indent, c, n))
}

fn is_rule(line: &str) -> bool {
    let t: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3 && ['-', '*', '_'].iter().any(|m| t.chars().all(|c| c == *m))
}

fn is_comment(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("<!--") && t.ends_with("-->")
}

/// The cells of a table row. A `|` inside backticks or after a backslash is
/// text.
fn cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t
        .strip_suffix('|')
        .filter(|_| !t.ends_with("\\|"))
        .unwrap_or(t);
    let c: Vec<char> = t.chars().collect();
    let mut out = vec![String::new()];
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '\\' if c.get(i + 1) == Some(&'|') => {
                out.last_mut().unwrap().push('|');
                i += 2;
            }
            '`' => {
                let n = c[i..].iter().take_while(|x| **x == '`').count();
                let close = (i + n..c.len()).find(|&j| {
                    c[j] == '`' && c[j..].iter().take_while(|x| **x == '`').count() == n
                });
                let end = close.map_or(i + n, |j| j + n);
                out.last_mut().unwrap().extend(&c[i..end]);
                i = end;
            }
            '|' => {
                out.push(String::new());
                i += 1;
            }
            x => {
                out.last_mut().unwrap().push(x);
                i += 1;
            }
        }
    }
    out.into_iter().map(|s| s.trim().to_string()).collect()
}

fn is_separator(cells: &[String]) -> bool {
    !cells.is_empty()
        && cells.iter().all(|c| {
            let t = c.trim_matches(':');
            !t.is_empty() && t.chars().all(|x| x == '-')
        })
}

struct Drawer {
    width: usize,
    kind: String,
    lines: Vec<Line>,
    anchors: Vec<Anchor>,
    /// No blank line before the next block (it follows a heading or an item).
    glue: bool,
    title: Option<String>,
    first_h2: Option<usize>,
    /// The table being drawn starts with a head row.
    table_has_head: bool,
    /// The last block drawn was a list item (true: a bullet, false: a number).
    last_item: Option<bool>,
}

impl Drawer {
    fn blank(&mut self) {
        if self.lines.last().is_some_and(|l| !l.text().is_empty()) && !self.glue {
            self.lines.push(Line::blank());
        }
        self.glue = false;
    }

    fn push(&mut self, style: Style, text: String) {
        self.lines.push(Line::new(style, text));
    }

    fn text_block(&mut self, text: &str, indent: usize) {
        let pad = " ".repeat(indent);
        self.blank();
        for l in wrap(text, &pad, &pad, self.width.max(indent + 10)) {
            self.push(Style::Plain, l);
        }
    }

    fn list_item(&mut self, level: usize, marker: &str, text: &str, after_item: bool) {
        let lead = " ".repeat(INDENT + 2 * level.min(6));
        let prefix = format!("{lead}{marker} ");
        let hang = " ".repeat(prefix.chars().count());
        if !after_item {
            self.blank();
        }
        for l in wrap(text, &prefix, &hang, self.width.max(prefix.len() + 10)) {
            self.push(Style::Plain, l);
        }
    }

    fn code(&mut self, indent: usize, lines: &[String]) {
        self.blank();
        let pad = " ".repeat(INDENT + indent);
        for l in lines {
            self.push(
                Style::Code,
                if l.is_empty() {
                    String::new()
                } else {
                    format!("{pad}{l}")
                },
            );
        }
    }

    fn table(&mut self, rows: &[Vec<String>]) {
        let mut rows: Vec<Vec<String>> = rows
            .iter()
            .map(|r| r.iter().map(|c| inline(c, &self.kind)).collect())
            .collect();
        let n = rows.iter().map(Vec::len).max().unwrap_or(0);
        for r in &mut rows {
            r.resize(n, String::new());
        }
        if n == 0 {
            return;
        }
        self.blank();
        let avail = self.width.saturating_sub(INDENT);
        let gap = 2;
        let widths: Vec<usize> = (0..n)
            .map(|j| rows.iter().map(|r| width_of(&r[j])).max().unwrap_or(0))
            .collect();
        let fixed: usize = widths[..n - 1].iter().sum::<usize>() + gap * (n - 1);
        let last = avail.saturating_sub(fixed);
        let longest_word = rows
            .iter()
            .flat_map(|r| r[n - 1].split_whitespace().map(width_of))
            .max()
            .unwrap_or(0);
        // the last column must hold its longest word, and not be a sliver
        let aligned = n == 1 || (last >= widths[n - 1].clamp(12, 24) && last >= longest_word);
        let pad = " ".repeat(INDENT);
        if aligned {
            for (ri, r) in rows.iter().enumerate() {
                let style = if ri == 0 && self.table_has_head {
                    Style::Label
                } else {
                    Style::Plain
                };
                let mut first = pad.clone();
                for (j, cell) in r.iter().enumerate().take(n - 1) {
                    first.push_str(cell);
                    first.push_str(&" ".repeat(widths[j] - width_of(cell) + gap));
                }
                let rest = " ".repeat(width_of(&first));
                let ls = wrap(&r[n - 1], &first, &rest, width_of(&first) + last.max(1));
                for l in ls {
                    self.push(style, l.trim_end().to_string());
                }
            }
        } else {
            let head = if self.table_has_head {
                Some(rows.remove(0))
            } else {
                None
            };
            if let Some(h) = &head {
                let h: Vec<&str> = h
                    .iter()
                    .map(String::as_str)
                    .filter(|s| !s.is_empty())
                    .collect();
                if !h.is_empty() {
                    for l in wrap(&h.join(" / "), &pad, &pad, self.width) {
                        self.push(Style::Label, l);
                    }
                }
            }
            let hang = " ".repeat(INDENT + 4);
            for r in &rows {
                for l in wrap(&r[0], &pad, &pad, self.width) {
                    self.push(Style::Sub, l);
                }
                for (j, cell) in r.iter().enumerate().skip(1) {
                    if cell.is_empty() {
                        continue;
                    }
                    let label = head
                        .as_ref()
                        .map(|h| h[j].as_str())
                        .filter(|s| !s.is_empty() && n > 2);
                    let text = match label {
                        Some(l) => format!("{l}: {cell}"),
                        None => cell.clone(),
                    };
                    for l in wrap(&text, &hang, &hang, self.width.max(INDENT + 14)) {
                        self.push(Style::Plain, l);
                    }
                }
            }
        }
    }
}

/// Draws a page body (no front matter, no marker lines) `width` columns wide.
/// `kind` is the folder of the page, for links to a page of the same folder.
pub fn render(body: &str, width: usize, kind: &str) -> Body {
    let text = clean(body);
    let src: Vec<&str> = text.split('\n').collect();
    let mut d = Drawer {
        width: width.max(INDENT + 12),
        kind: kind.to_string(),
        lines: Vec::new(),
        anchors: Vec::new(),
        glue: true,
        title: None,
        first_h2: None,
        table_has_head: false,
        last_item: None,
    };
    // the paragraph or list item being collected
    enum Cur {
        None,
        Para(usize, Vec<String>),
        Item(usize, String, Vec<String>, bool),
    }
    let mut cur = Cur::None;
    let mut i = 0;
    macro_rules! flush {
        () => {
            match std::mem::replace(&mut cur, Cur::None) {
                Cur::None => {}
                Cur::Para(indent, ls) => {
                    let t = inline(&ls.join(" "), kind);
                    d.text_block(&t, indent);
                    d.last_item = None;
                }
                Cur::Item(level, marker, ls, after) => {
                    let t = inline(&ls.join(" "), kind);
                    d.list_item(level, &marker, &t, after);
                    d.last_item = Some(marker == "-");
                }
            }
        };
    }
    while i < src.len() {
        let line = src[i];
        if let Some((fi, ch, n)) = fence(line) {
            flush!();
            let mut code = Vec::new();
            i += 1;
            while i < src.len() {
                let l = src[i];
                let t = l.trim();
                if fence(l).is_some_and(|(_, c, m)| c == ch && m >= n) && t.chars().all(|x| x == ch)
                {
                    break;
                }
                let strip = l.len() - l.trim_start_matches(' ').len();
                code.push(l[strip.min(fi)..].to_string());
                i += 1;
            }
            d.code(fi, &code);
            d.last_item = None;
            i += 1;
            continue;
        }
        if line.trim().is_empty() {
            flush!();
            i += 1;
            continue;
        }
        if is_comment(line) {
            i += 1;
            continue;
        }
        if let Some((level, title)) = heading(line) {
            flush!();
            d.last_item = None;
            let title = inline(title, kind);
            if level == 1 && d.title.is_none() {
                d.title = Some(title);
                i += 1;
                continue;
            }
            d.blank();
            d.first_h2.get_or_insert(d.lines.len());
            d.anchors.push(Anchor {
                src_line: i,
                out_line: d.lines.len(),
                level: level.max(2),
                title: title.clone(),
            });
            if level <= 2 {
                for l in wrap(&title.to_uppercase(), "", "", d.width) {
                    d.push(Style::Head, l);
                }
            } else {
                let pad = " ".repeat(3 + 2 * (level - 3).min(3));
                for l in wrap(&title, &pad, &pad, d.width) {
                    d.push(Style::Sub, l);
                }
            }
            d.glue = true;
            i += 1;
            continue;
        }
        if is_rule(line) {
            flush!();
            i += 1;
            continue;
        }
        if line.trim_start().starts_with('|') {
            flush!();
            let mut rows = Vec::new();
            while i < src.len() && src[i].trim_start().starts_with('|') {
                rows.push(cells(src[i]));
                i += 1;
            }
            d.table_has_head = rows.get(1).is_some_and(|r| is_separator(r));
            if d.table_has_head {
                rows.remove(1);
            }
            rows.retain(|r| !is_separator(r));
            d.table(&rows);
            d.last_item = None;
            continue;
        }
        if let Some((n, marker, rest)) = item(line) {
            // an item follows the one before it, with no blank line, when it is
            // the same kind of list
            let bullet = marker == "-";
            let after = match &cur {
                Cur::Item(_, m, _, _) => (m == "-") == bullet,
                Cur::Para(..) => false,
                Cur::None => d.last_item == Some(bullet),
            };
            flush!();
            cur = Cur::Item(n / 2, marker, vec![rest.trim().to_string()], after);
            i += 1;
            continue;
        }
        if let Some(q) = line.trim_start().strip_prefix('>') {
            if !matches!(cur, Cur::Para(INDENT_QUOTE, _)) {
                flush!();
            }
            match &mut cur {
                Cur::Para(_, ls) => ls.push(q.trim().to_string()),
                _ => cur = Cur::Para(INDENT_QUOTE, vec![q.trim().to_string()]),
            }
            i += 1;
            continue;
        }
        match &mut cur {
            Cur::Para(_, ls) | Cur::Item(_, _, ls, _) => ls.push(line.trim().to_string()),
            Cur::None => {
                d.last_item = None;
                cur = Cur::Para(INDENT, vec![line.trim().to_string()]);
            }
        }
        i += 1;
    }
    flush!();
    let intro = d.first_h2.unwrap_or(d.lines.len());
    Body {
        title: d.title,
        intro,
        lines: d.lines,
        anchors: d.anchors,
    }
}

const INDENT_QUOTE: usize = INDENT + 2;

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(b: &Body) -> Vec<String> {
        b.lines.iter().map(Line::text).collect()
    }

    #[test]
    fn the_signs_go_and_the_words_stay() {
        let md = "# Title\n\nSome **bold**, `code`, *soft* and snake_case text with a [task](../item-kind/task.md) and [web](https://example.com/x).\n";
        let b = render(md, 80, "command");
        assert_eq!(b.title.as_deref(), Some("Title"));
        let t = texts(&b).join("\n");
        assert!(
            t.contains("Some bold, code, soft and snake_case text"),
            "{t}"
        );
        assert!(t.contains("task(records)"), "{t}");
        assert!(t.contains("(https://example.com/x)"), "{t}");
        assert!(!t.contains("**") && !t.contains('`') && !t.contains("]("));
    }

    #[test]
    fn code_lines_are_kept_exactly_and_never_wrapped() {
        let long = format!(
            "{{\"op\":\"create\",\"fields\":{{\"subject\":\"{}\"}}}}",
            "x ".repeat(60)
        );
        let md = format!("Text.\n\n```\n{long}\n  indented  line\n```\n");
        let b = render(&md, 40, "command");
        let t = texts(&b);
        assert!(t.contains(&format!("{}{long}", " ".repeat(INDENT))));
        assert!(t.contains(&format!("{}  indented  line", " ".repeat(INDENT))));
        assert!(
            b.lines
                .iter()
                .filter(|l| l.spans[0].0 == Style::Code)
                .count()
                == 2
        );
    }

    #[test]
    fn markers_and_comments_do_not_show() {
        let b = render("<!-- gem: a/b | c -->\n\ntext\n", 80, "x");
        assert_eq!(texts(&b).join("\n"), "       text");
    }

    #[test]
    fn a_table_is_aligned_when_it_fits_and_a_list_when_it_does_not() {
        let md = "| Field | What goes in it |\n|---|---|\n| `severity` | How bad it is: low, normal, high or critical |\n| `repro` | The steps |\n";
        let wide = texts(&render(md, 80, "x"));
        assert_eq!(wide[0].trim_end(), "       Field     What goes in it");
        assert_eq!(
            wide[1],
            "       severity  How bad it is: low, normal, high or critical"
        );
        let narrow = texts(&render(md, 22, "x"));
        assert_eq!(narrow[0], "       Field / What goes in it");
        assert_eq!(narrow[1], "       severity");
        assert!(narrow[2].starts_with("           How bad"), "{narrow:?}");
        // a pipe in backticks is not a cell edge
        let c = texts(&render("| a | b |\n|--|--|\n| `x|y` | z |\n", 80, "x"));
        assert!(
            c.iter().any(|l| l.contains("x|y") && l.contains('z')),
            "{c:?}"
        );
    }

    #[test]
    fn lists_hang_and_headings_are_capitals() {
        let md = "# T\n\n## See also\n\n- one two three four five six seven eight nine ten\n- second\n\n1. first\n2. next\n\n### sub\n\nBody.\n";
        let b = render(md, 30, "x");
        let t = texts(&b);
        assert!(t.contains(&"SEE ALSO".to_string()), "{t:?}");
        assert!(
            t.contains(&"       - one two three four".to_string()),
            "{t:?}"
        );
        assert!(
            t.contains(&"         five six seven eight".to_string()),
            "{t:?}"
        );
        assert!(t.contains(&"         nine ten".to_string()), "{t:?}");
        assert!(t.contains(&"       1. first".to_string()));
        assert!(t.contains(&"   sub".to_string()));
        let sub = b.anchors.iter().find(|a| a.title == "sub").unwrap();
        assert_eq!((sub.level, t[sub.out_line].as_str()), (3, "   sub"));
        assert_eq!(sub.src_line, 10);
    }

    #[test]
    fn control_characters_are_removed() {
        let b = render(
            "a\u{1b}[31mred\u{7}\u{202e}x\n\n```\nc\u{1b}[0m\td\n```\n",
            80,
            "x",
        );
        let t = texts(&b).join("\n");
        assert!(
            !t.chars().any(|c| c.is_control() && c != '\n' && c != '\t'),
            "{t:?}"
        );
        assert!(t.contains("a[31mred") && t.contains("c[0m\td"));
        assert_eq!(clean("a\r\nb\u{0}"), "a\nb");
    }

    #[test]
    fn a_long_word_stays_whole() {
        let url = "https://example.invalid/".to_string() + &"a".repeat(80);
        let t = texts(&render(&format!("See {url} now"), 40, "x"));
        assert!(t.contains(&format!("       {url}")), "{t:?}");
    }
}

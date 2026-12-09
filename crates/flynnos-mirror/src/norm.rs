//! The "formatting only" normaliser. For the F-series private copy a
//! difference counts as formatting when, and only when, it is one of the
//! classes below; any other difference is a content diff. Fenced code blocks
//! are never touched except for line endings.

use crate::parse::head::{parse_f_heading, print_f_heading};
use crate::text::lines;

/// One class of difference the normaliser forgives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FormatClass {
    /// `\r\n` becomes `\n`.
    Crlf,
    /// Spaces and tabs at the end of a line are removed.
    TrailingSpaces,
    /// A table row is re-spaced as `| a | b |`, cells trimmed.
    TableCells,
    /// A table separator row becomes `| --- | --- |`.
    TableSeparator,
    /// A run of blank lines becomes one.
    BlankRuns,
    /// The text ends with exactly one newline.
    FinalNewline,
    /// A decision heading is reprinted in canonical form (id padded to 3,
    /// `(when): title`).
    HeadingCanon,
}

impl FormatClass {
    /// Every class, in the order they are applied.
    pub const ALL: [FormatClass; 7] = [
        FormatClass::Crlf,
        FormatClass::TrailingSpaces,
        FormatClass::TableCells,
        FormatClass::TableSeparator,
        FormatClass::BlankRuns,
        FormatClass::FinalNewline,
        FormatClass::HeadingCanon,
    ];

    /// The name used in reports.
    pub fn name(self) -> &'static str {
        match self {
            FormatClass::Crlf => "crlf",
            FormatClass::TrailingSpaces => "trailing_spaces",
            FormatClass::TableCells => "table_cells",
            FormatClass::TableSeparator => "table_separator",
            FormatClass::BlankRuns => "blank_runs",
            FormatClass::FinalNewline => "final_newline",
            FormatClass::HeadingCanon => "heading_canon",
        }
    }
}

/// Apply every class.
pub fn norm_all(text: &str) -> String {
    norm_with(text, &FormatClass::ALL)
}

/// Apply only the listed classes (always in the fixed order of
/// [`FormatClass::ALL`]).
pub fn norm_with(text: &str, classes: &[FormatClass]) -> String {
    let has = |c: FormatClass| classes.contains(&c);
    let mut s = text.to_string();
    if has(FormatClass::Crlf) {
        s = s.replace("\r\n", "\n");
    }
    if [
        FormatClass::TrailingSpaces,
        FormatClass::TableCells,
        FormatClass::TableSeparator,
        FormatClass::HeadingCanon,
    ]
    .iter()
    .any(|c| has(*c))
    {
        s = map_lines(&s, |line| {
            let mut l = line.to_string();
            if has(FormatClass::TrailingSpaces) {
                l = l.trim_end_matches([' ', '\t']).to_string();
            }
            if has(FormatClass::TableCells) || has(FormatClass::TableSeparator) {
                l = table_line(
                    &l,
                    has(FormatClass::TableCells),
                    has(FormatClass::TableSeparator),
                );
            }
            if has(FormatClass::HeadingCanon) {
                l = canon_heading(&l);
            }
            l
        });
    }
    if has(FormatClass::BlankRuns) {
        s = collapse_blank_runs(&s);
    }
    if has(FormatClass::FinalNewline) && !s.is_empty() {
        s = s.trim_end_matches('\n').to_string();
        s.push('\n');
    }
    s
}

/// Rewrite every line outside a fence, keeping line endings as they are.
fn map_lines<F: FnMut(&str) -> String>(s: &str, mut f: F) -> String {
    let mut out = String::with_capacity(s.len());
    for l in lines(s) {
        let has_nl = l.end > l.start && s.as_bytes()[l.end - 1] == b'\n';
        if l.in_fence {
            out.push_str(&s[l.start..l.end]);
            continue;
        }
        out.push_str(&f(l.text));
        if has_nl {
            out.push('\n');
        }
    }
    out
}

fn collapse_blank_runs(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_blank = false;
    for l in lines(s) {
        let blank = !l.in_fence && l.text.trim().is_empty() && !l.text.contains('\r');
        if blank && prev_blank {
            continue;
        }
        out.push_str(&s[l.start..l.end]);
        prev_blank = blank;
    }
    out
}

fn is_sep_cell(c: &str) -> bool {
    let c = c.trim();
    let c = c.strip_prefix(':').unwrap_or(c);
    let c = c.strip_suffix(':').unwrap_or(c);
    !c.is_empty() && c.bytes().all(|b| b == b'-')
}

/// Re-space a markdown table row; keep any leading indent.
fn table_line(line: &str, cells_on: bool, sep_on: bool) -> String {
    let indent_len = line.len() - line.trim_start().len();
    let (indent, rest) = line.split_at(indent_len);
    if !rest.starts_with('|') || !rest.trim_end().ends_with('|') || rest.trim() == "|" {
        return line.to_string();
    }
    let body = rest.trim_end();
    let body = &body[1..body.len() - 1];
    let mut cells: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'|') {
            cur.push_str("\\|");
            chars.next();
        } else if c == '|' {
            cells.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    cells.push(cur);
    let is_sep = cells.iter().all(|c| is_sep_cell(c));
    if is_sep {
        if !sep_on {
            return line.to_string();
        }
        let n = cells.len();
        return format!("{indent}| {} |", vec!["---"; n].join(" | "));
    }
    if !cells_on {
        return line.to_string();
    }
    let trimmed: Vec<&str> = cells.iter().map(|c| c.trim()).collect();
    format!("{indent}| {} |", trimmed.join(" | "))
}

/// Reprint a `## F-n ...` heading in canonical form; other lines unchanged.
fn canon_heading(line: &str) -> String {
    let Some(h) = line.strip_prefix("## ") else {
        return line.to_string();
    };
    match parse_f_heading(h) {
        Some(p) => format!(
            "## {}",
            print_f_heading(p.n, p.kind, p.stamp.as_ref(), &p.title)
        ),
        None => line.to_string(),
    }
}

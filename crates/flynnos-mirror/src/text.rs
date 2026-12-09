//! Line helpers shared by every parser: lossless line splitting with fence
//! tracking, so a `## ` line inside a code block never counts as a heading.

/// One line of a source text, borrowed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Line<'a> {
    /// The line without its `\n` (a `\r` before it stays in the text).
    pub text: &'a str,
    /// Byte offset of the first byte of the line.
    pub start: usize,
    /// Byte offset just past the line's `\n` (or the end of the source).
    pub end: usize,
    /// True for lines inside a fenced block, fence lines included.
    pub in_fence: bool,
}

/// Split `src` into lines, keeping exact byte offsets so any run of lines can
/// be sliced back out of `src` unchanged.
pub(crate) fn lines(src: &str) -> Vec<Line<'_>> {
    let mut out = Vec::new();
    let mut open: Option<char> = None;
    let mut pos = 0;
    while pos < src.len() {
        let rest = &src[pos..];
        let (text, end) = match rest.find('\n') {
            Some(i) => (&rest[..i], pos + i + 1),
            None => (rest, src.len()),
        };
        let fence = fence_char(text);
        let in_fence = match (open, fence) {
            (None, Some(c)) => {
                open = Some(c);
                true
            }
            (Some(o), Some(c)) if o == c && is_closing_fence(text) => {
                open = None;
                true
            }
            (Some(_), _) => true,
            (None, None) => false,
        };
        out.push(Line {
            text,
            start: pos,
            end,
            in_fence,
        });
        pos = end;
    }
    out
}

fn fence_char(line: &str) -> Option<char> {
    let t = line.trim_start();
    if t.starts_with("```") {
        Some('`')
    } else if t.starts_with("~~~") {
        Some('~')
    } else {
        None
    }
}

fn is_closing_fence(line: &str) -> bool {
    let t = line.trim();
    let Some(c) = t.chars().next() else {
        return false;
    };
    (c == '`' || c == '~') && t.chars().all(|x| x == c)
}

/// The text of a level-2 heading line (`## text`), if this line is one.
pub(crate) fn h2<'a>(line: &Line<'a>) -> Option<&'a str> {
    if line.in_fence {
        return None;
    }
    line.text.strip_prefix("## ")
}

/// 1-based line number of byte offset `off` in `src`.
pub(crate) fn line_of(src: &str, off: usize) -> usize {
    src[..off.min(src.len())].matches('\n').count() + 1
}

/// Split `src` into a preamble and sections. A section starts at every line
/// for which `starts` is true. Returns the byte ranges; together they tile
/// `src` exactly (the preamble may be empty).
pub(crate) fn split_sections<F>(src: &str, mut starts: F) -> (usize, Vec<(usize, usize)>)
where
    F: FnMut(&Line<'_>) -> bool,
{
    let ls = lines(src);
    let begins: Vec<usize> = ls.iter().filter(|l| starts(l)).map(|l| l.start).collect();
    let first = begins.first().copied().unwrap_or(src.len());
    let mut ranges = Vec::with_capacity(begins.len());
    for (i, b) in begins.iter().enumerate() {
        let e = begins.get(i + 1).copied().unwrap_or(src.len());
        ranges.push((*b, e));
    }
    (first, ranges)
}

/// Split a heading section into (heading text without `\n`, the rest). The
/// rest starts right after the heading line's `\n`. `None` if the section is
/// only a heading line with no newline (cannot be rendered back exactly).
pub(crate) fn heading_and_rest(section: &str) -> Option<(&str, &str)> {
    let i = section.find('\n')?;
    Some((&section[..i], &section[i + 1..]))
}

/// Parse a balanced `( ... )` group starting at the first `(` of `s`. Returns
/// the inner text and the byte index just past the closing `)` (or the end of
/// `s` when it never closes).
pub(crate) fn paren_group(s: &str) -> Option<(&str, usize)> {
    let open = s.find('(')?;
    let mut depth = 0usize;
    for (i, c) in s[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    let close = open + i;
                    return Some((&s[open + 1..close], close + 1));
                }
            }
            _ => {}
        }
    }
    Some((&s[open + 1..], s.len()))
}

/// True when `s` starts with `YYYY-MM-DD`.
pub(crate) fn starts_with_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 10
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
}

/// Parse a run of ASCII digits at the start of `s`: (value, rest).
pub(crate) fn leading_number(s: &str) -> Option<(u32, &str)> {
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    if n == 0 {
        return None;
    }
    let v = s[..n].parse().ok()?;
    Some((v, &s[n..]))
}

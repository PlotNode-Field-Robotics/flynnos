//! Laying text out for the reader: wrapping and the article's lines.

use super::data::{Article, Related};
use crate::theme::Role;
use crate::view::{Line, Span};

/// What a link on the page points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A stored file of the article (index into `files`).
    File(usize),
    /// Another article.
    Article(String),
    /// Something else (a ticket, an asset, a URL).
    Other(String),
}

/// One link on the page and the line it is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub line: usize,
    pub target: Target,
}

/// Terminal cells one character takes (std only: the common wide and
/// zero-width ranges, not the whole Unicode table).
pub fn cell_width(c: char) -> usize {
    match c as u32 {
        0x0300..=0x036F | 0x200B..=0x200F | 0x2060 | 0xFE00..=0xFE0F | 0x20D0..=0x20FF => 0,
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// The cells of a string.
pub fn text_width(s: &str) -> usize {
    s.chars().map(cell_width).sum()
}

/// Words wrapped to `w` cells; blank lines kept. A word longer than a line
/// is split where the line ends.
pub fn wrap(text: &str, w: usize) -> Vec<String> {
    let w = w.max(8);
    let mut out = Vec::new();
    for raw in text.lines() {
        if raw.trim().is_empty() {
            out.push(String::new());
            continue;
        }
        let indent: String = raw.chars().take_while(|c| *c == ' ').take(w / 2).collect();
        let mut cur = indent.clone();
        for word in raw.split_whitespace() {
            let room = w.saturating_sub(text_width(&indent)).max(1);
            // a word that cannot fit on any line is cut into line-sized pieces
            let mut pieces: Vec<String> = Vec::new();
            if text_width(word) > room {
                let mut p = String::new();
                for c in word.chars() {
                    if text_width(&p) + cell_width(c) > room {
                        pieces.push(std::mem::take(&mut p));
                    }
                    p.push(c);
                }
                pieces.push(p);
            } else {
                pieces.push(word.to_owned());
            }
            for piece in pieces {
                let add = text_width(&piece) + usize::from(!cur.trim().is_empty());
                if text_width(&cur) + add > w && !cur.trim().is_empty() {
                    out.push(std::mem::replace(&mut cur, indent.clone()));
                }
                if !cur.trim().is_empty() {
                    cur.push(' ');
                }
                cur.push_str(&piece);
            }
        }
        out.push(cur);
    }
    out
}

fn dim(s: impl Into<String>) -> Span {
    Span::new(s, Role::TextDim)
}

fn head(s: &str) -> Line {
    vec![Span::bold(s.to_owned(), Role::Accent)]
}

fn size(n: u64) -> String {
    if n >= 1 << 20 {
        format!("{:.1} MB", n as f64 / f64::from(1u32 << 20))
    } else if n >= 1 << 10 {
        format!("{} KB", n >> 10)
    } else {
        format!("{n} B")
    }
}

/// The article's page: its lines, and where the links are. `labels` are the
/// hint labels by link index (empty when hints are off), `typed` what has
/// been typed of one.
pub fn article_page(
    a: &Article,
    related: &[Related],
    w: usize,
    labels: &[(usize, String)],
    typed: &str,
) -> (Vec<Line>, Vec<Slot>) {
    let mut lines: Vec<Line> = Vec::new();
    let mut slots: Vec<Slot> = Vec::new();
    let label_of = |i: usize| labels.iter().find(|(k, _)| *k == i).map(|(_, l)| l.clone());
    // a link line: the hint label (when on) then the text
    let link = |lines: &mut Vec<Line>, slots: &mut Vec<Slot>, t: Target, body: Vec<Span>| {
        let i = slots.len();
        let mut l: Line = Vec::new();
        match label_of(i) {
            Some(lab) => {
                let live = lab.starts_with(typed);
                l.push(Span::bold(
                    format!("{lab} "),
                    if live { Role::Warn } else { Role::TextMuted },
                ));
            }
            None => l.push(Span::new("  ", Role::Text)),
        }
        l.extend(body);
        slots.push(Slot {
            line: lines.len(),
            target: t,
        });
        lines.push(l);
    };

    if !a.why.is_empty() {
        for t in wrap(&a.why, w) {
            lines.push(vec![Span::new(t, Role::TextSoft)]);
        }
        lines.push(Vec::new());
    }
    if !a.applies.is_empty() {
        lines.push(vec![
            dim("applies to · "),
            Span::new(a.applies.clone(), Role::Text),
        ]);
    }
    if !a.tags.is_empty() {
        lines.push(vec![
            dim("tags · "),
            Span::new(a.tags.join(", "), Role::Text),
        ]);
    }
    if !a.applies.is_empty() || !a.tags.is_empty() {
        lines.push(Vec::new());
    }
    if !a.need.is_empty() {
        lines.push(head("YOU'LL NEED"));
        for n in &a.need {
            lines.push(vec![Span::new(format!("  {n}"), Role::Text)]);
        }
        lines.push(Vec::new());
    }
    if !a.files.is_empty() {
        lines.push(head("FILES"));
        for (i, f) in a.files.iter().enumerate() {
            let mut b = vec![Span::new(f.name.clone(), Role::Text)];
            let mut note = format!(" · {}", size(f.size));
            if f.versions > 1 {
                note += &format!(" · {} versions", f.versions);
            }
            if !f.caption.is_empty() {
                note += &format!(" · {}", f.caption);
            }
            b.push(dim(note));
            link(&mut lines, &mut slots, Target::File(i), b);
        }
        lines.push(Vec::new());
    }
    if !a.claims.is_empty() {
        lines.push(head("CLAIMS"));
        for c in &a.claims {
            let role = match c.mark {
                super::data::Mark::Disputed => Role::Warn,
                super::data::Mark::Tested => Role::Accent,
                _ => Role::TextSoft,
            };
            let mut first = true;
            for t in wrap(&c.text, w.saturating_sub(16)) {
                let mut l = if first {
                    vec![Span::new(
                        format!("{} {:<11} ", c.mark.glyph(), c.mark.label()),
                        role,
                    )]
                } else {
                    vec![Span::new(" ".repeat(14), Role::Text)]
                };
                l.push(Span::new(t, Role::Text));
                lines.push(l);
                first = false;
            }
            let mut by = Vec::new();
            if !c.applies.is_empty() {
                by.push(c.applies.clone());
            }
            if !c.source.is_empty() {
                by.push(c.source.clone());
            }
            if !by.is_empty() {
                lines.push(vec![dim(format!("{}{}", " ".repeat(14), by.join(" · ")))]);
            }
        }
        lines.push(Vec::new());
    }
    if !a.body.is_empty() {
        lines.push(head("BODY"));
        for t in wrap(&a.body, w) {
            lines.push(vec![Span::new(t, Role::Text)]);
        }
        lines.push(Vec::new());
    }
    if !a.links.is_empty() {
        lines.push(head("LINKED"));
        for l in &a.links {
            let t = if l.target.starts_with("CDX-") {
                Target::Article(l.target.clone())
            } else {
                Target::Other(l.target.clone())
            };
            link(
                &mut lines,
                &mut slots,
                t,
                vec![
                    Span::new(l.target.clone(), Role::Accent),
                    dim(format!("  {}", l.title)),
                ],
            );
        }
        lines.push(Vec::new());
    }
    if !a.notes.is_empty() {
        lines.push(head("NOTES"));
        for t in wrap(&a.notes, w) {
            lines.push(vec![Span::new(t, Role::TextSoft)]);
        }
        lines.push(Vec::new());
    }
    if !related.is_empty() {
        lines.push(head("POSSIBLY RELATED"));
        for r in related {
            link(
                &mut lines,
                &mut slots,
                Target::Article(r.id.clone()),
                vec![
                    Span::new(r.id.clone(), Role::Accent),
                    Span::new(format!("  {}", r.title), Role::Text),
                    dim(format!("  ({})", r.why)),
                ],
            );
        }
        lines.push(Vec::new());
    }
    if lines.is_empty() {
        lines.push(vec![dim("(empty article)")]);
    }
    (lines, slots)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_letters_count_two_and_long_words_split() {
        for l in wrap("日本語日本語日本語 ok", 10) {
            assert!(text_width(&l) <= 10, "{l}");
        }
        let l = wrap(&"x".repeat(50), 20);
        assert!(
            l.len() >= 3 && l.iter().all(|x| text_width(x) <= 20),
            "{l:?}"
        );
        assert_eq!(wrap("a b\n\nc", 20), ["a b", "", "c"]);
    }
}

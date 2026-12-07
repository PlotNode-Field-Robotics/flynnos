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

/// Words wrapped to `w` cells; blank lines kept.
pub fn wrap(text: &str, w: usize) -> Vec<String> {
    let w = w.max(8);
    let mut out = Vec::new();
    for raw in text.lines() {
        if raw.trim().is_empty() {
            out.push(String::new());
            continue;
        }
        let indent: String = raw.chars().take_while(|c| *c == ' ').collect();
        let mut cur = indent.clone();
        for word in raw.split_whitespace() {
            let add = word.chars().count() + usize::from(!cur.trim().is_empty());
            if cur.chars().count() + add > w && !cur.trim().is_empty() {
                out.push(std::mem::replace(&mut cur, indent.clone()));
            }
            if !cur.trim().is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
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

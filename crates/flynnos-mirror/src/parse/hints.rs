//! Supersede hints found in decision text: `supersedes F-n`,
//! `superseded by D-n`, `replaces D-n`. A hint that names a whole decision of
//! the same series becomes a link; one that names a part becomes an
//! `amends` entry; anything else goes on the "look at these" list.

use std::fmt;

/// A decision id in one of the two series.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeriesId {
    /// `'F'` or `'D'`.
    pub series: char,
    pub n: u32,
}

impl fmt::Display for SeriesId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{:03}", self.series, self.n)
    }
}

/// What a hint resolved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// `newer` supersedes the whole of `older` (same series).
    Link { newer: SeriesId, older: SeriesId },
    /// `by` changes only a part of `target`; `part` is the text as written
    /// (`D-020 item 32`, `F-004.5`).
    Amend {
        by: SeriesId,
        target: SeriesId,
        part: String,
    },
    /// Could not be resolved mechanically; a person looks.
    Look { reason: String },
}

/// One hint with where it was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    /// The decision whose text holds the hint.
    pub source: SeriesId,
    /// 1-based line within the scanned text.
    pub line: usize,
    /// The phrase that matched, with a little context.
    pub snippet: String,
    pub outcome: Outcome,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dir {
    /// source supersedes the target (`supersedes`, `replaces`).
    Newer,
    /// the target supersedes the source (`superseded by`).
    Older,
}

const KEYWORDS: [(&str, Dir); 3] = [
    ("superseded by", Dir::Older),
    ("supersedes", Dir::Newer),
    ("replaces", Dir::Newer),
];

/// Scan `text` (the whole section of decision `source`) for hints.
pub fn scan(source: SeriesId, text: &str) -> Vec<Hint> {
    let mut out: Vec<Hint> = Vec::new();
    for (ln, line) in text.lines().enumerate() {
        let lower = line.to_ascii_lowercase();
        for (kw, dir) in KEYWORDS {
            let mut from = 0;
            while let Some(i) = lower[from..].find(kw) {
                let at = from + i;
                from = at + kw.len();
                let boundary = at == 0 || !lower.as_bytes()[at - 1].is_ascii_alphanumeric();
                if !boundary {
                    continue;
                }
                let after = &line[from..];
                let Some((target, tail)) = take_ref(after.trim_start()) else {
                    continue;
                };
                let snippet: String = line[at..].chars().take(60).collect();
                let outcome = resolve(source, dir, target, tail, after.trim_start());
                let Some(outcome) = outcome else { continue };
                let hint = Hint {
                    source,
                    line: ln + 1,
                    snippet,
                    outcome,
                };
                if !out.iter().any(|h| h.outcome == hint.outcome) {
                    out.push(hint);
                }
            }
        }
    }
    out
}

/// Read `F-012` or `D-7` at the start of `s`; returns the id and the rest.
fn take_ref(s: &str) -> Option<(SeriesId, &str)> {
    let series = s.chars().next().filter(|c| matches!(c, 'F' | 'D'))?;
    let rest = s[1..].strip_prefix('-')?;
    let (n, rest) = crate::text::leading_number(rest)?;
    Some((SeriesId { series, n }, rest))
}

fn resolve(
    source: SeriesId,
    dir: Dir,
    target: SeriesId,
    tail: &str,
    full: &str,
) -> Option<Outcome> {
    if target == source {
        return None;
    }
    // A part named right after the id: `.5`, ` item 32`, ` #4`.
    let part = part_of(tail);
    let partial = {
        let t = tail.trim_start();
        t.starts_with("in part") || t.starts_with("partly") || t.starts_with("partially")
    };
    let compound = {
        let t = tail.trim_start();
        t.starts_with('/')
            || t.starts_with("and ")
            || t.starts_with("or ")
            || t.starts_with(", D-")
            || t.starts_with(", F-")
            || t.starts_with("'s")
            || t.starts_with("’s")
    };
    if let Some(p) = part {
        return Some(match dir {
            Dir::Newer => Outcome::Amend {
                by: source,
                target,
                part: format!("{}{}", target_text(full), p),
            },
            Dir::Older => Outcome::Look {
                reason: format!("{source} is superseded in part by {target}"),
            },
        });
    }
    if compound || partial {
        return Some(Outcome::Look {
            reason: format!("{source} names {target} inside a list, a possessive or a partial"),
        });
    }
    if source.series != target.series {
        return Some(Outcome::Look {
            reason: format!("{source} and {target} are in different series"),
        });
    }
    Some(match dir {
        Dir::Newer => Outcome::Link {
            newer: source,
            older: target,
        },
        Dir::Older => Outcome::Link {
            newer: target,
            older: source,
        },
    })
}

/// The reference as written in `full` (`D-020`, not padded).
fn target_text(full: &str) -> String {
    let n_len = full[2..].bytes().take_while(u8::is_ascii_digit).count();
    full[..2 + n_len].to_string()
}

/// A part reference right after an id, without the leading id: `.5`,
/// ` item 32`, ` items 3 and 4`.
fn part_of(tail: &str) -> Option<String> {
    if let Some(r) = tail.strip_prefix('.')
        && r.starts_with(|c: char| c.is_ascii_digit())
    {
        let n = 1 + r
            .bytes()
            .take_while(|b| b.is_ascii_digit() || *b == b'.')
            .count();
        return Some(tail[..n].trim_end_matches('.').to_string());
    }
    let t = tail.trim_start();
    for w in ["items", "item", "rules", "rule", "point", "part", "#", "§"] {
        let Some(r) = t.strip_prefix(w) else { continue };
        let word = w.starts_with(|c: char| c.is_ascii_alphabetic());
        // A word must stand alone ("partly" and "items" are not "part"/"item").
        if word
            && !(r.is_empty() || r.starts_with(|c: char| c.is_whitespace() || c.is_ascii_digit()))
        {
            continue;
        }
        return Some(format!(" {w}{}", number_run(r)));
    }
    None
}

/// The numbers (and joining `and` / `or`) at the start of `r`, as written
/// with a leading space (` 3 and 4`); empty when `r` does not start with one.
fn number_run(r: &str) -> String {
    let mut out = String::new();
    let mut pending = String::new();
    for tok in r.split_whitespace() {
        let bare = tok.trim_end_matches([',', ';', '.', ')']);
        if !bare.is_empty() && bare.bytes().all(|b| b.is_ascii_digit()) {
            out.push_str(&pending);
            out.push(' ');
            out.push_str(bare);
            pending.clear();
            if tok.ends_with(['.', ';', ')']) {
                break;
            }
        } else if matches!(bare, "and" | "or" | "&") && !out.is_empty() {
            pending.push(' ');
            pending.push_str(bare);
        } else {
            break;
        }
    }
    out
}

/// Hints over a whole F-series file: each decision's body and its addenda,
/// with the decision as the source.
pub fn scan_f_file(file: &crate::model::FFile) -> Vec<Hint> {
    let mut out = Vec::new();
    for d in &file.decisions {
        let src = SeriesId {
            series: 'F',
            n: d.n,
        };
        out.extend(scan(src, &d.body));
        for a in &d.addenda {
            out.extend(scan(src, &a.body));
        }
    }
    out
}

/// Hints over a whole D-series file. A group's own record is scanned without
/// its member rows (each member is scanned as itself).
pub fn scan_d_file(file: &crate::model::DFile) -> Vec<Hint> {
    let mut out = Vec::new();
    for d in &file.decisions {
        let src = SeriesId {
            series: 'D',
            n: d.n,
        };
        let mut text = d.md.clone();
        if d.group_last.is_some() {
            for m in file.decisions.iter().filter(|m| m.group_of == Some(d.n)) {
                text = text.replacen(&m.md, "", 1);
            }
        }
        out.extend(scan(src, &text));
        for a in &d.addenda {
            out.extend(scan(src, &a.md));
        }
    }
    out
}

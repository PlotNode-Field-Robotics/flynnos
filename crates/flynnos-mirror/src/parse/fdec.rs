//! The F series (`## F-n (when): title`, plus addenda and clarifications).

use super::head::{FHead, parse_f_heading};
use super::words::words_refs;
use crate::model::{FAddendum, FDecision, FFile, ParseError, WordsRef};
use crate::text::{h2, heading_and_rest, line_of, split_sections};

fn is_f_heading(text: &str) -> bool {
    text.strip_prefix("F-")
        .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
}

/// Parse a decisions file of the F series. Every `## F-<digits>` line outside
/// a code block starts a section; the section text after the heading line is
/// kept verbatim. Addenda attach to their decision wherever they sit.
pub fn parse_f_file(src: &str) -> Result<FFile, ParseError> {
    let (first, ranges) = split_sections(src, |l| h2(l).is_some_and(is_f_heading));
    let mut file = FFile {
        preamble: src[..first].to_string(),
        ..FFile::default()
    };
    let mut last_words: Option<String> = None;
    let mut pending_add: Vec<(usize, FHead, FAddendumBody)> = Vec::new();
    for (pos, (a, b)) in ranges.into_iter().enumerate() {
        let line = line_of(src, a);
        let sec = &src[a..b];
        let (heading, body) = heading_and_rest(sec).ok_or(ParseError::HeadingAtEof { line })?;
        let text = heading.trim_end_matches('\r');
        let head = parse_f_heading(&text[3..]).ok_or_else(|| ParseError::Heading {
            line,
            text: text.to_string(),
        })?;
        let pos = u32::try_from(pos).unwrap_or(u32::MAX);
        // Thread the "same source" pointer through the document in order.
        let words = words_refs(body, &mut last_words);
        if head.kind.is_some() {
            pending_add.push((
                line,
                head,
                FAddendumBody {
                    body: body.to_string(),
                    pos,
                    words,
                },
            ));
            continue;
        }
        if file.decisions.iter().any(|d| d.n == head.n) {
            return Err(ParseError::Duplicate {
                line,
                id: format!("F-{:03}", head.n),
            });
        }
        file.decisions.push(FDecision {
            n: head.n,
            stamp: head.stamp,
            title: head.title,
            words,
            body: body.to_string(),
            file_pos: Some(pos),
            addenda: Vec::new(),
        });
    }
    for (line, head, add) in pending_add {
        let Some(parent) = file.decisions.iter_mut().find(|d| d.n == head.n) else {
            return Err(ParseError::Orphan {
                line,
                id: format!("F-{:03}", head.n),
            });
        };
        let Some(kind) = head.kind else { continue };
        parent.addenda.push(FAddendum {
            kind,
            stamp: head.stamp,
            title: head.title,
            body: add.body,
            file_pos: Some(add.pos),
            words: add.words,
        });
    }
    Ok(file)
}

struct FAddendumBody {
    body: String,
    pos: u32,
    words: Vec<WordsRef>,
}

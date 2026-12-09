//! The D series: the legacy decision log. Stored losslessly: each section's
//! heading line and body are kept verbatim, so the renderer can give the file
//! back byte for byte.

use super::head::{DHead, parse_d_heading};
use crate::model::{DAddendum, DFile, LegacyDecision, ParseError, Warning};
use crate::text::{h2, heading_and_rest, leading_number, line_of, lines, split_sections};

fn is_d_heading(text: &str) -> bool {
    text.strip_prefix("D-")
        .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
}

/// Parse the D-series file. Sections start at every `## D-<digits>` line
/// outside a code block, so other `##` headings stay inside the previous
/// section's text. Group headings (`D-120 .. D-135`) become one record that
/// holds the group's text, plus one member record per table row or bullet.
pub fn parse_d_file(src: &str) -> Result<DFile, ParseError> {
    let (first, ranges) = split_sections(src, |l| h2(l).is_some_and(is_d_heading));
    let mut file = DFile {
        preamble: src[..first].to_string(),
        ..DFile::default()
    };
    let mut adds: Vec<(usize, DHead, DAddendum)> = Vec::new();
    for (pos, (a, b)) in ranges.into_iter().enumerate() {
        let line = line_of(src, a);
        let (heading, md) =
            heading_and_rest(&src[a..b]).ok_or(ParseError::HeadingAtEof { line })?;
        let head = parse_d_heading(&heading[3..]).ok_or_else(|| ParseError::Heading {
            line,
            text: heading.to_string(),
        })?;
        let pos = u32::try_from(pos).unwrap_or(u32::MAX);
        if head.status_update {
            let add = DAddendum {
                heading: heading.to_string(),
                md: md.to_string(),
                title: head.title.clone(),
                stamp: head.stamp.clone(),
                file_pos: pos,
            };
            adds.push((line, head, add));
            continue;
        }
        push_unique(&mut file, line, head.n)?;
        file.decisions.push(LegacyDecision {
            n: head.n,
            heading: heading.to_string(),
            md: md.to_string(),
            title: head.title,
            stamp: head.stamp,
            group_last: head.last,
            group_of: None,
            addenda: Vec::new(),
            file_pos: pos,
        });
        if let Some(last) = head.last {
            let n = head.n;
            let members = group_members(md, n, last, pos);
            for m in members {
                push_unique(&mut file, line, m.n)?;
                file.decisions.push(m);
            }
            let missing: Vec<u32> = (n + 1..=last)
                .filter(|k| !file.decisions.iter().any(|d| d.n == *k))
                .collect();
            if !missing.is_empty() {
                file.warnings.push(Warning {
                    line,
                    message: format!(
                        "group D-{n:03} .. D-{last:03}: no row or bullet for {} id(s)",
                        missing.len()
                    ),
                });
            }
        }
    }
    for (line, head, add) in adds {
        let Some(parent) = file
            .decisions
            .iter_mut()
            .find(|d| d.n == head.n && d.group_of.is_none())
        else {
            return Err(ParseError::Orphan {
                line,
                id: format!("D-{:03}", head.n),
            });
        };
        parent.addenda.push(add);
    }
    Ok(file)
}

fn push_unique(file: &mut DFile, line: usize, n: u32) -> Result<(), ParseError> {
    if file.decisions.iter().any(|d| d.n == n) {
        return Err(ParseError::Duplicate {
            line,
            id: format!("D-{n:03}"),
        });
    }
    Ok(())
}

/// Members of a group heading found in its body: table rows whose first cell
/// is `D-n`, and `- **D-n:** text` bullets (with their indented lines).
fn group_members(md: &str, head: u32, last: u32, pos: u32) -> Vec<LegacyDecision> {
    let ls = lines(md);
    let mut out: Vec<LegacyDecision> = Vec::new();
    let mut i = 0;
    while i < ls.len() {
        let l = ls[i];
        if l.in_fence {
            i += 1;
            continue;
        }
        let t = l.text.trim_start();
        if let Some((n, title)) = table_member(t)
            && n > head
            && n <= last
        {
            out.push(member(n, head, title, &md[l.start..l.end], pos));
        } else if let Some((n, title)) = bullet_member(t)
            && n > head
            && n <= last
        {
            let mut end = l.end;
            let mut j = i + 1;
            while j < ls.len()
                && ls[j].text.starts_with([' ', '\t'])
                && !ls[j].text.trim().is_empty()
            {
                end = ls[j].end;
                j += 1;
            }
            out.push(member(n, head, title, &md[l.start..end], pos));
            i = j;
            continue;
        }
        i += 1;
    }
    out
}

fn member(n: u32, head: u32, title: String, md: &str, pos: u32) -> LegacyDecision {
    LegacyDecision {
        n,
        heading: String::new(),
        md: md.to_string(),
        title,
        stamp: None,
        group_last: None,
        group_of: Some(head),
        addenda: Vec::new(),
        file_pos: pos,
    }
}

/// `| D-121 | short name | ... |` gives (121, "short name").
fn table_member(t: &str) -> Option<(u32, String)> {
    let t = t.strip_prefix('|')?;
    let mut cells = t.split('|');
    let id = cells.next()?.trim();
    let n = id.strip_prefix("D-").and_then(|r| {
        let (n, rest) = leading_number(r)?;
        rest.is_empty().then_some(n)
    })?;
    let title = cells.next().map_or(String::new(), |c| c.trim().to_string());
    Some((n, title))
}

/// `- **D-148:** text` gives (148, "text").
fn bullet_member(t: &str) -> Option<(u32, String)> {
    let r = t.strip_prefix("- **D-")?;
    let (n, rest) = leading_number(r)?;
    let text = rest.strip_prefix(":**")?;
    Some((n, text.trim().to_string()))
}

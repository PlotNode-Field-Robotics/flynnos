//! The rules draft: section 1, one table per group (`### W. title`).

use crate::model::{Rule, RuleGroup, RulesDoc, Warning};
use crate::text::lines;

const LETTERS: &str = "WDCSHAT";
const OPEN_MARK: &str = "**[open";

/// Parse the group tables of the rules draft. Anything outside the group
/// tables is ignored; a row that does not fit goes to `warnings`.
pub fn parse_rules_draft(src: &str) -> RulesDoc {
    let mut doc = RulesDoc::default();
    let mut current: Option<usize> = None;
    for (i, l) in lines(src).iter().enumerate() {
        if l.in_fence {
            continue;
        }
        let t = l.text.trim_end_matches('\r');
        if t.starts_with("## ") {
            current = None;
            continue;
        }
        if let Some(h) = t.strip_prefix("### ") {
            current = group_heading(h).map(|(letter, title)| {
                doc.groups.push(RuleGroup {
                    letter,
                    title,
                    rules: Vec::new(),
                });
                doc.groups.len() - 1
            });
            continue;
        }
        let Some(g) = current else { continue };
        let cells = split_row(t);
        let Some(code) = cells.first().filter(|c| c.starts_with("RULE-")) else {
            continue;
        };
        let letter = doc.groups[g].letter;
        match row(code, &cells, letter) {
            Ok(rule) => doc.groups[g].rules.push(rule),
            Err(message) => doc.warnings.push(Warning {
                line: i + 1,
                message,
            }),
        }
    }
    doc
}

fn group_heading(h: &str) -> Option<(char, String)> {
    let mut chars = h.chars();
    let letter = chars.next().filter(|c| LETTERS.contains(*c))?;
    let rest = chars.as_str().strip_prefix(". ")?;
    Some((letter, rest.trim().to_string()))
}

/// Split a table row on unescaped `|`, trimming cells and unescaping `\|`.
fn split_row(line: &str) -> Vec<String> {
    let t = line.trim();
    let Some(t) = t.strip_prefix('|') else {
        return Vec::new();
    };
    let t = t.strip_suffix('|').unwrap_or(t);
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'|') {
            cur.push('|');
            chars.next();
        } else if c == '|' {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

fn row(code: &str, cells: &[String], letter: char) -> Result<Rule, String> {
    if cells.len() != 5 {
        return Err(format!("{code}: expected 5 cells, found {}", cells.len()));
    }
    let want = format!("RULE-{letter}-");
    if !code.starts_with(&want) {
        return Err(format!("{code}: not in group {letter}"));
    }
    let (text, text_open) = split_open(&cells[1]);
    let (sources, src_open) = split_open(&cells[4]);
    let open_note = src_open.or(text_open);
    Ok(Rule {
        code: code.to_string(),
        group: letter,
        decisions: decision_ids(&sources),
        text,
        scope: cells[2].clone(),
        strength_raw: cells[3].clone(),
        sources,
        open_note,
    })
}

/// Cut a trailing `**[open ...]**` marker off a cell.
fn split_open(cell: &str) -> (String, Option<String>) {
    match cell.find(OPEN_MARK) {
        Some(i) => (
            cell[..i].trim_end().to_string(),
            Some(cell[i..].trim().to_string()),
        ),
        None => (cell.to_string(), None),
    }
}

/// `F-069.3` and `D-174` tokens, in order, unique. Ids are three digits and
/// must not sit inside a longer word (`RULE-D-01` is not a decision).
pub fn decision_ids(s: &str) -> Vec<String> {
    let b = s.as_bytes();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i + 5 <= b.len() {
        let head = matches!(b[i], b'F' | b'D') && b[i + 1] == b'-';
        let prev_ok = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'-');
        if head && prev_ok && b[i + 2..i + 5].iter().all(u8::is_ascii_digit) {
            let mut end = i + 5;
            if end < b.len() && b[end].is_ascii_digit() {
                i += 1;
                continue;
            }
            if end + 1 < b.len() && b[end] == b'.' && b[end + 1].is_ascii_digit() {
                end += 1;
                while end < b.len() && b[end].is_ascii_digit() {
                    end += 1;
                }
            }
            let id = s[i..end].to_string();
            if !out.contains(&id) {
                out.push(id);
            }
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

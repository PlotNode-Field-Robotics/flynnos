//! Splitters for the four instruction files. Every byte of a file belongs to
//! exactly one section, so joining the sections gives the file back.

use crate::model::{InstrFile, Instruction};
use crate::text::{Line, lines};

/// Split an instruction file into sections.
///
/// * `RULES.md`: every `##` and `###` heading starts a section.
/// * `STANDING-ORDERS.md`: every `##` heading starts a section.
/// * `AGENTS.md`: every top-level numbered item (`N. ` at column 0).
/// * `CLAUDE.md`: one section.
///
/// Text before the first start is the section `head`. Codes are `R5`, `P1`,
/// `SO-1`, `AGENTS-9`; a heading with no id gets a slug of its title. Codes
/// are made unique within the file.
pub fn parse_instructions(file: InstrFile, src: &str) -> Vec<Instruction> {
    if src.is_empty() {
        return Vec::new();
    }
    let ls = lines(src);
    let mut starts: Vec<(usize, String)> = Vec::new();
    for l in &ls {
        if l.in_fence {
            continue;
        }
        if let Some(code) = section_code(file, l) {
            starts.push((l.start, code));
        }
    }
    if file == InstrFile::Claude {
        starts.clear();
    }
    let mut cuts: Vec<(usize, String)> = Vec::new();
    if starts.first().is_none_or(|(s, _)| *s > 0) {
        let code = if file == InstrFile::Claude {
            "CLAUDE"
        } else {
            "head"
        };
        cuts.push((0, code.to_string()));
    }
    cuts.extend(starts);
    let mut used: Vec<String> = Vec::new();
    let mut out = Vec::with_capacity(cuts.len());
    for (i, (a, code)) in cuts.iter().enumerate() {
        let b = cuts.get(i + 1).map_or(src.len(), |c| c.0);
        let code = unique(&mut used, code);
        out.push(Instruction {
            file,
            code,
            md: src[*a..b].to_string(),
            file_pos: u32::try_from(i).unwrap_or(u32::MAX),
        });
    }
    out
}

fn unique(used: &mut Vec<String>, code: &str) -> String {
    let mut c = code.to_string();
    let mut k = 2;
    while used.contains(&c) {
        c = format!("{code}-{k}");
        k += 1;
    }
    used.push(c.clone());
    c
}

fn section_code(file: InstrFile, l: &Line<'_>) -> Option<String> {
    let t = l.text;
    match file {
        InstrFile::Rules => {
            let h = t.strip_prefix("### ").or_else(|| t.strip_prefix("## "))?;
            Some(code_of_heading(h))
        }
        InstrFile::StandingOrders => t.strip_prefix("## ").map(code_of_heading),
        InstrFile::Agents => {
            let n = t.bytes().take_while(u8::is_ascii_digit).count();
            (n > 0 && t[n..].starts_with(". ")).then(|| format!("AGENTS-{}", &t[..n]))
        }
        InstrFile::Claude => None,
    }
}

/// `R5. title` gives `R5`; `SO-1: title (date)` gives `SO-1`; otherwise a slug.
fn code_of_heading(h: &str) -> String {
    let h = h.trim();
    let letters = h.bytes().take_while(u8::is_ascii_uppercase).count();
    if (1..=3).contains(&letters) {
        let mut end = letters;
        if h[end..].starts_with('-') {
            end += 1;
        }
        let digits = h[end..].bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            end += digits;
            if h[end..].starts_with(|c: char| c.is_ascii_lowercase())
                && !h[end + 1..].starts_with(|c: char| c.is_ascii_alphanumeric())
            {
                end += 1;
            }
            let after = &h[end..];
            if after.is_empty() || after.starts_with(['.', ':', ' ']) {
                return h[..end].to_string();
            }
        }
    }
    slug(h)
}

fn slug(h: &str) -> String {
    let mut s = String::new();
    for c in h.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
        if s.len() >= 40 {
            break;
        }
    }
    let s = s.trim_end_matches('-').to_string();
    if s.is_empty() {
        "section".to_string()
    } else {
        s
    }
}

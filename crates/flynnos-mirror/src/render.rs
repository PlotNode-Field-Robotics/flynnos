//! Renderers: the inverse of the parsers. The same code serves the importer's
//! round-trip check and the nightly copy, so both sides of every comparison
//! come from one place.

use crate::model::{DFile, FDecision, Instruction, LegacyDecision, Rule, RuleGroup, RulesDoc};
use crate::parse::head::print_f_heading;

/// The D-series file: `preamble`, then every record by `file_pos` (heading
/// line, newline, `md`, and its status updates at their own positions).
/// Group members are not printed: their text is inside the group's record.
/// The chain has no record for the preamble, so the caller supplies it.
pub fn render_d_file(preamble: &str, decisions: &[LegacyDecision]) -> String {
    enum E<'a> {
        Dec(&'a LegacyDecision),
        Add(&'a crate::model::DAddendum),
    }
    let mut entries: Vec<(u32, E<'_>)> = Vec::new();
    for d in decisions.iter().filter(|d| d.group_of.is_none()) {
        entries.push((d.file_pos, E::Dec(d)));
        for a in &d.addenda {
            entries.push((a.file_pos, E::Add(a)));
        }
    }
    entries.sort_by_key(|(pos, _)| *pos);
    let mut out = String::from(preamble);
    for (_, e) in entries {
        let (h, md) = match e {
            E::Dec(d) => (&d.heading, &d.md),
            E::Add(a) => (&a.heading, &a.md),
        };
        out.push_str(h);
        out.push('\n');
        out.push_str(md);
    }
    out
}

/// Render a [`DFile`] back (its own preamble).
pub fn render_d(file: &DFile) -> String {
    render_d_file(&file.preamble, &file.decisions)
}

/// The F-series private copy: `header`, then decisions and their addenda.
/// Positioned sections come first in file order; new decisions (no
/// `file_pos`) follow by id, each with its addenda; a new addendum of a
/// positioned decision goes right after the last positioned section of that
/// decision. A body that does not end in a newline gets one.
pub fn render_f_file(header: &str, decisions: &[FDecision]) -> String {
    let mut entries: Vec<((u64, u32, u32), String)> = Vec::new();
    for d in decisions {
        let block_max = d
            .file_pos
            .into_iter()
            .chain(d.addenda.iter().filter_map(|a| a.file_pos))
            .max();
        let (dk, anchor) = match d.file_pos {
            Some(p) => ((u64::from(p), 0, 0), block_max.map_or(0, u64::from)),
            None => ((u64::MAX, d.n, 0), u64::MAX),
        };
        entries.push((
            dk,
            section(
                &print_f_heading(d.n, None, d.stamp.as_ref(), &d.title),
                &d.body,
            ),
        ));
        for (i, a) in d.addenda.iter().enumerate() {
            let key = match a.file_pos {
                Some(p) => (u64::from(p), 0, 0),
                None => (anchor, d.n, 1 + u32::try_from(i).unwrap_or(0)),
            };
            entries.push((
                key,
                section(
                    &print_f_heading(d.n, Some(a.kind), a.stamp.as_ref(), &a.title),
                    &a.body,
                ),
            ));
        }
    }
    entries.sort_by_key(|e| e.0);
    let mut out = String::from(header);
    for (_, text) in entries {
        out.push_str(&text);
    }
    out
}

fn section(heading: &str, body: &str) -> String {
    let mut s = format!("## {heading}\n{body}");
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// An instruction file: the sections joined by `file_pos`.
pub fn render_instructions(sections: &[Instruction]) -> String {
    let mut v: Vec<&Instruction> = sections.iter().collect();
    v.sort_by_key(|s| s.file_pos);
    v.iter().map(|s| s.md.as_str()).collect()
}

/// One rules-draft table row.
pub fn render_rule_row(r: &Rule) -> String {
    let esc = |s: &str| s.replace('|', "\\|");
    let mut sources = esc(&r.sources);
    if let Some(o) = &r.open_note {
        if !sources.is_empty() {
            sources.push(' ');
        }
        sources.push_str(&esc(o));
    }
    format!(
        "| {} | {} | {} | {} | {} |",
        r.code,
        esc(&r.text),
        esc(&r.scope),
        r.strength_raw,
        sources
    )
}

/// The group tables of the rules draft (heading, header row, rows), the
/// inverse of `parse_rules_draft` for the part it reads.
pub fn render_rules_tables(doc: &RulesDoc) -> String {
    let mut out = String::new();
    for g in &doc.groups {
        out.push_str(&render_group(g));
    }
    out
}

fn render_group(g: &RuleGroup) -> String {
    let mut s = format!(
        "### {}. {}\n\n| id | text | scope | strength | sources |\n|---|---|---|---|---|\n",
        g.letter, g.title
    );
    for r in &g.rules {
        s.push_str(&render_rule_row(r));
        s.push('\n');
    }
    s.push('\n');
    s
}

/// Owner words: the parts joined in order (byte exact).
pub fn render_words(parts: &[&str]) -> String {
    parts.concat()
}

/// A log day after the switch: the article body, then one section per
/// checkpoint or handoff of that day.
pub fn render_log_day(body: &str, sections: &[LogSection]) -> String {
    let mut out = String::from(body);
    for s in sections {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.is_empty() && !out.ends_with("\n\n") {
            out.push('\n');
        }
        out.push_str(&format!("## {} {} ({})\n", s.hhmm, s.summary, s.agent));
    }
    out
}

/// One checkpoint or handoff line of a log day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogSection {
    /// Home-zone `HH:MM`.
    pub hhmm: String,
    pub summary: String,
    pub agent: String,
}

/// An open or answered question ticket for `docs/questions.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionRecord {
    /// The ticket id, `FT-123`.
    pub id: String,
    pub title: String,
    pub answered: bool,
    /// The question text (any Markdown: see [`render_questions`]).
    pub body: String,
    /// The answer, when answered.
    pub answer: Option<String>,
}

/// Render `docs/questions.md`: a fixed title, then one section per question:
/// `## FT-123: title`, a `Status:` line, a blank line, the body, and for an
/// answered one `Answer:` plus the answer. This file's format is the copy's
/// own (new in Stage 3); `parse_questions` reads it back. A line of the body
/// or answer that would read as one of those markers (`## ...` or `Answer:`
/// after a blank line) gets a `\` in front, which the parser takes off.
pub fn render_questions(qs: &[QuestionRecord]) -> String {
    let mut out = String::from("# Questions\n\n");
    for q in qs {
        out.push_str(&format!(
            "## {}: {}\nStatus: {}\n\n{}\n",
            q.id,
            q.title,
            if q.answered { "answered" } else { "open" },
            escape_markers(q.body.trim_end_matches('\n'), true)
        ));
        if let Some(a) = &q.answer {
            out.push_str(&format!(
                "\nAnswer:\n{}\n",
                escape_markers(a.trim_end_matches('\n'), false)
            ));
        }
        out.push('\n');
    }
    out
}

/// Whether `line` is a section marker of `docs/questions.md`, or one already
/// escaped (so a real leading `\` survives the round trip).
fn is_marker(line: &str) -> bool {
    let l = line.trim_start_matches('\\');
    l.starts_with("## ") || l == "Answer:"
}

/// Run `f` over every line of `text` that follows a blank line (`first`:
/// whether the first line does), the only places a marker counts.
fn map_after_blank(text: &str, first: bool, f: impl Fn(&str) -> String) -> String {
    let mut after_blank = first;
    let lines: Vec<String> = text
        .split('\n')
        .map(|l| {
            let out = if after_blank { f(l) } else { l.to_string() };
            after_blank = l.is_empty();
            out
        })
        .collect();
    lines.join("\n")
}

fn escape_markers(text: &str, first: bool) -> String {
    map_after_blank(text, first, |l| {
        if is_marker(l) {
            format!("\\{l}")
        } else {
            l.to_string()
        }
    })
}

fn unescape_markers(text: &str, first: bool) -> String {
    map_after_blank(text, first, |l| match l.strip_prefix('\\') {
        Some(rest) if is_marker(rest) => rest.to_string(),
        _ => l.to_string(),
    })
}

/// Inverse of [`render_questions`]. Returns `None` for text that is not in
/// that format.
pub fn parse_questions(src: &str) -> Option<Vec<QuestionRecord>> {
    let rest = src.strip_prefix("# Questions\n\n")?;
    let mut out = Vec::new();
    if rest.is_empty() {
        return Some(out);
    }
    let rest = rest.strip_prefix("## ")?;
    // only the last section still has its closing blank line; an empty body
    // ends in one of its own
    let rest = rest
        .strip_suffix("\n\n")
        .or_else(|| rest.strip_suffix('\n'))
        .unwrap_or(rest);
    for sec in rest.split("\n\n## ") {
        let (head, tail) = sec.split_once('\n')?;
        let (id, title) = head.split_once(": ")?;
        let tail = tail.strip_prefix("Status: ")?;
        let (status, tail) = tail.split_once("\n\n")?;
        let answered = match status {
            "open" => false,
            "answered" => true,
            _ => return None,
        };
        let (body, answer) = match tail.split_once("\n\nAnswer:\n") {
            Some((b, a)) => (unescape_markers(b, true), Some(unescape_markers(a, false))),
            None => (unescape_markers(tail, true), None),
        };
        out.push(QuestionRecord {
            id: id.to_string(),
            title: title.to_string(),
            answered,
            body,
            answer,
        });
    }
    Some(out)
}

/// Render an [`FFile`](crate::model::FFile) back (its own preamble).
pub fn render_f(file: &crate::model::FFile) -> String {
    render_f_file(&file.preamble, &file.decisions)
}

//! The two exit checks of the nightly copy (C1 chain fidelity, C2 parser
//! fidelity) as pure functions over text.

use crate::diff::{classes_between, unified_diff};
use crate::manifest::{Fidelity, OwnedKind, classify};
use crate::model::{InstrFile, ParseError};
use crate::norm::{FormatClass, norm_all};
use crate::parse::{parse_d_file, parse_f_file, parse_instructions, parse_pending};
use crate::render::{parse_questions, render_d, render_f, render_instructions, render_questions};

/// How two texts compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Byte for byte the same.
    Identical,
    /// Different, but only by these formatting classes.
    Formatting(Vec<FormatClass>),
    /// A real difference: the unified diff (of the normalised texts where
    /// formatting is forgiven).
    Content(String),
}

impl Verdict {
    /// True for [`Identical`](Verdict::Identical) and
    /// [`Formatting`](Verdict::Formatting).
    pub fn is_ok(&self) -> bool {
        !matches!(self, Verdict::Content(_))
    }

    /// `identical`, `formatting` or `content`.
    pub fn label(&self) -> &'static str {
        match self {
            Verdict::Identical => "identical",
            Verdict::Formatting(_) => "formatting",
            Verdict::Content(_) => "content",
        }
    }
}

/// Compare `repo` with `rendered` under a path's fidelity.
pub fn compare(fidelity: Fidelity, repo: &str, rendered: &str) -> Verdict {
    if repo == rendered {
        return Verdict::Identical;
    }
    match fidelity {
        Fidelity::ByteExact => Verdict::Content(unified_diff("repo", "rendered", repo, rendered)),
        Fidelity::Formatting => {
            let (a, b) = (norm_all(repo), norm_all(rendered));
            if a == b {
                Verdict::Formatting(classes_between(repo, rendered))
            } else {
                Verdict::Content(unified_diff("repo", "rendered", &a, &b))
            }
        }
    }
}

/// `render(parse(text))` for the kind of file `path` is.
pub fn render_by_path(path: &str, text: &str) -> Result<String, ParseError> {
    let kind = classify(path).ok_or_else(|| ParseError::NotOwned(path.to_string()))?;
    Ok(match kind {
        OwnedKind::Instruction(f) => render_instructions(&parse_instructions(f, text)),
        OwnedKind::LegacyDecisions => render_d(&parse_d_file(text)?),
        OwnedKind::FlynnDecisions => render_f(&parse_f_file(text)?),
        OwnedKind::Pending | OwnedKind::OpenQuestions => {
            // Archived whole; parse it so a future parse failure shows here.
            let _ = parse_pending(text);
            text.to_string()
        }
        OwnedKind::Questions => {
            let qs = parse_questions(text).ok_or_else(|| ParseError::Heading {
                line: 1,
                text: "docs/questions.md is not in the copy's format".to_string(),
            })?;
            render_questions(&qs)
        }
        OwnedKind::Words | OwnedKind::Component | OwnedKind::Log => text.to_string(),
    })
}

/// C2, parser fidelity: the repo file against `render(parse(repo file))`.
pub fn c2_parser_fidelity(path: &str, repo_text: &str) -> Result<Verdict, ParseError> {
    let kind = classify(path).ok_or_else(|| ParseError::NotOwned(path.to_string()))?;
    let rendered = render_by_path(path, repo_text)?;
    Ok(compare(kind.fidelity(), repo_text, &rendered))
}

/// C1, chain fidelity: what the chain renders against `render(parse(repo
/// file))`. Always byte exact.
pub fn c1_chain_fidelity(
    path: &str,
    chain_render: &str,
    repo_text: &str,
) -> Result<Verdict, ParseError> {
    let from_repo = render_by_path(path, repo_text)?;
    Ok(compare(Fidelity::ByteExact, &from_repo, chain_render))
}

/// The instruction file for a path, if it is one.
pub fn instruction_file(path: &str) -> Option<InstrFile> {
    InstrFile::from_name(path)
}

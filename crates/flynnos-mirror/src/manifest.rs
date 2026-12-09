//! The manifest of paths the nightly copy owns (and so may overwrite). Every
//! other path of the design repo stays hand-written and is never touched.

use crate::model::InstrFile;

/// What an owned path is rendered from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnedKind {
    /// One of the four instruction files.
    Instruction(InstrFile),
    /// `docs/decisions.md`, the D series.
    LegacyDecisions,
    /// `docs/decisions-flynnos.md`, the F series private copy.
    FlynnDecisions,
    /// `docs/decisions-pending.md`.
    Pending,
    /// `docs/open-questions.md`.
    OpenQuestions,
    /// `docs/questions.md`, question tickets created after the import.
    Questions,
    /// A file under `docs/source/`: owner words, kept as bytes.
    Words,
    /// A file under `docs/components/`.
    Component,
    /// A file under `docs/log/`.
    Log,
}

/// How strictly the parser round trip is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fidelity {
    /// `render(parse(file))` must equal the file byte for byte.
    ByteExact,
    /// Equal after the formatting normaliser (`norm_all`).
    Formatting,
}

impl OwnedKind {
    pub fn fidelity(self) -> Fidelity {
        match self {
            OwnedKind::FlynnDecisions => Fidelity::Formatting,
            _ => Fidelity::ByteExact,
        }
    }
}

/// Owned paths that name one file.
pub const OWNED_FILES: [&str; 9] = [
    "RULES.md",
    "STANDING-ORDERS.md",
    "AGENTS.md",
    "CLAUDE.md",
    "docs/decisions.md",
    "docs/decisions-flynnos.md",
    "docs/decisions-pending.md",
    "docs/open-questions.md",
    "docs/questions.md",
];

/// Owned directories: every file below them is owned.
pub const OWNED_DIRS: [&str; 3] = ["docs/source/", "docs/components/", "docs/log/"];

/// Classify a repo-relative path (forward slashes). `None` means the copy
/// must not touch it. Paths with `..`, a leading `/`, a backslash or an
/// empty segment are never owned.
pub fn classify(path: &str) -> Option<OwnedKind> {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return None;
    }
    if let Some(f) = InstrFile::from_name(path) {
        return Some(OwnedKind::Instruction(f));
    }
    match path {
        "docs/decisions.md" => return Some(OwnedKind::LegacyDecisions),
        "docs/decisions-flynnos.md" => return Some(OwnedKind::FlynnDecisions),
        "docs/decisions-pending.md" => return Some(OwnedKind::Pending),
        "docs/open-questions.md" => return Some(OwnedKind::OpenQuestions),
        "docs/questions.md" => return Some(OwnedKind::Questions),
        _ => {}
    }
    if path.starts_with("docs/source/") {
        Some(OwnedKind::Words)
    } else if path.starts_with("docs/components/") {
        Some(OwnedKind::Component)
    } else if path.starts_with("docs/log/") {
        Some(OwnedKind::Log)
    } else {
        None
    }
}

/// True when the copy owns `path`.
pub fn is_owned(path: &str) -> bool {
    classify(path).is_some()
}

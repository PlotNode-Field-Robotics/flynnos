//! The plain structs this crate owns. They carry exactly what the importer
//! stores and the renderer needs; the record types of `flynnos-records` map
//! onto them field by field (see the PR notes).

/// A parse note for the "look at these" list of the import report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    /// 1-based line in the parsed text.
    pub line: usize,
    pub message: String,
}

/// Why a file could not be parsed. Any error means the file is not owned by
/// the mirror yet: the run fails and nothing is pushed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// A heading that looks like a decision heading but does not fit a form.
    Heading { line: usize, text: String },
    /// An addendum or status update whose decision is not in the file.
    Orphan { line: usize, id: String },
    /// The same decision id twice.
    Duplicate { line: usize, id: String },
    /// A section that is only a heading line with no newline after it.
    HeadingAtEof { line: usize },
    /// A file name the instruction splitter does not know.
    UnknownFile(String),
    /// No parser or renderer for this path.
    NotOwned(String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Heading { line, text } => {
                write!(f, "line {line}: unparsed heading: {text}")
            }
            ParseError::Orphan { line, id } => {
                write!(f, "line {line}: addendum without its decision {id}")
            }
            ParseError::Duplicate { line, id } => write!(f, "line {line}: duplicate {id}"),
            ParseError::HeadingAtEof { line } => {
                write!(
                    f,
                    "line {line}: heading is the last line and has no newline"
                )
            }
            ParseError::UnknownFile(n) => write!(f, "unknown instruction file {n}"),
            ParseError::NotOwned(p) => write!(f, "not an owned path: {p}"),
        }
    }
}

impl std::error::Error for ParseError {}

/// The date and time part of a heading, `(2026-12-05 17:30)` or
/// `(2026-11-30 19:46, Name)`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Stamp {
    /// `YYYY-MM-DD` when the group starts with one.
    pub date: Option<String>,
    /// Everything after the date up to the comma (or the end), trimmed:
    /// `17:30`, `21:07-21:12`, `~19:00-19:10 UTC`, or empty.
    pub when: String,
    /// The text after the first comma (legacy decisions only), trimmed.
    pub who: Option<String>,
}

impl Stamp {
    /// Parse the inside of a heading's parenthesis group. `split_who` is true
    /// for legacy decision headings, where a comma separates the author.
    pub fn parse(inner: &str, split_who: bool) -> Stamp {
        let inner = inner.trim();
        let (date, rest) = if crate::text::starts_with_date(inner) {
            (Some(inner[..10].to_string()), inner[10..].trim())
        } else {
            (None, inner)
        };
        if split_who && let Some((w, who)) = rest.split_once(',') {
            return Stamp {
                date,
                when: w.trim().to_string(),
                who: Some(who.trim().to_string()),
            };
        }
        Stamp {
            date,
            when: rest.to_string(),
            who: None,
        }
    }

    /// `HH:MM` when the time part is a plain clock time (a decision's `When`).
    pub fn time(&self) -> Option<&str> {
        let b = self.when.as_bytes();
        let ok = b.len() == 5
            && b[..2].iter().all(u8::is_ascii_digit)
            && b[2] == b':'
            && b[3..].iter().all(u8::is_ascii_digit);
        ok.then_some(self.when.as_str())
    }

    /// The time part when it is not a clean `HH:MM` (a range, `~`, a zone):
    /// the record's `when_text`.
    pub fn when_text(&self) -> Option<&str> {
        if self.when.is_empty() || self.time().is_some() {
            None
        } else {
            Some(&self.when)
        }
    }

    /// The text that goes between the parentheses.
    pub fn inner(&self) -> String {
        let mut s = String::new();
        if let Some(d) = &self.date {
            s.push_str(d);
        }
        if !self.when.is_empty() {
            if !s.is_empty() {
                s.push(' ');
            }
            s.push_str(&self.when);
        }
        if let Some(w) = &self.who {
            s.push_str(", ");
            s.push_str(w);
        }
        s
    }
}

/// A pointer from a decision to owner words: `docs/source/<file>` and the
/// `HH:MM` anchors named next to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordsRef {
    pub file: String,
    pub anchors: Vec<String>,
}

/// `addendum` or `clarification` (F series).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddKind {
    Addendum,
    Clarification,
}

impl AddKind {
    pub fn word(self) -> &'static str {
        match self {
            AddKind::Addendum => "addendum",
            AddKind::Clarification => "clarification",
        }
    }
}

/// An `F-n addendum` or `F-n clarification` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FAddendum {
    pub kind: AddKind,
    pub stamp: Option<Stamp>,
    pub title: String,
    /// Everything after the heading line, verbatim.
    pub body: String,
    /// Ordinal among the file's sections; `None` for a new one.
    pub file_pos: Option<u32>,
    pub words: Vec<WordsRef>,
}

/// One `## F-n (when): title` section of the F series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FDecision {
    pub n: u32,
    pub stamp: Option<Stamp>,
    pub title: String,
    /// Everything after the heading line up to the next section, verbatim.
    pub body: String,
    /// Ordinal among the file's sections; `None` for a decision made after the
    /// import (rendered after the positioned ones, by id).
    pub file_pos: Option<u32>,
    pub words: Vec<WordsRef>,
    pub addenda: Vec<FAddendum>,
}

/// A parsed F-series file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FFile {
    /// Text before the first decision heading, verbatim.
    pub preamble: String,
    pub decisions: Vec<FDecision>,
    pub warnings: Vec<Warning>,
}

/// A `## D-n status update (...)` section of the D series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DAddendum {
    /// The heading line without its newline, verbatim.
    pub heading: String,
    /// Everything after the heading line, verbatim.
    pub md: String,
    pub title: String,
    pub stamp: Option<Stamp>,
    pub file_pos: u32,
}

/// One decision of the D series (or one member of a group heading).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyDecision {
    pub n: u32,
    /// The heading line without its newline, verbatim. For a group member: empty.
    pub heading: String,
    /// Everything after the heading line, verbatim. For a group member: its
    /// table row or bullet.
    pub md: String,
    pub title: String,
    pub stamp: Option<Stamp>,
    /// Last id of a group heading (`D-120 .. D-135`): this record holds the
    /// group's whole text.
    pub group_last: Option<u32>,
    /// The first id of the group this record is a member of.
    pub group_of: Option<u32>,
    pub addenda: Vec<DAddendum>,
    /// Ordinal among the file's sections (members share their group's).
    pub file_pos: u32,
}

/// A parsed D-series file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DFile {
    /// Text before the first decision heading, verbatim. The chain has no
    /// record for it: whoever renders must supply it (see `render_d_file`).
    pub preamble: String,
    /// In file order; group members follow their group's record.
    pub decisions: Vec<LegacyDecision>,
    pub warnings: Vec<Warning>,
}

/// The four chained instruction files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum InstrFile {
    Rules,
    StandingOrders,
    Agents,
    Claude,
}

impl InstrFile {
    pub const ALL: [InstrFile; 4] = [
        InstrFile::Rules,
        InstrFile::StandingOrders,
        InstrFile::Agents,
        InstrFile::Claude,
    ];

    /// The file name, also the record's `file` enum value.
    pub fn name(self) -> &'static str {
        match self {
            InstrFile::Rules => "RULES.md",
            InstrFile::StandingOrders => "STANDING-ORDERS.md",
            InstrFile::Agents => "AGENTS.md",
            InstrFile::Claude => "CLAUDE.md",
        }
    }

    pub fn from_name(name: &str) -> Option<InstrFile> {
        InstrFile::ALL.into_iter().find(|f| f.name() == name)
    }
}

/// One section of an instruction file; every byte of the file belongs to
/// exactly one section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instruction {
    pub file: InstrFile,
    /// `R5`, `SO-1`, `AGENTS-9`, `head`, or a slug; unique within the file.
    pub code: String,
    /// The section's bytes, heading included.
    pub md: String,
    pub file_pos: u32,
}

/// Rule strength as the rules draft writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strength {
    Safety,
    Must,
    Should,
}

/// One row of the rules draft (`rule` record, minus the state fields).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// `RULE-S-01`, `RULE-D-01b`.
    pub code: String,
    /// The group letter, one of `WDCSHAT`.
    pub group: char,
    pub text: String,
    pub scope: String,
    /// The strength cell as written: `must`, `should` or `must*`.
    pub strength_raw: String,
    /// The sources cell without a trailing open marker.
    pub sources: String,
    /// A trailing `**[open: ...]**` marker (the "needs Flynn" flag), as written.
    pub open_note: Option<String>,
    /// Decision ids named in `sources` (`F-069.3`, `D-174`), in order, unique.
    pub decisions: Vec<String>,
}

impl Rule {
    /// `must*` is a safety rule.
    pub fn strength(&self) -> Option<Strength> {
        match self.strength_raw.as_str() {
            "must*" => Some(Strength::Safety),
            "must" => Some(Strength::Must),
            "should" => Some(Strength::Should),
            _ => None,
        }
    }
}

/// A group table of the rules draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleGroup {
    pub letter: char,
    /// The heading text after `### X. `.
    pub title: String,
    pub rules: Vec<Rule>,
}

/// The rules draft's section 1.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RulesDoc {
    pub groups: Vec<RuleGroup>,
    pub warnings: Vec<Warning>,
}

impl RulesDoc {
    pub fn rules(&self) -> impl Iterator<Item = &Rule> {
        self.groups.iter().flat_map(|g| g.rules.iter())
    }
}

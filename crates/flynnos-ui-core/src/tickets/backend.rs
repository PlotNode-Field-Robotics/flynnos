//! The data trait the tickets view talks through. The methods are the MCP
//! tools of `tickets-spec.md` §8 in typed form: `find`, `get`, `plan` +
//! `apply` (every write, undo included), `comment`, `release`. PORTAL's
//! client over MCP implements it; tests use [`crate::tickets::FakeBackend`].
//!
//! The view adds no write path of its own: everything that changes state is
//! a [`Op`] list sent to `plan` and then `apply` (spec §11).

use std::fmt;

use super::data::{Row, Ticket, Value};

/// A refused call: the closed codes of spec §8.3, with the server's `fix`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendError {
    pub code: String,
    pub message: String,
    pub fix: Option<String>,
    /// A `conflict` over real field overlap: what each field is now and who
    /// wrote it (spec 2, per-field conflicts).
    pub overlap: Vec<Overlap>,
}

/// One field both sides changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overlap {
    pub field: String,
    /// The value at the version the edit started from.
    pub original: String,
    pub current: String,
    pub by: String,
    pub at: String,
    pub reason: Option<String>,
}

impl BackendError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        BackendError {
            code: code.to_string(),
            message: message.into(),
            fix: None,
            overlap: Vec::new(),
        }
    }

    #[must_use]
    pub fn overlap(mut self, o: Vec<Overlap>) -> Self {
        self.overlap = o;
        self
    }

    #[must_use]
    pub fn fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)?;
        if let Some(fix) = &self.fix {
            write!(f, " ({fix})")?;
        }
        Ok(())
    }
}

impl std::error::Error for BackendError {}

pub type Result<T> = std::result::Result<T, BackendError>;

/// Open, closed or both (`find.state`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateFilter {
    Open,
    Closed,
    Any,
}

impl StateFilter {
    pub fn label(self) -> &'static str {
        match self {
            StateFilter::Open => "open",
            StateFilter::Closed => "closed",
            StateFilter::Any => "any",
        }
    }

    pub fn next(self) -> StateFilter {
        match self {
            StateFilter::Open => StateFilter::Closed,
            StateFilter::Closed => StateFilter::Any,
            StateFilter::Any => StateFilter::Open,
        }
    }
}

/// How a filter term compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmp {
    Eq,
    Not,
    Lt,
    Gt,
    /// The field contains the text (lists, tags, text).
    Has,
}

/// One `field:value` filter term. Any column can be a field, stored or
/// computed (`overdue`, `lane`, `ready`, `urgency`...).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Term {
    pub field: String,
    pub cmp: Cmp,
    pub value: String,
}

/// A sort key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SortKey {
    pub field: String,
    pub desc: bool,
}

/// A `find` query (spec §8.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub state: StateFilter,
    pub terms: Vec<Term>,
    /// Full-text over subject, body and comments (sensitive excluded).
    pub text: String,
    pub order: Vec<SortKey>,
    pub group_by: Option<String>,
    pub limit: usize,
}

impl Default for Query {
    fn default() -> Self {
        Query {
            state: StateFilter::Open,
            terms: Vec::new(),
            text: String::new(),
            order: vec![SortKey {
                field: "urgency".into(),
                desc: true,
            }],
            group_by: None,
            limit: 500,
        }
    }
}

/// A plan op the view sends (spec §8.2). Version-pinned where the spec
/// says so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Update {
        id: String,
        version: u32,
        set: Vec<(String, Value)>,
        unset: Vec<String>,
        reason: Option<String>,
    },
    Close {
        id: String,
        version: u32,
        status: Option<String>,
        resolution: String,
    },
    Reopen {
        id: String,
        version: u32,
    },
    Create {
        kind: String,
        fields: Vec<(String, Value)>,
    },
    Link {
        from: String,
        ty: String,
        to: String,
    },
    Unlink {
        link: String,
    },
    /// Asks the owner a question about a ticket: creates a `question` that
    /// blocks `on` and sets a waiting `on` ticket to waiting on the owner
    /// (spec section 8.2 `ask`).
    Ask {
        on: String,
        subject: String,
        choices: Vec<String>,
        recommendation: Option<String>,
    },
    /// The owner answers a question (spec 8.2.1): closes it `answered` and
    /// clears the wait on the tickets it blocked. Owner only (F-025).
    Answer {
        id: String,
        version: u32,
        answer: String,
    },
    /// Saves the current query as a view (`VW-n`, spec 8.5).
    SaveView {
        name: String,
        query: Query,
        shared: bool,
    },
    DeleteView {
        id: String,
    },
    Undo {
        receipt: String,
    },
}

/// A saved view: the built-ins (`inbox`, `ready`, `overdue`,
/// `waiting-on-owner`) and the owner's own `VW-n`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedView {
    /// `VW-n`, or the built-in's name.
    pub id: String,
    pub name: String,
    pub query: Query,
    pub builtin: bool,
    pub shared: bool,
}

/// What `plan` returns: a preview and the knock-on effects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub plan_id: String,
    /// One line per change, `FT-88 priority: normal → high`.
    pub rows: Vec<String>,
    /// Effects beyond the edited field: a close, tickets unblocked, a kind
    /// change, a claim ended. A plan with none applies at once; with some it
    /// is shown first (F-020 #3).
    pub knock_ons: Vec<String>,
    pub warnings: Vec<String>,
    /// The claim an owner edit would end (`claude`).
    pub ends_claim: Option<String>,
    /// Stale edits re-planned on the head because nothing they want changed:
    /// `FT-88 v4 → v7 (planned changed meanwhile)`.
    pub replanned: Vec<String>,
}

impl Plan {
    /// Whether the person must see this plan before it applies.
    pub fn needs_preview(&self) -> bool {
        !self.knock_ons.is_empty() || self.ends_claim.is_some()
    }
}

/// What `apply` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    /// `rc-N`.
    pub id: String,
    pub summary: String,
    /// Ids the apply created.
    pub created: Vec<String>,
}

/// What the link / asset picker searches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickKind {
    /// Tickets (`FT-n`).
    Ticket,
    /// Assets (`AS-n`).
    Asset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickItem {
    pub id: String,
    pub label: String,
}

/// The tickets service as the view sees it.
pub trait TicketsBackend {
    /// Whether this connection is the verified owner. Only the owner may
    /// write an `answer` (F-025), so the question panel's Send is disabled
    /// when this is false (an agent connection such as PORTAL's `portal`
    /// over MCP, until the owner path exists).
    fn is_owner(&self) -> bool {
        false
    }
    /// The saved views, built-ins first.
    fn views(&mut self) -> Result<Vec<SavedView>>;
    /// Captures ideas, one per subject, in one call (at most 200). Written
    /// at once with a receipt (spec 8.1 `capture`).
    fn capture(&mut self, subjects: &[String]) -> Result<Receipt>;
    /// Today's date in the home zone (`2026-12-06`).
    fn today(&self) -> String;
    /// The list: `find` with the columns of [`Row`].
    fn find(&mut self, query: &Query) -> Result<Vec<Row>>;
    /// One whole ticket (`get view=full` with links, attachments, comments).
    fn get(&mut self, id: &str) -> Result<Ticket>;
    /// Live category codes (`area` or `area.sub`).
    fn categories(&mut self) -> Result<Vec<String>>;
    /// Searches tickets or assets by id or words, for the picker.
    fn pick(&mut self, kind: PickKind, text: &str) -> Result<Vec<PickItem>>;
    /// Previews ops without writing.
    fn plan(&mut self, ops: &[Op]) -> Result<Plan>;
    /// Applies a plan; returns the receipt that `Op::Undo` takes.
    fn apply(&mut self, plan_id: &str) -> Result<Receipt>;
    /// Appends a comment (written straight away, never undone).
    fn comment(&mut self, id: &str, body: &str) -> Result<Receipt>;
    /// The owner releases a claim without its token (spec §8.2.2).
    fn release(&mut self, id: &str, reason: &str) -> Result<Receipt>;
    /// Moves Flynn's seen markers forward (`apply mark_seen`, inline, no
    /// plan, never conflicts, not undoable; spec 11.4). `None` = every
    /// ticket. Returns how many markers moved.
    fn mark_seen(&mut self, ids: Option<&[String]>) -> Result<usize>;
}

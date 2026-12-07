//! The data trait the tickets view talks through. The methods are the MCP
//! tools of `tickets-spec.md` §8 in typed form: `find`, `get`, `plan` +
//! `apply` (every write, undo included), `comment`, `release`. PORTAL's
//! client over MCP implements it; tests use [`crate::tickets::FakeBackend`].
//!
//! The view adds no write path of its own: everything that changes state is
//! a [`Op`] list sent to `plan` and then `apply` (spec §11).
//!
//! # Contract for the real client
//!
//! - Every write (`apply`, `comment`, `release`, and the later `capture` and
//!   `mark_seen`) takes an `idempotency_key` (spec 8.1). The view makes one
//!   per plan and reuses it on a retry, so a replay answers with the first
//!   receipt.
//! - `plan` returns `plan_id`, `expires_in_s`, `preview`, `effects` and
//!   `warnings` (spec 8.1). **Spec gap:** the spec has no "needs a look"
//!   flag. The view derives it ([`Plan::needs_preview`]): any knock-on line,
//!   an ended claim, or a warning. A real client fills `knock_ons` from the
//!   `preview` lines that touch something other than the edited fields (a
//!   close, an unblock, a kind change, a spawned copy) and from `effects`.
//!   A plan that expired or whose knock-ons changed (`plan_expired`,
//!   `plan_not_found`, or `conflict` at `apply`) is planned again and shown
//!   again, never applied unseen.
//! - Agents must give a `reason` when they change an owner-set field
//!   (KR-001) and when they close a question (F-026). Every op here carries
//!   `reason`; the view stamps one naming the action.
//! - `release` takes `claims: [{claim, token?}]`; a token-less release is for
//!   the owner only (spec 8.2.2).
//! - `find` returns one page: `rows`, `count`, `next_cursor`, `truncated`.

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

/// A claim to release (`release.claims[]`). The token is the holder's; the
/// owner may leave it out (spec 8.2.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimRef {
    /// `cl-N`.
    pub claim: String,
    pub token: Option<String>,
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
    /// `next_cursor` of the page before.
    pub cursor: Option<String>,
}

/// One page of `find` (spec 8.1 `results[]`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub rows: Vec<Row>,
    /// All matches, not just this page.
    pub count: usize,
    pub next_cursor: Option<String>,
    /// The result was cut by the byte budget.
    pub truncated: bool,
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
            cursor: None,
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
        reason: Option<String>,
    },
    Reopen {
        id: String,
        version: u32,
        reason: Option<String>,
    },
    Create {
        kind: String,
        fields: Vec<(String, Value)>,
    },
    Link {
        from: String,
        ty: String,
        to: String,
        reason: Option<String>,
    },
    Unlink {
        link: String,
        reason: Option<String>,
    },
    /// Asks the owner a question about a ticket: creates a `question` that
    /// blocks `on` and sets a waiting `on` ticket to waiting on the owner
    /// (spec section 8.2 `ask`).
    Ask {
        on: String,
        subject: String,
        choices: Vec<String>,
        recommendation: Option<String>,
        reason: Option<String>,
    },
    /// The owner answers a question (spec 8.2.1): closes it `answered` and
    /// clears the wait on the tickets it blocked. Owner only (F-025).
    Answer {
        id: String,
        version: u32,
        answer: String,
        reason: Option<String>,
    },
    /// Saves the current query as a view (`VW-n`, spec 8.5).
    SaveView {
        name: String,
        query: Query,
        shared: bool,
        reason: Option<String>,
    },
    /// Deletes a view, pinned to the version the view was read at (spec 8.2:
    /// `delete_view` takes a version).
    DeleteView {
        id: String,
        version: u32,
        reason: Option<String>,
    },
    Undo {
        receipt: String,
    },
}

impl Op {
    /// The op's `reason`, when it takes one and has one.
    pub fn reason(&self) -> Option<&str> {
        match self {
            Op::Update { reason, .. }
            | Op::Close { reason, .. }
            | Op::Reopen { reason, .. }
            | Op::Link { reason, .. }
            | Op::Unlink { reason, .. }
            | Op::Ask { reason, .. }
            | Op::Answer { reason, .. }
            | Op::SaveView { reason, .. }
            | Op::DeleteView { reason, .. } => reason.as_deref(),
            Op::Create { .. } | Op::Undo { .. } => None,
        }
    }

    /// Sets the reason on an op that has none (KR-001 and F-026 want one
    /// from an agent). `create` and `undo` take none here.
    pub fn with_default_reason(mut self, why: &str) -> Op {
        match &mut self {
            Op::Update { reason, .. }
            | Op::Close { reason, .. }
            | Op::Reopen { reason, .. }
            | Op::Link { reason, .. }
            | Op::Unlink { reason, .. }
            | Op::Ask { reason, .. }
            | Op::Answer { reason, .. }
            | Op::SaveView { reason, .. }
            | Op::DeleteView { reason, .. } => {
                if reason.is_none() {
                    *reason = Some(why.to_string());
                }
            }
            Op::Create { .. } | Op::Undo { .. } => {}
        }
        self
    }
}

/// What the plan will do, in counts (`plan.effects`, spec 8.1).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    pub created: u32,
    pub updated: u32,
    pub linked: u32,
    pub closed: u32,
    pub spawned: u32,
}

/// A stale edit the service re-planned on the head because nothing it wants
/// had changed (`replanned: [{id, from, to, others_changed}]`, spec 2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replanned {
    pub id: String,
    pub from: u32,
    pub to: u32,
    pub others_changed: Vec<String>,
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
    /// The view's version, what `delete_view` is pinned to.
    pub v: u32,
}

/// What `plan` returns: a preview and the knock-on effects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub plan_id: String,
    /// Seconds the plan stays valid (`expires_in_s`).
    pub expires_in_s: u32,
    /// One line per change, `FT-88 priority: normal → high` (`preview`).
    pub preview: Vec<String>,
    pub effects: Effects,
    /// Effects beyond the edited field: a close, tickets unblocked, a kind
    /// change, a claim ended. **Spec gap:** derived by the client from
    /// `preview` and `effects` (see the module docs). A plan with none
    /// applies at once; with some it is shown first (F-020 #3).
    pub knock_ons: Vec<String>,
    pub warnings: Vec<String>,
    /// The claim an owner edit would end (`claude`).
    pub ends_claim: Option<String>,
    pub replanned: Vec<Replanned>,
}

impl Plan {
    /// Whether the person must see this plan before it applies.
    pub fn needs_preview(&self) -> bool {
        !self.knock_ons.is_empty() || self.ends_claim.is_some() || !self.warnings.is_empty()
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
    /// Whether `undo` can take it back (spec 8.2.3: not `create`, `capture`,
    /// `comment`, `release`).
    pub undoable: bool,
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
/// Every tickets service also serves the shared viewer (attachments open in
/// it); [`crate::viewer::ViewSource`]'s methods all have defaults.
pub trait TicketsBackend: crate::viewer::ViewSource {
    /// Whether this connection is the verified owner. Only the owner may
    /// write an `answer` (F-025), release a claim without its token (8.2.2)
    /// or close an unanswered question (F-026).
    fn is_owner(&self) -> bool {
        false
    }
    /// The saved views, built-ins first.
    fn views(&mut self) -> Result<Vec<SavedView>>;
    /// Captures ideas, one per subject, in one call (at most 200). Written
    /// at once with a receipt (spec 8.1 `capture`); not undoable (8.2.3).
    fn capture(&mut self, subjects: &[String], idempotency_key: &str) -> Result<Receipt>;
    /// Today's date in the home zone (`2026-12-06`).
    fn today(&self) -> String;
    /// One page of the list: `find` with the columns of [`Row`].
    fn find(&mut self, query: &Query) -> Result<Page>;
    /// One whole ticket (`get view=full` with links, attachments, comments).
    fn get(&mut self, id: &str) -> Result<Ticket>;
    /// Live category codes (`area` or `area.sub`).
    fn categories(&mut self) -> Result<Vec<String>>;
    /// Searches tickets or assets by id or words, for the picker.
    fn pick(&mut self, kind: PickKind, text: &str) -> Result<Vec<PickItem>>;
    /// Previews ops without writing.
    fn plan(&mut self, ops: &[Op]) -> Result<Plan>;
    /// Applies a plan; returns the receipt that `Op::Undo` takes. The same
    /// key answers with the first receipt.
    fn apply(&mut self, plan_id: &str, idempotency_key: &str) -> Result<Receipt>;
    /// Appends a comment (written straight away, never undone).
    fn comment(&mut self, id: &str, body: &str, idempotency_key: &str) -> Result<Receipt>;
    /// Releases claims. A claim without a token is the owner's release
    /// (spec 8.2.2); anyone else is refused `not_permitted`.
    fn release(
        &mut self,
        claims: &[ClaimRef],
        reason: &str,
        idempotency_key: &str,
    ) -> Result<Receipt>;
    /// Completions of a file path typed on this machine (`~` allowed): the
    /// candidates in the same form, directories ending in `/`. PORTAL reads
    /// its own disk; a service without one offers none.
    fn complete_path(&mut self, _partial: &str) -> Vec<String> {
        Vec::new()
    }
    /// Reads the file at `path` on this machine, uploads it and attaches it
    /// to `id` in one go (`upload`, then plan/apply `attach`). Returns the
    /// file name attached. Unless `confirmed`, a plan with warnings is not
    /// applied: the error (code `confirm`) carries them, to be shown and
    /// confirmed first.
    fn attach_file(
        &mut self,
        _id: &str,
        _path: &str,
        _idempotency_key: &str,
        _confirmed: bool,
    ) -> Result<String> {
        Err(BackendError::new(
            "not_supported",
            "attaching files is not available on this connection",
        ))
    }
    /// Moves Flynn's seen markers forward (`apply mark_seen`, inline, no
    /// plan, never conflicts, not undoable; spec 11.4). Each item is
    /// `(id, version)`: the version Flynn actually looked at, so a change
    /// written after the list was loaded is not marked seen. `None` = every
    /// ticket at its head. Returns how many markers moved.
    fn mark_seen(
        &mut self,
        items: Option<&[(String, u32)]>,
        idempotency_key: &str,
    ) -> Result<usize>;
}

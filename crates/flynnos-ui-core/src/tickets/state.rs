//! The tickets view's state and what its actions do. Every write is a list
//! of [`Op`]s sent through `plan` and then `apply` (spec §11): a plan with
//! no knock-on applies at once and can be undone (`u`); one with knock-ons
//! is shown first.

use super::backend::{
    ClaimRef, Cmp, Op, PickItem, PickKind, Plan, Query, Result, SortKey, StateFilter, Term,
    TicketsBackend,
};
use super::data::{
    CheckItem, FieldDef, FieldType, Group, KINDS, RESOLUTIONS, Row, Ticket, Value, editable_fields,
    kind_info, parse_money_input, parse_when_input,
};
use crate::keys::{Key, KeyPress};
use crate::lens::LensOutcome;

pub(super) const OV_FILTER: &str = "tickets.filter";
pub(super) const OV_COMMENT: &str = "tickets.comment";
pub(super) const OV_FIELDS: &str = "tickets.fields";
pub(super) const OV_EDIT: &str = "tickets.edit";
pub(super) const OV_PREVIEW: &str = "tickets.preview";
pub(super) const OV_NEW: &str = "tickets.new";
pub(super) const OV_PICK: &str = "tickets.pick";
pub(super) const OV_CLOSE: &str = "tickets.close";
pub(super) const OV_CHOOSE: &str = "tickets.choose";
pub(super) const OV_REASON: &str = "tickets.reason";

/// How often the list reloads on its own.
const POLL_MS: u64 = 5000;

/// Columns a filter or sort may name (stored and computed).
pub const FILTER_FIELDS: &[&str] = &[
    "id",
    "subject",
    "kind",
    "status",
    "group",
    "lane",
    "category",
    "priority",
    "tags",
    "due",
    "start",
    "planned",
    "holder",
    "overdue",
    "ready",
    "blocked",
    "urgency",
    "waiting_on",
    "resolution",
    "updated",
    "body",
];

/// The link types the picker offers: label, wire type, true when the new
/// link points at the open ticket (`blocked by`).
pub(super) const LINK_TYPES: &[(&str, &str, bool)] = &[
    ("blocks", "blocks", false),
    ("blocked by", "blocks", true),
    ("relates to", "relates", false),
    ("duplicates", "duplicates", false),
    ("sparked", "sparked", false),
];

/// The waiting reasons the editor offers (spec §4.1).
const WAITING: &[&str] = &[
    "(none)",
    "owner",
    "part",
    "weather",
    "agent:claude",
    "other…",
];

pub(super) enum Editor {
    Choose {
        items: Vec<String>,
        sel: usize,
    },
    Line {
        text: String,
    },
    Multi {
        text: String,
    },
    Check {
        items: Vec<CheckItem>,
        sel: usize,
        adding: Option<String>,
    },
}

pub(super) struct FieldEdit {
    pub id: String,
    pub version: u32,
    pub kind: String,
    pub def: FieldDef,
    pub editor: Editor,
    /// Fields already chosen in this edit (a waiting status brings its
    /// `waiting_on`).
    pub pending: Vec<(String, Value)>,
    pub error: Option<String>,
    /// Bulk edit: every selected ticket with its version (always previewed).
    pub bulk: Option<Vec<(String, u32)>>,
    /// Someone else wrote this ticket while the editor was open.
    pub clash: Option<super::seen::ClashNote>,
}

impl FieldEdit {
    /// The ops for this edit: one update, or one per selected ticket (bulk,
    /// which is always previewed).
    pub(super) fn update_ops(
        &self,
        set: Vec<(String, Value)>,
        unset: Vec<String>,
    ) -> (Vec<Op>, bool) {
        let one = |id: &str, version: u32| Op::Update {
            id: id.to_string(),
            version,
            set: set.clone(),
            unset: unset.clone(),
            reason: None,
        };
        match &self.bulk {
            Some(t) => (t.iter().map(|(id, v)| one(id, *v)).collect(), true),
            None => (vec![one(&self.id, self.version)], false),
        }
    }
}

pub(super) enum NewStep {
    Kind {
        sel: usize,
    },
    /// Typing the required field `idx` (0 is the subject).
    Field {
        idx: usize,
        text: String,
    },
}

pub(super) struct NewState {
    pub step: NewStep,
    pub kind: String,
    pub values: Vec<(String, Value)>,
    pub error: Option<String>,
}

pub(super) enum PickFor {
    Link {
        id: String,
    },
    /// Pick the ticket that blocks `id` (a lane move into Blocked).
    Blocker {
        id: String,
    },
    Field {
        edit: Box<FieldEdit>,
    },
    New {
        state: Box<NewState>,
    },
}

pub(super) struct PickState {
    pub purpose: PickFor,
    pub kind: PickKind,
    pub query: String,
    pub items: Vec<PickItem>,
    pub sel: usize,
    pub link_ty: usize,
    pub error: Option<String>,
}

pub(super) struct CloseState {
    pub id: String,
    pub version: u32,
    /// (resolution, status it lands on).
    pub options: Vec<(String, String)>,
    pub sel: usize,
    pub note: Option<String>,
    /// Bulk close: every selected ticket with its version.
    pub bulk: Option<Vec<(String, u32)>>,
}

pub(super) enum Modal {
    None,
    Filter {
        input: String,
        error: Option<String>,
    },
    Comment {
        id: String,
        input: String,
        error: Option<String>,
    },
    Fields {
        sel: usize,
    },
    Edit(Box<FieldEdit>),
    Preview {
        plan: Plan,
        title: String,
    },
    New(Box<NewState>),
    Pick(Box<PickState>),
    Close(CloseState),
    Choose(Box<super::lanes::ChooseState>),
    Reason(Box<super::lanes::ReasonState>),
    Capture(super::capture::CaptureState),
    Jump {
        input: String,
        error: Option<String>,
    },
    /// `a`: a file on this machine to attach (path, tab completes).
    Attach {
        input: String,
        error: Option<String>,
        /// The candidates the last tab found, when it found several.
        matches: Vec<String>,
        /// A warning was shown for this path (it looks like a secret, or
        /// the plan warned): the next enter goes ahead.
        armed: Option<String>,
    },
    Views {
        sel: usize,
    },
    SaveView {
        input: String,
        error: Option<String>,
    },
    Question(Box<super::capture::QuestionState>),
    Clash(Box<super::seen::ClashState>),
}

impl Modal {
    /// The overlay name this dialog is shown under (`None` for no dialog).
    pub(super) fn overlay_name(&self) -> Option<&'static str> {
        use super::bulk::{OV_JUMP, OV_SAVEVIEW, OV_VIEWS};
        use super::capture::{OV_CAPTURE, OV_QUESTION};
        use super::seen::OV_CLASH;
        Some(match self {
            Modal::None => return None,
            Modal::Filter { .. } => OV_FILTER,
            Modal::Comment { .. } => OV_COMMENT,
            Modal::Fields { .. } => OV_FIELDS,
            Modal::Edit(_) => OV_EDIT,
            Modal::Preview { .. } => OV_PREVIEW,
            Modal::New(_) => OV_NEW,
            Modal::Pick(_) => OV_PICK,
            Modal::Close(_) => OV_CLOSE,
            Modal::Choose(_) => OV_CHOOSE,
            Modal::Reason(_) => OV_REASON,
            Modal::Capture(_) => OV_CAPTURE,
            Modal::Jump { .. } => OV_JUMP,
            Modal::Attach { .. } => super::bulk::OV_ATTACH,
            Modal::Views { .. } => OV_VIEWS,
            Modal::SaveView { .. } => OV_SAVEVIEW,
            Modal::Question(_) => OV_QUESTION,
            Modal::Clash(_) => OV_CLASH,
        })
    }
}

/// What the view last did, for its status line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Last {
    None,
    Done(String),
    Failed(String),
}

/// The lens's state. See [`super::TicketsLens`].
pub struct State {
    pub(super) backend: Box<dyn TicketsBackend>,
    pub(super) today: String,
    pub(super) query: Query,
    pub(super) filter_text: String,
    pub(super) rows: Vec<Row>,
    pub(super) selected: usize,
    pub(super) ticket: Option<Ticket>,
    pub(super) detail_open: bool,
    pub(super) modal: Modal,
    pub(super) last: Last,
    pub(super) receipt: Option<String>,
    pub(super) categories: Vec<String>,
    pub(super) polled_at: u64,
    pub(super) mode: ViewMode,
    /// Lanes: the focused lane (index in `Lane::ALL`) and card in it.
    pub(super) lane: usize,
    pub(super) card: usize,
    /// How far back the Done lane reaches, in days (0 = today).
    pub(super) done_window: i64,
    /// Bulk selection (`x`).
    pub(super) marked: std::collections::BTreeSet<String>,
    pub(super) views: Vec<super::backend::SavedView>,
    /// The saved view in force, by name.
    pub(super) view_name: Option<String>,
    /// The last refusal in full (a conflict carries its overlap).
    pub(super) last_err: Option<super::backend::BackendError>,
    /// All matches of the query, and where the next page starts (`find`).
    pub(super) count: usize,
    pub(super) next_cursor: Option<String>,
    pub(super) truncated: bool,
    /// The idempotency key made for each plan (a retry reuses it).
    keys: std::collections::BTreeMap<String, String>,
    key_seed: u64,
    key_n: u64,
    /// The ops behind each plan shown, to plan again when it expires.
    plan_ops: std::collections::BTreeMap<String, Vec<Op>>,
    /// Whether the last write can be undone (spec 8.2.3).
    pub(super) receipt_undoable: bool,
}

/// Which of the two views is up (`v` switches).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    List,
    Lanes,
}

/// Parses `kind:build tag:solar due:<2026-12-10 sort:-due group:lane words`.
/// Returns the query with the terms applied, or why it failed.
pub fn parse_filter(text: &str, base: &Query) -> std::result::Result<Query, String> {
    let mut q = Query {
        terms: Vec::new(),
        text: String::new(),
        ..base.clone()
    };
    let mut words: Vec<&str> = Vec::new();
    for tok in text.split_whitespace() {
        let Some((field, value)) = tok.split_once(':') else {
            words.push(tok);
            continue;
        };
        if value.is_empty() {
            return Err(format!("{field}: needs a value"));
        }
        match field {
            "state" => {
                q.state = match value {
                    "open" => StateFilter::Open,
                    "closed" => StateFilter::Closed,
                    "any" => StateFilter::Any,
                    _ => return Err("state is open, closed or any".into()),
                }
            }
            "sort" => {
                let (desc, f) = match value.strip_prefix('-') {
                    Some(f) => (true, f),
                    None => (false, value),
                };
                if !FILTER_FIELDS.contains(&f) {
                    return Err(format!("no field {f} to sort by"));
                }
                q.order = vec![SortKey {
                    field: f.to_string(),
                    desc,
                }];
            }
            "group" => {
                if value == "none" {
                    q.group_by = None;
                } else if FILTER_FIELDS.contains(&value) {
                    q.group_by = Some(value.to_string());
                } else {
                    return Err(format!("no field {value} to group by"));
                }
            }
            f => {
                if !FILTER_FIELDS.contains(&f) && !is_kind_field(f) {
                    return Err(format!("no field {f}"));
                }
                let (cmp, v) = match value.as_bytes()[0] {
                    b'<' => (Cmp::Lt, &value[1..]),
                    b'>' => (Cmp::Gt, &value[1..]),
                    b'!' => (Cmp::Not, &value[1..]),
                    b'~' => (Cmp::Has, &value[1..]),
                    _ => (Cmp::Eq, value),
                };
                if v.is_empty() {
                    return Err(format!("{f}: needs a value"));
                }
                q.terms.push(Term {
                    field: f.to_string(),
                    cmp,
                    value: v.to_string(),
                });
            }
        }
    }
    q.text = words.join(" ");
    Ok(q)
}

fn is_kind_field(name: &str) -> bool {
    KINDS
        .iter()
        .any(|k| k.fields.iter().any(|f| f.name == name))
}

/// The filter line back as text.
pub fn filter_to_text(q: &Query) -> String {
    let mut parts: Vec<String> = Vec::new();
    for t in &q.terms {
        let op = match t.cmp {
            Cmp::Eq => "",
            Cmp::Not => "!",
            Cmp::Lt => "<",
            Cmp::Gt => ">",
            Cmp::Has => "~",
        };
        parts.push(format!("{}:{op}{}", t.field, t.value));
    }
    if !q.text.is_empty() {
        parts.push(q.text.clone());
    }
    parts.join(" ")
}

pub(super) fn type_into(buf: &mut String, key: KeyPress, multiline: bool) -> bool {
    if !key.mods.is_empty() {
        return false;
    }
    match key.key {
        Key::Char(c) => {
            buf.push(c);
            true
        }
        Key::Backspace => {
            buf.pop();
            true
        }
        Key::Enter if multiline => {
            buf.push('\n');
            true
        }
        _ => false,
    }
}

fn msg(s: impl Into<String>) -> LensOutcome {
    LensOutcome::Message(s.into())
}

fn close() -> LensOutcome {
    LensOutcome::CloseOverlay
}

fn open(name: &str) -> LensOutcome {
    LensOutcome::OpenOverlay(name.to_string())
}

fn seq(v: Vec<LensOutcome>) -> LensOutcome {
    LensOutcome::Sequence(v)
}

/// A per-session seed for idempotency keys.
fn seed_from_clock() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0x9e37_79b9_7f4a_7c15, |d| d.as_nanos() as u64)
}

fn step(i: usize, len: usize, delta: i32) -> usize {
    if len == 0 {
        return 0;
    }
    ((i as i64 + i64::from(delta)).rem_euclid(len as i64)) as usize
}

impl State {
    pub(super) fn new(mut backend: Box<dyn TicketsBackend>) -> Self {
        let today = backend.today();
        let categories = backend.categories().unwrap_or_default();
        let mut s = State {
            backend,
            today,
            query: Query::default(),
            filter_text: String::new(),
            rows: Vec::new(),
            selected: 0,
            ticket: None,
            detail_open: false,
            modal: Modal::None,
            last: Last::None,
            receipt: None,
            categories,
            polled_at: 0,
            mode: ViewMode::List,
            lane: 0,
            card: 0,
            done_window: 7,
            marked: std::collections::BTreeSet::new(),
            views: Vec::new(),
            view_name: None,
            last_err: None,
            count: 0,
            next_cursor: None,
            truncated: false,
            keys: std::collections::BTreeMap::new(),
            key_seed: seed_from_clock(),
            key_n: 0,
            plan_ops: std::collections::BTreeMap::new(),
            receipt_undoable: false,
        };
        s.reload(None);
        s
    }

    pub(super) fn current_id(&self) -> Option<&str> {
        match self.mode {
            ViewMode::List => self.rows.get(self.selected).map(|r| r.id.as_str()),
            ViewMode::Lanes => self
                .lane_rows(self.lane)
                .get(self.card)
                .map(|r| r.id.as_str()),
        }
    }

    /// Reloads the list (and the open ticket), keeping the selection on
    /// `keep` (or the current ticket) when it is still listed.
    pub(super) fn reload(&mut self, keep: Option<&str>) {
        let want = keep
            .map(String::from)
            .or_else(|| self.current_id().map(String::from));
        let found = match self.mode {
            ViewMode::List => {
                let first = Query {
                    cursor: None,
                    ..self.query.clone()
                };
                self.backend.find(&first)
            }
            ViewMode::Lanes => self.find_lanes().map(|rows| super::backend::Page {
                count: rows.len(),
                rows,
                next_cursor: None,
                truncated: false,
            }),
        };
        match found {
            Ok(page) => {
                self.rows = page.rows;
                if self.mode == ViewMode::List {
                    self.regroup();
                }
                self.count = page.count;
                self.next_cursor = page.next_cursor;
                self.truncated = page.truncated;
                let listed: std::collections::BTreeSet<&str> =
                    self.rows.iter().map(|r| r.id.as_str()).collect();
                self.marked.retain(|id| listed.contains(id.as_str()));
                self.today = self.backend.today();
            }
            Err(e) => {
                self.last = Last::Failed(e.to_string());
                return;
            }
        }
        match self.mode {
            ViewMode::List => {
                self.selected = want
                    .and_then(|id| self.rows.iter().position(|r| r.id == id))
                    .unwrap_or_else(|| self.selected.min(self.rows.len().saturating_sub(1)));
            }
            ViewMode::Lanes => self.place_card(want.as_deref()),
        }
        self.load_detail();
    }

    /// Loads the next page of the list (`find` with the cursor) and adds it.
    pub(super) fn load_more(&mut self) -> LensOutcome {
        let Some(cursor) = self.next_cursor.clone() else {
            return msg("that is the whole list");
        };
        let q = Query {
            cursor: Some(cursor),
            ..self.query.clone()
        };
        match self.backend.find(&q) {
            Ok(page) => {
                self.rows.extend(page.rows);
                self.regroup();
                self.count = page.count;
                self.next_cursor = page.next_cursor;
                self.truncated = page.truncated;
                msg(format!("{} of {} tickets", self.rows.len(), self.count))
            }
            Err(e) => {
                self.last = Last::Failed(e.to_string());
                msg(e.to_string())
            }
        }
    }

    pub(super) fn load_detail(&mut self) {
        self.ticket = match self.current_id().map(String::from) {
            Some(id) => match self.backend.get(&id) {
                Ok(t) => Some(t),
                Err(e) => {
                    self.last = Last::Failed(e.to_string());
                    None
                }
            },
            None => None,
        };
    }

    pub(super) fn tick(&mut self, elapsed_ms: u64) {
        if elapsed_ms >= self.polled_at + POLL_MS {
            self.polled_at = elapsed_ms;
            if matches!(self.modal, Modal::None) {
                self.reload(None);
            } else {
                self.probe_clash();
            }
        }
    }

    // ---- movement and filters --------------------------------------------

    pub(super) fn move_sel(&mut self, delta: i64) {
        if self.mode == ViewMode::Lanes {
            return self.move_card_cursor(delta);
        }
        if self.rows.is_empty() {
            return;
        }
        let max = self.rows.len() as i64 - 1;
        self.selected = (self.selected as i64 + delta).clamp(0, max) as usize;
        self.load_detail();
    }

    pub(super) fn go_to(&mut self, index: usize) {
        if self.mode == ViewMode::Lanes {
            let n = self.lane_rows(self.lane).len();
            self.card = index.min(n.saturating_sub(1));
            return self.load_detail();
        }
        if self.rows.is_empty() {
            return;
        }
        self.selected = index.min(self.rows.len() - 1);
        self.load_detail();
    }

    pub(super) fn cycle_state(&mut self) {
        self.query.state = self.query.state.next();
        self.reload(None);
    }

    pub(super) fn cycle_sort(&mut self) {
        let cols = [
            "urgency", "due", "id", "status", "kind", "priority", "category", "updated",
        ];
        let cur = self.query.order.first().map(|k| k.field.as_str());
        let i = cols
            .iter()
            .position(|c| Some(*c) == cur)
            .map_or(0, |i| i + 1)
            % cols.len();
        let desc = cols[i] == "urgency";
        self.query.order = vec![SortKey {
            field: cols[i].into(),
            desc,
        }];
        self.reload(None);
    }

    pub(super) fn reverse_sort(&mut self) {
        if let Some(k) = self.query.order.first_mut() {
            k.desc = !k.desc;
        }
        self.reload(None);
    }

    /// The heading of the group a row falls in (`None` when not grouped).
    pub(super) fn group_of(&self, r: &Row) -> Option<String> {
        let g = self.query.group_by.as_deref()?;
        Some(match g {
            "kind" => r.kind.clone(),
            "status" => r.status.clone(),
            "category" => r.category.clone(),
            "priority" => r.priority.clone(),
            "lane" => r.lane.title().to_string(),
            _ => return None,
        })
    }

    /// Puts the rows of one group together (the order inside a group stays
    /// the server's), so each group gets one heading.
    pub(super) fn regroup(&mut self) {
        if self.query.group_by.is_none() {
            return;
        }
        let keys: Vec<Option<String>> = self.rows.iter().map(|r| self.group_of(r)).collect();
        let mut idx: Vec<usize> = (0..self.rows.len()).collect();
        let mut first: Vec<Option<String>> = Vec::new();
        for k in &keys {
            if !first.contains(k) {
                first.push(k.clone());
            }
        }
        idx.sort_by_key(|i| first.iter().position(|k| *k == keys[*i]).unwrap_or(0));
        let sel = self.rows.get(self.selected).map(|r| r.id.clone());
        let old = std::mem::take(&mut self.rows);
        self.rows = idx.into_iter().map(|i| old[i].clone()).collect();
        if let Some(id) = sel
            && let Some(p) = self.rows.iter().position(|r| r.id == id)
        {
            self.selected = p;
        }
    }

    pub(super) fn cycle_group(&mut self) {
        let cols = ["kind", "status", "category", "priority", "lane"];
        self.query.group_by = match self.query.group_by.as_deref() {
            None => Some(cols[0].to_string()),
            Some(g) => cols
                .iter()
                .position(|c| *c == g)
                .and_then(|i| cols.get(i + 1))
                .map(|c| (*c).to_string()),
        };
        self.reload(None);
    }

    /// Cycles the kind filter: any, then each kind.
    pub(super) fn cycle_kind(&mut self) {
        let cur = self
            .query
            .terms
            .iter()
            .position(|t| t.field == "kind" && t.cmp == Cmp::Eq);
        let next = match cur {
            Some(i) => {
                let name = self.query.terms.remove(i).value;
                KINDS
                    .iter()
                    .position(|k| k.name == name)
                    .and_then(|p| KINDS.get(p + 1))
            }
            None => KINDS.first(),
        };
        if let Some(k) = next {
            self.query.terms.push(Term {
                field: "kind".into(),
                cmp: Cmp::Eq,
                value: k.name.into(),
            });
        }
        self.reload(None);
    }

    pub(super) fn clear_filters(&mut self) {
        self.view_name = None;
        self.query = Query::default();
        self.filter_text.clear();
        self.reload(None);
    }

    pub(super) fn open_filter(&mut self) -> LensOutcome {
        self.modal = Modal::Filter {
            input: filter_to_text(&self.query),
            error: None,
        };
        open(OV_FILTER)
    }

    pub(super) fn apply_filter(&mut self) -> LensOutcome {
        let Modal::Filter { input, .. } = &self.modal else {
            return LensOutcome::None;
        };
        let input = input.clone();
        if super::bulk::parse_ticket_ref(&input).is_some() {
            return match self.jump_to(&input) {
                Ok(()) => {
                    self.modal = Modal::None;
                    close()
                }
                Err(e) => {
                    self.modal = Modal::Filter {
                        input,
                        error: Some(e),
                    };
                    LensOutcome::None
                }
            };
        }
        match parse_filter(&input, &self.query) {
            Ok(q) => {
                self.query = q;
                self.filter_text = input;
                self.modal = Modal::None;
                self.reload(None);
                close()
            }
            Err(e) => {
                self.modal = Modal::Filter {
                    input,
                    error: Some(e),
                };
                LensOutcome::None
            }
        }
    }

    // ---- writes ------------------------------------------------------------

    /// A fresh idempotency key (`k-1a2b3c4d`).
    pub(super) fn new_key(&mut self) -> String {
        self.key_n += 1;
        let mut x = self.key_seed ^ self.key_n.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        x ^= x >> 31;
        x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x ^= x >> 29;
        format!("k-{:08x}", x as u32)
    }

    /// The key of a plan: made once, so a retry replays the first receipt.
    fn key_for(&mut self, plan_id: &str) -> String {
        if let Some(k) = self.keys.get(plan_id) {
            return k.clone();
        }
        let k = self.new_key();
        self.keys.insert(plan_id.to_string(), k.clone());
        k
    }

    /// Plans, and applies at once when nothing needs a look.
    pub(super) fn commit(&mut self, ops: Vec<Op>, title: &str) -> Committed {
        self.commit_with(ops, title, false)
    }

    /// Like [`State::commit`]; `force` always shows the preview (bulk).
    pub(super) fn commit_with(&mut self, ops: Vec<Op>, title: &str, force: bool) -> Committed {
        self.last_err = None;
        let why = format!("Flynn, in the tickets view: {title}");
        let ops: Vec<Op> = ops
            .into_iter()
            .map(|o| o.with_default_reason(&why))
            .collect();
        let plan = match self.backend.plan(&ops) {
            Ok(p) => p,
            Err(e) => {
                let text = e.to_string();
                self.last_err = Some(e);
                return Committed::Failed(text);
            }
        };
        self.plan_ops.insert(plan.plan_id.clone(), ops);
        if force || plan.needs_preview() {
            return Committed::Preview(plan);
        }
        match self.finish(&plan) {
            Ok(()) => Committed::Applied,
            Err(e) => {
                let text = format!("{title}: {e}");
                self.last_err = Some(e);
                Committed::Failed(text)
            }
        }
    }

    /// Applies a plan and records the receipt.
    pub(super) fn finish(&mut self, plan: &Plan) -> Result<()> {
        let key = self.key_for(&plan.plan_id);
        let rc = self.backend.apply(&plan.plan_id, &key)?;
        self.plan_ops.remove(&plan.plan_id);
        let what = plan
            .preview
            .first()
            .cloned()
            .unwrap_or_else(|| rc.summary.clone());
        let more = plan.preview.len().saturating_sub(1);
        let undo = if rc.undoable { " · u undo" } else { "" };
        let text = if more > 0 {
            format!("{what} (+{more}) · {}{undo}", rc.id)
        } else {
            format!("{what} · {}{undo}", rc.id)
        };
        let text = if plan.replanned.is_empty() {
            text
        } else {
            let r: Vec<String> = plan
                .replanned
                .iter()
                .map(|r| {
                    format!(
                        "{} v{} → v{} ({} changed meanwhile)",
                        r.id,
                        r.from,
                        r.to,
                        r.others_changed.join(", ")
                    )
                })
                .collect();
            format!("{text} · re-planned: {}", r.join("; "))
        };
        let text = if plan.replanned.is_empty() {
            text
        } else {
            format!(
                "{text} · re-planned: {}",
                plan.replanned
                    .iter()
                    .map(|r| {
                        format!(
                            "{} v{} → v{} ({} changed meanwhile)",
                            r.id,
                            r.from,
                            r.to,
                            r.others_changed.join(", ")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
            )
        };
        self.last = Last::Done(text);
        self.receipt = Some(rc.id.clone());
        self.receipt_undoable = rc.undoable;
        let keep = rc.created.first().filter(|c| c.starts_with("FT-")).cloned();
        self.reload(keep.as_deref());
        Ok(())
    }

    /// Runs a commit from a key (not from inside an editor): previews open
    /// the preview dialog, failures show on the status line.
    pub(super) fn commit_top(&mut self, ops: Vec<Op>, title: &str) -> LensOutcome {
        match self.commit(ops, title) {
            Committed::Applied => msg(self.status_text()),
            Committed::Preview(plan) => {
                self.modal = Modal::Preview {
                    plan,
                    title: title.to_string(),
                };
                open(OV_PREVIEW)
            }
            Committed::Failed(e) => {
                self.last = Last::Failed(e.clone());
                msg(e)
            }
        }
    }

    pub(super) fn status_text(&self) -> String {
        match &self.last {
            Last::Done(s) | Last::Failed(s) => s.clone(),
            Last::None => String::new(),
        }
    }

    pub(super) fn undo(&mut self) -> LensOutcome {
        match self.receipt.clone() {
            Some(rc) => self.commit_top(vec![Op::Undo { receipt: rc }], "undo"),
            None => msg("nothing to undo"),
        }
    }

    pub(super) fn preview_apply(&mut self) -> LensOutcome {
        let Modal::Preview { plan, title } = std::mem::replace(&mut self.modal, Modal::None) else {
            return LensOutcome::None;
        };
        match self.finish(&plan) {
            Ok(()) => seq(vec![close(), msg(self.status_text())]),
            Err(e) => {
                // A plan that timed out, or whose effects changed, is planned
                // again and shown again: nobody applies a preview unseen.
                let stale = matches!(
                    e.code.as_str(),
                    "plan_expired" | "plan_not_found" | "conflict"
                );
                if let (true, Some(ops)) = (stale, self.plan_ops.remove(&plan.plan_id)) {
                    self.keys.remove(&plan.plan_id);
                    match self.backend.plan(&ops) {
                        Ok(fresh) => {
                            self.plan_ops.insert(fresh.plan_id.clone(), ops);
                            let why = if e.code == "conflict" {
                                "it changed since you looked"
                            } else {
                                "the preview timed out"
                            };
                            self.last =
                                Last::Done(format!("{title}: {why}; here is a fresh preview"));
                            self.modal = Modal::Preview { plan: fresh, title };
                            return seq(vec![close(), open(OV_PREVIEW), msg(self.status_text())]);
                        }
                        Err(e2) => {
                            let text = format!("{title}: {e2}");
                            self.last = Last::Failed(text.clone());
                            return seq(vec![close(), msg(text)]);
                        }
                    }
                }
                let text = format!("{title}: {e}");
                self.last = Last::Failed(text.clone());
                seq(vec![close(), msg(text)])
            }
        }
    }

    pub(super) fn reopen(&mut self) -> LensOutcome {
        let Some(t) = &self.ticket else {
            return msg("no ticket");
        };
        if !t.row.group.finished() {
            return msg(format!("{} is not closed", t.row.id));
        }
        let op = Op::Reopen {
            id: t.row.id.clone(),
            version: t.row.v,
            reason: None,
        };
        self.commit_top(vec![op], "reopen")
    }

    pub(super) fn release(&mut self) -> LensOutcome {
        let Some(t) = &self.ticket else {
            return msg("no ticket");
        };
        let Some(h) = &t.holder else {
            return msg(format!("{} has no claim", t.row.id));
        };
        let (id, agent, claim) = (t.row.id.clone(), h.agent.clone(), h.claim.clone());
        let key = self.new_key();
        let claims = [ClaimRef { claim, token: None }];
        match self
            .backend
            .release(&claims, "released by the owner from the tickets view", &key)
        {
            Ok(rc) => {
                self.last = Last::Done(format!("released {agent}'s claim on {id} · {}", rc.id));
                self.reload(None);
                msg(self.status_text())
            }
            Err(e) => {
                self.last = Last::Failed(e.to_string());
                msg(e.to_string())
            }
        }
    }

    // ---- comment -----------------------------------------------------------

    pub(super) fn open_comment(&mut self) -> LensOutcome {
        let Some(id) = self.current_id().map(String::from) else {
            return msg("no ticket");
        };
        self.modal = Modal::Comment {
            id,
            input: String::new(),
            error: None,
        };
        open(OV_COMMENT)
    }

    pub(super) fn send_comment(&mut self) -> LensOutcome {
        let Modal::Comment { id, input, .. } = &self.modal else {
            return LensOutcome::None;
        };
        let (id, input) = (id.clone(), input.clone());
        if input.trim().is_empty() {
            // Refused here: the service never sees an empty comment.
            self.modal = Modal::Comment {
                id,
                input,
                error: Some("type a comment first".into()),
            };
            return LensOutcome::None;
        }
        let key = self.new_key();
        match self.backend.comment(&id, input.trim(), &key) {
            Ok(rc) => {
                self.modal = Modal::None;
                self.last = Last::Done(format!("comment added to {id} · {}", rc.id));
                self.reload(None);
                seq(vec![close(), msg(self.status_text())])
            }
            Err(e) => {
                self.modal = Modal::Comment {
                    id,
                    input,
                    error: Some(e.to_string()),
                };
                LensOutcome::None
            }
        }
    }

    // ---- field editing -----------------------------------------------------

    pub(super) fn open_fields(&mut self) -> LensOutcome {
        if !self.marked.is_empty() {
            return self.open_bulk_fields();
        }
        if self.ticket.is_none() {
            return msg("no ticket");
        }
        self.modal = Modal::Fields { sel: 0 };
        open(OV_FIELDS)
    }

    /// The editable fields of the open ticket, with why one is locked.
    pub(super) fn field_list(&self) -> Vec<(FieldDef, Option<&'static str>)> {
        if !self.marked.is_empty() {
            return self
                .bulk_field_list()
                .into_iter()
                .map(|d| (d, None))
                .collect();
        }
        let Some(t) = &self.ticket else {
            return Vec::new();
        };
        editable_fields(&t.row.kind)
            .into_iter()
            .map(|d| {
                let locked = if d.name == "answer" {
                    Some("owner only (F-025)")
                } else {
                    None
                };
                (d, locked)
            })
            .collect()
    }

    pub(super) fn fields_go(&mut self) -> LensOutcome {
        let Modal::Fields { sel } = self.modal else {
            return LensOutcome::None;
        };
        let list = self.field_list();
        let Some((def, locked)) = list.get(sel).copied() else {
            return LensOutcome::None;
        };
        if let Some(why) = locked {
            return msg(format!(
                "{} is {why}: answering needs the owner path, not this client",
                def.name
            ));
        }
        if !self.marked.is_empty() {
            return self.open_bulk_editor(def);
        }
        self.open_editor(def)
    }

    /// Opens the editor for one field of the open ticket (replacing the
    /// field list when that is what is up).
    pub(super) fn open_editor(&mut self, def: FieldDef) -> LensOutcome {
        let Some(t) = self.ticket.clone() else {
            return msg("no ticket");
        };
        let was_list = matches!(self.modal, Modal::Fields { .. });
        let cur = t.show_field(def.name);
        let editor = match (def.name, def.ty) {
            ("status", _) => {
                let Some(info) = kind_info(&t.row.kind) else {
                    return msg(format!(
                        "“{}” is a kind the tickets view cannot change here",
                        t.row.kind
                    ));
                };
                let items: Vec<String> = info
                    .statuses
                    .iter()
                    .filter(|(_, g)| !g.finished())
                    .map(|(s, _)| (*s).to_string())
                    .collect();
                let sel = items.iter().position(|s| *s == cur).unwrap_or(0);
                Editor::Choose { items, sel }
            }
            ("kind", _) => {
                let items: Vec<String> = KINDS.iter().map(|k| k.name.to_string()).collect();
                let sel = items.iter().position(|s| *s == cur).unwrap_or(0);
                Editor::Choose { items, sel }
            }
            ("category", _) => {
                let items = self.categories.clone();
                let sel = items.iter().position(|s| *s == cur).unwrap_or(0);
                Editor::Choose { items, sel }
            }
            ("waiting_on", _) => {
                let items: Vec<String> = WAITING.iter().map(|s| (*s).to_string()).collect();
                let sel = items
                    .iter()
                    .position(|s| *s == cur)
                    .unwrap_or(if cur.is_empty() { 0 } else { items.len() - 1 });
                Editor::Choose { items, sel }
            }
            (_, FieldType::Enum(vals)) => {
                let items: Vec<String> = vals.iter().map(|s| (*s).to_string()).collect();
                let sel = items.iter().position(|s| *s == cur).unwrap_or(0);
                Editor::Choose { items, sel }
            }
            (_, FieldType::Markdown) => Editor::Multi { text: cur },
            (_, FieldType::TextList) => Editor::Multi {
                text: match t.fields.get(def.name) {
                    Some(Value::List(l)) => l.join("\n"),
                    _ => String::new(),
                },
            },
            (_, FieldType::Checklist) => Editor::Check {
                items: match t.fields.get(def.name) {
                    Some(Value::Checklist(c)) => c.clone(),
                    _ => Vec::new(),
                },
                sel: 0,
                adding: None,
            },
            (_, FieldType::Money) => Editor::Line {
                text: match t.fields.get(def.name) {
                    Some(Value::Money { amount, .. }) => amount.clone(),
                    _ => String::new(),
                },
            },
            (_, FieldType::Ref(prefix)) => {
                let kind = if prefix == "AS" {
                    PickKind::Asset
                } else {
                    PickKind::Ticket
                };
                let edit = Box::new(FieldEdit {
                    id: t.row.id.clone(),
                    version: t.row.v,
                    kind: t.row.kind.clone(),
                    def,
                    editor: Editor::Line {
                        text: String::new(),
                    },
                    pending: Vec::new(),
                    error: None,
                    bulk: None,
                    clash: None,
                });
                return self.open_pick(
                    PickFor::Field { edit },
                    kind,
                    was_list.then_some(OV_FIELDS),
                );
            }
            (_, FieldType::Tags) => Editor::Line {
                text: t.row.tags.join(" "),
            },
            _ => Editor::Line { text: cur },
        };
        self.modal = Modal::Edit(Box::new(FieldEdit {
            id: t.row.id.clone(),
            version: t.row.v,
            kind: t.row.kind.clone(),
            def,
            editor,
            pending: Vec::new(),
            error: None,
            bulk: None,
            clash: None,
        }));
        if was_list {
            seq(vec![close(), open(OV_EDIT)])
        } else {
            open(OV_EDIT)
        }
    }

    fn edit_mut(&mut self) -> Option<&mut FieldEdit> {
        match &mut self.modal {
            Modal::Edit(e) => Some(e),
            _ => None,
        }
    }

    pub(super) fn edit_move(&mut self, delta: i32) -> LensOutcome {
        let Some(e) = self.edit_mut() else {
            return LensOutcome::None;
        };
        let (sel, n) = match &mut e.editor {
            Editor::Choose { items, sel } => (sel, items.len()),
            Editor::Check {
                items,
                sel,
                adding: None,
            } => (sel, items.len()),
            _ => return msg("this field is typed in, there is no list to move in"),
        };
        if n < 2 {
            return msg("only one choice");
        }
        *sel = step(*sel, n, delta);
        LensOutcome::None
    }

    pub(super) fn edit_toggle(&mut self) -> LensOutcome {
        match self.edit_mut().map(|e| &mut e.editor) {
            Some(Editor::Check {
                items,
                sel,
                adding: None,
            }) => match items.get_mut(*sel) {
                Some(i) => {
                    i.done = !i.done;
                    LensOutcome::None
                }
                None => msg("no row to tick"),
            },
            Some(_) => msg("this field is not a checklist"),
            None => LensOutcome::None,
        }
    }

    pub(super) fn edit_add(&mut self) -> LensOutcome {
        match self.edit_mut().map(|e| &mut e.editor) {
            Some(Editor::Check { adding, .. }) => {
                if adding.is_none() {
                    *adding = Some(String::new());
                }
                LensOutcome::None
            }
            Some(_) => msg("this field is not a checklist"),
            None => LensOutcome::None,
        }
    }

    pub(super) fn edit_delete(&mut self) -> LensOutcome {
        match self.edit_mut().map(|e| &mut e.editor) {
            Some(Editor::Check {
                items,
                sel,
                adding: None,
            }) => {
                if *sel < items.len() {
                    items.remove(*sel);
                    *sel = (*sel).min(items.len().saturating_sub(1));
                    LensOutcome::None
                } else {
                    msg("no row to delete")
                }
            }
            Some(_) => msg("this field is not a checklist"),
            None => LensOutcome::None,
        }
    }

    /// Clears the field (unsets it) after a preview-less plan.
    pub(super) fn edit_clear(&mut self) -> LensOutcome {
        let Some(e) = self.edit_mut() else {
            return LensOutcome::None;
        };
        if e.def.name == "subject" {
            e.error = Some("a subject is required".into());
            return LensOutcome::None;
        }
        let name = e.def.name.to_string();
        let (ops, force) = e.update_ops(Vec::new(), vec![name]);
        self.submit_edit(ops, "edit", force)
    }

    pub(super) fn edit_text_key(&mut self, key: KeyPress) -> Option<LensOutcome> {
        let e = self.edit_mut()?;
        match &mut e.editor {
            Editor::Line { text } => type_into(text, key, false).then(|| {
                e.error = None;
                LensOutcome::None
            }),
            Editor::Multi { text } => type_into(text, key, true).then(|| {
                e.error = None;
                LensOutcome::None
            }),
            Editor::Check { adding, items, .. } => {
                let buf = adding.as_mut()?;
                if key.mods.is_empty() && key.key == Key::Enter {
                    let text = buf.trim().to_string();
                    *adding = None;
                    if !text.is_empty() {
                        items.push(CheckItem { text, done: false });
                    }
                    return Some(LensOutcome::None);
                }
                type_into(buf, key, false).then_some(LensOutcome::None)
            }
            Editor::Choose { .. } => None,
        }
    }

    pub(super) fn edit_wants_text(&self) -> bool {
        match &self.modal {
            Modal::Edit(e) => match &e.editor {
                Editor::Line { .. } | Editor::Multi { .. } => true,
                Editor::Check { adding, .. } => adding.is_some(),
                Editor::Choose { .. } => false,
            },
            _ => false,
        }
    }

    /// Saves the editor: builds the value, plans, and applies or previews.
    pub(super) fn edit_save(&mut self) -> LensOutcome {
        let today = self.today.clone();
        let Some(e) = self.edit_mut() else {
            return LensOutcome::None;
        };
        let name = e.def.name;
        // Checklist: a pending "adding" line is committed by enter in
        // text_key, so enter here saves the list.
        let value: std::result::Result<Option<Value>, String> = match &e.editor {
            Editor::Choose { items, sel } => {
                let pick = items.get(*sel).cloned().unwrap_or_default();
                if name == "waiting_on" && pick == "other…" {
                    e.editor = Editor::Line {
                        text: String::new(),
                    };
                    return LensOutcome::None;
                }
                if name == "waiting_on" && pick == "(none)" {
                    Ok(None)
                } else if name == "status" {
                    let group = kind_info(&e.kind)
                        .and_then(|k| k.group_of(&pick))
                        .or_else(|| KINDS.iter().find_map(|k| k.group_of(&pick)));
                    if group == Some(Group::Waiting) {
                        // A waiting status needs to say what it waits on.
                        e.pending.push(("status".into(), Value::Text(pick)));
                        e.def = editable_fields(&e.kind)
                            .into_iter()
                            .find(|d| d.name == "waiting_on")
                            .expect("waiting_on");
                        e.editor = Editor::Choose {
                            items: WAITING.iter().map(|s| (*s).to_string()).collect(),
                            sel: 1,
                        };
                        return LensOutcome::None;
                    }
                    Ok(Some(Value::Text(pick)))
                } else {
                    Ok(Some(Value::Text(pick)))
                }
            }
            Editor::Line { text } => line_value(e.def, text, &today),
            Editor::Multi { text } => match e.def.ty {
                FieldType::TextList => {
                    let list: Vec<String> = text
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .map(String::from)
                        .collect();
                    Ok((!list.is_empty()).then_some(Value::List(list)))
                }
                _ => {
                    let t = text.trim_end().to_string();
                    Ok((!t.is_empty()).then_some(Value::Text(t)))
                }
            },
            Editor::Check { items, .. } => {
                Ok((!items.is_empty()).then(|| Value::Checklist(items.clone())))
            }
        };
        let value = match value {
            Ok(v) => v,
            Err(m) => {
                e.error = Some(m);
                return LensOutcome::None;
            }
        };
        if name == "subject" && value.is_none() {
            e.error = Some("a subject is required".into());
            return LensOutcome::None;
        }
        let mut set = std::mem::take(&mut e.pending);
        let mut unset = Vec::new();
        match value {
            Some(v) => set.push((name.to_string(), v)),
            None => unset.push(name.to_string()),
        }
        let (ops, force) = e.update_ops(set, unset);
        self.submit_edit(ops, "edit", force)
    }

    /// Sends an edit; on a refusal the editor stays up with the reason.
    fn submit_edit(&mut self, ops: Vec<Op>, title: &str, force: bool) -> LensOutcome {
        if ops.len() > super::capture::CAPTURE_MAX {
            let m = format!(
                "too_many: {} tickets selected, the limit is {}",
                ops.len(),
                super::capture::CAPTURE_MAX
            );
            if let Some(e) = self.edit_mut() {
                e.error = Some(m);
            }
            return LensOutcome::None;
        }
        let keep = ops.clone();
        match self.commit_with(ops, title, force) {
            Committed::Applied => {
                self.modal = Modal::None;
                seq(vec![close(), msg(self.status_text())])
            }
            Committed::Preview(plan) => {
                self.modal = Modal::Preview {
                    plan,
                    title: title.to_string(),
                };
                seq(vec![close(), open(OV_PREVIEW)])
            }
            Committed::Failed(m) => {
                if let Some(out) = self.open_clash(keep) {
                    return out;
                }
                if let Some(e) = self.edit_mut() {
                    e.error = Some(m);
                }
                LensOutcome::None
            }
        }
    }

    // ---- pickers -----------------------------------------------------------

    pub(super) fn open_link_picker(&mut self) -> LensOutcome {
        let Some(id) = self.current_id().map(String::from) else {
            return msg("no ticket");
        };
        self.open_pick(PickFor::Link { id }, PickKind::Ticket, None)
    }

    pub(super) fn open_pick(
        &mut self,
        purpose: PickFor,
        kind: PickKind,
        replacing: Option<&str>,
    ) -> LensOutcome {
        let items = self.backend.pick(kind, "").unwrap_or_default();
        self.modal = Modal::Pick(Box::new(PickState {
            purpose,
            kind,
            query: String::new(),
            items,
            sel: 0,
            link_ty: 0,
            error: None,
        }));
        if replacing.is_some() {
            seq(vec![close(), open(OV_PICK)])
        } else {
            open(OV_PICK)
        }
    }

    pub(super) fn pick_text_key(&mut self, key: KeyPress) -> Option<LensOutcome> {
        let Modal::Pick(p) = &mut self.modal else {
            return None;
        };
        if !type_into(&mut p.query, key, false) {
            return None;
        }
        p.error = None;
        p.sel = 0;
        let (kind, q) = (p.kind, p.query.clone());
        let items = self.backend.pick(kind, &q).unwrap_or_default();
        if let Modal::Pick(p) = &mut self.modal {
            p.items = items;
        }
        Some(LensOutcome::None)
    }

    pub(super) fn pick_move(&mut self, delta: i32) {
        if let Modal::Pick(p) = &mut self.modal {
            p.sel = step(p.sel, p.items.len(), delta);
        }
    }

    pub(super) fn pick_type(&mut self) {
        if let Modal::Pick(p) = &mut self.modal
            && matches!(p.purpose, PickFor::Link { .. })
        {
            p.link_ty = (p.link_ty + 1) % LINK_TYPES.len();
        }
    }

    pub(super) fn pick_choose(&mut self) -> LensOutcome {
        let Modal::Pick(p) = std::mem::replace(&mut self.modal, Modal::None) else {
            return LensOutcome::None;
        };
        let mut p = p;
        let Some(item) = p.items.get(p.sel).cloned() else {
            p.error = Some("nothing picked: type to search".into());
            self.modal = Modal::Pick(p);
            return LensOutcome::None;
        };
        let version = self.ticket.as_ref().map_or(0, |t| t.row.v);
        match p.purpose {
            PickFor::Link { id } => {
                let (_, ty, inward) = LINK_TYPES[p.link_ty];
                let (from, to) = if inward {
                    (item.id.clone(), id)
                } else {
                    (id, item.id.clone())
                };
                let op = Op::Link {
                    from,
                    ty: ty.to_string(),
                    to,
                    reason: None,
                };
                match self.commit(vec![op], "link") {
                    Committed::Applied => seq(vec![close(), msg(self.status_text())]),
                    Committed::Preview(plan) => {
                        self.modal = Modal::Preview {
                            plan,
                            title: "link".into(),
                        };
                        seq(vec![close(), open(OV_PREVIEW)])
                    }
                    Committed::Failed(m) => {
                        self.last = Last::Failed(m.clone());
                        seq(vec![close(), msg(m)])
                    }
                }
            }
            PickFor::Blocker { id } => {
                let op = Op::Link {
                    from: item.id.clone(),
                    ty: "blocks".to_string(),
                    to: id,
                    reason: None,
                };
                match self.commit(vec![op], "blocked") {
                    Committed::Applied => seq(vec![close(), msg(self.status_text())]),
                    Committed::Preview(plan) => {
                        self.modal = Modal::Preview {
                            plan,
                            title: "blocked".into(),
                        };
                        seq(vec![close(), open(OV_PREVIEW)])
                    }
                    Committed::Failed(m) => {
                        self.last = Last::Failed(m.clone());
                        seq(vec![close(), msg(m)])
                    }
                }
            }
            PickFor::Field { edit } => {
                let op = Op::Update {
                    id: edit.id.clone(),
                    version: if version > 0 { version } else { edit.version },
                    set: vec![(edit.def.name.to_string(), Value::Text(item.id))],
                    unset: Vec::new(),
                    reason: None,
                };
                match self.commit(vec![op], "edit") {
                    Committed::Applied => seq(vec![close(), msg(self.status_text())]),
                    Committed::Preview(plan) => {
                        self.modal = Modal::Preview {
                            plan,
                            title: "edit".into(),
                        };
                        seq(vec![close(), open(OV_PREVIEW)])
                    }
                    Committed::Failed(m) => {
                        self.last = Last::Failed(m.clone());
                        seq(vec![close(), msg(m)])
                    }
                }
            }
            PickFor::New { state } => {
                let mut st = *state;
                let idx = match &st.step {
                    NewStep::Field { idx, .. } => *idx,
                    NewStep::Kind { .. } => 0,
                };
                let names = required_names(&st.kind);
                st.values
                    .push((names[idx].to_string(), Value::Text(item.id)));
                self.new_advance(st, idx, true)
            }
        }
    }

    // ---- close -------------------------------------------------------------

    pub(super) fn open_close(&mut self) -> LensOutcome {
        if !self.marked.is_empty() {
            return self.open_bulk_close();
        }
        let Some(t) = &self.ticket else {
            return msg("no ticket");
        };
        if t.row.group.finished() {
            return msg(format!("{} is already closed", t.row.id));
        }
        let Some(info) = kind_info(&t.row.kind) else {
            return msg(format!(
                "“{}” is a kind the tickets view cannot change here",
                t.row.kind
            ));
        };
        let mut options = Vec::new();
        let mut note = None;
        for r in RESOLUTIONS {
            let want = if *r == "done" {
                Group::Done
            } else {
                Group::Canceled
            };
            let Some(st) = info.first_in(want) else {
                continue;
            };
            if t.row.kind == "question" && *r == "done" {
                note = Some(
                    "answering a question is the answer panel (owner path), not close".to_string(),
                );
                continue;
            }
            options.push(((*r).to_string(), st.to_string()));
        }
        if options.is_empty() {
            return msg("this ticket cannot be closed here");
        }
        self.modal = Modal::Close(CloseState {
            id: t.row.id.clone(),
            version: t.row.v,
            options,
            sel: 0,
            note,
            bulk: None,
        });
        open(OV_CLOSE)
    }

    pub(super) fn close_move(&mut self, delta: i32) {
        if let Modal::Close(c) = &mut self.modal {
            c.sel = step(c.sel, c.options.len(), delta);
        }
    }

    pub(super) fn close_go(&mut self) -> LensOutcome {
        let Modal::Close(c) = std::mem::replace(&mut self.modal, Modal::None) else {
            return LensOutcome::None;
        };
        let (resolution, status) = c.options[c.sel].clone();
        let (ops, force) = match &c.bulk {
            Some(t) => (
                t.iter()
                    .map(|(id, v)| Op::Close {
                        id: id.clone(),
                        version: *v,
                        status: None,
                        resolution: resolution.clone(),
                        reason: None,
                    })
                    .collect::<Vec<_>>(),
                true,
            ),
            None => (
                vec![Op::Close {
                    id: c.id,
                    version: c.version,
                    status: Some(status),
                    resolution,
                    reason: None,
                }],
                false,
            ),
        };
        if ops.len() > super::capture::CAPTURE_MAX {
            let m = format!(
                "too_many: {} tickets selected, the limit is {}",
                ops.len(),
                super::capture::CAPTURE_MAX
            );
            self.last = Last::Failed(m.clone());
            return seq(vec![close(), msg(m)]);
        }
        match self.commit_with(ops, "close", force) {
            Committed::Applied => seq(vec![close(), msg(self.status_text())]),
            Committed::Preview(plan) => {
                self.modal = Modal::Preview {
                    plan,
                    title: "close".into(),
                };
                seq(vec![close(), open(OV_PREVIEW)])
            }
            Committed::Failed(m) => {
                self.last = Last::Failed(m.clone());
                seq(vec![close(), msg(m)])
            }
        }
    }

    // ---- new ---------------------------------------------------------------

    pub(super) fn open_new(&mut self) -> LensOutcome {
        self.modal = Modal::New(Box::new(NewState {
            step: NewStep::Kind { sel: 0 },
            kind: String::new(),
            values: Vec::new(),
            error: None,
        }));
        open(OV_NEW)
    }

    pub(super) fn new_move(&mut self, delta: i32) -> LensOutcome {
        if let Modal::New(n) = &mut self.modal {
            if let NewStep::Kind { sel } = &mut n.step {
                *sel = step(*sel, KINDS.len(), delta);
            } else {
                return msg("the kind is chosen; type the fields");
            }
        }
        LensOutcome::None
    }

    pub(super) fn new_wants_text(&self) -> bool {
        matches!(&self.modal, Modal::New(n) if matches!(n.step, NewStep::Field { .. }))
    }

    pub(super) fn new_text_key(&mut self, key: KeyPress) -> Option<LensOutcome> {
        let Modal::New(n) = &mut self.modal else {
            return None;
        };
        let NewStep::Field { text, .. } = &mut n.step else {
            return None;
        };
        type_into(text, key, false).then(|| {
            n.error = None;
            LensOutcome::None
        })
    }

    pub(super) fn new_go(&mut self) -> LensOutcome {
        let Modal::New(n) = std::mem::replace(&mut self.modal, Modal::None) else {
            return LensOutcome::None;
        };
        let mut st = *n;
        match &st.step {
            NewStep::Kind { sel } => {
                st.kind = KINDS[*sel].name.to_string();
                self.new_prompt(st, 0)
            }
            NewStep::Field { idx, text } => {
                let idx = *idx;
                let names = required_names(&st.kind);
                let name = names[idx];
                let def = editable_fields(&st.kind)
                    .into_iter()
                    .find(|d| d.name == name)
                    .expect("required field");
                match line_value(def, text, &self.today) {
                    Ok(Some(v)) => {
                        st.values.push((name.to_string(), v));
                        self.new_advance(st, idx, false)
                    }
                    Ok(None) => {
                        st.error = Some(format!("{name} is required"));
                        self.modal = Modal::New(Box::new(st));
                        LensOutcome::None
                    }
                    Err(m) => {
                        st.error = Some(m);
                        self.modal = Modal::New(Box::new(st));
                        LensOutcome::None
                    }
                }
            }
        }
    }

    /// Shows the prompt for required field `idx`, or the picker for a ref.
    fn new_prompt(&mut self, st: NewState, idx: usize) -> LensOutcome {
        let names = required_names(&st.kind);
        let name = names[idx];
        let def = editable_fields(&st.kind)
            .into_iter()
            .find(|d| d.name == name)
            .expect("required field");
        if let FieldType::Ref(prefix) = def.ty {
            let kind = if prefix == "AS" {
                PickKind::Asset
            } else {
                PickKind::Ticket
            };
            let mut st = st;
            st.step = NewStep::Field {
                idx,
                text: String::new(),
            };
            return self.open_pick(
                PickFor::New {
                    state: Box::new(st),
                },
                kind,
                Some(OV_NEW),
            );
        }
        let mut st = st;
        st.step = NewStep::Field {
            idx,
            text: String::new(),
        };
        self.modal = Modal::New(Box::new(st));
        LensOutcome::None
    }

    /// After field `idx` is answered: the next prompt, or create.
    fn new_advance(&mut self, st: NewState, idx: usize, from_pick: bool) -> LensOutcome {
        let names = required_names(&st.kind);
        if idx + 1 < names.len() {
            let out = self.new_prompt(st, idx + 1);
            // A picker answer came from the picker overlay: swap back.
            return if from_pick && matches!(self.modal, Modal::New(_)) {
                seq(vec![close(), open(OV_NEW)])
            } else {
                out
            };
        }
        let op = Op::Create {
            kind: st.kind.clone(),
            fields: st.values.clone(),
        };
        let title = "new";
        match self.commit(vec![op], title) {
            Committed::Applied => {
                self.modal = Modal::None;
                seq(vec![close(), msg(self.status_text())])
            }
            Committed::Preview(plan) => {
                self.modal = Modal::Preview {
                    plan,
                    title: title.into(),
                };
                seq(vec![close(), open(OV_PREVIEW)])
            }
            Committed::Failed(m) => {
                let mut st = st;
                st.error = Some(m);
                let last = names.len() - 1;
                st.values.pop();
                st.step = NewStep::Field {
                    idx: last,
                    text: String::new(),
                };
                self.modal = Modal::New(Box::new(st));
                if from_pick {
                    seq(vec![close(), open(OV_NEW)])
                } else {
                    LensOutcome::None
                }
            }
        }
    }
}

/// What a commit did.
pub(super) enum Committed {
    Applied,
    Preview(Plan),
    Failed(String),
}

/// Required field names for create: the subject, then the kind's own.
pub(super) fn required_names(kind: &str) -> Vec<&'static str> {
    let mut v = vec!["subject"];
    if let Some(k) = kind_info(kind) {
        v.extend(k.fields.iter().filter(|d| d.required).map(|d| d.name));
    }
    v
}

fn line_value(
    def: FieldDef,
    text: &str,
    today: &str,
) -> std::result::Result<Option<Value>, String> {
    let t = text.trim();
    match def.ty {
        FieldType::When => Ok(parse_when_input(t, today)?.map(Value::Text)),
        FieldType::Money => {
            if t.is_empty() {
                Ok(None)
            } else {
                parse_money_input(t).map(Some)
            }
        }
        FieldType::Int => {
            if t.is_empty() {
                Ok(None)
            } else {
                t.parse::<i64>()
                    .map(|n| Some(Value::Int(n)))
                    .map_err(|_| format!("{t:?} is not a whole number"))
            }
        }
        FieldType::Tags => {
            let tags: Vec<String> = t.split_whitespace().map(str::to_lowercase).collect();
            for tag in &tags {
                if !is_slug(tag) {
                    return Err(format!("{tag:?} is not a tag: use a-z, 0-9 and -"));
                }
            }
            Ok((!tags.is_empty()).then_some(Value::List(tags)))
        }
        FieldType::Slug => {
            if t.is_empty() {
                Ok(None)
            } else if is_slug(t) {
                Ok(Some(Value::Text(t.to_string())))
            } else {
                Err(format!("{t:?} is not a slug: use a-z, 0-9 and -"))
            }
        }
        _ => Ok((!t.is_empty()).then(|| Value::Text(t.to_string()))),
    }
}

fn is_slug(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(f) if f.is_ascii_lowercase() || f.is_ascii_digit())
        && s.len() <= 40
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

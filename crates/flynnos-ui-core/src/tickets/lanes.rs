//! Lanes and lane moves (spec section 11.1 and 11.2). A move is a plan: a
//! plain status change applies at once with undo; a close, a promote or a
//! link previews. Refused moves say why. Keyboard (`<` `>`) and a drag
//! ([`super::TicketsLens::move_to_lane`]) run the same rules.

use super::backend::{Op, PickKind, Query, Result, SortKey, StateFilter, Term};
use super::data::{Group, KINDS, Lane, Row, Ticket, Value, format_date, kind_info, parse_date};
use super::state::{Last, Modal, OV_CHOOSE, OV_REASON, PickFor, State, ViewMode, type_into};
use crate::keys::KeyPress;
use crate::lens::LensOutcome;

/// What choosing a row of a move dialog does.
#[derive(Clone, Debug)]
pub(super) enum Act {
    /// Plan these ops (the title names the dialog the preview came from).
    Ops(Vec<Op>, String),
    /// Pick a kind to promote an idea to, landing in `target`.
    Promote {
        id: String,
        version: u32,
        target: Group,
    },
    /// Pick the ticket that blocks `id`.
    PickBlocker {
        id: String,
    },
    /// Type a waiting reason for `id` (the kind's waiting status).
    Reason {
        id: String,
        version: u32,
        status: String,
    },
    /// Type a question to the owner about `on`.
    Ask {
        on: String,
        subject: String,
    },
    /// Close a blocker with the usual preview.
    CloseTicket {
        id: String,
    },
    Nothing,
}

pub(super) struct ChooseState {
    pub title: String,
    pub prompt: Vec<String>,
    pub items: Vec<(String, Act)>,
    pub sel: usize,
}

pub(super) enum ReasonKind {
    Waiting {
        id: String,
        version: u32,
        status: String,
    },
    Question {
        on: String,
    },
}

pub(super) struct ReasonState {
    pub title: String,
    pub prompt: String,
    pub label: String,
    pub input: String,
    pub kind: ReasonKind,
    pub error: Option<String>,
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

const REASONS: &[&str] = &["part", "weather", "agent:claude"];
const PROMOTE_TO: &[&str] = &["task", "build", "bug", "chore", "purchase", "epic"];

impl State {
    // ---- loading -----------------------------------------------------------

    /// Open tickets, plus those closed inside the Done window.
    pub(super) fn find_lanes(&mut self) -> Result<Vec<Row>> {
        let open = Query {
            state: StateFilter::Open,
            ..self.query.clone()
        };
        let mut rows = self.find_all(&open)?;
        let today = parse_date(&self.backend.today()).unwrap_or(0);
        let mut closed = self.query.clone();
        closed.state = StateFilter::Closed;
        closed.terms.push(Term {
            field: "updated".into(),
            cmp: super::backend::Cmp::Gt,
            value: format_date(today - self.done_window - 1),
        });
        closed.order = vec![SortKey {
            field: "updated".into(),
            desc: true,
        }];
        rows.extend(self.find_all(&closed)?);
        Ok(rows)
    }

    /// Every page of a query (the lanes need all of it); a cut result is
    /// remembered so the view can say so.
    fn find_all(&mut self, q: &Query) -> Result<Vec<Row>> {
        let mut rows = Vec::new();
        let mut q = Query {
            cursor: None,
            ..q.clone()
        };
        for _ in 0..50 {
            let page = self.backend.find(&q)?;
            rows.extend(page.rows);
            self.truncated |= page.truncated;
            match page.next_cursor {
                Some(c) => q.cursor = Some(c),
                None => return Ok(rows),
            }
        }
        self.truncated = true;
        Ok(rows)
    }

    pub(super) fn lane_rows(&self, lane: usize) -> Vec<&Row> {
        let l = Lane::ALL[lane.min(Lane::ALL.len() - 1)];
        self.rows.iter().filter(|r| r.lane == l).collect()
    }

    /// Puts the cursor on `want` if it is in a lane, else keeps it in range.
    pub(super) fn place_card(&mut self, want: Option<&str>) {
        if let Some(id) = want
            && let Some(r) = self.rows.iter().find(|r| r.id == id)
            && let Some(li) = Lane::ALL.iter().position(|l| *l == r.lane)
        {
            self.lane = li;
            self.card = self
                .lane_rows(li)
                .iter()
                .position(|r| r.id == id)
                .unwrap_or(0);
            return;
        }
        let n = self.lane_rows(self.lane).len();
        self.card = self.card.min(n.saturating_sub(1));
    }

    pub(super) fn move_card_cursor(&mut self, delta: i64) {
        let n = self.lane_rows(self.lane).len() as i64;
        if n == 0 {
            return;
        }
        self.card = (self.card as i64 + delta).clamp(0, n - 1) as usize;
        self.load_detail();
    }

    /// Moves the focus to the next or previous lane. In the list view the
    /// same keys step between the list and the ticket's detail (the
    /// narrow layout shows one at a time; the wide one shows both).
    pub(super) fn lane_step(&mut self, delta: i64) -> LensOutcome {
        if self.mode != ViewMode::Lanes {
            if self.current_id().is_none() {
                return LensOutcome::Message("no tickets listed".into());
            }
            let want = delta > 0;
            if self.detail_open == want {
                // Wide layout: the ticket is always beside the list, so
                // there is nothing to step to (listed in keysweep-noops).
                return LensOutcome::None;
            }
            self.detail_open = want;
            if want {
                self.see_current();
            }
            return LensOutcome::None;
        }
        let max = Lane::ALL.len() as i64 - 1;
        let to = (self.lane as i64 + delta).clamp(0, max) as usize;
        if to == self.lane {
            return LensOutcome::Message(if delta < 0 {
                "this is the first lane".into()
            } else {
                "this is the last lane".into()
            });
        }
        self.lane = to;
        let n = self.lane_rows(self.lane).len();
        self.card = self.card.min(n.saturating_sub(1));
        self.load_detail();
        LensOutcome::None
    }

    pub(super) fn toggle_view(&mut self) {
        let want = self.current_id().map(String::from);
        self.mode = match self.mode {
            ViewMode::List => ViewMode::Lanes,
            ViewMode::Lanes => ViewMode::List,
        };
        self.detail_open = false;
        self.reload(want.as_deref());
    }

    pub(super) fn cycle_window(&mut self) {
        self.done_window = match self.done_window {
            0 => 7,
            7 => 30,
            _ => 0,
        };
        self.reload(None);
    }

    // ---- moves -------------------------------------------------------------

    /// One lane left (`<`) or right (`>`) of the ticket's own lane.
    pub(super) fn move_step(&mut self, delta: i64) -> LensOutcome {
        let Some(t) = &self.ticket else {
            return msg("no ticket");
        };
        let at = Lane::ALL.iter().position(|l| *l == t.row.lane).unwrap_or(0) as i64;
        let to = at + delta;
        if to < 0 || to >= Lane::ALL.len() as i64 {
            return msg(format!("{} is already in the last lane that way", t.row.id));
        }
        self.move_to(Lane::ALL[to as usize])
    }

    fn refuse(&mut self, why: String) -> LensOutcome {
        self.last = Last::Failed(why.clone());
        msg(why)
    }

    /// Moves the open ticket into `target`, by the per-kind table.
    pub(super) fn move_to(&mut self, target: Lane) -> LensOutcome {
        let Some(t) = self.ticket.clone() else {
            return msg("no ticket");
        };
        let r = &t.row;
        let Some(info) = kind_info(&r.kind) else {
            return msg(format!(
                "“{}” is a kind the tickets view cannot change here",
                r.kind
            ));
        };
        let from = r.lane;
        if from == target {
            return msg(format!("{} is already in {}", r.id, target.title()));
        }
        if from == Lane::Done {
            return self.refuse(format!("{} is closed: reopen it first (O)", r.id));
        }
        if target == Lane::Done {
            return self.open_close();
        }
        if from == Lane::BlockedWaiting && !r.blocked_by.is_empty() {
            return self.blocked_dialog(&t);
        }
        if from == Lane::NeedsFlynn && r.kind == "question" {
            return self.open_answer();
        }
        match target {
            Lane::Ideas => {
                if r.kind == "idea" {
                    return self.refuse("an idea is already in Ideas".into());
                }
                match info.first_in(Group::Backlog) {
                    Some(st) => self.status_move(&t, st),
                    None => self.refuse(format!("a {} has no backlog", r.kind)),
                }
            }
            Lane::Todo => {
                if r.kind == "idea" {
                    return self.promote_dialog(&t, Group::Todo);
                }
                if r.kind == "purchase" {
                    return self.refuse("a purchase has no to-do status".into());
                }
                self.group_move(&t, Group::Todo)
            }
            Lane::InProgress => {
                match r.kind.as_str() {
                    "errand" => {
                        return self.refuse("an errand goes straight to done".into());
                    }
                    "question" => {
                        return self
                            .refuse("a question is asked or answered: use Needs Flynn".into());
                    }
                    "idea" => return self.idea_progress_dialog(&t),
                    _ => {}
                }
                self.group_move(&t, Group::Active)
            }
            Lane::BlockedWaiting => self.blocked_or_waiting_dialog(&t),
            Lane::NeedsFlynn => self.needs_flynn(&t),
            Lane::Done => unreachable!("handled above"),
        }
    }

    /// A status change that also drops a stale `waiting_on`.
    fn status_ops(&self, t: &Ticket, status: &str) -> Vec<Op> {
        let r = &t.row;
        vec![Op::Update {
            id: r.id.clone(),
            version: r.v,
            set: vec![("status".into(), Value::Text(status.into()))],
            unset: if r.waiting_on.is_some() {
                vec!["waiting_on".into()]
            } else {
                Vec::new()
            },
            reason: None,
        }]
    }

    fn status_move(&mut self, t: &Ticket, status: &str) -> LensOutcome {
        let ops = self.status_ops(t, status);
        self.commit_top(ops, "move")
    }

    /// Moves to the kind's status in `group`; asks when there are several.
    fn group_move(&mut self, t: &Ticket, group: Group) -> LensOutcome {
        let Some(info) = kind_info(&t.row.kind) else {
            return msg(format!(
                "“{}” is a kind the tickets view cannot change here",
                t.row.kind
            ));
        };
        let options: Vec<&str> = info
            .statuses
            .iter()
            .filter(|(_, g)| *g == group)
            .map(|(s, _)| *s)
            .collect();
        // FT-1164: a task has review beside doing, but a drag or a move key
        // into In progress means doing, as it always has; review is picked
        // in the status editor
        if t.row.kind == "task" && group == Group::Active && options.contains(&"doing") {
            return self.status_move(t, "doing");
        }
        match options.as_slice() {
            [] => self.refuse(format!("a {} has no {} status", t.row.kind, group.as_str())),
            [one] => self.status_move(t, one),
            many => {
                let items = many
                    .iter()
                    .map(|s| {
                        (
                            (*s).to_string(),
                            Act::Ops(self.status_ops(t, s), "move".into()),
                        )
                    })
                    .collect();
                self.open_choose(
                    "MOVE",
                    vec![format!("Which {} status?", group.as_str())],
                    items,
                )
            }
        }
    }

    fn idea_progress_dialog(&mut self, t: &Ticket) -> LensOutcome {
        let items = vec![
            (
                "exploring".to_string(),
                Act::Ops(self.status_ops(t, "exploring"), "move".into()),
            ),
            (
                "promote to another kind…".to_string(),
                Act::Promote {
                    id: t.row.id.clone(),
                    version: t.row.v,
                    target: Group::Active,
                },
            ),
        ];
        self.open_choose(
            "MOVE",
            vec!["An idea in progress is exploring, or promoted.".into()],
            items,
        )
    }

    fn promote_dialog(&mut self, t: &Ticket, target: Group) -> LensOutcome {
        self.open_choose(
            "PROMOTE",
            vec!["Promote this idea to which kind? A preview follows.".into()],
            self.promote_items(&t.row.id, t.row.v, target),
        )
    }

    fn promote_items(&self, id: &str, version: u32, target: Group) -> Vec<(String, Act)> {
        PROMOTE_TO
            .iter()
            .map(|k| {
                let ki = KINDS.iter().find(|x| x.name == *k).expect("kind");
                let mut set = vec![("kind".to_string(), Value::Text((*k).into()))];
                if let Some(st) = ki.first_in(target) {
                    set.push(("status".into(), Value::Text(st.into())));
                }
                (
                    (*k).to_string(),
                    Act::Ops(
                        vec![Op::Update {
                            id: id.into(),
                            version,
                            set,
                            unset: Vec::new(),
                            reason: None,
                        }],
                        "promote".into(),
                    ),
                )
            })
            .collect()
    }

    /// Into Blocked / Waiting: a blocker ticket, or a waiting reason.
    fn blocked_or_waiting_dialog(&mut self, t: &Ticket) -> LensOutcome {
        let Some(info) = kind_info(&t.row.kind) else {
            return msg(format!(
                "“{}” is a kind the tickets view cannot change here",
                t.row.kind
            ));
        };
        let mut items: Vec<(String, Act)> = Vec::new();
        if let Some(w) = info.first_in(Group::Waiting) {
            for reason in REASONS {
                items.push((
                    format!("waiting on {reason}"),
                    Act::Ops(
                        vec![Op::Update {
                            id: t.row.id.clone(),
                            version: t.row.v,
                            set: vec![
                                ("status".into(), Value::Text(w.into())),
                                ("waiting_on".into(), Value::Text((*reason).into())),
                            ],
                            unset: Vec::new(),
                            reason: None,
                        }],
                        "move".into(),
                    ),
                ));
            }
            items.push((
                "waiting on something else…".into(),
                Act::Reason {
                    id: t.row.id.clone(),
                    version: t.row.v,
                    status: w.into(),
                },
            ));
        }
        items.push((
            "blocked by a ticket…".into(),
            Act::PickBlocker {
                id: t.row.id.clone(),
            },
        ));
        let prompt = if info.can_wait() {
            "Blocked by which ticket, or waiting on what?"
        } else {
            "A blocker only: this kind has no waiting status. Blocked by which ticket?"
        };
        self.open_choose("BLOCKED / WAITING", vec![prompt.into()], items)
    }

    /// Into Needs Flynn: waiting on the owner, or a question about it.
    fn needs_flynn(&mut self, t: &Ticket) -> LensOutcome {
        let r = &t.row;
        let Some(info) = kind_info(&r.kind) else {
            return msg(format!(
                "“{}” is a kind the tickets view cannot change here",
                r.kind
            ));
        };
        if r.kind == "question" {
            let ops = vec![Op::Update {
                id: r.id.clone(),
                version: r.v,
                set: vec![("status".into(), Value::Text("asked".into()))],
                unset: Vec::new(),
                reason: None,
            }];
            return self.commit_top(ops, "move");
        }
        if let Some(w) = info.first_in(Group::Waiting) {
            let ops = vec![Op::Update {
                id: r.id.clone(),
                version: r.v,
                set: vec![
                    ("status".into(), Value::Text(w.into())),
                    ("waiting_on".into(), Value::Text("owner".into())),
                ],
                unset: Vec::new(),
                reason: None,
            }];
            return self.commit_top(ops, "move");
        }
        // No waiting status: suggest a question about it instead.
        let subject = format!("About {}: {}", r.id, r.subject);
        let items = vec![
            (
                "ask a question about it…".to_string(),
                Act::Ask {
                    on: r.id.clone(),
                    subject,
                },
            ),
            ("cancel".to_string(), Act::Nothing),
        ];
        self.open_choose(
            "NEEDS FLYNN",
            vec![format!(
                "A {} has no waiting status. Ask a question about it instead? It shows in Needs Flynn and blocks this ticket.",
                r.kind
            )],
            items,
        )
    }

    /// A plain move out of an open blocker is refused, with choices.
    fn blocked_dialog(&mut self, t: &Ticket) -> LensOutcome {
        let r = &t.row;
        let mut items: Vec<(String, Act)> = Vec::new();
        for l in t.links.iter().filter(|l| l.ty == "blocks" && l.inward) {
            if r.blocked_by.contains(&l.other) {
                items.push((
                    format!("close {}", l.other),
                    Act::CloseTicket {
                        id: l.other.clone(),
                    },
                ));
                items.push((
                    format!("remove the link from {} ({})", l.other, l.id),
                    Act::Ops(
                        vec![Op::Unlink {
                            link: l.id.clone(),
                            reason: None,
                        }],
                        "unblock".into(),
                    ),
                ));
            }
        }
        items.push(("cancel".into(), Act::Nothing));
        self.last = Last::Failed(format!(
            "{} is blocked by {}: not moved",
            r.id,
            r.blocked_by.join(", ")
        ));
        self.open_choose(
            "BLOCKED",
            vec![format!(
                "{} is blocked by {}. A plain move is refused.",
                r.id,
                r.blocked_by.join(", ")
            )],
            items,
        )
    }

    // ---- the choose dialog -------------------------------------------------

    fn open_choose(
        &mut self,
        title: &str,
        prompt: Vec<String>,
        items: Vec<(String, Act)>,
    ) -> LensOutcome {
        self.modal = Modal::Choose(Box::new(ChooseState {
            title: title.into(),
            prompt,
            items,
            sel: 0,
        }));
        open(OV_CHOOSE)
    }

    pub(super) fn choose_move(&mut self, delta: i32) -> LensOutcome {
        if let Modal::Choose(c) = &mut self.modal {
            if c.items.len() < 2 {
                return LensOutcome::Message("only one choice".into());
            }
            let n = c.items.len() as i64;
            c.sel = ((c.sel as i64 + i64::from(delta)).rem_euclid(n)) as usize;
        }
        LensOutcome::None
    }

    /// What an empty cursor says: this lane (others have tickets) or the list.
    pub(super) fn empty_note(&self) -> &'static str {
        if self.mode == ViewMode::Lanes
            && (0..Lane::ALL.len()).any(|l| !self.lane_rows(l).is_empty())
        {
            "this lane is empty"
        } else {
            "no tickets listed"
        }
    }

    pub(super) fn choose_go(&mut self) -> LensOutcome {
        let Modal::Choose(c) = std::mem::replace(&mut self.modal, Modal::None) else {
            return LensOutcome::None;
        };
        let Some((_, act)) = c.items.get(c.sel).cloned() else {
            return close();
        };
        let out = match act {
            Act::Nothing => LensOutcome::None,
            Act::Ops(ops, title) => self.commit_top(ops, &title),
            Act::Promote {
                id,
                version,
                target,
            } => self.open_choose(
                "PROMOTE",
                vec!["Promote this idea to which kind? A preview follows.".into()],
                self.promote_items(&id, version, target),
            ),
            Act::PickBlocker { id } => {
                return self.open_pick(PickFor::Blocker { id }, PickKind::Ticket, Some(OV_CHOOSE));
            }
            Act::Reason {
                id,
                version,
                status,
            } => {
                self.modal = Modal::Reason(Box::new(ReasonState {
                    title: "WAITING".into(),
                    prompt: "Waiting on what?".into(),
                    label: "waiting on".into(),
                    input: String::new(),
                    kind: ReasonKind::Waiting {
                        id,
                        version,
                        status,
                    },
                    error: None,
                }));
                open(OV_REASON)
            }
            Act::Ask { on, subject } => {
                self.modal = Modal::Reason(Box::new(ReasonState {
                    title: "ASK A QUESTION".into(),
                    prompt: "The question shows in Needs Flynn; the ticket waits behind it.".into(),
                    label: "question".into(),
                    input: subject,
                    kind: ReasonKind::Question { on },
                    error: None,
                }));
                open(OV_REASON)
            }
            Act::CloseTicket { id } => match self.backend.get(&id) {
                Ok(b) => {
                    let ops = vec![Op::Close {
                        id: b.row.id.clone(),
                        version: b.row.v,
                        status: None,
                        resolution: "done".into(),
                        reason: None,
                    }];
                    self.commit_top(ops, "close")
                }
                Err(e) => self.refuse(e.to_string()),
            },
        };
        // The dialog is closed; what it opened (a preview, a text box, a
        // picker) replaces it. A picker already did its own swap.
        seq(vec![close(), out])
    }

    pub(super) fn reason_wants_text(&self) -> bool {
        matches!(self.modal, Modal::Reason(_))
    }

    pub(super) fn reason_text_key(&mut self, key: KeyPress) -> Option<LensOutcome> {
        let Modal::Reason(r) = &mut self.modal else {
            return None;
        };
        type_into(&mut r.input, key, false).then(|| {
            r.error = None;
            LensOutcome::None
        })
    }

    pub(super) fn reason_send(&mut self) -> LensOutcome {
        let Modal::Reason(r) = std::mem::replace(&mut self.modal, Modal::None) else {
            return LensOutcome::None;
        };
        let text = r.input.trim().to_string();
        if text.is_empty() {
            let mut r = r;
            r.error = Some("type something first".into());
            self.modal = Modal::Reason(r);
            return LensOutcome::None;
        }
        let ops = match &r.kind {
            ReasonKind::Waiting {
                id,
                version,
                status,
            } => vec![Op::Update {
                id: id.clone(),
                version: *version,
                set: vec![
                    ("status".into(), Value::Text(status.clone())),
                    ("waiting_on".into(), Value::Text(text)),
                ],
                unset: Vec::new(),
                reason: None,
            }],
            ReasonKind::Question { on } => vec![Op::Ask {
                on: on.clone(),
                subject: text,
                choices: Vec::new(),
                recommendation: None,
                reason: None,
            }],
        };
        let out = self.commit_top(ops, "move");
        // A failed plan leaves the text box up with the reason.
        if let Last::Failed(e) = &self.last
            && !matches!(self.modal, Modal::Preview { .. })
            && self.receipt_unchanged_after_fail(&out)
        {
            let mut r = r;
            r.error = Some(e.clone());
            self.modal = Modal::Reason(r);
            return LensOutcome::None;
        }
        seq(vec![close(), out])
    }

    /// Whether a commit's outcome was a plain refusal message.
    fn receipt_unchanged_after_fail(&self, out: &LensOutcome) -> bool {
        matches!(out, LensOutcome::Message(m) if matches!(&self.last, Last::Failed(f) if f == m))
    }
}

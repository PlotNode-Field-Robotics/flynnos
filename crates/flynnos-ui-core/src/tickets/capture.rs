//! Quick capture and the question panel (spec section 11.3).

use super::backend::Op;
use super::data::Value;
use super::state::{Last, Modal, State, type_into};
use crate::keys::KeyPress;
use crate::lens::LensOutcome;

pub(super) const OV_CAPTURE: &str = "tickets.capture";
pub(super) const OV_QUESTION: &str = "tickets.question";
/// The most ideas one capture call takes (spec section 8.1).
pub const CAPTURE_MAX: usize = 200;
/// The longest idea (spec section 8.1: a subject is 1 to 200 characters).
pub const IDEA_MAX: usize = 200;
/// The most text one paste into the capture box may carry. A bigger paste is
/// refused whole, so a stray clipboard cannot flood the view.
pub const PASTE_MAX: usize = 64 * 1024;
/// The longest free answer, in characters.
pub const ANSWER_MAX: usize = 4000;

pub(super) struct CaptureState {
    /// Lines pasted (or typed and accepted) so far, one idea each.
    pub lines: Vec<String>,
    /// The line being typed.
    pub input: String,
    pub error: Option<String>,
}

pub(super) struct QuestionState {
    pub id: String,
    pub version: u32,
    pub subject: String,
    pub choices: Vec<String>,
    pub recommendation: Option<String>,
    /// The picked choice (starts on Claude's pick).
    pub sel: Option<usize>,
    /// The free answer, while typing one.
    pub free: Option<String>,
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

/// Splits pasted text into ideas: one per non-empty line.
pub fn split_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

/// Which choice is Claude's pick: the recommendation names it by text, by
/// letter (`B`) or by number (`2`).
pub fn recommended_index(choices: &[String], rec: &str) -> Option<usize> {
    let r = rec.trim();
    if let Some(i) = choices.iter().position(|c| c.eq_ignore_ascii_case(r)) {
        return Some(i);
    }
    let mut it = r.chars();
    let (first, rest) = (it.next()?, it.as_str());
    if rest.is_empty() || rest.starts_with([' ', ':', '.', ')']) {
        if first.is_ascii_alphabetic() {
            let i = (first.to_ascii_uppercase() as u8 - b'A') as usize;
            return (i < choices.len()).then_some(i);
        }
        if let Some(d) = first.to_digit(10) {
            let i = (d as usize).checked_sub(1)?;
            return (i < choices.len()).then_some(i);
        }
    }
    None
}

impl State {
    // ---- quick capture -----------------------------------------------------

    pub(super) fn open_capture(&mut self) -> LensOutcome {
        match self.modal {
            Modal::Capture(_) => return LensOutcome::None,
            // `i` is a global key: it must not replace a dialog that is open
            // (an editor half filled in, a preview waiting to be applied).
            Modal::None => {}
            _ => return msg("finish or cancel this dialog first (esc), then press i"),
        }
        self.modal = Modal::Capture(CaptureState {
            lines: Vec::new(),
            input: String::new(),
            error: None,
        });
        open(OV_CAPTURE)
    }

    pub(super) fn capture_text_key(&mut self, key: KeyPress) -> Option<LensOutcome> {
        let Modal::Capture(c) = &mut self.modal else {
            return None;
        };
        type_into(&mut c.input, key, false).then(|| {
            c.error = None;
            LensOutcome::None
        })
    }

    /// Pasted text: many lines make many ideas, none of them sent yet.
    pub(super) fn capture_paste(&mut self, text: &str, overlay_open: bool) -> LensOutcome {
        let mut out = LensOutcome::None;
        if !overlay_open {
            out = self.open_capture();
        }
        let Modal::Capture(c) = &mut self.modal else {
            return LensOutcome::None;
        };
        if text.len() > PASTE_MAX {
            c.error = Some(format!(
                "that paste is {} KiB: the limit is {} KiB. Nothing was added.",
                text.len().div_ceil(1024),
                PASTE_MAX / 1024
            ));
            return out;
        }
        let lines = split_lines(text);
        if let Some((i, l)) = lines
            .iter()
            .enumerate()
            .find(|(_, l)| l.chars().count() > IDEA_MAX)
        {
            c.error = Some(format!(
                "line {} is {} characters: an idea is at most {IDEA_MAX}. Nothing was added.",
                i + 1,
                l.chars().count()
            ));
            return out;
        }
        let single_line = !text.trim_end().contains('\n');
        if single_line {
            let joined = format!("{}{}", c.input, text.trim());
            if joined.chars().count() > IDEA_MAX {
                c.error = Some(format!(
                    "that makes {} characters: an idea is at most {IDEA_MAX}. Nothing was added.",
                    joined.chars().count()
                ));
                return out;
            }
            c.input = joined;
        } else {
            let mut all = c.lines.clone();
            if !c.input.trim().is_empty() {
                all.push(c.input.trim().to_string());
            }
            all.extend(lines);
            if all.len() > CAPTURE_MAX {
                c.error = Some(format!(
                    "{} lines: the limit is {CAPTURE_MAX} per capture. Nothing was added.",
                    all.len()
                ));
                return out;
            }
            c.lines = all;
            c.input.clear();
        }
        c.error = None;
        out
    }

    pub(super) fn capture_send(&mut self) -> LensOutcome {
        let Modal::Capture(c) = &mut self.modal else {
            return LensOutcome::None;
        };
        let mut subjects = c.lines.clone();
        if !c.input.trim().is_empty() {
            subjects.push(c.input.trim().to_string());
        }
        if subjects.is_empty() {
            c.error = Some("type an idea, or paste some lines".into());
            return LensOutcome::None;
        }
        // Refused before sending, with the count.
        if subjects.len() > CAPTURE_MAX {
            c.error = Some(format!(
                "{} ideas: the limit is {CAPTURE_MAX} per capture",
                subjects.len()
            ));
            return LensOutcome::None;
        }
        let key = self.new_key();
        match self.backend.capture(&subjects, &key) {
            Ok(rc) => {
                self.modal = Modal::None;
                let n = rc.created.len();
                let span = match (rc.created.first(), rc.created.last()) {
                    (Some(a), Some(b)) if a != b => format!("{a}..{b}"),
                    (Some(a), _) => a.clone(),
                    _ => String::new(),
                };
                self.last = Last::Done(format!(
                    "captured {n} idea{} {span} · {}",
                    if n == 1 { "" } else { "s" },
                    rc.id
                ));
                self.receipt = Some(rc.id);
                self.receipt_undoable = rc.undoable;
                self.reload(None);
                seq(vec![close(), msg(self.status_text())])
            }
            Err(e) => {
                if let Modal::Capture(c) = &mut self.modal {
                    c.error = Some(e.to_string());
                }
                LensOutcome::None
            }
        }
    }

    // ---- the question panel ------------------------------------------------

    /// Opens the panel for the open ticket when it is an open question.
    pub(super) fn open_answer(&mut self) -> LensOutcome {
        let Some(t) = &self.ticket else {
            return msg("no ticket");
        };
        if t.row.kind != "question" {
            return msg(format!("{} is not a question", t.row.id));
        }
        if t.row.group.finished() {
            return msg(format!("{} is already closed", t.row.id));
        }
        let choices = match t.fields.get("choices") {
            Some(Value::List(l)) => l.clone(),
            _ => Vec::new(),
        };
        let recommendation = match t.fields.get("recommendation") {
            Some(Value::Text(s)) if !s.is_empty() => Some(s.clone()),
            _ => None,
        };
        let sel = recommendation
            .as_deref()
            .and_then(|r| recommended_index(&choices, r));
        self.modal = Modal::Question(Box::new(QuestionState {
            id: t.row.id.clone(),
            version: t.row.v,
            subject: t.row.subject.clone(),
            choices,
            recommendation,
            sel,
            free: None,
            error: None,
        }));
        open(OV_QUESTION)
    }

    pub(super) fn question_pick(&mut self, n: usize) {
        if let Modal::Question(q) = &mut self.modal
            && n < q.choices.len()
        {
            q.sel = Some(n);
            q.free = None;
            q.error = None;
        }
    }

    pub(super) fn question_move(&mut self, delta: i64) {
        if let Modal::Question(q) = &mut self.modal
            && q.free.is_none()
            && !q.choices.is_empty()
        {
            let n = q.choices.len() as i64;
            q.sel = Some(((q.sel.map_or(-1, |s| s as i64) + delta).rem_euclid(n)) as usize);
        }
    }

    pub(super) fn question_free(&mut self) {
        if let Modal::Question(q) = &mut self.modal {
            q.free.get_or_insert_with(String::new);
            q.error = None;
        }
    }

    pub(super) fn question_wants_text(&self) -> bool {
        matches!(&self.modal, Modal::Question(q) if q.free.is_some())
    }

    pub(super) fn question_text_key(&mut self, key: KeyPress) -> Option<LensOutcome> {
        let Modal::Question(q) = &mut self.modal else {
            return None;
        };
        let buf = q.free.as_mut()?;
        type_into(buf, key, false).then(|| {
            q.error = None;
            LensOutcome::None
        })
    }

    /// Pasted text into the free answer: kept verbatim, line breaks and all
    /// (an answer is the owner's own words). Over the cap it is refused whole.
    pub(super) fn question_paste(&mut self, text: &str) -> LensOutcome {
        let Modal::Question(q) = &mut self.modal else {
            return LensOutcome::None;
        };
        let Some(buf) = q.free.as_mut() else {
            return LensOutcome::None;
        };
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let total = buf.chars().count() + text.chars().count();
        if total > ANSWER_MAX {
            q.error = Some(format!(
                "that makes {total} characters: an answer is at most {ANSWER_MAX}. Nothing was added."
            ));
            return LensOutcome::None;
        }
        buf.push_str(&text);
        q.error = None;
        LensOutcome::None
    }

    /// Send: plans the `answer` (always previewed, with its knock-ons).
    /// Disabled when this connection is not the verified owner (F-025).
    pub(super) fn question_send(&mut self) -> LensOutcome {
        let owner = self.backend.is_owner();
        let Modal::Question(q) = &mut self.modal else {
            return LensOutcome::None;
        };
        if !owner {
            let why = "Send is off: only the owner writes an answer (F-025), and this connection is an agent"
                .to_string();
            q.error = Some(why.clone());
            self.last = Last::Failed(why.clone());
            return msg(why);
        }
        let answer = match (&q.free, q.sel) {
            // Verbatim: not trimmed, not reflowed.
            (Some(text), _) if !text.trim().is_empty() => text.clone(),
            (Some(_), _) => {
                q.error = Some("write an answer, or pick a choice".into());
                return LensOutcome::None;
            }
            (None, Some(i)) => q.choices[i].clone(),
            (None, None) => {
                q.error = Some("pick a choice (1-8) or press a to write your own".into());
                return LensOutcome::None;
            }
        };
        let op = Op::Answer {
            id: q.id.clone(),
            version: q.version,
            answer,
            reason: None,
        };
        match self.commit(vec![op], "answer") {
            super::state::Committed::Applied => {
                self.modal = Modal::None;
                seq(vec![close(), msg(self.status_text())])
            }
            super::state::Committed::Preview(plan) => {
                self.modal = Modal::Preview {
                    plan,
                    title: "answer".into(),
                };
                seq(vec![close(), open(super::state::OV_PREVIEW)])
            }
            super::state::Committed::Failed(m) => {
                if let Modal::Question(q) = &mut self.modal {
                    q.error = Some(m);
                }
                LensOutcome::None
            }
        }
    }

    /// True when `enter` on the current card should open the answer panel.
    pub(super) fn enter_opens_answer(&self) -> bool {
        self.mode == super::state::ViewMode::Lanes
            && self
                .ticket
                .as_ref()
                .is_some_and(|t| t.row.kind == "question" && !t.row.group.finished())
    }
}

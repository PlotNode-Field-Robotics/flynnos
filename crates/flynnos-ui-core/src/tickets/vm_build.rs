//! Builds the view-models from the state.

use super::data::{FieldChange, Group, Lane, Row, Ticket, Value, due_label, short_date};
use super::state::{
    Editor, FILTER_FIELDS, LINK_TYPES, Last, Modal, NewStep, PickFor, State, ViewMode,
    required_names,
};
use super::vm::{
    CardVm, Chip, DetailVm, FieldRowVm, LaneVm, LanesVm, ModalVm, RowVm, SectionVm, SinceLineVm,
    SinceVm, TicketsVm,
};
use crate::theme::Role;
use crate::view::{Line, Span};

/// The editor's banner when someone else wrote the ticket meanwhile.
fn clash_text(c: &super::seen::ClashNote) -> String {
    let mut t = format!(
        "{} changed {} while you edit (now v{}){}",
        c.by,
        if c.fields.is_empty() {
            "the ticket".to_string()
        } else {
            c.fields.join(", ").replace('_', " ")
        },
        c.version,
        c.reason
            .as_ref()
            .map_or(String::new(), |r| format!(" · \"{r}\"")),
    );
    t.push_str(if c.same_field {
        " · the same field: you choose on save"
    } else {
        " · other fields merge on save"
    });
    t
}

fn dash(s: &str) -> String {
    if s.is_empty() {
        "—".into()
    } else {
        s.replace('\n', " ")
    }
}

const DETAIL_KEYS: &str = "e edit · c comment · a attach · L link · D close · R release claim";

fn glyph(r: &Row) -> Span {
    if r.lane == Lane::NeedsFlynn {
        Span::new("?", Role::Warn)
    } else if r.overdue {
        Span::new("▲", Role::Danger)
    } else if r.lane == Lane::BlockedWaiting {
        Span::new("■", Role::TextSoft)
    } else if r.group == Group::Active {
        Span::new("◆", Role::Warn)
    } else if r.repeats {
        Span::new("↻", Role::TextDim)
    } else if r.kind == "purchase" {
        Span::new("$", Role::TextDim)
    } else if r.kind == "idea" {
        Span::new("✦", Role::Accent)
    } else {
        Span::new("·", Role::TextMuted)
    }
}

fn due_span(r: &Row, today: &str) -> Span {
    match &r.due {
        None => Span::new("—", Role::TextMuted),
        Some(d) => {
            let label = due_label(d, today);
            let role = if r.overdue {
                Role::Danger
            } else if label == "today" {
                Role::Warn
            } else {
                Role::Text
            };
            Span::new(label, role)
        }
    }
}

impl State {
    pub(super) fn row_vm(&self, i: usize, r: &Row) -> RowVm {
        RowVm {
            marker: glyph(r),
            id: r.id.clone(),
            subject: r.subject.clone(),
            status: r.status.clone(),
            due: due_span(r, &self.today),
            current: i == self.selected,
            marked: self.marked.contains(&r.id),
            unseen: r.unseen,
            dim: r.group == Group::Canceled,
            heading: self.group_of(r).filter(|g| {
                i == 0 || self.rows.get(i - 1).and_then(|p| self.group_of(p)).as_ref() != Some(g)
            }),
        }
    }

    /// The "more…" row under a list that `find` did not return whole.
    fn more_line(&self) -> Option<String> {
        if self.next_cursor.is_some() {
            Some(format!(
                "more… {} of {} · + loads the next page",
                self.rows.len(),
                self.count
            ))
        } else if self.truncated {
            Some(format!(
                "cut short at {} of {} · narrow the filter",
                self.rows.len(),
                self.count
            ))
        } else {
            None
        }
    }

    pub(super) fn chips(&self) -> Vec<Chip> {
        let q = &self.query;
        let mut chips = vec![Chip {
            label: format!("state: {} ×", q.state.label()),
            active: true,
        }];
        for t in &q.terms {
            chips.push(Chip {
                label: format!("{}: {} ×", t.field, t.value),
                active: true,
            });
        }
        if !q.text.is_empty() {
            chips.push(Chip {
                label: format!("text: {} ×", q.text),
                active: true,
            });
        }
        let sort = q.order.first().map_or("none".to_string(), |k| {
            format!("{}{}", if k.desc { "-" } else { "" }, k.field)
        });
        chips.push(Chip {
            label: format!("sort ▾ {sort}"),
            active: false,
        });
        chips.push(Chip {
            label: format!("group ▾ {}", q.group_by.as_deref().unwrap_or("none")),
            active: false,
        });
        chips
    }

    pub(super) fn filter_line(&self) -> String {
        let q = &self.query;
        let sort = q.order.first().map_or("none".to_string(), |k| {
            format!("{}{}", if k.desc { "-" } else { "" }, k.field)
        });
        let mut s = if self.mode == ViewMode::Lanes {
            format!(
                "filter: open + done in {}",
                match self.done_window {
                    0 => "today".to_string(),
                    n => format!("{n}d"),
                }
            )
        } else {
            format!("filter: {}", q.state.label())
        };
        for t in &q.terms {
            s.push_str(&format!(" · {}={}", t.field, t.value));
        }
        if !q.text.is_empty() {
            s.push_str(&format!(" · \"{}\"", q.text));
        }
        s.push_str(&format!(" · sort: {sort}"));
        if let Some(v) = &self.view_name {
            s.push_str(&format!(" · view: {v}"));
        }
        if !self.marked.is_empty() {
            s.push_str(&format!(" · {} selected", self.marked.len()));
        }
        s
    }

    pub(super) fn vm(&self) -> TicketsVm {
        let rows: Vec<RowVm> = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| self.row_vm(i, r))
            .collect();
        let status = match &self.last {
            Last::None => None,
            Last::Done(s) => Some(Span::new(s.clone(), Role::Accent)),
            Last::Failed(s) => Some(Span::new(s.clone(), Role::Danger)),
        };
        TicketsVm {
            tabs: vec![
                ("LIST".into(), self.mode == ViewMode::List),
                ("LANES".into(), self.mode == ViewMode::Lanes),
            ],
            lanes: (self.mode == ViewMode::Lanes).then(|| self.lanes_vm()),
            filter: self.filter_line(),
            chips: self.chips(),
            count: self.rows.len(),
            selected: (!self.rows.is_empty()).then_some(self.selected),
            rows,
            legend: "▲ late ◆ doing ? needs Flynn ■ blocked/waiting ↻ repeats $ purchase ✦ idea · j/k move · enter open"
                .into(),
            detail: self.ticket.as_ref().map(|t| self.detail_vm(t)),
            detail_open: self.detail_open,
            status,
            empty: "no tickets match · C clears the filter".into(),
            more: self.more_line(),
        }
    }

    pub(super) fn detail_vm(&self, t: &Ticket) -> DetailVm {
        let r = &t.row;
        let mut sections = Vec::new();
        if let Some(info) = super::data::kind_info(&r.kind) {
            for def in info.fields {
                if def.name == "about" {
                    continue;
                }
                let Some(v) = t.fields.get(def.name) else {
                    continue;
                };
                let lines: Vec<Line> = match v {
                    Value::List(l) => l
                        .iter()
                        .map(|s| vec![Span::new(s.clone(), Role::Text)])
                        .collect(),
                    Value::Checklist(c) => c
                        .iter()
                        .map(|i| {
                            vec![Span::new(
                                format!("[{}] {}", if i.done { "x" } else { " " }, i.text),
                                Role::Text,
                            )]
                        })
                        .collect(),
                    other => vec![vec![Span::new(other.show(), Role::Text)]],
                };
                sections.push(SectionVm {
                    title: def.label.to_uppercase(),
                    lines,
                });
            }
        }
        // attachments have their own section; their links are not repeated
        let links: Vec<&super::data::LinkVm> =
            t.links.iter().filter(|l| l.ty != "attachment").collect();
        if !links.is_empty() {
            let lines = links
                .iter()
                .map(|l| {
                    let ty = match (l.ty.as_str(), l.inward) {
                        ("blocks", true) => "blocked by".to_string(),
                        ("sparked", true) => "sparked by".to_string(),
                        ("parent", true) => "epic".to_string(),
                        ("parent", false) => "child".to_string(),
                        (ty, _) => ty.replace('_', " "),
                    };
                    vec![
                        Span::new(format!("{ty} "), Role::TextDim),
                        Span::new(l.other.clone(), Role::Accent),
                        Span::new(
                            if l.label.is_empty() {
                                String::new()
                            } else {
                                format!(" {}", l.label)
                            },
                            Role::Text,
                        ),
                    ]
                })
                .collect();
            sections.push(SectionVm {
                title: "LINKS".into(),
                lines,
            });
        }
        if !t.attachments.is_empty() {
            let lines = t
                .attachments
                .iter()
                .map(|a| {
                    let tag = match a.mime.as_str() {
                        "application/pdf" => "PDF",
                        m if m.starts_with("image/") => "IMG",
                        _ => "FILE",
                    };
                    vec![
                        Span::new(format!("{tag} "), Role::Accent),
                        Span::new(a.filename.clone(), Role::Text),
                    ]
                })
                .collect();
            sections.push(SectionVm {
                title: "ATTACHMENTS · o open".into(),
                lines,
            });
        }
        if !t.comments.is_empty() {
            let lines = t
                .comments
                .iter()
                .map(|c| {
                    let who = if crate::tickets::data::is_flynn(&c.by) {
                        Role::Accent
                    } else {
                        Role::Warn
                    };
                    vec![
                        Span::new(c.by.clone(), who),
                        Span::new(format!(" {} ", c.at), Role::TextMuted),
                        Span::new(c.body.clone(), Role::Text),
                    ]
                })
                .collect();
            sections.push(SectionVm {
                title: format!("COMMENTS · {}", t.comments.len()),
                lines,
            });
        }

        let dim = |s: &str| vec![Span::new(s.to_string(), Role::TextDim)];
        let val = |s: &str| vec![Span::new(s.to_string(), Role::Text)];
        let none = || vec![Span::new("—", Role::TextMuted)];
        let or_none = |s: String| if s.is_empty() { none() } else { val(&s) };
        let due: Line = match &r.due {
            None => none(),
            Some(d) => {
                let late = r.overdue;
                let mut text = short_date(d);
                if late {
                    let label = due_label(d, &self.today);
                    text.push_str(&format!(" · {} late", label.trim_start_matches('-')));
                }
                vec![Span::new(
                    text,
                    if late { Role::Danger } else { Role::Text },
                )]
            }
        };
        let status_role = match r.group {
            Group::Active => Role::Warn,
            _ => Role::Text,
        };
        let mut fields = vec![
            FieldRowVm {
                label: "status".into(),
                changed: false,
                value: vec![Span::new(format!("{} ▾", r.status), status_role)],
            },
            FieldRowVm {
                label: "kind".into(),
                changed: false,
                value: val(&format!("{} ▾", r.kind)),
            },
            FieldRowVm {
                label: "priority".into(),
                changed: false,
                value: val(&format!("{} ▾", r.priority)),
            },
            FieldRowVm {
                label: "category".into(),
                changed: false,
                value: val(&format!("{} ▾", r.category.replace('.', " › "))),
            },
            FieldRowVm {
                label: "tags".into(),
                changed: false,
                value: or_none(r.tags.join(" · ")),
            },
            FieldRowVm {
                label: "start".into(),
                changed: false,
                value: or_none(t.start.as_deref().map(short_date).unwrap_or_default()),
            },
            FieldRowVm {
                label: "planned".into(),
                changed: false,
                value: or_none(t.planned.as_deref().map(short_date).unwrap_or_default()),
            },
            FieldRowVm {
                label: "due".into(),
                changed: false,
                value: due,
            },
            FieldRowVm {
                label: "waiting on".into(),
                changed: false,
                value: or_none(r.waiting_on.clone().unwrap_or_default()),
            },
            FieldRowVm {
                label: "holder".into(),
                changed: false,
                value: match &r.holder {
                    Some(h) => vec![Span::new(h.clone(), Role::Warn)],
                    None => none(),
                },
            },
            FieldRowVm {
                label: "epic".into(),
                changed: false,
                value: match &t.epic {
                    Some(e) => vec![Span::new(e.clone(), Role::Accent)],
                    None => none(),
                },
            },
            FieldRowVm {
                label: "created".into(),
                changed: false,
                value: val(&format!("{} · {}", short_date(&t.created), t.created_by)),
            },
            FieldRowVm {
                label: "edited".into(),
                changed: false,
                value: val(&format!(
                    "{} · {}",
                    r.updated.get(11..).unwrap_or(&r.updated),
                    t.updated_by
                )),
            },
            FieldRowVm {
                label: "history".into(),
                changed: false,
                value: dim(&format!("{} changes · who · why", t.history_len)),
            },
        ];
        self.highlight_changes(t, &mut fields);
        DetailVm {
            since: self.since_vm(t),
            id: r.id.clone(),
            meta: format!("{} · {} · v{}", r.kind, r.category, r.v),
            claim: t
                .holder
                .as_ref()
                .map(|h| format!("held by {} · {}m", h.agent, h.expires_in_s / 60)),
            subject: r.subject.clone(),
            actions: DETAIL_KEYS.into(),
            body: t.body.lines().map(String::from).collect(),
            sections,
            fields,
        }
    }

    /// Fields others changed since Flynn looked: the new value, then the old
    /// one after `←` (spec 11.4).
    fn highlight_changes(&self, t: &Ticket, fields: &mut [FieldRowVm]) {
        for f in fields.iter_mut() {
            let name = f.label.replace(' ', "_");
            let hits: Vec<&FieldChange> = t
                .changes
                .iter()
                .flat_map(|c| c.fields.iter())
                .filter(|x| x.field == name)
                .collect();
            let (Some(first), Some(last)) = (hits.first(), hits.last()) else {
                continue;
            };
            let show = |v: &str| {
                let v = if matches!(name.as_str(), "start" | "planned" | "due") && !v.is_empty() {
                    short_date(v)
                } else {
                    v.to_string()
                };
                if v.is_empty() { "—".to_string() } else { v }
            };
            f.changed = true;
            let now = match &last.to {
                Some(v) => show(v),
                None => f.value.iter().map(|s| s.text.as_str()).collect(),
            };
            f.value = vec![Span::new(now, Role::Warn)];
            if let Some(old) = &first.from {
                f.value
                    .push(Span::new(format!(" ← {}", show(old)), Role::TextDim));
            }
        }
    }

    /// The banner: who changed what in this ticket since Flynn looked.
    fn since_vm(&self, t: &Ticket) -> Option<SinceVm> {
        if t.changes.is_empty() {
            return None;
        }
        let mut who: Vec<String> = Vec::new();
        for c in &t.changes {
            if !who.contains(&c.agent) {
                who.push(c.agent.clone());
            }
        }
        let n = t.changes.len();
        let mut lines = Vec::new();
        for c in &t.changes {
            let mut parts: Vec<Line> = c
                .fields
                .iter()
                .map(|f| {
                    vec![
                        Span::new(format!("{} ", f.field.replace('_', " ")), Role::TextDim),
                        Span::new(
                            match (&f.from, &f.to) {
                                (Some(a), Some(b)) => format!("{} → {}", dash(a), dash(b)),
                                (None, Some(b)) => format!("→ {}", dash(b)),
                                _ => "changed".to_string(),
                            },
                            Role::Text,
                        ),
                    ]
                })
                .collect();
            if c.fields.is_empty() {
                parts.push(vec![Span::new(c.op.clone(), Role::Text)]);
            }
            if parts.is_empty() {
                parts.push(vec![Span::new("changed", Role::TextDim)]);
            }
            for (i, text) in parts.into_iter().enumerate() {
                lines.push(SinceLineVm {
                    time: if i == 0 {
                        c.at.clone().unwrap_or_default()
                    } else {
                        String::new()
                    },
                    text,
                    why: if i == 0 {
                        c.reasons.first().cloned()
                    } else {
                        None
                    },
                });
            }
        }
        Some(SinceVm {
            title: format!(
                "SINCE YOU LOOKED · {n} CHANGE{} BY {}",
                if n == 1 { "" } else { "S" },
                who.join(" · ").to_uppercase()
            ),
            right: format!("seen v{} → now v{} · . mark seen", t.seen, t.row.v),
            lines,
        })
    }

    // ---- lanes -------------------------------------------------------------

    fn card_vm(&self, r: &Row, current: bool) -> CardVm {
        let note = match r.lane {
            Lane::Todo | Lane::Ideas if r.overdue => Span::new(
                format!(
                    "{} late",
                    r.due
                        .as_deref()
                        .map_or(String::new(), |d| due_label(d, &self.today))
                ),
                Role::Danger,
            ),
            Lane::NeedsFlynn => match (&r.recommendation, r.choices) {
                (Some(rec), _) => Span::new(format!("Claude recommends {rec}"), Role::Warn),
                (None, n) if n > 0 => Span::new(format!("choose 1 of {n}"), Role::Warn),
                _ => Span::new("waiting on you", Role::Warn),
            },
            Lane::BlockedWaiting => match (r.blocked_by.first(), &r.waiting_on) {
                (Some(b), _) => Span::new(format!("by {b}"), Role::TextSoft),
                (None, Some(w)) => Span::new(format!("waiting: {w}"), Role::TextSoft),
                _ => Span::new("waiting", Role::TextSoft),
            },
            Lane::InProgress => match &r.holder {
                Some(h) => Span::new(format!("◐ {h}"), Role::Warn),
                None => Span::new(r.status.clone(), Role::TextDim),
            },
            Lane::Done => match (&r.resolution, r.group) {
                (_, Group::Canceled) => Span::new("canceled", Role::TextMuted),
                _ => Span::new(self.closed_label(&r.updated), Role::TextDim),
            },
            _ => match (&r.sparked_by, &r.due) {
                (Some(s), _) => Span::new(format!("sparked by {s}"), Role::TextDim),
                (None, Some(d)) => Span::new(due_label(d, &self.today), Role::TextDim),
                _ => Span::new(r.status.clone(), Role::TextDim),
            },
        };
        let foot = if r.group == Group::Canceled {
            format!("canceled · {}", r.resolution.as_deref().unwrap_or("—"))
        } else if matches!(r.kind.as_str(), "purchase" | "question") {
            format!("{} · {}", r.kind, r.status)
        } else {
            r.category.clone()
        };
        CardVm {
            id: r.id.clone(),
            note,
            subject: r.subject.clone(),
            foot,
            current,
            marked: self.marked.contains(&r.id),
            unseen: r.unseen,
            dim: r.group == Group::Canceled,
        }
    }

    /// When a ticket was last touched, for the Done lane.
    fn closed_label(&self, updated: &str) -> String {
        let (Some(d), Some(t)) = (
            super::data::parse_date(updated),
            super::data::parse_date(&self.today),
        ) else {
            return String::new();
        };
        match t - d {
            0 => "today".into(),
            1 => "yesterday".into(),
            n => format!("{n}d ago"),
        }
    }

    pub(super) fn lanes_vm(&self) -> LanesVm {
        let lanes = Lane::ALL
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let rows = self.lane_rows(i);
                let focused = i == self.lane;
                let glyph = match l {
                    Lane::Ideas => Span::new("✦", Role::Accent),
                    Lane::Todo => Span::new("·", Role::TextDim),
                    Lane::InProgress => Span::new("◆", Role::Warn),
                    Lane::BlockedWaiting => Span::new("■", Role::TextSoft),
                    Lane::NeedsFlynn => Span::new("?", Role::Warn),
                    Lane::Done => Span::new("✓", Role::TextDim),
                };
                LaneVm {
                    glyph,
                    title: l.title().to_string(),
                    count: rows.len(),
                    cards: rows
                        .iter()
                        .enumerate()
                        .map(|(c, r)| self.card_vm(r, focused && c == self.card))
                        .collect(),
                    focused,
                    alert: *l == Lane::NeedsFlynn,
                }
            })
            .collect();
        let window = match self.done_window {
            0 => "today".to_string(),
            n => format!("{n}d"),
        };
        LanesVm {
            lanes,
            scope: format!("open + done in {window}"),
        }
    }

    // ---- dialogs -----------------------------------------------------------

    pub(super) fn modal_vm(&self) -> Option<ModalVm> {
        let plain = |s: &str| vec![Span::new(s.to_string(), Role::Text)];
        match &self.modal {
            Modal::None => None,
            Modal::Filter { input, error } => Some(ModalVm {
                title: "FILTER".into(),
                prompt: vec![
                    plain("field:value, field:<v, field:>v, field:!v, field:~v"),
                    vec![Span::new(
                        "words search subject, body and comments · sort:-due · group:kind",
                        Role::TextDim,
                    )],
                ],
                input: Some(("/".into(), input.clone())),
                lines: vec![vec![Span::new(
                    format!("fields: {}", FILTER_FIELDS.join(" ")),
                    Role::TextMuted,
                )]],
                selected: None,
                note: error.as_ref().map(|e| Span::new(e.clone(), Role::Danger)),
                footer: "enter apply · esc cancel".into(),
            }),
            Modal::Comment { id, input, error } => Some(ModalVm {
                title: format!("COMMENT · {id}"),
                prompt: vec![plain("Comments are append-only; they cannot be undone.")],
                input: Some(("comment".into(), input.clone())),
                lines: Vec::new(),
                selected: None,
                note: error.as_ref().map(|e| Span::new(e.clone(), Role::Danger)),
                footer: "enter send · esc cancel".into(),
            }),
            Modal::Clash(c) => {
                let mut lines: Vec<Line> = Vec::new();
                for o in &c.overlap {
                    let name = o.field.replace('_', " ");
                    lines.push(vec![Span::new(name.to_uppercase(), Role::TextMuted)]);
                    lines.push(vec![
                        Span::new(format!("{:<9}", "original"), Role::TextDim),
                        Span::new(dash(&o.original), Role::TextDim),
                    ]);
                    lines.push(vec![
                        Span::new(format!("{:<9}", "yours"), Role::TextDim),
                        Span::new(dash(&c.mine(&o.field)), Role::Accent),
                    ]);
                    let mut theirs = vec![
                        Span::new(format!("{:<9}", o.by), Role::TextDim),
                        Span::new(dash(&o.current), Role::Warn),
                        Span::new(format!(" · {}", o.at), Role::TextDim),
                    ];
                    if let Some(r) = &o.reason {
                        theirs.push(Span::new(format!(" · \"{r}\""), Role::TextDim));
                    }
                    lines.push(theirs);
                }
                let who = c
                    .overlap
                    .first()
                    .map_or("another writer", |o| o.by.as_str());
                let what: Vec<String> = c
                    .overlap
                    .iter()
                    .map(|o| o.field.replace('_', " "))
                    .collect();
                Some(ModalVm {
                    title: format!(
                        "CLASH · YOU AND {} BOTH CHANGED {}",
                        who.to_uppercase(),
                        what.join(", ").to_uppercase()
                    ),
                    prompt: vec![plain("Nothing is saved until you pick.")],
                    input: None,
                    lines,
                    selected: None,
                    note: c.error.as_ref().map(|m| Span::new(m.clone(), Role::Danger)),
                    footer: "1 keep mine · 2 keep theirs · e edit again · esc cancel".into(),
                })
            }
            Modal::Attach {
                input,
                error,
                matches,
                armed,
            } => Some(ModalVm {
                title: "ATTACH A FILE".into(),
                prompt: vec![plain(
                    "A file on this Mac, by its path (~ is your home folder). Tab completes. Up to 1 MiB for now.",
                )],
                input: Some(("file".into(), input.clone())),
                lines: matches
                    .iter()
                    .take(8)
                    .map(|m| vec![Span::new(m.clone(), Role::TextDim)])
                    .chain((matches.len() > 8).then(|| {
                        vec![Span::new(
                            format!("… {} more", matches.len() - 8),
                            Role::TextMuted,
                        )]
                    }))
                    .collect(),
                selected: None,
                note: error.as_ref().map(|e| {
                    Span::new(
                        e.clone(),
                        if armed.is_some() {
                            Role::Warn
                        } else {
                            Role::Danger
                        },
                    )
                }),
                footer: if armed.is_some() {
                    "enter attach anyway · type to change · esc cancel".into()
                } else {
                    "tab complete · enter attach · esc cancel".into()
                },
            }),
            Modal::Jump { input, error } => Some(ModalVm {
                title: "JUMP TO TICKET".into(),
                prompt: vec![plain("Type a ticket number: 88 or FT-88.")],
                input: Some(("ticket".into(), input.clone())),
                lines: Vec::new(),
                selected: None,
                note: error.as_ref().map(|e| Span::new(e.clone(), Role::Danger)),
                footer: "enter jump · esc cancel".into(),
            }),
            Modal::SaveView { input, error } => Some(ModalVm {
                title: "SAVE VIEW".into(),
                prompt: vec![
                    plain("Save the current filter, sort and grouping under a name."),
                    vec![Span::new(
                        format!("filter: {}", super::state::filter_to_text(&self.query)),
                        Role::TextDim,
                    )],
                ],
                input: Some(("name".into(), input.clone())),
                lines: Vec::new(),
                selected: None,
                note: error.as_ref().map(|e| Span::new(e.clone(), Role::Danger)),
                footer: "enter save · esc cancel".into(),
            }),
            Modal::Views { sel } => Some(ModalVm {
                title: "SAVED VIEWS".into(),
                prompt: vec![plain("Pick a view to apply it to the list and the lanes.")],
                input: None,
                lines: self
                    .views
                    .iter()
                    .map(|v| {
                        let tag = if v.builtin {
                            "built in"
                        } else if v.shared {
                            "shared"
                        } else {
                            "yours"
                        };
                        vec![
                            Span::new(format!("{:<22}", v.name), Role::Text),
                            Span::new(tag, Role::TextMuted),
                        ]
                    })
                    .collect(),
                selected: (!self.views.is_empty()).then_some(*sel),
                note: self
                    .views
                    .is_empty()
                    .then(|| Span::new("no saved views yet", Role::TextDim)),
                footer: "j/k move · enter apply · d delete · esc cancel".into(),
            }),
            Modal::Fields { sel } if !self.marked.is_empty() => Some(ModalVm {
                title: format!("EDIT · {} SELECTED", self.marked.len()),
                prompt: vec![plain("Which field to set on every selected ticket?")],
                input: None,
                lines: self
                    .bulk_field_list()
                    .iter()
                    .map(|d| vec![Span::new(d.label.to_string(), Role::Text)])
                    .collect(),
                selected: Some(*sel),
                note: None,
                footer: "j/k move · enter edit · esc cancel".into(),
            }),
            Modal::Fields { sel } => {
                let list = self.field_list();
                let t = self.ticket.as_ref()?;
                let lines = list
                    .iter()
                    .map(|(d, locked)| {
                        let cur = t.show_field(d.name);
                        let cur: String =
                            cur.lines().next().unwrap_or("").chars().take(40).collect();
                        match locked {
                            Some(why) => vec![
                                Span::new(format!("{:<14}", d.label), Role::TextMuted),
                                Span::new(format!("locked · {why}"), Role::TextMuted),
                            ],
                            None => vec![
                                Span::new(format!("{:<14}", d.label), Role::TextDim),
                                Span::new(
                                    if cur.is_empty() { "—".into() } else { cur },
                                    Role::Text,
                                ),
                            ],
                        }
                    })
                    .collect();
                Some(ModalVm {
                    title: format!("EDIT · {}", t.row.id),
                    prompt: vec![plain("Which field?")],
                    input: None,
                    lines,
                    selected: Some(*sel),
                    note: None,
                    footer: "j/k move · enter edit · esc cancel".into(),
                })
            }
            Modal::Edit(e) => Some(self.edit_vm(e)),
            Modal::Choose(c) => Some(ModalVm {
                title: c.title.clone(),
                prompt: c.prompt.iter().map(|p| plain(p)).collect(),
                input: None,
                lines: c.items.iter().map(|(l, _)| plain(l)).collect(),
                selected: Some(c.sel),
                note: None,
                footer: "j/k move · enter choose · esc cancel".into(),
            }),
            Modal::Capture(c) => {
                let n = c.lines.len() + usize::from(!c.input.trim().is_empty());
                Some(ModalVm {
                    title: "QUICK CAPTURE".into(),
                    prompt: vec![
                        plain("One line = one idea. Paste many lines to make many ideas."),
                        vec![Span::new(
                            format!(
                                "{n} idea{} ready (at most {} per capture)",
                                if n == 1 { "" } else { "s" },
                                super::capture::CAPTURE_MAX
                            ),
                            Role::TextDim,
                        )],
                    ],
                    input: Some(("idea".into(), c.input.clone())),
                    lines: c
                        .lines
                        .iter()
                        .enumerate()
                        .map(|(i, l)| {
                            vec![
                                Span::new(format!("{:>3}  ", i + 1), Role::TextMuted),
                                Span::new(l.clone(), Role::Text),
                            ]
                        })
                        .collect(),
                    selected: None,
                    note: c.error.as_ref().map(|e| Span::new(e.clone(), Role::Danger)),
                    footer: "enter capture · esc cancel".into(),
                })
            }
            Modal::Question(q) => {
                let owner = self.backend.is_owner();
                let pick = q
                    .recommendation
                    .as_deref()
                    .and_then(|r| super::capture::recommended_index(&q.choices, r));
                let mut prompt = vec![vec![Span::bold(q.subject.clone(), Role::Text)]];
                if let Some(r) = &q.recommendation {
                    prompt.push(vec![Span::new(
                        format!("Claude recommends {r}"),
                        Role::Warn,
                    )]);
                }
                let mut lines: Vec<Line> = q
                    .choices
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let mut l = vec![
                            Span::new(format!("{}  ", i + 1), Role::Accent),
                            Span::new(c.clone(), Role::Text),
                        ];
                        if pick == Some(i) {
                            l.push(Span::new("  ★ Claude's pick", Role::Warn));
                        }
                        l
                    })
                    .collect();
                if q.choices.is_empty() {
                    lines.push(vec![Span::new(
                        "no choices: press a to write an answer",
                        Role::TextDim,
                    )]);
                }
                let note = match (&q.error, owner) {
                    (Some(e), _) => Some(Span::new(e.clone(), Role::Danger)),
                    (None, false) => Some(Span::new(
                        "Send is off: only the owner writes an answer (F-025). This connection is an agent; the owner path comes later.",
                        Role::Warn,
                    )),
                    (None, true) => None,
                };
                Some(ModalVm {
                    title: format!("QUESTION · {}", q.id),
                    prompt,
                    input: q
                        .free
                        .as_ref()
                        .map(|t| ("answer".to_string(), t.replace('\n', " ⏎ "))),
                    lines,
                    selected: if q.free.is_some() { None } else { q.sel },
                    note,
                    footer: if owner {
                        "1-8 pick · a write your own · enter preview · esc cancel".into()
                    } else {
                        "1-8 pick · a write your own · enter (disabled) · esc cancel".into()
                    },
                })
            }
            Modal::Reason(r) => Some(ModalVm {
                title: r.title.clone(),
                prompt: vec![plain(&r.prompt)],
                input: Some((r.label.clone(), r.input.clone())),
                lines: Vec::new(),
                selected: None,
                note: r.error.as_ref().map(|e| Span::new(e.clone(), Role::Danger)),
                footer: "enter send · esc cancel".into(),
            }),
            Modal::Preview { plan, title } => {
                let mut lines: Vec<Line> = plan
                    .preview
                    .iter()
                    .map(|r| vec![Span::new(r.clone(), Role::Text)])
                    .collect();
                if !plan.knock_ons.is_empty() {
                    lines.push(vec![Span::new("Also:", Role::Warn)]);
                    for k in &plan.knock_ons {
                        lines.push(vec![Span::new(format!("  {k}"), Role::Warn)]);
                    }
                }
                for w in &plan.warnings {
                    lines.push(vec![Span::new(format!("warning: {w}"), Role::TextDim)]);
                }
                if plan.expires_in_s > 0 && plan.expires_in_s < 60 {
                    lines.push(vec![Span::new(
                        format!("this preview expires in {}s", plan.expires_in_s),
                        Role::TextDim,
                    )]);
                }
                Some(ModalVm {
                    title: format!("PREVIEW · {}", title.to_uppercase()),
                    prompt: vec![plain("This changes more than the one field:")],
                    input: None,
                    lines,
                    selected: None,
                    note: None,
                    footer: "enter apply · esc cancel".into(),
                })
            }
            Modal::New(n) => Some(match &n.step {
                NewStep::Kind { sel } => ModalVm {
                    title: "NEW TICKET".into(),
                    prompt: vec![plain("What kind?")],
                    input: None,
                    lines: super::data::KINDS
                        .iter()
                        .map(|k| {
                            vec![
                                Span::new(format!("{:<12}", k.name), Role::Text),
                                Span::new(
                                    k.fields
                                        .iter()
                                        .filter(|f| f.required)
                                        .map(|f| f.name)
                                        .collect::<Vec<_>>()
                                        .join(" "),
                                    Role::TextDim,
                                ),
                            ]
                        })
                        .collect(),
                    selected: Some(*sel),
                    note: n.error.as_ref().map(|e| Span::new(e.clone(), Role::Danger)),
                    footer: "j/k move · enter choose · esc cancel".into(),
                },
                NewStep::Field { idx, text } => {
                    let names = required_names(&n.kind);
                    ModalVm {
                        title: format!("NEW {}", n.kind.to_uppercase()),
                        prompt: vec![plain(&format!(
                            "Only the required fields: {} of {}",
                            idx + 1,
                            names.len()
                        ))],
                        input: Some((names[*idx].to_string(), text.clone())),
                        lines: n
                            .values
                            .iter()
                            .map(|(k, v)| {
                                vec![
                                    Span::new(format!("{k:<10}"), Role::TextDim),
                                    Span::new(v.show(), Role::Text),
                                ]
                            })
                            .collect(),
                        selected: None,
                        note: n.error.as_ref().map(|e| Span::new(e.clone(), Role::Danger)),
                        footer: "enter next · esc cancel".into(),
                    }
                }
            }),
            Modal::Pick(p) => {
                let (what, extra) = match &p.purpose {
                    PickFor::Link { .. } => ("LINK", Some(LINK_TYPES[p.link_ty].0)),
                    PickFor::Blocker { .. } => ("BLOCKER", None),
                    PickFor::Field { edit } => (edit.def.label, None),
                    PickFor::New { .. } => ("ASSET", None),
                };
                let mut prompt = vec![plain(&match extra {
                    Some(ty) => format!("Link type: {ty} (ctrl-t changes it)"),
                    None => "Type to search; pick one".to_string(),
                })];
                if p.items.is_empty() {
                    prompt.push(vec![Span::new("no matches", Role::TextMuted)]);
                }
                Some(ModalVm {
                    title: format!("PICK · {}", what.to_uppercase()),
                    prompt,
                    input: Some(("find".into(), p.query.clone())),
                    lines: p
                        .items
                        .iter()
                        .map(|i| {
                            vec![
                                Span::new(format!("{:<7}", i.id), Role::Accent),
                                Span::new(i.label.clone(), Role::Text),
                            ]
                        })
                        .collect(),
                    selected: (!p.items.is_empty()).then_some(p.sel),
                    note: p.error.as_ref().map(|e| Span::new(e.clone(), Role::Danger)),
                    footer: "↑/↓ move · enter pick · esc cancel".into(),
                })
            }
            Modal::Close(c) => Some(ModalVm {
                title: match &c.bulk {
                    Some(b) => format!("CLOSE · {} SELECTED", b.len()),
                    None => format!("CLOSE · {}", c.id),
                },
                prompt: vec![plain("How does it end? A preview follows.")],
                input: None,
                lines: c
                    .options
                    .iter()
                    .map(|(r, s)| {
                        vec![
                            Span::new(format!("{r:<10}"), Role::Text),
                            Span::new(format!("→ {s}"), Role::TextDim),
                        ]
                    })
                    .collect(),
                selected: Some(c.sel),
                note: c.note.as_ref().map(|n| Span::new(n.clone(), Role::TextDim)),
                footer: "j/k move · enter close · esc cancel".into(),
            }),
        }
    }

    fn edit_vm(&self, e: &super::state::FieldEdit) -> ModalVm {
        let plain = |s: &str| vec![Span::new(s.to_string(), Role::Text)];
        let note = match (&e.error, &e.clash) {
            (Some(m), _) => Some(Span::new(m.clone(), Role::Danger)),
            (None, Some(c)) => Some(Span::new(clash_text(c), Role::Warn)),
            _ => None,
        };
        let who = match &e.bulk {
            Some(b) => format!("{} SELECTED", b.len()),
            None => e.id.clone(),
        };
        let title = format!("EDIT · {who} · {}", e.def.label.to_uppercase());
        match &e.editor {
            Editor::Choose { items, sel } => ModalVm {
                title,
                prompt: if e.pending.is_empty() {
                    Vec::new()
                } else {
                    vec![plain("A waiting status needs a reason:")]
                },
                input: None,
                lines: items.iter().map(|i| plain(i)).collect(),
                selected: Some(*sel),
                note,
                footer: "j/k move · enter save · ctrl-d clear · esc cancel".into(),
            },
            Editor::Line { text } => {
                let hint = match e.def.ty {
                    super::data::FieldType::When => "2026-12-08 · today · +3d · dec 8",
                    super::data::FieldType::Money => "18.50",
                    super::data::FieldType::Tags => "space-separated",
                    _ => "",
                };
                ModalVm {
                    title,
                    prompt: if hint.is_empty() {
                        Vec::new()
                    } else {
                        vec![vec![Span::new(hint, Role::TextDim)]]
                    },
                    input: Some((e.def.label.to_string(), text.clone())),
                    lines: Vec::new(),
                    selected: None,
                    note,
                    footer: "enter save · ctrl-d clear · esc cancel".into(),
                }
            }
            Editor::Multi { text } => {
                let mut lines: Vec<Line> = text.split('\n').map(plain).collect();
                if let Some(last) = lines.last_mut() {
                    last.push(Span::new("▏", Role::Accent));
                }
                ModalVm {
                    title,
                    prompt: vec![vec![Span::new(
                        if matches!(e.def.ty, super::data::FieldType::TextList) {
                            "one per line"
                        } else {
                            "Markdown"
                        },
                        Role::TextDim,
                    )]],
                    input: None,
                    lines,
                    selected: None,
                    note,
                    footer: "enter newline · ctrl-s save · ctrl-d clear · esc cancel".into(),
                }
            }
            Editor::Check { items, sel, adding } => {
                let mut lines: Vec<Line> = items
                    .iter()
                    .map(|i| plain(&format!("[{}] {}", if i.done { "x" } else { " " }, i.text)))
                    .collect();
                if let Some(a) = adding {
                    lines.push(vec![Span::new(format!("+ {a}▏"), Role::Accent)]);
                }
                ModalVm {
                    title,
                    prompt: Vec::new(),
                    input: None,
                    lines,
                    selected: adding
                        .is_none()
                        .then_some(*sel)
                        .filter(|_| !items.is_empty()),
                    note,
                    footer: if adding.is_some() {
                        "enter add item · esc cancel".into()
                    } else {
                        "x toggle · a add · d delete · enter save · esc cancel".into()
                    },
                }
            }
        }
    }
}

//! Search and jump, saved views, and bulk select (spec section 11.5).

use super::backend::{Op, Query, SavedView, StateFilter};
use super::capture::CAPTURE_MAX;
use super::data::{FieldDef, FieldType, KINDS, RESOLUTIONS, Row, editable_fields, kind_info};
use super::state::{
    CloseState, Committed, Editor, FieldEdit, Last, Modal, OV_CLOSE, OV_EDIT, OV_FIELDS, State,
    ViewMode, type_into,
};
use crate::keys::KeyPress;
use crate::lens::LensOutcome;

pub(super) const OV_JUMP: &str = "tickets.jump";
pub(super) const OV_ATTACH: &str = "tickets.attach";

/// A path that may hold a secret: SSH and GnuPG folders, keychains, `.env`
/// files, keys and certificates by name. Attaching one needs a second enter.
pub(super) fn looks_secret(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    let name = p.rsplit('/').next().unwrap_or(&p);
    [
        ".ssh/",
        ".gnupg/",
        "keychains/",
        ".aws/",
        ".kube/",
        ".docker/config",
    ]
    .iter()
    .any(|d| p.contains(d))
        || name == ".env"
        || name.starts_with(".env.")
        || name.ends_with(".env")
        || [
            ".pem",
            ".p12",
            ".pfx",
            ".key",
            ".keychain",
            ".keychain-db",
            ".kdbx",
        ]
        .iter()
        .any(|e| name.ends_with(e))
        || name.contains("key")
        || name.contains("secret")
        || name.contains("token")
        || name.starts_with("id_")
}

/// The longest prefix every string in `v` shares (by characters).
fn common_prefix(v: &[String]) -> String {
    let Some(first) = v.first() else {
        return String::new();
    };
    let mut n = first.chars().count();
    for s in &v[1..] {
        n = n.min(
            first
                .chars()
                .zip(s.chars())
                .take_while(|(a, b)| a == b)
                .count(),
        );
    }
    first.chars().take(n).collect()
}
pub(super) const OV_VIEWS: &str = "tickets.views";
pub(super) const OV_SAVEVIEW: &str = "tickets.saveview";

/// Fields a bulk edit may set on many tickets at once.
const BULK_FIELDS: &[&str] = &[
    "status",
    "priority",
    "category",
    "tags",
    "start",
    "planned",
    "due",
    "waiting_on",
];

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

/// `88`, `#88` and `FT-88` all name ticket 88.
pub fn parse_ticket_ref(input: &str) -> Option<String> {
    let t = input.trim().trim_start_matches('#');
    let digits = t
        .strip_prefix("FT-")
        .or_else(|| t.strip_prefix("ft-"))
        .unwrap_or(t);
    (!digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
        .then(|| format!("FT-{}", digits.trim_start_matches('0').max("0")))
        .map(|s| if s == "FT-" { "FT-0".into() } else { s })
}

impl State {
    // ---- attach a file -----------------------------------------------------

    /// `a`: the attach dialog for the open (or selected) ticket.
    pub(super) fn open_attach(&mut self) -> LensOutcome {
        if self.current_id().is_none() {
            return msg("select a ticket first");
        }
        self.modal = Modal::Attach {
            input: String::new(),
            error: None,
            matches: Vec::new(),
            armed: None,
        };
        open(OV_ATTACH)
    }

    /// Typing, and tab: complete the path from this machine's files.
    pub(super) fn attach_text_key(&mut self, key: KeyPress) -> Option<LensOutcome> {
        let Modal::Attach {
            input,
            error,
            matches,
            armed,
        } = &mut self.modal
        else {
            return None;
        };
        if key.key == crate::keys::Key::Tab && key.mods.is_empty() {
            let found = self.backend.complete_path(input);
            let Modal::Attach {
                input,
                error,
                matches,
                ..
            } = &mut self.modal
            else {
                return None;
            };
            *error = None;
            match found.len() {
                0 => {
                    *error = Some("no file or folder starts like that".into());
                    matches.clear();
                }
                1 => {
                    *input = found[0].clone();
                    matches.clear();
                }
                _ => {
                    let p = common_prefix(&found);
                    if p.chars().count() > input.chars().count() {
                        *input = p;
                    }
                    *matches = found;
                }
            }
            return Some(LensOutcome::None);
        }
        type_into(input, key, false).then(|| {
            *error = None;
            *armed = None;
            matches.clear();
            LensOutcome::None
        })
    }

    /// Enter: read, upload and attach the file in one go. A path that looks
    /// like a secret, or a plan with warnings, is shown first and needs a
    /// second enter.
    pub(super) fn attach_go(&mut self) -> LensOutcome {
        let Modal::Attach { input, armed, .. } = &self.modal else {
            return LensOutcome::None;
        };
        let path = input.trim().to_string();
        let confirmed = armed.as_deref() == Some(path.as_str());
        let warn = |s: &mut Self, e: String, arm: bool| {
            if let Modal::Attach { error, armed, .. } = &mut s.modal {
                *error = Some(e);
                *armed = arm.then(|| path.clone());
            }
            LensOutcome::None
        };
        if path.is_empty() || path.ends_with('/') {
            return warn(
                self,
                "type the path of a file (tab completes)".into(),
                false,
            );
        }
        if !confirmed && looks_secret(&path) {
            return warn(
                self,
                "this looks like a secret (keys, .env, keychains): enter again to attach it anyway"
                    .into(),
                true,
            );
        }
        let Some(id) = self.current_id().map(str::to_owned) else {
            return warn(self, "no ticket is selected".into(), false);
        };
        let key = self.new_key();
        match self.backend.attach_file(&id, &path, &key, confirmed) {
            Ok(name) => {
                self.modal = Modal::None;
                self.reload(Some(&id));
                let m = format!("attached {name} to {id}");
                self.last = Last::Done(m.clone());
                seq(vec![close(), msg(m)])
            }
            Err(e) if e.code == "confirm" => warn(
                self,
                format!("{} · enter again to attach anyway", e.message),
                true,
            ),
            Err(e) => {
                let m = match e.fix {
                    Some(f) => format!("{} ({f})", e.message),
                    None => e.message,
                };
                warn(self, format!("not attached: {m}"), false)
            }
        }
    }

    // ---- jump --------------------------------------------------------------

    pub(super) fn open_jump(&mut self) -> LensOutcome {
        self.modal = Modal::Jump {
            input: String::new(),
            error: None,
        };
        open(OV_JUMP)
    }

    pub(super) fn jump_text_key(&mut self, key: KeyPress) -> Option<LensOutcome> {
        let Modal::Jump { input, error } = &mut self.modal else {
            return None;
        };
        type_into(input, key, false).then(|| {
            *error = None;
            LensOutcome::None
        })
    }

    pub(super) fn jump_go(&mut self) -> LensOutcome {
        let Modal::Jump { input, .. } = &self.modal else {
            return LensOutcome::None;
        };
        let input = input.clone();
        match self.jump_to(&input) {
            Ok(()) => {
                self.modal = Modal::None;
                close()
            }
            Err(e) => {
                self.modal = Modal::Jump {
                    input,
                    error: Some(e),
                };
                LensOutcome::None
            }
        }
    }

    /// Selects the ticket named by `88` or `FT-88`, widening the filter when
    /// it is not listed.
    pub(super) fn jump_to(&mut self, input: &str) -> std::result::Result<(), String> {
        let Some(id) = parse_ticket_ref(input) else {
            return Err("type a ticket number: 88 or FT-88".into());
        };
        let ticket = self.backend.get(&id).map_err(|e| e.to_string())?;
        let listed = |s: &State| s.rows.iter().any(|r| r.id == id);
        self.reload(Some(&id));
        let mut reset = false;
        if !listed(self) {
            reset = true;
            self.query = Query {
                state: StateFilter::Any,
                ..Query::default()
            };
            self.view_name = None;
            self.filter_text.clear();
            self.reload(Some(&id));
        }
        if self.current_id() != Some(id.as_str()) {
            // Outside the lanes' Done window, say: show it on its own.
            self.ticket = Some(ticket);
            self.detail_open = true;
        }
        self.last = Last::Done(if reset {
            format!("jumped to {id} · the filter was reset to any state because it hid {id}")
        } else {
            format!("jumped to {id}")
        });
        Ok(())
    }

    // ---- saved views -------------------------------------------------------

    pub(super) fn open_views(&mut self) -> LensOutcome {
        match self.backend.views() {
            Ok(v) => self.views = v,
            Err(e) => return msg(e.to_string()),
        }
        let sel = self
            .view_name
            .as_ref()
            .and_then(|n| self.views.iter().position(|v| &v.name == n))
            .unwrap_or(0);
        self.modal = Modal::Views { sel };
        open(OV_VIEWS)
    }

    pub(super) fn views_move(&mut self, delta: i64) {
        if let Modal::Views { sel } = &mut self.modal {
            let n = self.views.len().max(1) as i64;
            *sel = ((*sel as i64 + delta).rem_euclid(n)) as usize;
        }
    }

    pub(super) fn views_go(&mut self) -> LensOutcome {
        let Modal::Views { sel } = self.modal else {
            return LensOutcome::None;
        };
        let Some(v) = self.views.get(sel).cloned() else {
            return close();
        };
        self.apply_view(&v);
        self.modal = Modal::None;
        close()
    }

    /// Puts a saved view's query in force (list and lanes alike).
    pub(super) fn apply_view(&mut self, v: &SavedView) {
        self.query = v.query.clone();
        self.view_name = Some(v.name.clone());
        self.filter_text.clear();
        self.last = Last::Done(format!("view {}", v.name));
        self.reload(None);
    }

    pub(super) fn views_delete(&mut self) -> LensOutcome {
        let Modal::Views { sel } = self.modal else {
            return LensOutcome::None;
        };
        let Some(v) = self.views.get(sel).cloned() else {
            return LensOutcome::None;
        };
        if v.builtin {
            return msg(format!("{} is built in and cannot be deleted", v.name));
        }
        match self.commit(
            vec![Op::DeleteView {
                id: v.id.clone(),
                version: v.v,
                reason: None,
            }],
            "delete view",
        ) {
            Committed::Applied => {
                if self.view_name.as_deref() == Some(v.name.as_str()) {
                    self.view_name = None;
                }
                self.views = self.backend.views().unwrap_or_default();
                let n = self.views.len().saturating_sub(1);
                self.modal = Modal::Views { sel: sel.min(n) };
                msg(format!("deleted view {}", v.name))
            }
            Committed::Preview(_) => msg("deleting a view needs no preview"),
            Committed::Failed(e) => msg(e),
        }
    }

    pub(super) fn open_save_view(&mut self) -> LensOutcome {
        self.modal = Modal::SaveView {
            input: String::new(),
            error: None,
        };
        open(OV_SAVEVIEW)
    }

    pub(super) fn save_view_text_key(&mut self, key: KeyPress) -> Option<LensOutcome> {
        let Modal::SaveView { input, error } = &mut self.modal else {
            return None;
        };
        type_into(input, key, false).then(|| {
            *error = None;
            LensOutcome::None
        })
    }

    pub(super) fn save_view_go(&mut self) -> LensOutcome {
        let Modal::SaveView { input, .. } = &self.modal else {
            return LensOutcome::None;
        };
        let name = input.trim().to_string();
        if name.is_empty() {
            // Refused here: the service never sees an empty view name.
            self.modal = Modal::SaveView {
                input: input.clone(),
                error: Some("type a name for the view first".into()),
            };
            return LensOutcome::None;
        }
        let op = Op::SaveView {
            name: name.clone(),
            query: self.query.clone(),
            shared: false,
            reason: None,
        };
        match self.commit(vec![op], "save view") {
            Committed::Applied => {
                self.modal = Modal::None;
                self.view_name = Some(name.clone());
                self.last = Last::Done(format!("saved view {name}"));
                seq(vec![close(), msg(format!("saved view {name}"))])
            }
            Committed::Preview(_) => msg("saving a view needs no preview"),
            Committed::Failed(e) => {
                self.last = Last::Failed(e.clone());
                self.modal = Modal::SaveView {
                    input: name,
                    error: Some(e.clone()),
                };
                msg(e)
            }
        }
    }

    // ---- bulk select -------------------------------------------------------

    pub(super) fn toggle_mark(&mut self) {
        let Some(id) = self.current_id().map(String::from) else {
            return;
        };
        if !self.marked.remove(&id) {
            self.marked.insert(id);
        }
    }

    pub(super) fn mark_all(&mut self) {
        match self.mode {
            ViewMode::List => self.marked = self.rows.iter().map(|r| r.id.clone()).collect(),
            ViewMode::Lanes => {
                self.marked = self
                    .lane_rows(self.lane)
                    .iter()
                    .map(|r| r.id.clone())
                    .collect();
            }
        }
    }

    pub(super) fn clear_marks(&mut self) {
        self.marked.clear();
    }

    /// Every selected ticket with its version, or why not.
    fn bulk_targets(&self) -> std::result::Result<Vec<(String, u32)>, String> {
        if self.marked.len() > CAPTURE_MAX {
            return Err(format!(
                "too_many: {} tickets selected, the limit is {CAPTURE_MAX}",
                self.marked.len()
            ));
        }
        Ok(self
            .rows
            .iter()
            .filter(|r| self.marked.contains(&r.id))
            .map(|r| (r.id.clone(), r.v))
            .collect())
    }

    pub(super) fn open_bulk_fields(&mut self) -> LensOutcome {
        if let Err(e) = self.bulk_targets() {
            self.last = Last::Failed(e.clone());
            return msg(e);
        }
        self.modal = Modal::Fields { sel: 0 };
        open(OV_FIELDS)
    }

    /// The fields a bulk edit offers.
    pub(super) fn bulk_field_list(&self) -> Vec<FieldDef> {
        editable_fields("task")
            .into_iter()
            .filter(|d| BULK_FIELDS.contains(&d.name))
            .collect()
    }

    pub(super) fn open_bulk_editor(&mut self, def: FieldDef) -> LensOutcome {
        let targets = match self.bulk_targets() {
            Ok(t) => t,
            Err(e) => return msg(e),
        };
        let kinds: Vec<&str> = self
            .rows
            .iter()
            .filter(|r| self.marked.contains(&r.id))
            .map(|r| r.kind.as_str())
            .collect();
        let editor = match (def.name, def.ty) {
            ("status", _) => {
                // only a status every selected kind has: a status one kind
                // lacks would be refused for that ticket, and the whole
                // batch with it (the key sweep found this)
                let open_of = |k: &str| -> Vec<String> {
                    kind_info(k)
                        .map(|info| {
                            info.statuses
                                .iter()
                                .filter(|(_, g)| !g.finished())
                                .map(|(s, _)| (*s).to_string())
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let mut items = kinds.first().map(|k| open_of(k)).unwrap_or_default();
                for k in kinds.iter().skip(1) {
                    let these = open_of(k);
                    items.retain(|s| these.contains(s));
                }
                if items.is_empty() {
                    let m = "the selected kinds share no open status: select tickets of one kind to set their status".to_string();
                    self.last = Last::Failed(m.clone());
                    return msg(m);
                }
                Editor::Choose { items, sel: 0 }
            }
            ("category", _) => Editor::Choose {
                items: self.categories.clone(),
                sel: 0,
            },
            ("waiting_on", _) => Editor::Choose {
                items: [
                    "(none)",
                    "owner",
                    "part",
                    "weather",
                    "agent:claude",
                    "other…",
                ]
                .map(String::from)
                .to_vec(),
                sel: 1,
            },
            (_, FieldType::Enum(vals)) => Editor::Choose {
                items: vals.iter().map(|s| (*s).to_string()).collect(),
                sel: 0,
            },
            _ => Editor::Line {
                text: String::new(),
            },
        };
        let first = targets.first().cloned().unwrap_or_default();
        self.modal = Modal::Edit(Box::new(FieldEdit {
            id: first.0,
            version: first.1,
            kind: kinds.first().copied().unwrap_or("task").to_string(),
            def,
            editor,
            pending: Vec::new(),
            error: None,
            bulk: Some(targets),
            clash: None,
        }));
        seq(vec![close(), open(OV_EDIT)])
    }

    pub(super) fn open_bulk_close(&mut self) -> LensOutcome {
        let targets = match self.bulk_targets() {
            Ok(t) => t,
            Err(e) => {
                self.last = Last::Failed(e.clone());
                return msg(e);
            }
        };
        let picked: Vec<&Row> = self
            .rows
            .iter()
            .filter(|r| targets.iter().any(|(id, _)| *id == r.id))
            .collect();
        // Any ticket that is already finished, of any kind, stops the close.
        if let Some(r) = picked.iter().find(|r| r.group.finished()) {
            let m = format!("{} is already closed: unselect it first", r.id);
            self.last = Last::Failed(m.clone());
            return msg(m);
        }
        // An unanswered question is closed by its answer, and only the owner
        // closes one without (F-026).
        let questions: Vec<&str> = picked
            .iter()
            .filter(|r| r.kind == "question")
            .map(|r| r.id.as_str())
            .collect();
        if !questions.is_empty() && !self.backend.is_owner() {
            let m = format!(
                "{} unanswered question{} selected ({}): only the owner closes those (F-026). Unselect them first.",
                questions.len(),
                if questions.len() == 1 { "" } else { "s" },
                questions.join(", ")
            );
            self.last = Last::Failed(m.clone());
            return msg(m);
        }
        let options: Vec<(String, String)> = RESOLUTIONS
            .iter()
            .filter(|r| questions.is_empty() || **r != "done")
            .map(|r| ((*r).to_string(), "each kind's own".to_string()))
            .collect();
        let mut note = format!(
            "{} tickets close with the resolution; each kind picks its own status",
            targets.len()
        );
        if !questions.is_empty() {
            note.push_str(&format!(
                ". `done` is not offered: {} unanswered question{} selected ({}), answered in the answer panel, not closed done.",
                questions.len(),
                if questions.len() == 1 { " is" } else { "s are" },
                questions.join(", ")
            ));
        }
        let _ = KINDS;
        self.modal = Modal::Close(CloseState {
            id: String::new(),
            version: 0,
            options,
            sel: 0,
            note: Some(note),
            bulk: Some(targets),
        });
        open(OV_CLOSE)
    }
}

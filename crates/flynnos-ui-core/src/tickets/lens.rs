//! The tickets lens: registers the view's actions (every key, in the one
//! registry) and routes them to the state.

use super::backend::TicketsBackend;
use super::bulk::{OV_ATTACH, OV_JUMP, OV_SAVEVIEW, OV_VIEWS};
use super::capture::{OV_CAPTURE, OV_QUESTION};
use super::seen::OV_CLASH;
use super::state::{
    Modal, OV_CHOOSE, OV_CLOSE, OV_COMMENT, OV_EDIT, OV_FIELDS, OV_FILTER, OV_NEW, OV_PICK,
    OV_PREVIEW, OV_REASON, State,
};
use crate::actions::{Action, ActionId, RegistryError, Scope};
use crate::keys::KeyPress;
use crate::layout::PanelId;
use crate::lens::{Lens, LensOutcome, Registrar};
use crate::view::Body;

/// The tickets view as a lens. It fills the main view's Tickets panel and
/// opens its dialogs as overlays.
pub struct TicketsLens {
    pub(super) s: State,
    /// The shared viewer, while it is open over an attachment.
    pub(super) viewer: Option<crate::viewer::Viewer>,
    /// A viewer closed with an unsaved edit (focus moved away, not esc): it
    /// comes back on the next `o` on the same ticket.
    pub(super) parked: Option<(String, crate::viewer::Viewer)>,
}

/// The viewer window's overlay.
pub const OV_VIEWER: &str = "tickets.viewer";

/// The viewer's actions: (short name, title, keys). Registered as
/// `tickets.viewer.<name>` in the viewer's overlay; the shared viewer
/// interprets them by its mode (reading or editing).
pub(crate) const VIEWER_KEYS: &[(&str, &str, &[&str])] = &[
    (
        "close",
        "Close the viewer (leave insert mode, the editor, the search)",
        &["esc"],
    ),
    ("quit", "Close the viewer", &["q"]),
    ("down", "Scroll down (editor: line down)", &["j", "down"]),
    ("up", "Scroll up (editor: line up)", &["k", "up"]),
    (
        "left",
        "Pan left when zoomed (editor: left)",
        &["h", "left"],
    ),
    (
        "right",
        "Pan right when zoomed (editor: right)",
        &["l", "right"],
    ),
    ("half.down", "Half a window down", &["ctrl-d"]),
    ("half.up", "Half a window up", &["ctrl-u"]),
    ("top", "Top of the page", &["g g"]),
    ("bottom", "Bottom of the page", &["G"]),
    ("page.next", "Next page", &["J"]),
    ("page.prev", "Previous page", &["K"]),
    ("zoom.in", "Zoom in", &["+", "="]),
    ("zoom.out", "Zoom out", &["-"]),
    ("zoom.fit", "Fit the width", &["0"]),
    ("text", "A PDF: its text or its pictures", &["t"]),
    ("search", "Search the text (every page of a PDF)", &["/"]),
    ("hit.next", "Next match", &["n"]),
    ("hit.prev", "Previous match", &["N"]),
    ("file.next", "Next attachment", &["L"]),
    ("file.prev", "Previous attachment", &["H"]),
    ("edit", "Edit (text and Markdown)", &["e"]),
    ("insert", "Editor: insert before the cursor", &["i"]),
    ("append", "Editor: insert after the cursor", &["a"]),
    ("open.below", "Editor: new line below", &["o"]),
    ("delete.char", "Editor: delete the character", &["x"]),
    ("delete.line", "Editor: delete the line", &["d d"]),
    (
        "preview",
        "Editor: show or hide the Markdown preview",
        &["p"],
    ),
    ("save", "Editor: save a new version", &["ctrl-s"]),
    (
        "comment",
        "Editor: after a refused save, post the text as a comment",
        &["c"],
    ),
];

impl TicketsLens {
    /// A lens over a service. It loads the list at once.
    pub fn new(backend: Box<dyn TicketsBackend>) -> Self {
        TicketsLens {
            s: State::new(Box::new(super::sanitise::Sanitised::new(backend))),
            viewer: None,
            parked: None,
        }
    }
}

fn panel(id: &str, title: &str) -> Action {
    Action::new(id, title).scope(Scope::panel("tickets"))
}

fn overlay(id: &str, title: &str, ov: &str) -> Action {
    Action::new(id, title).scope(Scope::overlay(ov))
}

fn gem(a: Action) -> Action {
    let g = format!("tickets/1/{}", a.id);
    a.gem(&g)
}

impl TicketsLens {
    /// `o`: the ticket's attachments in the shared viewer, the first one up.
    fn open_viewer(&mut self) -> LensOutcome {
        let Some(t) = self.s.ticket.as_ref() else {
            return LensOutcome::Message("open a ticket first (enter)".into());
        };
        // an unsaved edit parked when the window lost focus comes back
        if let Some((id, mut v)) = self.parked.take() {
            if id == t.row.id {
                v.notice("your unsaved edit is back · ctrl-s saves · esc twice discards");
                self.viewer = Some(v);
                return LensOutcome::OpenOverlay(OV_VIEWER.into());
            }
            self.parked = Some((id, v));
        }
        if t.attachments.is_empty() {
            return LensOutcome::Message(format!("{} has no attachments", t.row.id));
        }
        let items = t
            .attachments
            .iter()
            .map(|a| crate::viewer::Item {
                blob: a.blob.clone(),
                filename: a.filename.clone(),
                lk: a.lk.clone(),
                owner: t.row.id.clone(),
            })
            .collect();
        let mut v = crate::viewer::Viewer::new(items, 0);
        v.load(&mut *self.s.backend);
        self.viewer = Some(v);
        LensOutcome::OpenOverlay(OV_VIEWER.into())
    }

    /// Close the viewer: forget it and reload the ticket (a save made a new
    /// version, and the attachment list shows it).
    fn close_viewer(&mut self) {
        self.viewer = None;
        self.s.reload(None);
    }

    /// After a save whose new link was not known: reload the ticket and
    /// take the link of the attachment that now holds the saved blob.
    fn relink(&mut self) {
        self.s.reload(None);
        let Some(v) = self.viewer.as_mut() else {
            return;
        };
        let Some(blob) = v.blob().map(str::to_owned) else {
            return;
        };
        if let Some(a) = self
            .s
            .ticket
            .as_ref()
            .and_then(|t| t.attachments.iter().find(|a| a.blob == blob))
        {
            v.relink(&a.lk);
        }
    }

    /// The open viewer, for tests and shells.
    pub fn viewer(&self) -> Option<&crate::viewer::Viewer> {
        self.viewer.as_ref()
    }

    /// A card dropped on a lane (a drag): the same rules as `<` and `>`.
    pub fn move_to_lane(&mut self, id: &str, lane: super::data::Lane) -> LensOutcome {
        self.s.reload(Some(id));
        if self.s.current_id() != Some(id) {
            return LensOutcome::Message(format!("{id} is not listed"));
        }
        self.s.move_to(lane)
    }
}

impl Lens for TicketsLens {
    fn id(&self) -> &'static str {
        "tickets"
    }

    fn register(&self, r: &mut Registrar<'_>) -> Result<(), RegistryError> {
        r.screen("list", "Tickets · list");
        let acts: Vec<Action> = vec![
            // The list (panel scope: the Tickets panel has focus).
            panel("tickets.down", "Next ticket").key("j").key("down"),
            panel("tickets.up", "Previous ticket").key("k").key("up"),
            panel("tickets.top", "First ticket").key("g g"),
            panel("tickets.bottom", "Last ticket").key("G"),
            panel("tickets.open", "Open the ticket (narrow: show it full)")
                .key("enter")
                .footer("open"),
            panel(
                "tickets.filter",
                "Filter: field:value, words, sort:, group:",
            )
            .key("/")
            .footer("filter"),
            panel("tickets.sort", "Sort by the next column")
                .override_key("s")
                .footer("sort"),
            panel("tickets.sort.reverse", "Reverse the sort").key("r"),
            panel("tickets.group", "Group by the next column").key("b"),
            panel("tickets.state", "Show open, closed or any").key("S"),
            panel("tickets.kind", "Filter by the next kind").key("F"),
            panel("tickets.filter.clear", "Clear every filter").key("C"),
            panel("tickets.view", "Switch between the list and the lanes")
                .key("v")
                .footer("lanes / list"),
            panel("tickets.lane.prev", "Focus the lane to the left")
                .key("h")
                .key("left"),
            // `l` is the global "focus Logs" (ui.focus.logs). On the Tickets
            // panel, `l` means "the lane to the right" so that h and l move
            // between lanes like in vim. This is a deliberate, panel-scoped
            // override: with focus elsewhere `l` still focuses Logs, and the
            // Logs panel stays reachable here by its panel key or the
            // command palette.
            panel("tickets.lane.next", "Focus the lane to the right")
                .override_key("l")
                .key("right"),
            panel("tickets.move.prev", "Move the card one lane left")
                .key("<")
                .footer("move card"),
            panel("tickets.move.next", "Move the card one lane right").key(">"),
            panel("tickets.window", "Done lane window: today, 7 days, 30 days").key("W"),
            Action::new("tickets.capture", "Quick capture: one line = one idea")
                .key("i")
                .footer("capture"),
            panel("tickets.answer", "Answer the question (owner only)").key("A"),
            panel("tickets.new", "New ticket (kind first)")
                .key("n")
                .footer("new"),
            panel("tickets.edit", "Edit a field of the ticket")
                .key("e")
                .footer("edit"),
            panel("tickets.comment", "Comment on the ticket").key("c"),
            panel("tickets.link", "Link the ticket to another").key("L"),
            panel("tickets.attach", "Attach a file from this Mac").key("a"),
            panel(
                "tickets.attachment.open",
                "Open an attachment in the viewer",
            )
            .key("o"),
            panel("tickets.close", "Close the ticket (previews)").key("D"),
            panel("tickets.reopen", "Reopen a closed ticket").key("O"),
            panel("tickets.release", "Release Claude's claim (owner)").key("R"),
            panel("tickets.undo", "Undo the last change (15 min)").key("u"),
            panel("tickets.refresh", "Reload the list").key("ctrl-r"),
            panel("tickets.jump", "Jump to a ticket by number")
                .key("#")
                .footer("jump"),
            panel("tickets.views", "Saved views")
                .key("V")
                .footer("views"),
            panel("tickets.view.save", "Save the filter as a view").key("Z"),
            panel("tickets.seen", "Mark the ticket seen").key("."),
            panel("tickets.seen.all", "Mark every listed ticket seen").key("M"),
            panel(
                "tickets.mark",
                "Select / unselect the ticket for a bulk edit",
            )
            .key("x")
            .footer("select"),
            panel("tickets.mark.all", "Select every listed ticket").key("X"),
            panel("tickets.mark.clear", "Clear the selection").key("ctrl-x"),
            panel("tickets.more", "Load the next page of the list").key("+"),
            // Dialogs.
            overlay("tickets.filter.apply", "Apply the filter", OV_FILTER).key("enter"),
            overlay("tickets.comment.send", "Send the comment", OV_COMMENT).key("enter"),
            overlay("tickets.fields.next", "Next field", OV_FIELDS)
                .key("j")
                .key("down"),
            overlay("tickets.fields.prev", "Previous field", OV_FIELDS)
                .key("k")
                .key("up"),
            overlay("tickets.fields.go", "Edit this field", OV_FIELDS).key("enter"),
            overlay("tickets.edit.next", "Next choice", OV_EDIT)
                .key("j")
                .key("down"),
            overlay("tickets.edit.prev", "Previous choice", OV_EDIT)
                .key("k")
                .key("up"),
            overlay("tickets.edit.save", "Save the field", OV_EDIT)
                .key("enter")
                .key("ctrl-s"),
            overlay("tickets.edit.toggle", "Toggle the checklist row", OV_EDIT).key("x"),
            overlay("tickets.edit.add", "Add a checklist row", OV_EDIT).key("a"),
            overlay("tickets.edit.delete", "Delete the checklist row", OV_EDIT).key("d"),
            overlay("tickets.edit.clear", "Clear the field", OV_EDIT).key("ctrl-d"),
            overlay(
                "tickets.preview.apply",
                "Apply the previewed change",
                OV_PREVIEW,
            )
            .key("enter"),
            overlay("tickets.new.next", "Next kind", OV_NEW)
                .key("j")
                .key("down"),
            overlay("tickets.new.prev", "Previous kind", OV_NEW)
                .key("k")
                .key("up"),
            overlay("tickets.new.go", "Choose / next field / create", OV_NEW).key("enter"),
            overlay("tickets.pick.next", "Next match", OV_PICK)
                .key("down")
                .key("ctrl-n"),
            overlay("tickets.pick.prev", "Previous match", OV_PICK)
                .key("up")
                .key("ctrl-p"),
            overlay("tickets.pick.type", "Next link type", OV_PICK).key("ctrl-t"),
            overlay("tickets.pick.choose", "Pick this one", OV_PICK).key("enter"),
            overlay("tickets.close.next", "Next resolution", OV_CLOSE)
                .key("j")
                .key("down"),
            overlay("tickets.close.prev", "Previous resolution", OV_CLOSE)
                .key("k")
                .key("up"),
            overlay("tickets.choose.next", "Next choice", OV_CHOOSE)
                .key("j")
                .key("down"),
            overlay("tickets.choose.prev", "Previous choice", OV_CHOOSE)
                .key("k")
                .key("up"),
            overlay("tickets.choose.go", "Choose this", OV_CHOOSE).key("enter"),
            overlay("tickets.reason.send", "Send", OV_REASON).key("enter"),
            overlay("tickets.clash.mine", "Keep mine", OV_CLASH).key("1"),
            overlay("tickets.clash.theirs", "Keep the other writer's", OV_CLASH).key("2"),
            overlay(
                "tickets.clash.edit",
                "Edit again on the new version",
                OV_CLASH,
            )
            .key("e"),
            overlay("tickets.jump.go", "Jump to the ticket", OV_JUMP).key("enter"),
            overlay("tickets.attach.go", "Upload and attach the file", OV_ATTACH).key("enter"),
            overlay("tickets.saveview.go", "Save the view", OV_SAVEVIEW).key("enter"),
            overlay("tickets.views.next", "Next view", OV_VIEWS)
                .key("j")
                .key("down"),
            overlay("tickets.views.prev", "Previous view", OV_VIEWS)
                .key("k")
                .key("up"),
            overlay("tickets.views.go", "Apply the view", OV_VIEWS).key("enter"),
            overlay("tickets.views.delete", "Delete the view", OV_VIEWS).key("d"),
            overlay("tickets.question.pick1", "Pick choice 1", OV_QUESTION).key("1"),
            overlay("tickets.question.pick2", "Pick choice 2", OV_QUESTION).key("2"),
            overlay("tickets.question.pick3", "Pick choice 3", OV_QUESTION).key("3"),
            overlay("tickets.question.pick4", "Pick choice 4", OV_QUESTION).key("4"),
            overlay("tickets.question.pick5", "Pick choice 5", OV_QUESTION).key("5"),
            overlay("tickets.question.pick6", "Pick choice 6", OV_QUESTION).key("6"),
            overlay("tickets.question.pick7", "Pick choice 7", OV_QUESTION).key("7"),
            overlay("tickets.question.pick8", "Pick choice 8", OV_QUESTION).key("8"),
            overlay("tickets.question.next", "Next choice", OV_QUESTION)
                .key("j")
                .key("down"),
            overlay("tickets.question.prev", "Previous choice", OV_QUESTION)
                .key("k")
                .key("up"),
            overlay("tickets.question.free", "Write a free answer", OV_QUESTION).key("a"),
            overlay(
                "tickets.question.send",
                "Send the answer (owner only)",
                OV_QUESTION,
            )
            .key("enter"),
            overlay("tickets.capture.send", "Capture the idea(s)", OV_CAPTURE).key("enter"),
            overlay("tickets.close.go", "Close with this resolution", OV_CLOSE).key("enter"),
        ];
        let mut acts = acts;
        for (name, title, keys) in VIEWER_KEYS {
            let mut a = overlay(&format!("tickets.viewer.{name}"), title, OV_VIEWER);
            for k in *keys {
                a = a.key(k);
            }
            acts.push(a);
        }
        for mut a in acts {
            // A dialog's keys win over the panel's while it is open.
            if matches!(a.scope, Scope::Overlay(_)) {
                a.overrides = a.keys.iter().cloned().collect();
                let id = a.id.as_str();
                let label = ["apply", "send", "save", "go", "choose"]
                    .into_iter()
                    .find(|w| id.ends_with(&format!(".{w}")));
                // the viewer shows its own keys in its window
                if let Some(w) = label.filter(|_| !id.starts_with("tickets.viewer.")) {
                    a.footer = Some(if w == "go" { "ok" } else { w }.to_string());
                }
            }
            r.action(gem(a))?;
        }
        Ok(())
    }

    fn panel_body(&self, panel: PanelId) -> Option<Body> {
        (panel == PanelId::TICKETS).then(|| Body::Tickets(Box::new(self.s.vm())))
    }

    fn overlay_body(&self, overlay: &str) -> Option<Body> {
        if overlay == OV_VIEWER {
            return self.viewer.as_ref().map(|v| Body::Viewer(Box::new(v.vm())));
        }
        self.s.modal_vm().map(|m| Body::Modal(Box::new(m)))
    }

    fn overlay_alive(&self, overlay: &str) -> bool {
        if overlay == OV_VIEWER {
            return self.viewer.is_some();
        }
        // One dialog at a time: an overlay name still on the core's stack
        // after another dialog replaced its dialog has nothing behind it.
        self.s.modal_vm().is_some() && self.s.modal.overlay_name() == Some(overlay)
    }

    fn overlay_closed(&mut self, overlay: &str) {
        if overlay == OV_VIEWER {
            // closed from outside (focus moved, the leader menu): an unsaved
            // edit is parked and offered back on the next `o`
            let Some(v) = self.viewer.take() else {
                return;
            };
            if v.has_unsaved_edit()
                && let Some(owner) = v.items.get(v.at).map(|i| i.owner.clone())
            {
                self.parked = Some((owner, v));
            }
            self.close_viewer();
            return;
        }
        self.s.modal = Modal::None;
    }

    fn cell_px(&mut self, w: u16, h: u16) {
        if let Some(v) = self.viewer.as_mut() {
            v.set_cell_px(w, h);
        }
    }

    fn screen_size(&mut self, cols: u16, rows: u16) {
        if let Some(v) = self.viewer.as_mut() {
            v.sync(&mut *self.s.backend, cols, rows);
        }
    }

    fn paste(&mut self, overlay: Option<&str>, text: &str) -> Option<LensOutcome> {
        if overlay == Some(OV_VIEWER) {
            return self.viewer.as_mut().and_then(|v| v.paste(text));
        }
        match overlay {
            Some(OV_CAPTURE) => Some(self.s.capture_paste(text, true)),
            // Free text into the question panel's own answer.
            Some(OV_QUESTION) if self.s.question_wants_text() => Some(self.s.question_paste(text)),
            Some(_) => None,
            None => Some(self.s.capture_paste(text, false)),
        }
    }

    fn tick(&mut self, elapsed_ms: u64) {
        self.s.tick(elapsed_ms);
    }

    fn wants_text(&self, overlay: &str) -> bool {
        match overlay {
            OV_VIEWER => self.viewer.as_ref().is_some_and(|v| v.wants_text()),
            OV_JUMP => matches!(self.s.modal, Modal::Jump { .. }),
            OV_ATTACH => matches!(self.s.modal, Modal::Attach { .. }),
            OV_SAVEVIEW => matches!(self.s.modal, Modal::SaveView { .. }),
            OV_FILTER | OV_COMMENT | OV_PICK => matches!(
                (&self.s.modal, overlay),
                (Modal::Filter { .. }, OV_FILTER)
                    | (Modal::Comment { .. }, OV_COMMENT)
                    | (Modal::Pick(_), OV_PICK)
            ),
            OV_EDIT => self.s.edit_wants_text(),
            OV_NEW => self.s.new_wants_text(),
            OV_REASON => self.s.reason_wants_text(),
            OV_CAPTURE => matches!(self.s.modal, Modal::Capture(_)),
            OV_QUESTION => self.s.question_wants_text(),
            _ => false,
        }
    }

    fn text_key(&mut self, overlay: &str, key: KeyPress) -> Option<LensOutcome> {
        use super::state::type_into;
        if overlay == OV_VIEWER {
            let v = self.viewer.as_mut()?;
            return v.text_key(key, &mut *self.s.backend);
        }
        match (&mut self.s.modal, overlay) {
            (Modal::Filter { input, error }, OV_FILTER) => {
                type_into(input, key, false).then(|| {
                    *error = None;
                    LensOutcome::None
                })
            }
            (Modal::Comment { input, error, .. }, OV_COMMENT) => {
                type_into(input, key, false).then(|| {
                    *error = None;
                    LensOutcome::None
                })
            }
            (Modal::Jump { .. }, OV_JUMP) => self.s.jump_text_key(key),
            (Modal::Attach { .. }, OV_ATTACH) => self.s.attach_text_key(key),
            (Modal::SaveView { .. }, OV_SAVEVIEW) => self.s.save_view_text_key(key),
            (Modal::Edit(_), OV_EDIT) => self.s.edit_text_key(key),
            (Modal::New(_), OV_NEW) => self.s.new_text_key(key),
            (Modal::Pick(_), OV_PICK) => self.s.pick_text_key(key),
            (Modal::Reason(_), OV_REASON) => self.s.reason_text_key(key),
            (Modal::Capture(_), OV_CAPTURE) => self.s.capture_text_key(key),
            (Modal::Question(_), OV_QUESTION) => self.s.question_text_key(key),
            _ => None,
        }
    }

    fn run(&mut self, action: &ActionId) -> LensOutcome {
        if let Some(name) = action.as_str().strip_prefix("tickets.viewer.") {
            let Some(v) = self.viewer.as_mut() else {
                return LensOutcome::CloseOverlay;
            };
            let out = v.run(name, &mut *self.s.backend);
            if v.take_reload() {
                self.relink();
            }
            if out == LensOutcome::CloseOverlay {
                // esc / q: the core does not call overlay_closed for a
                // lens's own close, so the window is cleared here
                self.close_viewer();
            }
            return out;
        }
        if action.as_str() == "tickets.attachment.open" {
            return self.open_viewer();
        }
        let s = &mut self.s;
        // Cursor and select keys on an empty list say so instead of nothing.
        if matches!(
            action.as_str(),
            "tickets.down"
                | "tickets.up"
                | "tickets.top"
                | "tickets.bottom"
                | "tickets.mark"
                | "tickets.mark.all"
        ) && s.current_id().is_none()
        {
            return LensOutcome::Message(s.empty_note().into());
        }
        match action.as_str() {
            "tickets.down" => s.move_sel(1),
            "tickets.up" => s.move_sel(-1),
            "tickets.top" => s.go_to(0),
            "tickets.bottom" => s.go_to(usize::MAX),
            "tickets.open" => {
                if s.enter_opens_answer() {
                    return s.open_answer();
                }
                s.detail_open = !s.detail_open;
                s.see_current();
            }
            "tickets.filter" => return s.open_filter(),
            "tickets.sort" => s.cycle_sort(),
            "tickets.sort.reverse" => s.reverse_sort(),
            "tickets.group" => s.cycle_group(),
            "tickets.state" => s.cycle_state(),
            "tickets.kind" => s.cycle_kind(),
            "tickets.filter.clear" => s.clear_filters(),
            "tickets.view" => s.toggle_view(),
            "tickets.lane.prev" => return s.lane_step(-1),
            "tickets.lane.next" => return s.lane_step(1),
            "tickets.move.prev" => return s.move_step(-1),
            "tickets.move.next" => return s.move_step(1),
            "tickets.window" => s.cycle_window(),
            "tickets.choose.next" => return s.choose_move(1),
            "tickets.choose.prev" => return s.choose_move(-1),
            "tickets.choose.go" => return s.choose_go(),
            "tickets.reason.send" => return s.reason_send(),
            "tickets.capture" => return s.open_capture(),
            "tickets.answer" => return s.open_answer(),
            "tickets.capture.send" => return s.capture_send(),
            "tickets.question.next" => s.question_move(1),
            "tickets.question.prev" => s.question_move(-1),
            "tickets.question.free" => s.question_free(),
            "tickets.question.send" => return s.question_send(),
            id if id.starts_with("tickets.question.pick") => {
                let n: usize = id["tickets.question.pick".len()..].parse().unwrap_or(0);
                s.question_pick(n.saturating_sub(1));
            }
            "tickets.new" => return s.open_new(),
            "tickets.edit" => return s.open_fields(),
            "tickets.comment" => return s.open_comment(),
            "tickets.link" => return s.open_link_picker(),
            "tickets.attach" => return s.open_attach(),
            "tickets.attach.go" => return s.attach_go(),
            "tickets.close" => return s.open_close(),
            "tickets.reopen" => return s.reopen(),
            "tickets.release" => return s.release(),
            "tickets.undo" => return s.undo(),
            "tickets.refresh" => s.reload(None),
            "tickets.seen" => return s.mark_seen_current(),
            "tickets.seen.all" => return s.mark_seen_listed(),
            "tickets.clash.mine" => return s.clash_keep_mine(),
            "tickets.clash.theirs" => return s.clash_take_theirs(),
            "tickets.clash.edit" => return s.clash_edit_again(),
            "tickets.jump" => return s.open_jump(),
            "tickets.views" => return s.open_views(),
            "tickets.view.save" => return s.open_save_view(),
            "tickets.mark" => s.toggle_mark(),
            "tickets.mark.all" => s.mark_all(),
            "tickets.mark.clear" => s.clear_marks(),
            "tickets.jump.go" => return s.jump_go(),
            "tickets.saveview.go" => return s.save_view_go(),
            "tickets.views.next" => s.views_move(1),
            "tickets.views.prev" => s.views_move(-1),
            "tickets.views.go" => return s.views_go(),
            "tickets.views.delete" => return s.views_delete(),
            "tickets.more" => return s.load_more(),
            "tickets.filter.apply" => return s.apply_filter(),
            "tickets.comment.send" => return s.send_comment(),
            "tickets.fields.next" => {
                let n = s.field_list().len();
                if let Modal::Fields { sel } = &mut s.modal {
                    *sel = (*sel + 1) % n.max(1);
                }
            }
            "tickets.fields.prev" => {
                let n = s.field_list().len();
                if let Modal::Fields { sel } = &mut s.modal {
                    *sel = (*sel + n.max(1) - 1) % n.max(1);
                }
            }
            "tickets.fields.go" => return s.fields_go(),
            "tickets.edit.next" => return s.edit_move(1),
            "tickets.edit.prev" => return s.edit_move(-1),
            "tickets.edit.save" => return s.edit_save(),
            "tickets.edit.toggle" => return s.edit_toggle(),
            "tickets.edit.add" => return s.edit_add(),
            "tickets.edit.delete" => return s.edit_delete(),
            "tickets.edit.clear" => return s.edit_clear(),
            "tickets.preview.apply" => return s.preview_apply(),
            "tickets.new.next" => return s.new_move(1),
            "tickets.new.prev" => return s.new_move(-1),
            "tickets.new.go" => return s.new_go(),
            "tickets.pick.next" => s.pick_move(1),
            "tickets.pick.prev" => s.pick_move(-1),
            "tickets.pick.type" => s.pick_type(),
            "tickets.pick.choose" => return s.pick_choose(),
            "tickets.close.next" => s.close_move(1),
            "tickets.close.prev" => s.close_move(-1),
            "tickets.close.go" => return s.close_go(),
            _ => {}
        }
        LensOutcome::None
    }
}

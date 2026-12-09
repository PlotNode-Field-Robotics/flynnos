//! The model, its events and `update`, and `view` (Elm / Crux shape:
//! event -> update -> view-model). Pure: time, sizes and status arrive as
//! events; the only effect out is a request to quit.

use crate::actions::{
    Action, ActionId, FooterHint, KeyMatch, Keymap, PaletteEntry, Registry, RegistryError, Scope,
};
use crate::hints::{self, Hint, HintTarget};
use crate::keys::{Key, KeyPress, KeySeq, Mods};
use crate::layout::{self, Direction, Layout, PanelId, Rect};
use crate::lens::{Lens, LensOutcome, Registrar, ScreenSpec};
use crate::text_size::TextSize;
use crate::theme::Role;
use crate::view::{
    Body, BootCheck, BootVm, CheckState, MainVm, OverlayVm, PanelVm, ScreenVm, Span, StatusVm,
    TerminalVm, TopBarVm, ViewModel, doc_viewport,
};

/// The owner's name inside FlynnOS (F-018 #8).
pub const OWNER: &str = "Flynn";
/// The load screen's tagline.
pub const TAGLINE: &str = "ENTER THE GRID";
/// The load screen stays up at least this long once every check is done.
pub const BOOT_MIN_MS: u64 = 1800;
/// Below this width the main view stacks its panels.
pub const WIDE_MIN_COLS: u16 = 100;
/// Lens ids the core keeps for itself.
pub const RESERVED_LENS_IDS: [&str; 1] = ["ui"];

/// Input to `update`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Key(KeyPress),
    /// The grid size in cells.
    Resize {
        cols: u16,
        rows: u16,
    },
    /// Milliseconds since the shell started.
    Tick {
        elapsed_ms: u64,
    },
    /// Adds or updates a load-screen check (matched by id).
    BootCheck(BootCheck),
    /// The clock text for the top bar, already in the home zone.
    Clock(String),
    /// What the shell knows about gridd, the FlynnOS service.
    Gridd(GriddStatus),
    /// Runs an action directly (a click, a menu item).
    Run(ActionId),
    /// Pasted text (the shell's paste, with newlines kept).
    Paste(String),
    /// The pop-up terminal's screen from the shell (a session grid), or
    /// `None` when the shell has no session.
    Terminal(Option<TerminalVm>),
}

/// The service as the shell sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GriddStatus {
    Unknown,
    NotConnected,
    Running { version: String },
}

/// What `update` asks the shell to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Quit,
    /// The pop-up terminal opened: start a session (size: [`crate::terminal_grid`]).
    TerminalOpen,
    /// The pop-up terminal was closed: end the session.
    TerminalClose,
    /// A key for the live terminal session (it owns the keyboard while it
    /// runs; only ⌘T and ⌘Q stay with the UI).
    TerminalKey(KeyPress),
}

/// Input mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    /// The ⌘K / `:` palette has the keyboard.
    Palette,
    /// `f` was pressed: typed keys pick a hint label.
    Hints,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Normal => "NORMAL",
            Mode::Palette => "COMMAND",
            Mode::Hints => "HINTS",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Screen {
    Boot,
    Main,
}

impl Screen {
    fn id(self) -> &'static str {
        match self {
            Screen::Boot => "boot",
            Screen::Main => "main",
        }
    }
}

/// The UI state.
pub struct Model {
    /// The shell's cell size in device pixels when it draws images.
    cell_px: (u16, u16),
    registry: Registry,
    lenses: Vec<Box<dyn Lens>>,
    screens: Vec<ScreenSpec>,
    screen: Screen,
    mode: Mode,
    pending: Vec<KeyPress>,
    focus: PanelId,
    zoomed: Option<PanelId>,
    layout: Layout,
    cols: u16,
    rows: u16,
    text_size: TextSize,
    palette_query: String,
    palette_selected: usize,
    hints: Vec<Hint>,
    hint_typed: String,
    help_open: bool,
    terminal_open: bool,
    terminal_screen: Option<TerminalVm>,
    /// Lens overlays (viewer, editor, question), innermost last.
    overlays: Vec<String>,
    boot_checks: Vec<BootCheck>,
    boot_done_at: Option<u64>,
    elapsed_ms: u64,
    clock: String,
    gridd: GriddStatus,
    messages: Vec<String>,
    toast: Option<String>,
}

/// The core's own actions (all global), in status-bar order. The key map
/// follows F-022: `?` lists the keys, `K` opens the GEM page.
fn core_actions() -> Vec<Action> {
    vec![
        Action::new("ui.palette.open", "Command palette")
            .key("cmd-k")
            .key(":")
            .key("space p")
            .footer("command"),
        Action::new("ui.hints", "Link hints: label every pane and link")
            .key("f")
            .footer("hints"),
        Action::new("ui.terminal", "Pop-up terminal on ARCADE")
            .key("cmd-t")
            .footer("terminal"),
        Action::new("ui.focus.logs", "Focus Logs")
            .key("l")
            .footer("logs"),
        Action::new("ui.focus.tickets", "Focus Tickets").key("space t"),
        Action::new("ui.tickets.full", "Tickets full screen")
            .key("t")
            .footer("tickets"),
        Action::new("ui.claude.full", "Claude · Live full screen")
            .key("m")
            .footer("claude live"),
        Action::new("ui.widgets", "Widgets")
            .key("w")
            .footer("widgets (none on)"),
        Action::new("ui.gem", "GEM page for what is focused")
            .key("K")
            .footer("GEM"),
        Action::new("ui.help", "Keys you can press now")
            .key("?")
            .pinned("keys"),
        Action::new("ui.focus.system", "Focus System · ARCADE").key("s"),
        Action::new("ui.focus.claude", "Focus Claude · Live").key("space c"),
        Action::new("ui.focus.left", "Focus the pane to the left").key("ctrl-w h"),
        Action::new("ui.focus.down", "Focus the pane below").key("ctrl-w j"),
        Action::new("ui.focus.up", "Focus the pane above").key("ctrl-w k"),
        Action::new("ui.focus.right", "Focus the pane to the right").key("ctrl-w l"),
        Action::new("ui.focus.next", "Focus the next pane").key("tab"),
        Action::new("ui.focus.prev", "Focus the previous pane").key("backtab"),
        Action::new("ui.zoom", "Zoom the focused pane (and back)")
            .key("z")
            .key("space z"),
        Action::new("ui.text.bigger", "Bigger text")
            .key("cmd-=")
            .key("cmd-+"),
        Action::new("ui.text.smaller", "Smaller text").key("cmd--"),
        Action::new("ui.text.reset", "Default text size").key("cmd-0"),
        Action::new("ui.cancel", "Close the pop-up, or leave zoom").key("esc"),
        Action::new("ui.quit", "Quit PORTAL").key("cmd-q"),
    ]
}

impl Default for Model {
    fn default() -> Self {
        Model::new()
    }
}

/// A lens id is a plain name: not empty, no dots, not reserved.
pub fn valid_lens_id(id: &str) -> bool {
    !id.is_empty()
        && !id.contains('.')
        && !id.chars().any(char::is_whitespace)
        && !RESERVED_LENS_IDS.contains(&id)
}

impl Model {
    /// A model with the core actions and no lenses, on the load screen.
    pub fn new() -> Self {
        let mut registry = Registry::new();
        for a in core_actions() {
            if let Err(e) = registry.register(a) {
                unreachable!("core actions are consistent (tested): {e}");
            }
        }
        Model {
            cell_px: (0, 0),
            registry,
            lenses: Vec::new(),
            screens: Vec::new(),
            screen: Screen::Boot,
            mode: Mode::Normal,
            pending: Vec::new(),
            focus: PanelId::CLAUDE,
            zoomed: None,
            layout: Layout::main_view(),
            cols: 120,
            rows: 36,
            text_size: TextSize::default(),
            palette_query: String::new(),
            palette_selected: 0,
            hints: Vec::new(),
            hint_typed: String::new(),
            help_open: false,
            terminal_open: false,
            terminal_screen: None,
            overlays: Vec::new(),
            boot_checks: Vec::new(),
            boot_done_at: None,
            elapsed_ms: 0,
            clock: String::new(),
            gridd: GriddStatus::Unknown,
            messages: Vec::new(),
            toast: None,
        }
    }

    /// Installs a lens: its actions and screens join the one registry.
    /// Refuses a bad or reserved id, a second lens with the same id, and
    /// any clash, leaving the model unchanged.
    pub fn install(&mut self, lens: Box<dyn Lens>) -> Result<(), RegistryError> {
        let id = lens.id();
        if !valid_lens_id(id) {
            return Err(RegistryError::BadLensId(id.to_string()));
        }
        if self.lenses.iter().any(|l| l.id() == id) {
            return Err(RegistryError::DuplicateLens(id.to_string()));
        }
        let mut registry = self.registry.clone();
        let mut screens = self.screens.clone();
        lens.register(&mut Registrar::new(id, &mut registry, &mut screens))?;
        self.registry = registry;
        self.screens = screens;
        self.lenses.push(lens);
        Ok(())
    }

    /// Removes a lens and everything it registered.
    pub fn uninstall(&mut self, id: &str) {
        self.lenses.retain(|l| l.id() != id);
        self.registry.remove_owner(id);
        self.screens.retain(|s| s.lens != id);
        let prefix = format!("{id}.");
        self.overlays.retain(|o| !o.starts_with(&prefix));
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// The active scopes, outermost first: global, the screen, the focused
    /// panel (main view only), and the innermost open overlay.
    pub fn scopes(&self) -> Vec<Scope> {
        let mut chain = vec![Scope::Global, Scope::screen(self.screen.id())];
        // While a dialog is open the panel's own keys are inert (and not
        // listed): only the dialog's keys and the global ones act.
        if self.screen == Screen::Main && self.overlays.is_empty() {
            chain.push(Scope::panel(self.focus.as_str()));
        }
        if let Some(o) = self.overlays.last() {
            chain.push(Scope::overlay(o));
        }
        chain
    }

    /// The keymap for the active scopes.
    pub fn keymap(&self) -> Keymap {
        self.registry.keymap_for(&self.scopes())
    }

    /// The status-bar key hints for the active scopes.
    pub fn footer(&self) -> Vec<FooterHint> {
        self.registry.footer_for(&self.scopes())
    }

    /// The palette rows for a query in the active scopes.
    pub fn palette(&self, query: &str) -> Vec<PaletteEntry> {
        self.registry.palette_for(query, &self.scopes())
    }

    pub fn screens(&self) -> &[ScreenSpec] {
        &self.screens
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn focus(&self) -> PanelId {
        self.focus
    }

    pub fn zoomed(&self) -> Option<PanelId> {
        self.zoomed
    }

    pub fn on_main(&self) -> bool {
        self.screen == Screen::Main
    }

    /// Open lens overlays, innermost last.
    pub fn overlays(&self) -> &[String] {
        &self.overlays
    }

    /// The `:messages` log.
    pub fn messages(&self) -> &[String] {
        &self.messages
    }

    /// Rebinds an action from config text.
    pub fn rebind(&mut self, id: &ActionId, keys: &[&str]) -> Result<(), RegistryError> {
        self.registry.rebind(id, keys)
    }

    /// Rebinds several actions, all or nothing.
    pub fn rebind_many(&mut self, changes: &[(ActionId, Vec<&str>)]) -> Result<(), RegistryError> {
        self.registry.rebind_many(changes)
    }

    /// The text size for the current screen, in points.
    /// The shell draws images, with cells of `w` x `h` device pixels
    /// (Retina included). Lenses that show pictures ask for them at that
    /// density. (0, 0): it draws cells only.
    pub fn set_cell_px(&mut self, w: u16, h: u16) {
        self.cell_px = (w, h);
    }

    pub fn text_size_pt(&self) -> u16 {
        self.text_size.points(self.screen.id())
    }

    fn say(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        self.messages.push(msg.clone());
        self.toast = Some(msg);
    }

    /// Applies one event.
    pub fn update(&mut self, event: Event) -> Vec<Effect> {
        let effects = self.update_event(event);
        // Whatever the event was (a key, a tick that settled a request), no
        // dead lens overlay is left on the stack.
        self.prune_dead_overlays();
        let (c, r) = (self.cols, self.rows);
        let (pw, ph) = self.cell_px;
        for l in &mut self.lenses {
            l.cell_px(pw, ph);
            l.screen_size(c, r);
        }
        self.sync_viewports();
        effects
    }

    /// Tells the lenses how big a full-body overlay's text area is.
    fn sync_viewports(&mut self) {
        let (c, r) = doc_viewport(self.cols, self.rows);
        for l in &mut self.lenses {
            l.viewport(c, r);
        }
    }

    fn update_event(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Resize { cols, rows } => {
                self.cols = cols;
                self.rows = rows;
                if self.mode == Mode::Hints {
                    // Labels follow the panes to their new places.
                    self.hints = self.compute_hints();
                    self.hint_typed.clear();
                    if self.hints.is_empty() {
                        self.mode = Mode::Normal;
                    }
                    self.label_inline();
                }
                Vec::new()
            }
            Event::Tick { elapsed_ms } => {
                self.elapsed_ms = elapsed_ms;
                self.advance_boot();
                for l in &mut self.lenses {
                    l.tick(elapsed_ms);
                }
                Vec::new()
            }
            Event::Paste(text) => {
                self.paste(&text);
                Vec::new()
            }
            Event::BootCheck(check) => {
                match self.boot_checks.iter_mut().find(|c| c.id == check.id) {
                    Some(c) => *c = check,
                    None => self.boot_checks.push(check),
                }
                self.advance_boot();
                Vec::new()
            }
            Event::Clock(text) => {
                self.clock = text;
                Vec::new()
            }
            Event::Gridd(status) => {
                self.gridd = status;
                Vec::new()
            }
            Event::Run(id) => self.run(&id),
            Event::Terminal(t) => {
                self.terminal_screen = t;
                Vec::new()
            }
            Event::Key(key) => self.key(key),
        }
    }

    fn advance_boot(&mut self) {
        if self.screen != Screen::Boot || self.boot_checks.is_empty() {
            return;
        }
        let pending = self
            .boot_checks
            .iter()
            .any(|c| c.state == CheckState::Pending);
        if pending {
            self.boot_done_at = None;
            return;
        }
        let done_at = *self.boot_done_at.get_or_insert(self.elapsed_ms);
        if self.elapsed_ms >= BOOT_MIN_MS && self.elapsed_ms >= done_at {
            self.screen = Screen::Main;
        }
    }

    fn key(&mut self, key: KeyPress) -> Vec<Effect> {
        self.toast = None;
        if self.screen == Screen::Boot {
            // Quit works here too; any other key skips ("any key to skip").
            if self.keymap().feed(&[], key) == KeyMatch::Action("ui.quit".into()) {
                return vec![Effect::Quit];
            }
            self.screen = Screen::Main;
            return Vec::new();
        }
        // A live terminal owns the keyboard. ⌘T closes it and ⌘Q quits;
        // everything else, esc and the leader included, is the shell's.
        if self.terminal_open && self.terminal_screen.as_ref().is_some_and(|t| t.live) {
            return match self.keymap().feed(&[], key) {
                KeyMatch::Action(id) if matches!(id.as_str(), "ui.terminal" | "ui.quit") => {
                    self.run(&id)
                }
                _ => vec![Effect::TerminalKey(key)],
            };
        }
        // Quit works from the palette and the hint labels too.
        if matches!(self.mode, Mode::Palette | Mode::Hints)
            && self.keymap().feed(&[], key) == KeyMatch::Action("ui.quit".into())
        {
            return vec![Effect::Quit];
        }
        match self.mode {
            Mode::Palette => self.palette_key(key),
            Mode::Hints => {
                self.hint_key(key);
                Vec::new()
            }
            Mode::Normal => {
                if self.text_key(key) {
                    return Vec::new();
                }
                self.normal_key(key)
            }
        }
    }

    /// The lens that owns the innermost open overlay, by id.
    fn overlay_owner(&self) -> Option<(String, String)> {
        let o = self.overlays.last()?;
        let owner = o.split('.').next()?.to_string();
        Some((owner, o.clone()))
    }

    /// Offers a key to the lens whose text overlay is open. True when taken.
    fn text_key(&mut self, key: KeyPress) -> bool {
        let Some((owner, overlay)) = self.overlay_owner() else {
            return false;
        };
        let outcome = self
            .lenses
            .iter_mut()
            .find(|l| l.id() == owner && l.wants_text(&overlay))
            .and_then(|l| l.text_key(&overlay, key));
        match outcome {
            Some(o) => {
                self.pending.clear();
                self.apply_lens(&owner, o);
                true
            }
            None => false,
        }
    }

    fn paste(&mut self, text: &str) {
        if self.screen != Screen::Main || self.mode != Mode::Normal {
            return;
        }
        let (owner, overlay) = match self.overlay_owner() {
            Some((o, name)) => (o, Some(name)),
            // No overlay: the lens named like the focused panel gets it.
            None => (self.focus.as_str().to_string(), None),
        };
        let outcome = self
            .lenses
            .iter_mut()
            .find(|l| l.id() == owner)
            .and_then(|l| l.paste(overlay.as_deref(), text));
        if let Some(o) = outcome {
            self.apply_lens(&owner, o);
        }
    }

    fn close_overlays_from(&mut self, keep: usize) {
        while self.overlays.len() > keep {
            let Some(name) = self.overlays.pop() else {
                break;
            };
            let owner = name.split('.').next().unwrap_or_default().to_string();
            if let Some(l) = self.lenses.iter_mut().find(|l| l.id() == owner) {
                l.overlay_closed(&name);
            }
        }
    }

    fn normal_key(&mut self, key: KeyPress) -> Vec<Effect> {
        if !self.pending.is_empty() && key == KeyPress::plain(Key::Esc) {
            self.pending.clear();
            return Vec::new();
        }
        match self.keymap().feed(&self.pending, key) {
            KeyMatch::Action(id) => {
                self.pending.clear();
                self.run(&id)
            }
            KeyMatch::Pending => {
                self.pending.push(key);
                Vec::new()
            }
            KeyMatch::None => {
                if !self.pending.is_empty() {
                    let mut seq = self.pending.clone();
                    seq.push(key);
                    self.pending.clear();
                    self.say(format!("{} is not bound", KeySeq(seq)));
                }
                Vec::new()
            }
        }
    }

    fn palette_key(&mut self, key: KeyPress) -> Vec<Effect> {
        let entries = self.palette(&self.palette_query);
        let n = entries.len();
        let down = |s: usize| if n == 0 { 0 } else { (s + 1) % n };
        let up = |s: usize| if n == 0 { 0 } else { (s + n - 1) % n };
        match (key.key, key.mods) {
            (Key::Esc, _) => self.mode = Mode::Normal,
            (Key::Char('k'), m) if m == Mods::CMD => self.mode = Mode::Normal,
            (Key::Enter, _) => {
                self.mode = Mode::Normal;
                if let Some(e) = entries.get(self.palette_selected) {
                    let id = e.id.clone();
                    return self.run(&id);
                }
            }
            (Key::Down | Key::Tab, _) => self.palette_selected = down(self.palette_selected),
            (Key::Char('n'), m) if m == Mods::CTRL => {
                self.palette_selected = down(self.palette_selected);
            }
            (Key::Up | Key::BackTab, _) => self.palette_selected = up(self.palette_selected),
            (Key::Char('p'), m) if m == Mods::CTRL => {
                self.palette_selected = up(self.palette_selected);
            }
            (Key::Backspace, _) => {
                self.palette_query.pop();
                self.palette_selected = 0;
            }
            (Key::Char(c), m) if !m.cmd && !m.ctrl => {
                self.palette_query.push(c);
                self.palette_selected = 0;
            }
            _ => {}
        }
        Vec::new()
    }

    fn hint_key(&mut self, key: KeyPress) {
        match key.key {
            Key::Esc => {
                self.end_hints();
            }
            Key::Backspace => {
                self.hint_typed.pop();
                self.label_inline();
            }
            Key::Char(c) if key.mods.is_empty() => {
                self.hint_typed.push(c);
                let typed = self.hint_typed.clone();
                if let Some(h) = self.hints.iter().find(|h| h.label == typed).cloned() {
                    self.end_hints();
                    self.follow(&h.target);
                } else if !self.hints.iter().any(|h| h.label.starts_with(&typed)) {
                    self.end_hints();
                    self.say(format!("no hint {typed}"));
                } else {
                    self.label_inline();
                }
            }
            _ => {}
        }
    }

    /// Leaves hint mode and takes down any labels a lens drew.
    fn end_hints(&mut self) {
        self.mode = Mode::Normal;
        self.hint_typed.clear();
        self.hints.clear();
        self.label_inline();
    }

    /// Shows the lens that owns the open overlay the labels of its own
    /// links and what has been typed (or takes them down: no hints).
    fn label_inline(&mut self) {
        let Some((owner, overlay)) = self.overlay_owner() else {
            return;
        };
        let labels: Vec<(String, String)> = self
            .hints
            .iter()
            .filter_map(|h| match &h.target {
                HintTarget::Inline { id, .. } => Some((id.clone(), h.label.clone())),
                _ => None,
            })
            .collect();
        let typed = self.hint_typed.clone();
        if let Some(l) = self.lenses.iter_mut().find(|l| l.id() == owner) {
            l.link_labels(&overlay, &labels, &typed);
        }
    }

    fn follow(&mut self, target: &HintTarget) {
        match target {
            HintTarget::Panel(p) => self.set_focus(*p),
            HintTarget::Link { panel, id } => {
                self.set_focus(*panel);
                self.say(format!("open {id}"));
            }
            HintTarget::Inline { lens, id } => {
                let overlay = self.overlays.last().cloned().unwrap_or_default();
                let outcome = self
                    .lenses
                    .iter_mut()
                    .find(|l| l.id() == lens.as_str())
                    .map(|l| l.follow_link(&overlay, id));
                if let Some(o) = outcome {
                    self.apply_lens(&lens.clone(), o);
                }
            }
        }
    }

    /// Moves focus. Zoom follows focus: when a pane is zoomed, the newly
    /// focused pane is shown zoomed instead (one rule for every way of
    /// moving focus: panel keys, hints, ctrl-w, tab).
    /// Lens overlays belong to the pane that opened them, so moving focus
    /// to another pane closes them.
    fn set_focus(&mut self, p: PanelId) {
        if self.zoomed.is_some() {
            self.zoomed = Some(p);
        }
        if p != self.focus {
            self.close_overlays_from(0);
        }
        self.focus = p;
    }

    fn cycle_focus(&mut self, forward: bool) {
        let order = self.layout.panels();
        if order.is_empty() {
            return;
        }
        let i = order.iter().position(|p| *p == self.focus).unwrap_or(0);
        let n = order.len();
        let next = if forward {
            (i + 1) % n
        } else {
            (i + n - 1) % n
        };
        self.set_focus(order[next]);
    }

    fn move_focus(&mut self, dir: Direction) {
        // Geometry of the unzoomed layout, so ctrl-w works while zoomed too.
        let rects = self.layout_rects();
        if let Some(p) = layout::neighbour(&rects, self.focus, dir) {
            self.set_focus(p);
        }
    }

    /// Drops lens overlays whose lens has nothing to show for them any more
    /// (its dialog is gone but the name was left on the stack): an empty
    /// pop-up must not linger and swallow keys.
    fn prune_dead_overlays(&mut self) {
        let lenses = &self.lenses;
        self.overlays.retain(|o| {
            let owner = o.split('.').next().unwrap_or_default();
            match lenses.iter().find(|l| l.id() == owner) {
                Some(l) => l.overlay_alive(o),
                None => true,
            }
        });
    }

    fn apply_lens(&mut self, lens: &str, outcome: LensOutcome) {
        self.apply_lens_inner(lens, outcome);
        self.prune_dead_overlays();
    }

    fn apply_lens_inner(&mut self, lens: &str, outcome: LensOutcome) {
        match outcome {
            LensOutcome::Message(m) => self.say(m),
            LensOutcome::OpenOverlay(o) => {
                let own = format!("{lens}.");
                if !o.starts_with(&own) || o.len() == own.len() {
                    self.say(format!("lens {lens} may not open overlay {o:?}"));
                } else if self.overlays.contains(&o) {
                    self.say("that dialog is already open");
                } else {
                    self.pending.clear();
                    // A lens's dialog opens over the lens's own pane (`i`
                    // from Logs captures over Tickets), not over whatever
                    // pane happened to have focus.
                    if let Some(p) = self
                        .layout
                        .panels()
                        .into_iter()
                        .find(|p| p.as_str() == lens)
                    {
                        self.set_focus(p);
                    }
                    self.overlays.push(o);
                }
            }
            LensOutcome::CloseOverlay => {
                self.overlays.pop();
            }
            LensOutcome::Sequence(list) => {
                for o in list {
                    self.apply_lens_inner(lens, o);
                }
            }
            LensOutcome::None => {}
        }
    }

    /// Runs an action by id.
    pub fn run(&mut self, id: &ActionId) -> Vec<Effect> {
        let screen = self.screen.id();
        match id.as_str() {
            "ui.palette.open" => {
                self.mode = Mode::Palette;
                self.palette_query.clear();
                self.palette_selected = 0;
                self.help_open = false;
            }
            "ui.hints" => {
                self.hints = self.compute_hints();
                self.hint_typed.clear();
                self.help_open = false;
                if !self.hints.is_empty() {
                    self.mode = Mode::Hints;
                    self.label_inline();
                }
            }
            "ui.terminal" => {
                self.terminal_open = !self.terminal_open;
                return vec![if self.terminal_open {
                    Effect::TerminalOpen
                } else {
                    Effect::TerminalClose
                }];
            }
            "ui.focus.logs" => self.set_focus(PanelId::LOGS),
            "ui.focus.tickets" => self.set_focus(PanelId::TICKETS),
            "ui.focus.system" => self.set_focus(PanelId::SYSTEM),
            "ui.focus.claude" => self.set_focus(PanelId::CLAUDE),
            "ui.focus.left" => self.move_focus(Direction::Left),
            "ui.focus.right" => self.move_focus(Direction::Right),
            "ui.focus.up" => self.move_focus(Direction::Up),
            "ui.focus.down" => self.move_focus(Direction::Down),
            "ui.focus.next" => self.cycle_focus(true),
            "ui.focus.prev" => self.cycle_focus(false),
            // `m` is `z` aimed at Claude · Live.
            "ui.claude.full" => {
                if self.zoomed == Some(PanelId::CLAUDE) {
                    self.zoomed = None;
                } else {
                    // Through set_focus: another pane's open dialogs close.
                    self.set_focus(PanelId::CLAUDE);
                    self.zoomed = Some(PanelId::CLAUDE);
                }
            }
            // `t` is `z` aimed at Tickets (esc comes back).
            "ui.tickets.full" => {
                if self.zoomed == Some(PanelId::TICKETS) {
                    self.zoomed = None;
                } else {
                    self.set_focus(PanelId::TICKETS);
                    self.zoomed = Some(PanelId::TICKETS);
                }
            }
            "ui.zoom" => {
                self.zoomed = match self.zoomed {
                    Some(_) => None,
                    None => Some(self.focus),
                };
            }
            "ui.widgets" => self.say("no widgets are on (none by default)"),
            "ui.gem" => {
                // the page for what is focused: the lens of that panel
                let page = format!("ui-lens/{}", self.focus.as_str());
                let outcome = self
                    .lenses
                    .iter_mut()
                    .find_map(|l| l.show_page(&page).map(|o| (l.id().to_string(), o)));
                match outcome {
                    Some((lens, o)) => self.apply_lens(&lens, o),
                    None => self.say(format!("GEM {page}: no GEM viewer is installed")),
                }
            }
            "ui.help" => self.help_open = !self.help_open,
            "ui.text.bigger" => self.text_size.bigger(screen),
            "ui.text.smaller" => self.text_size.smaller(screen),
            "ui.text.reset" => self.text_size.reset(screen),
            "ui.cancel" => {
                if self.terminal_open {
                    self.terminal_open = false;
                    return vec![Effect::TerminalClose];
                } else if self.help_open {
                    self.help_open = false;
                } else if !self.overlays.is_empty() {
                    self.close_overlays_from(self.overlays.len() - 1);
                } else {
                    self.zoomed = None;
                }
            }
            "ui.quit" => return vec![Effect::Quit],
            _ => {
                let owner = id.owner().to_string();
                let outcome = self
                    .lenses
                    .iter_mut()
                    .find(|l| l.id() == owner)
                    .map(|l| l.run(id));
                match outcome {
                    Some(o) => self.apply_lens(&owner, o),
                    None => self.say(format!("no action {id}")),
                }
            }
        }
        Vec::new()
    }

    /// The panels' region: below the top bar, above the status bar, with an
    /// outer gap of one cell.
    pub fn body_area(&self) -> Rect {
        Rect::new(
            1.min(self.cols),
            2.min(self.rows),
            self.cols.saturating_sub(2),
            self.rows.saturating_sub(4),
        )
    }

    /// The layout's rectangles ignoring zoom.
    fn layout_rects(&self) -> Vec<(PanelId, Rect)> {
        let area = self.body_area();
        if area.width >= WIDE_MIN_COLS - 2 && area.height >= 12 {
            return self.layout.resolve(area);
        }
        // Narrow: stack the panels while each still gets a title and a row
        // (four panels of three rows plus three one-cell gaps).
        if area.height >= 15 {
            return Layout::stacked().resolve(area);
        }
        vec![(self.focus, area)]
    }

    /// The visible panels and their rectangles.
    pub fn panel_rects(&self) -> Vec<(PanelId, Rect)> {
        match self.zoomed {
            Some(z) => vec![(z, self.body_area())],
            None => self.layout_rects(),
        }
    }

    fn compute_hints(&mut self) -> Vec<Hint> {
        // An overlay that reads text (the GEM viewer) labels its own links.
        if let Some((owner, overlay)) = self.overlay_owner()
            && let Some(l) = self.lenses.iter_mut().find(|l| l.id() == owner)
            && l.overlay_fullscreen(&overlay)
        {
            let ids = l.link_targets(&overlay);
            if ids.is_empty() {
                self.say("no links on this screen");
            }
            return hints::labels(ids.len())
                .into_iter()
                .zip(ids)
                .map(|(label, id)| Hint {
                    label,
                    target: HintTarget::Inline {
                        lens: owner.clone(),
                        id,
                    },
                    x: 0,
                    y: 0,
                })
                .collect();
        }
        let targets = self
            .panel_rects()
            .into_iter()
            .filter(|(_, r)| !r.is_empty())
            .map(|(p, r)| {
                let (x, y) = hints::panel_anchor(r);
                (HintTarget::Panel(p), x, y)
            })
            .collect();
        hints::place(targets)
    }

    fn panel_meta(&self, p: PanelId) -> (&'static str, &'static str, &'static str) {
        // (title, Grid name, key action)
        match p {
            PanelId::SYSTEM => ("SYSTEM · ARCADE", "RECOGNIZER", "ui.focus.system"),
            PanelId::CLAUDE => ("CLAUDE · LIVE", "LIGHTCYCLE", "ui.claude.full"),
            PanelId::TICKETS => ("TICKETS", "", "ui.tickets.full"),
            PanelId::LOGS => ("LOGS", "I/O TOWER", "ui.focus.logs"),
            _ => ("", "", ""),
        }
    }

    fn empty_body(&self, p: PanelId) -> Body {
        let gridd_down = !matches!(self.gridd, GriddStatus::Running { .. });
        Body::Empty(
            match p {
                PanelId::SYSTEM if gridd_down => "no data · gridd not connected",
                PanelId::SYSTEM => "no system lens installed",
                PanelId::CLAUDE => "no session · the Claude · Live lens comes later",
                PanelId::TICKETS => "no tickets lens installed",
                PanelId::LOGS => "no log feed yet",
                _ => "",
            }
            .to_string(),
        )
    }

    /// The view-model for the current state.
    pub fn view(&self) -> ViewModel {
        let screen = match self.screen {
            Screen::Boot => ScreenVm::Boot(self.boot_vm()),
            Screen::Main => ScreenVm::Main(self.main_vm()),
        };
        ViewModel {
            cols: self.cols,
            rows: self.rows,
            text_size_pt: self.text_size_pt(),
            screen,
            overlay: self.overlay_vm(),
            hints: if self.mode == Mode::Hints {
                // labels a lens draws itself are not the shell's to place
                self.hints
                    .iter()
                    .filter(|h| !matches!(h.target, HintTarget::Inline { .. }))
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            },
            hint_typed: self.hint_typed.clone(),
            toast: self.toast.clone(),
        }
    }

    fn boot_vm(&self) -> BootVm {
        let total = self.boot_checks.len();
        let done = self
            .boot_checks
            .iter()
            .filter(|c| c.state != CheckState::Pending)
            .count();
        let progress = (done * 100).checked_div(total).unwrap_or(0) as u8;
        BootVm {
            tagline: TAGLINE,
            checks: self.boot_checks.clone(),
            progress,
            footer: "PLOTNODE FIELD ROBOTICS  ·  any key to skip".to_string(),
        }
    }

    fn main_vm(&self) -> MainVm {
        let keymap = self.keymap();
        let panels = self
            .panel_rects()
            .into_iter()
            .map(|(p, rect)| {
                let (title, tag, key_action) = self.panel_meta(p);
                let id = ActionId::from(key_action);
                let mut key = self
                    .registry
                    .get(&id)
                    .and_then(|a| a.keys.iter().find(|k| keymap.get(k) == Some(&id)))
                    .map(|k| format!("[{k}]"))
                    .unwrap_or_default();
                if matches!(p, PanelId::CLAUDE | PanelId::TICKETS) && !key.is_empty() {
                    key.push_str(" full");
                }
                let body = self
                    .lenses
                    .iter()
                    .find_map(|l| l.panel_body(p))
                    .unwrap_or_else(|| self.empty_body(p));
                PanelVm {
                    id: p,
                    title: title.to_string(),
                    tag: tag.to_string(),
                    key,
                    rect,
                    focused: p == self.focus,
                    body,
                }
            })
            .collect();

        let mut left = vec![
            Span::bold("⌜FLYNNOS⌟", Role::Accent),
            Span::new("  INDEX", Role::TextDim),
            Span::new("  • ", Role::Accent),
            Span::new("arcade", Role::Accent),
            Span::new("  gridd ", Role::TextDim),
        ];
        match &self.gridd {
            GriddStatus::Unknown => left.push(Span::new("…", Role::TextDim)),
            GriddStatus::NotConnected => left.push(Span::new("not connected", Role::Warn)),
            GriddStatus::Running { version } => {
                left.push(Span::new("running", Role::Accent));
                left.push(Span::new(format!(" · {version}"), Role::TextDim));
            }
        }
        let mut right = vec![Span::new(OWNER, Role::Text)];
        if !self.clock.is_empty() {
            right.push(Span::new(format!("   {}", self.clock), Role::TextSoft));
        }

        let mut crumb = format!("main › {}", self.panel_meta(self.focus).0.to_lowercase());
        if let Some(o) = self.overlays.last() {
            crumb.push_str(&format!(" › {o}"));
        }
        let status = StatusVm {
            mode: self.mode.label(),
            breadcrumb: crumb,
            hints: self.footer(),
            right: format!("{}pt", self.text_size_pt()),
        };
        MainVm {
            top: TopBarVm { left, right },
            area: self.body_area(),
            panels,
            status,
        }
    }

    fn overlay_vm(&self) -> Option<OverlayVm> {
        if self.screen != Screen::Main {
            return None;
        }
        if self.mode == Mode::Palette {
            let entries = self.palette(&self.palette_query);
            let selected = self.palette_selected.min(entries.len().saturating_sub(1));
            return Some(OverlayVm::Palette {
                query: self.palette_query.clone(),
                entries,
                selected,
            });
        }
        if !self.pending.is_empty() {
            return Some(OverlayVm::WhichKey {
                prefix: KeySeq(self.pending.clone()).to_string(),
                entries: self.keymap().which_key(&self.pending, &self.registry),
            });
        }
        if self.terminal_open {
            return Some(OverlayVm::Terminal {
                message: "starting the session on ARCADE…".to_string(),
                screen: self.terminal_screen.clone(),
            });
        }
        if self.help_open {
            return Some(OverlayVm::Help {
                entries: self.keymap().which_key(&[], &self.registry),
            });
        }
        if let Some(o) = self.overlays.last() {
            let owner = o.split('.').next().unwrap_or_default();
            let body = self
                .lenses
                .iter()
                .find(|l| l.id() == owner)
                .and_then(|l| l.overlay_body(o));
            // The pop-up sits over the pane that opened it, or over the whole
            // body when the lens says it needs the room (a document reader).
            let fullscreen = self
                .lenses
                .iter()
                .find(|l| l.id() == owner)
                .is_some_and(|l| l.overlay_fullscreen(o));
            let anchor = if fullscreen {
                self.body_area()
            } else {
                self.panel_rects()
                    .into_iter()
                    .find(|(p, _)| *p == self.focus)
                    .map(|(_, r)| r)
                    .unwrap_or_else(|| self.body_area())
            };
            return Some(OverlayVm::Lens {
                name: o.clone(),
                body,
                anchor,
            });
        }
        None
    }
}

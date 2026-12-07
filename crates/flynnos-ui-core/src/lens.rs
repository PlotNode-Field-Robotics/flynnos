//! Lenses are UI plugins. A lens registers its screens, actions and keys
//! into the one registry and fills panels with view-model bodies. Leaving a
//! lens out leaves no trace.

use crate::actions::{Action, ActionId, Registry, RegistryError, Scope};
use crate::keys::{Key, KeyPress, KeySeq, Mods};
use crate::layout::PanelId;
use crate::view::Body;

/// A screen a lens offers (for the palette, the Index lens and GEM).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenSpec {
    pub id: String,
    pub title: String,
    pub lens: &'static str,
}

/// What a lens's action asks the core to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LensOutcome {
    /// Show a message (also logged in `:messages`).
    Message(String),
    /// Open one of the lens's overlays (its keys become the innermost scope).
    OpenOverlay(String),
    /// Close the innermost overlay.
    CloseOverlay,
    /// Nothing visible.
    None,
    /// Several outcomes in order (close one overlay, open the next).
    Sequence(Vec<LensOutcome>),
}

/// A UI plugin.
pub trait Lens {
    /// The lens id; every action it registers must start with `id.`.
    fn id(&self) -> &'static str;

    /// Registers screens and actions.
    fn register(&self, r: &mut Registrar<'_>) -> Result<(), RegistryError>;

    /// The body for a panel this lens fills, if any.
    fn panel_body(&self, _panel: PanelId) -> Option<Body> {
        None
    }

    /// Runs one of this lens's actions.
    fn run(&mut self, _action: &ActionId) -> LensOutcome {
        LensOutcome::None
    }

    /// Whether the open overlay (the innermost one, owned by this lens) is
    /// taking typed text. While it is, plain keys go to [`Lens::text_key`]
    /// first; keys it does not take (enter, esc, ctrl and ⌘ keys) still go
    /// through the registry, so every command key stays an action.
    fn wants_text(&self, _overlay: &str) -> bool {
        false
    }

    /// A key typed into a text overlay. `None` means "not taken": the core
    /// then looks it up in the keymap as usual.
    fn text_key(&mut self, _overlay: &str, _key: KeyPress) -> Option<LensOutcome> {
        None
    }

    /// Pasted text: into the lens's open text overlay, or (with no overlay
    /// open) while the lens's panel has focus. `None` means not taken.
    fn paste(&mut self, _overlay: Option<&str>, _text: &str) -> Option<LensOutcome> {
        None
    }

    /// What one of this lens's overlays shows.
    fn overlay_body(&self, _overlay: &str) -> Option<Body> {
        None
    }

    /// False when one of this lens's overlays is still on the core's stack
    /// but the lens has nothing behind it any more; the core drops it
    /// rather than draw an empty pop-up that swallows keys.
    fn overlay_alive(&self, _overlay: &str) -> bool {
        true
    }

    /// The core closed one of this lens's overlays (esc, or focus moved).
    fn overlay_closed(&mut self, _overlay: &str) {}

    /// Time passes (milliseconds since the shell started); a lens may poll.
    fn tick(&mut self, _elapsed_ms: u64) {}

    /// The cells a full-body overlay's text area has ([`crate::doc_viewport`]),
    /// told after every event so the lens can lay its text out.
    fn viewport(&mut self, _cols: u16, _rows: u16) {}

    /// True when this overlay covers the whole body, not just the pane that
    /// opened it.
    fn overlay_fullscreen(&self, _overlay: &str) -> bool {
        false
    }

    /// `K`: show the GEM page `kind/slug` the core suggests for what is
    /// focused. `None`: this lens does not show pages.
    fn show_page(&mut self, _page: &str) -> Option<LensOutcome> {
        None
    }

    /// `f` inside this overlay: the ids of the links on screen, in reading
    /// order. Empty: nothing to label.
    fn link_targets(&mut self, _overlay: &str) -> Vec<String> {
        Vec::new()
    }

    /// The labels the core gave those links (all of them, empty to clear)
    /// and what has been typed so far; the lens draws them in its text.
    fn link_labels(&mut self, _overlay: &str, _labels: &[(String, String)], _typed: &str) {}

    /// A link label was completed: follow the link.
    fn follow_link(&mut self, _overlay: &str, _id: &str) -> LensOutcome {
        LensOutcome::None
    }

    /// The screen's size in cells, told after every event (the viewer lays
    /// its window out from it, [`crate::view::terminal_grid`]).
    fn screen_size(&mut self, _cols: u16, _rows: u16) {}

    /// The shell's cell size in device pixels, when it can draw images
    /// (PORTAL's GPU window); (0, 0) when it cannot. Told before
    /// [`Lens::screen_size`] after every event.
    fn cell_px(&mut self, _w: u16, _h: u16) {}
}

/// Keys no lens may ever bind, in any scope: the leader (`space` and every
/// sequence under it), `?` (keys), `⌘K` and `:` (palette), `⌘Q` (quit) and
/// `f` (hints). They must work the same everywhere.
pub fn protected_key(seq: &KeySeq) -> bool {
    let Some(first) = seq.keys().first() else {
        return false;
    };
    let single = seq.keys().len() == 1;
    *first == KeyPress::ch(' ')
        || (single
            && [
                KeyPress::ch('?'),
                KeyPress::ch(':'),
                KeyPress::ch('f'),
                KeyPress::with(Key::Char('k'), Mods::CMD),
                KeyPress::with(Key::Char('q'), Mods::CMD),
            ]
            .contains(first))
}

/// Handed to [`Lens::register`]: it keeps the lens inside its namespace.
pub struct Registrar<'a> {
    lens: &'static str,
    registry: &'a mut Registry,
    screens: &'a mut Vec<ScreenSpec>,
}

impl<'a> Registrar<'a> {
    pub(crate) fn new(
        lens: &'static str,
        registry: &'a mut Registry,
        screens: &'a mut Vec<ScreenSpec>,
    ) -> Self {
        Registrar {
            lens,
            registry,
            screens,
        }
    }

    /// Registers an action. Its id must be `<lens>.<name>`; its scope must
    /// be global or one the lens owns (a `<lens>.*` screen or overlay, or
    /// the panel named like the lens); and it may not use a protected key
    /// (see [`protected_key`]). `esc` may be overridden only inside the
    /// lens's own overlays.
    pub fn action(&mut self, action: Action) -> Result<(), RegistryError> {
        let lens = self.lens;
        if action.id.owner() != lens || !action.id.as_str().contains('.') {
            return Err(RegistryError::WrongNamespace {
                lens: lens.to_string(),
                id: action.id,
            });
        }
        let own = format!("{lens}.");
        let owned = match &action.scope {
            Scope::Global => true,
            Scope::Screen(s) | Scope::Overlay(s) => s.starts_with(&own) && s.len() > own.len(),
            Scope::Panel(p) => p == lens,
        };
        if !owned {
            return Err(RegistryError::ScopeNotOwned {
                lens: lens.to_string(),
                scope: action.scope,
            });
        }
        for seq in &action.keys {
            if protected_key(seq) {
                return Err(RegistryError::ProtectedKey(seq.clone()));
            }
        }
        let esc = KeySeq(vec![KeyPress::plain(Key::Esc)]);
        if action.overrides.contains(&esc) && !matches!(action.scope, Scope::Overlay(_)) {
            return Err(RegistryError::ProtectedKey(esc));
        }
        self.registry.register(action)
    }

    /// Registers a screen.
    pub fn screen(&mut self, id: &str, title: &str) {
        self.screens.push(ScreenSpec {
            id: format!("{}.{id}", self.lens),
            title: title.to_string(),
            lens: self.lens,
        });
    }
}

/// A stub lens that proves the plumbing: one screen, one action, one panel
/// body. Not installed by the shells.
#[derive(Debug, Default)]
pub struct StubLens {
    pub pings: u32,
}

impl Lens for StubLens {
    fn id(&self) -> &'static str {
        "stub"
    }

    fn register(&self, r: &mut Registrar<'_>) -> Result<(), RegistryError> {
        r.screen("hello", "Stub screen");
        r.action(
            Action::new("stub.ping", "Ping the stub lens")
                .key("g p")
                .gem("stub/1/ping"),
        )
    }

    fn panel_body(&self, panel: PanelId) -> Option<Body> {
        (panel == PanelId::TICKETS)
            .then(|| Body::Empty(format!("stub lens · {} pings", self.pings)))
    }

    fn run(&mut self, action: &ActionId) -> LensOutcome {
        if action.as_str() == "stub.ping" {
            self.pings += 1;
            LensOutcome::Message("stub: pong".to_string())
        } else {
            LensOutcome::None
        }
    }
}

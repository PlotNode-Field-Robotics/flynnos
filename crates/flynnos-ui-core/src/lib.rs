//! FlynnOS UI core: the part of the UI that describes, never draws.
//!
//! - **Pattern:** Elm / Crux. [`Event`] → [`Model::update`] → [`Model::view`]
//!   gives a [`ViewModel`]. Time, the grid size and service status arrive as
//!   events; the effects out are [`Effect::Quit`] and the pop-up terminal's open, close and keys. No I/O, std only.
//! - **One actions registry** ([`Registry`]): each action is defined once with
//!   an id, a title, default keys and a GEM page. The keymap, which-key, the
//!   ⌘K / `:` palette, the status-bar key hints and the help overlay are all
//!   derived from it.
//! - **Focus and layout:** a panels/layout tree resolved into cell rectangles
//!   ([`Layout`]); focus moves by geometry; `f` link hints are computed here
//!   so every shell shows the same labels.
//! - **Theme roles and text size:** shells read [`Role`]s, never raw colours;
//!   [`Theme::field_kit`] is the default. Text size steps are global and
//!   remembered per screen.
//! - **Lenses** ([`Lens`]) register their screens, actions and keys; leaving a
//!   lens out leaves no trace.

#![forbid(unsafe_code)]

pub mod actions;
pub mod app;
pub mod codex;
pub mod gem;
pub mod hints;
pub mod keys;
pub mod layout;
pub mod lens;
pub mod roadmap;
pub mod text_size;
pub mod theme;
pub mod tickets;
pub mod view;
pub mod viewer;

pub use actions::{
    Action, ActionId, FooterHint, KeyMatch, Keymap, PaletteEntry, Registry, RegistryError, Scope,
};
pub use app::{Effect, Event, GriddStatus, Mode, Model, OWNER, TAGLINE};
pub use hints::{Hint, HintTarget};
pub use keys::{Key, KeyPress, KeySeq, Mods};
pub use layout::{Direction, Layout, PanelId, Rect};
pub use lens::{Lens, LensOutcome, Registrar, StubLens};
pub use theme::{Rgb, Role, Theme};
pub use view::{
    Body, BootCheck, BootVm, CellPicture, CheckState, DocRow, DocVm, MainVm, OverlayVm, PanelVm,
    ScreenVm, Span, TerminalVm, ViewModel, ViewerVm, doc_viewport, terminal_grid, terminal_rect,
};

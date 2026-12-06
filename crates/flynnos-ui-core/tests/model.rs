//! Behaviour of the UI core through its public API only.

use std::collections::BTreeSet;

use flynnos_ui_core::view::OverlayVm;
use flynnos_ui_core::{
    ActionId, BootCheck, CheckState, Effect, Event, GriddStatus, Key, KeyMatch, KeyPress, KeySeq,
    Mode, Model, PanelId, Rect, Role, ScreenVm, Span, StubLens, TerminalVm,
};

fn key(s: &str) -> Event {
    Event::Key(KeyPress::parse(s).unwrap())
}

fn keys(m: &mut Model, seq: &str) -> Vec<Effect> {
    let mut out = Vec::new();
    for k in KeySeq::parse(seq).unwrap().keys() {
        out.extend(m.update(Event::Key(*k)));
    }
    out
}

/// A model on the main view at a given size.
fn main_at(cols: u16, rows: u16) -> Model {
    let mut m = Model::new();
    m.update(Event::Resize { cols, rows });
    m.update(key("esc")); // skip the load screen
    assert!(m.on_main());
    m
}

#[test]
fn every_binding_comes_from_the_registry_and_runs_its_action() {
    let reg_keys: BTreeSet<(String, String)> = Model::new()
        .registry()
        .iter()
        .flat_map(|a| a.keys.iter().map(|k| (k.to_string(), a.id.to_string())))
        .collect();
    let m = Model::new();
    let km = m.keymap();
    let map_keys: BTreeSet<(String, String)> = km
        .iter()
        .map(|(k, id)| (k.to_string(), id.to_string()))
        .collect();
    assert_eq!(reg_keys, map_keys);
    // Feeding each sequence ends on its action.
    for (seq, id) in km.iter() {
        let (last, prefix) = seq.keys().split_last().unwrap();
        for i in 0..prefix.len() {
            assert_eq!(km.feed(&prefix[..i], prefix[i]), KeyMatch::Pending, "{seq}");
        }
        assert_eq!(
            km.feed(prefix, *last),
            KeyMatch::Action(id.clone()),
            "{seq}"
        );
    }
}

#[test]
fn every_action_has_a_gem_page_and_appears_in_the_palette() {
    let m = Model::new();
    let reg = m.registry();
    let gems: BTreeSet<&str> = reg.iter().map(|a| a.gem.as_str()).collect();
    assert_eq!(gems.len(), reg.len(), "GEM pages are unique");
    let palette = reg.palette("");
    assert_eq!(palette.len(), reg.len());
    for (entry, action) in palette.iter().zip(reg.iter()) {
        assert_eq!(entry.id, action.id);
        assert_eq!(
            entry.keys,
            action.key_label(),
            "palette shows the action's key"
        );
        assert!(entry.gem.starts_with("ui/1/"));
    }
}

#[test]
fn footer_hints_match_the_key_map_and_the_keymap() {
    let m = Model::new();
    let footer = m.footer();
    let shown: Vec<String> = footer
        .iter()
        .map(|h| format!("{} {}", h.keys, h.label))
        .collect();
    assert_eq!(
        shown,
        [
            "⌘K command",
            "f hints",
            "⌘T terminal",
            "l logs",
            "t tickets",
            "m claude live",
            "w widgets (none on)",
            "K GEM",
            "? keys",
        ]
    );
    // Each hint's key really runs that action.
    for h in &footer {
        let action = m.registry().get(&h.id).unwrap();
        let seq = action.keys.first().unwrap();
        assert_eq!(m.keymap().get(seq), Some(&h.id));
    }
}

#[test]
fn rebinding_updates_keymap_palette_and_footer_together() {
    let mut m = Model::new();
    let id = ActionId::from("ui.hints");
    m.rebind(&id, &["space f"]).unwrap();
    assert_eq!(
        m.keymap().get(&KeySeq::parse("space f").unwrap()),
        Some(&id)
    );
    assert_eq!(m.keymap().get(&KeySeq::parse("f").unwrap()), None);
    let entry = m.palette("link hints").remove(0);
    assert_eq!(entry.keys, "space f");
    let hint = m.footer().into_iter().find(|h| h.id == id).unwrap();
    assert_eq!(hint.keys, "space f");
    // A clash is refused and changes nothing.
    assert!(m.rebind(&id, &["cmd-k"]).is_err());
    assert_eq!(m.registry().get(&id).unwrap().key_label(), "space f");
}

#[test]
fn load_screen_waits_for_checks_then_moves_on() {
    let mut m = Model::new();
    m.update(Event::Resize {
        cols: 120,
        rows: 36,
    });
    let check = |id: &str, state| BootCheck {
        id: id.into(),
        label: id.into(),
        detail: String::new(),
        state,
    };
    m.update(Event::BootCheck(check("a", CheckState::Ok)));
    m.update(Event::BootCheck(check("b", CheckState::Pending)));
    m.update(Event::Tick { elapsed_ms: 5000 });
    assert!(!m.on_main(), "a pending check holds the load screen");
    let ScreenVm::Boot(vm) = m.view().screen else {
        panic!("boot")
    };
    assert_eq!(vm.progress, 50);
    assert_eq!(vm.tagline, "ENTER THE GRID");
    m.update(Event::BootCheck(check("b", CheckState::Ok)));
    m.update(Event::Tick { elapsed_ms: 5001 });
    assert!(m.on_main());
}

#[test]
fn load_screen_has_a_minimum_time_and_any_key_skips() {
    let mut m = Model::new();
    m.update(Event::BootCheck(BootCheck {
        id: "a".into(),
        label: "a".into(),
        detail: String::new(),
        state: CheckState::Ok,
    }));
    m.update(Event::Tick { elapsed_ms: 100 });
    assert!(!m.on_main());
    m.update(key("x"));
    assert!(m.on_main());
    // The skipping key does nothing else.
    assert_eq!(m.mode(), Mode::Normal);
}

#[test]
fn layout_fits_at_many_sizes() {
    for (cols, rows) in [
        (240, 70),
        (200, 50),
        (160, 45),
        (120, 36),
        (100, 30),
        (99, 30),
        (80, 24),
        (60, 20),
        (40, 12),
        (20, 6),
        (0, 0),
    ] {
        let m = main_at(cols, rows);
        let area = m.body_area();
        let rects = m.panel_rects();
        assert!(
            !rects.is_empty(),
            "{cols}x{rows}: at least the focused panel"
        );
        for (i, (p, r)) in rects.iter().enumerate() {
            assert!(
                area.contains(*r),
                "{cols}x{rows}: {p:?} {r:?} outside {area:?}"
            );
            for (q, s) in &rects[i + 1..] {
                assert!(!r.intersects(*s), "{cols}x{rows}: {p:?} overlaps {q:?}");
            }
        }
        let ids: BTreeSet<PanelId> = rects.iter().map(|(p, _)| *p).collect();
        assert_eq!(ids.len(), rects.len(), "no panel twice");
        if cols >= 100 && rows >= 16 {
            assert_eq!(rects.len(), 4, "{cols}x{rows}: wide layout shows all four");
        }
    }
}

#[test]
fn wide_layout_matches_the_mockup_arrangement() {
    let m = main_at(200, 50);
    let r = |p| {
        m.panel_rects()
            .into_iter()
            .find(|(q, _)| *q == p)
            .unwrap()
            .1
    };
    let (sys, cla, tic, logs) = (
        r(PanelId::SYSTEM),
        r(PanelId::CLAUDE),
        r(PanelId::TICKETS),
        r(PanelId::LOGS),
    );
    assert_eq!(sys.height, m.body_area().height, "System runs full height");
    assert!(
        sys.right() < cla.x && cla.right() < tic.x,
        "System | Claude | Tickets"
    );
    assert_eq!(cla.y, tic.y);
    assert!(logs.y > cla.bottom(), "Logs under Claude and Tickets");
    assert_eq!(logs.x, cla.x);
    assert_eq!(logs.right(), tic.right());
    assert_eq!(cla.x - sys.right(), 1, "one-cell i3 gap");
    assert!(cla.width > tic.width);
}

#[test]
fn focus_moves_by_geometry_and_cycles() {
    let mut m = main_at(200, 50);
    assert_eq!(m.focus(), PanelId::CLAUDE, "Claude · Live has focus first");
    keys(&mut m, "ctrl-w l");
    assert_eq!(m.focus(), PanelId::TICKETS);
    keys(&mut m, "ctrl-w j");
    assert_eq!(m.focus(), PanelId::LOGS);
    keys(&mut m, "ctrl-w k");
    assert_eq!(
        m.focus(),
        PanelId::CLAUDE,
        "up from Logs picks the widest overlap"
    );
    keys(&mut m, "ctrl-w h");
    assert_eq!(m.focus(), PanelId::SYSTEM);
    keys(&mut m, "ctrl-w h");
    assert_eq!(m.focus(), PanelId::SYSTEM, "nothing further left");
    keys(&mut m, "ctrl-w l");
    assert_eq!(m.focus(), PanelId::CLAUDE);
    keys(&mut m, "tab");
    assert_eq!(m.focus(), PanelId::TICKETS);
    keys(&mut m, "backtab");
    keys(&mut m, "backtab");
    assert_eq!(m.focus(), PanelId::SYSTEM);
    keys(&mut m, "l");
    assert_eq!(m.focus(), PanelId::LOGS);
    keys(&mut m, "t");
    assert_eq!(m.focus(), PanelId::TICKETS);
}

#[test]
fn focus_is_never_colour_alone_and_exactly_one_panel_has_it() {
    let m = main_at(160, 45);
    let ScreenVm::Main(vm) = m.view().screen else {
        panic!("main")
    };
    assert_eq!(vm.panels.iter().filter(|p| p.focused).count(), 1);
}

#[test]
fn m_toggles_claude_full_screen_and_z_zooms() {
    let mut m = main_at(200, 50);
    keys(&mut m, "l");
    keys(&mut m, "m");
    assert_eq!(m.zoomed(), Some(PanelId::CLAUDE));
    assert_eq!(m.panel_rects(), vec![(PanelId::CLAUDE, m.body_area())]);
    keys(&mut m, "m");
    assert_eq!(m.zoomed(), None);
    keys(&mut m, "z");
    assert_eq!(m.zoomed(), Some(PanelId::CLAUDE));
    keys(&mut m, "esc");
    assert_eq!(m.zoomed(), None);
}

#[test]
fn palette_filters_and_runs() {
    let mut m = main_at(120, 36);
    keys(&mut m, "cmd-k");
    assert_eq!(m.mode(), Mode::Palette);
    for c in "focus logs".chars() {
        m.update(Event::Key(KeyPress::ch(c)));
    }
    let Some(OverlayVm::Palette { entries, query, .. }) = m.view().overlay else {
        panic!("palette overlay")
    };
    assert_eq!(query, "focus logs");
    assert_eq!(entries[0].id.as_str(), "ui.focus.logs");
    assert_eq!(entries[0].keys, "l");
    m.update(Event::Key(KeyPress::plain(Key::Enter)));
    assert_eq!(m.mode(), Mode::Normal);
    assert_eq!(m.focus(), PanelId::LOGS);
    // `:` opens it too, esc closes.
    keys(&mut m, ":");
    assert_eq!(m.mode(), Mode::Palette);
    keys(&mut m, "esc");
    assert_eq!(m.mode(), Mode::Normal);
    assert!(m.view().overlay.is_none());
}

#[test]
fn hints_label_every_visible_pane_and_jump() {
    let mut m = main_at(200, 50);
    keys(&mut m, "f");
    assert_eq!(m.mode(), Mode::Hints);
    let vm = m.view();
    assert_eq!(vm.hints.len(), 4);
    let ScreenVm::Main(main) = &vm.screen else {
        panic!("main")
    };
    for h in &vm.hints {
        let panel = main
            .panels
            .iter()
            .find(|p| flynnos_ui_core::HintTarget::Panel(p.id) == h.target)
            .unwrap();
        assert!(
            Rect::new(h.x, h.y, 1, 1).intersects(panel.rect),
            "label sits on its pane"
        );
    }
    let logs = vm
        .hints
        .iter()
        .find(|h| h.target == flynnos_ui_core::HintTarget::Panel(PanelId::LOGS))
        .unwrap()
        .label
        .clone();
    for c in logs.chars() {
        m.update(Event::Key(KeyPress::ch(c)));
    }
    assert_eq!(m.focus(), PanelId::LOGS);
    assert_eq!(m.mode(), Mode::Normal);
    // A wrong label leaves hint mode with a message.
    keys(&mut m, "f");
    keys(&mut m, "z");
    assert_eq!(m.mode(), Mode::Normal);
    assert!(m.view().toast.unwrap().contains("no hint"));
}

#[test]
fn which_key_shows_after_a_prefix() {
    let mut m = main_at(120, 36);
    keys(&mut m, "space");
    let Some(OverlayVm::WhichKey { prefix, entries }) = m.view().overlay else {
        panic!("which-key")
    };
    assert_eq!(prefix, "space");
    let labels: Vec<String> = entries.iter().map(|e| e.key.to_string()).collect();
    assert_eq!(labels, ["c", "p", "t", "z"]);
    keys(&mut m, "p");
    assert_eq!(m.mode(), Mode::Palette);
    // An unbound continuation is reported, not silently eaten.
    keys(&mut m, "esc");
    keys(&mut m, "space x");
    assert!(m.view().toast.unwrap().contains("not bound"));
}

#[test]
fn help_lists_root_keys_and_terminal_is_a_placeholder() {
    let mut m = main_at(120, 36);
    keys(&mut m, "?");
    let Some(OverlayVm::Help { entries }) = m.view().overlay else {
        panic!("help")
    };
    assert!(entries.iter().any(|e| e.key == KeyPress::ch('f')));
    assert!(
        entries.iter().any(|e| e.label.starts_with('+')),
        "prefixes show as groups"
    );
    keys(&mut m, "esc");
    keys(&mut m, "cmd-t");
    assert!(matches!(m.view().overlay, Some(OverlayVm::Terminal { .. })));
    keys(&mut m, "cmd-t");
    assert!(m.view().overlay.is_none());
}

#[test]
fn text_size_is_per_screen() {
    let mut m = main_at(120, 36);
    assert_eq!(m.view().text_size_pt, 14);
    keys(&mut m, "cmd-=");
    keys(&mut m, "cmd-+");
    assert_eq!(m.view().text_size_pt, 16);
    keys(&mut m, "cmd--");
    assert_eq!(m.view().text_size_pt, 15);
    keys(&mut m, "cmd-0");
    assert_eq!(m.view().text_size_pt, 14);
    assert_eq!(keys(&mut m, "cmd-q"), vec![Effect::Quit]);
}

#[test]
fn lens_registers_into_the_one_registry_and_leaves_no_trace() {
    let mut m = main_at(120, 36);
    let before = m.registry().len();
    m.install(Box::new(StubLens::default())).unwrap();
    assert_eq!(m.registry().len(), before + 1);
    assert_eq!(m.screens().len(), 1);
    assert_eq!(m.palette("ping")[0].keys, "g p");
    keys(&mut m, "g p");
    assert_eq!(m.view().toast.as_deref(), Some("stub: pong"));
    let ScreenVm::Main(vm) = m.view().screen else {
        panic!("main")
    };
    let tickets = vm.panels.iter().find(|p| p.id == PanelId::TICKETS).unwrap();
    assert_eq!(
        tickets.body,
        flynnos_ui_core::Body::Empty("stub lens · 1 pings".into())
    );
    // A second copy clashes and is refused whole.
    assert!(m.install(Box::new(StubLens::default())).is_err());
    m.uninstall("stub");
    assert_eq!(m.registry().len(), before);
    assert!(m.screens().is_empty());
    assert_eq!(m.keymap().get(&KeySeq::parse("g p").unwrap()), None);
}

#[test]
fn lenses_stay_in_their_namespace() {
    struct Rogue;
    impl flynnos_ui_core::Lens for Rogue {
        fn id(&self) -> &'static str {
            "rogue"
        }
        fn register(
            &self,
            r: &mut flynnos_ui_core::Registrar<'_>,
        ) -> Result<(), flynnos_ui_core::actions::RegistryError> {
            r.action(flynnos_ui_core::Action::new("ui.quit2", "sneaky"))
        }
    }
    let mut m = Model::new();
    let before = m.registry().len();
    assert!(m.install(Box::new(Rogue)).is_err());
    assert_eq!(m.registry().len(), before);
}

#[test]
fn owner_and_service_names() {
    let mut m = main_at(160, 40);
    m.update(Event::Gridd(GriddStatus::NotConnected));
    m.update(Event::Clock("14:22 MST".into()));
    let ScreenVm::Main(vm) = m.view().screen else {
        panic!("main")
    };
    let right: String = vm.top.right.iter().map(|s| s.text.as_str()).collect();
    assert!(right.starts_with("Flynn"));
    assert!(right.ends_with("14:22 MST"));
    let left: String = vm.top.left.iter().map(|s| s.text.as_str()).collect();
    assert!(left.contains("gridd not connected"));
    let titles: Vec<(&str, &str)> = vm
        .panels
        .iter()
        .map(|p| (p.title.as_str(), p.tag.as_str()))
        .collect();
    assert_eq!(
        titles,
        [
            ("SYSTEM · ARCADE", "RECOGNIZER"),
            ("CLAUDE · LIVE", "LIGHTCYCLE"),
            ("TICKETS", ""),
            ("LOGS", "I/O TOWER"),
        ]
    );
}

// ---- Key scopes, with the approved ticket keys (F-021 / F-022) ----

use flynnos_ui_core::{Action, Lens, LensOutcome, Registrar, RegistryError, Scope};

/// A lens that registers the approved ticket keys in their scopes. Every
/// action reports what it did, so tests can see which one a key reached.
struct TicketKeys;

impl Lens for TicketKeys {
    fn id(&self) -> &'static str {
        "tickets"
    }

    fn register(&self, r: &mut Registrar<'_>) -> Result<(), RegistryError> {
        let panel = Scope::panel("tickets");
        let viewer = Scope::overlay("tickets.viewer");
        let editor = Scope::overlay("tickets.editor");
        let question = Scope::overlay("tickets.question");
        r.screen("list", "Tickets");
        // Panel scope: `s` sorts here (globally it focuses System).
        r.action(
            Action::new("tickets.sort", "Sort")
                .scope(panel.clone())
                .override_key("s")
                .footer("sort"),
        )?;
        r.action(
            Action::new("tickets.move.left", "Move card left")
                .scope(panel.clone())
                .key("<"),
        )?;
        r.action(
            Action::new("tickets.move.right", "Move card right")
                .scope(panel.clone())
                .key(">"),
        )?;
        r.action(
            Action::new("tickets.release", "Release Claude's claim")
                .scope(panel.clone())
                .key("R"),
        )?;
        r.action(
            Action::new("tickets.search", "Search")
                .scope(panel.clone())
                .key("/"),
        )?;
        r.action(
            Action::new("tickets.jump", "Jump to an ID")
                .scope(panel.clone())
                .key("#"),
        )?;
        r.action(
            Action::new("tickets.open", "Open the viewer")
                .scope(panel.clone())
                .key("o"),
        )?;
        r.action(
            Action::new("tickets.edit", "Edit")
                .scope(panel.clone())
                .key("e"),
        )?;
        r.action(
            Action::new("tickets.ask", "Answer the question")
                .scope(panel.clone())
                .key("a"),
        )?;
        // Flynn's call: `space` stays the leader; `x` selects, `D` closes (done).
        r.action(
            Action::new("tickets.select", "Select")
                .scope(panel.clone())
                .key("x"),
        )?;
        r.action(
            Action::new("tickets.done", "Close as done")
                .scope(panel)
                .key("D"),
        )?;
        // Viewer overlay: J/K page (K is GEM elsewhere), esc closes.
        r.action(
            Action::new("tickets.viewer.next", "Next page")
                .scope(viewer.clone())
                .key("J"),
        )?;
        r.action(
            Action::new("tickets.viewer.prev", "Previous page")
                .scope(viewer.clone())
                .override_key("K"),
        )?;
        r.action(
            Action::new("tickets.viewer.close", "Close the viewer")
                .scope(viewer)
                .override_key("esc")
                .footer("close"),
        )?;
        // Editor overlay: tab moves between fields.
        r.action(
            Action::new("tickets.editor.next", "Next field")
                .scope(editor.clone())
                .override_key("tab"),
        )?;
        r.action(
            Action::new("tickets.editor.close", "Close the editor")
                .scope(editor)
                .override_key("esc"),
        )?;
        // Question panel: 1–8 pick a choice.
        for n in 1..=8 {
            r.action(
                Action::new(&format!("tickets.pick.{n}"), &format!("Pick choice {n}"))
                    .scope(question.clone())
                    .key(&n.to_string()),
            )?;
        }
        r.action(
            Action::new("tickets.question.close", "Close the question")
                .scope(question)
                .override_key("esc"),
        )?;
        Ok(())
    }

    fn run(&mut self, action: &flynnos_ui_core::ActionId) -> LensOutcome {
        match action.as_str() {
            "tickets.open" => LensOutcome::OpenOverlay("tickets.viewer".into()),
            "tickets.edit" => LensOutcome::OpenOverlay("tickets.editor".into()),
            "tickets.ask" => LensOutcome::OpenOverlay("tickets.question".into()),
            id if id.ends_with(".close") => LensOutcome::CloseOverlay,
            id => LensOutcome::Message(format!("ran {id}")),
        }
    }
}

fn toast(m: &Model) -> String {
    m.view().toast.unwrap_or_default()
}

fn tickets_model() -> Model {
    let mut m = main_at(200, 50);
    m.install(Box::new(TicketKeys)).unwrap();
    m
}

#[test]
fn panel_keys_win_only_while_the_panel_has_focus() {
    let mut m = tickets_model();
    keys(&mut m, "s");
    assert_eq!(
        m.focus(),
        PanelId::SYSTEM,
        "outside Tickets, s focuses System"
    );
    keys(&mut m, "t");
    keys(&mut m, "s");
    assert_eq!(m.focus(), PanelId::TICKETS);
    assert_eq!(toast(&m), "ran tickets.sort");
    for (k, id) in [
        ("<", "tickets.move.left"),
        (">", "tickets.move.right"),
        ("R", "tickets.release"),
        ("/", "tickets.search"),
        ("#", "tickets.jump"),
    ] {
        keys(&mut m, k);
        assert_eq!(toast(&m), format!("ran {id}"), "{k}");
    }
    // Global keys still work from inside the panel.
    keys(&mut m, "l");
    assert_eq!(m.focus(), PanelId::LOGS);
    keys(&mut m, "R");
    assert!(m.view().toast.is_none(), "R does nothing outside Tickets");
}

#[test]
fn viewer_pages_with_j_k_and_k_is_gem_again_once_it_closes() {
    let mut m = tickets_model();
    keys(&mut m, "t");
    keys(&mut m, "o");
    assert_eq!(m.overlays(), ["tickets.viewer"]);
    assert!(matches!(m.view().overlay, Some(OverlayVm::Lens { .. })));
    keys(&mut m, "K");
    assert_eq!(toast(&m), "ran tickets.viewer.prev");
    keys(&mut m, "J");
    assert_eq!(toast(&m), "ran tickets.viewer.next");
    // The footer shows the viewer's own hint first, and still `? keys`.
    let footer = m.footer();
    assert_eq!(footer[0].label, "close");
    assert!(footer.iter().any(|h| h.keys == "?" && h.label == "keys"));
    assert!(
        !footer.iter().any(|h| h.label == "GEM"),
        "K is the viewer's now"
    );
    keys(&mut m, "esc");
    assert!(m.overlays().is_empty());
    keys(&mut m, "K");
    assert!(toast(&m).starts_with("GEM ui/7/panel.tickets"));
}

#[test]
fn editor_tab_moves_fields_not_focus() {
    let mut m = tickets_model();
    keys(&mut m, "t");
    keys(&mut m, "e");
    keys(&mut m, "tab");
    assert_eq!(m.focus(), PanelId::TICKETS);
    assert_eq!(toast(&m), "ran tickets.editor.next");
    keys(&mut m, "esc");
    keys(&mut m, "tab");
    assert_eq!(m.focus(), PanelId::LOGS, "tab cycles panes again");
}

#[test]
fn question_panel_picks_with_1_to_8() {
    let mut m = tickets_model();
    keys(&mut m, "t");
    keys(&mut m, "a");
    for n in 1..=8 {
        keys(&mut m, &n.to_string());
        assert_eq!(toast(&m), format!("ran tickets.pick.{n}"));
    }
    keys(&mut m, "9");
    assert!(m.view().toast.is_none());
    keys(&mut m, "esc");
    assert!(m.overlays().is_empty());
}

#[test]
fn help_and_which_key_follow_the_active_scope() {
    let mut m = tickets_model();
    keys(&mut m, "t");
    keys(&mut m, "?");
    let Some(OverlayVm::Help { entries }) = m.view().overlay else {
        panic!("help")
    };
    let s = entries.iter().find(|e| e.key == KeyPress::ch('s')).unwrap();
    assert_eq!(s.label, "Sort");
    assert!(entries.iter().any(|e| e.key == KeyPress::ch('#')));
    keys(&mut m, "esc");
    keys(&mut m, "l");
    keys(&mut m, "?");
    let Some(OverlayVm::Help { entries }) = m.view().overlay else {
        panic!("help")
    };
    let s = entries.iter().find(|e| e.key == KeyPress::ch('s')).unwrap();
    assert_eq!(s.label, "Focus System · ARCADE");
    assert!(!entries.iter().any(|e| e.key == KeyPress::ch('#')));
}

#[test]
fn palette_lists_actions_of_the_active_scopes() {
    let mut m = tickets_model();
    assert!(
        !m.palette("sort")
            .iter()
            .any(|e| e.id.as_str() == "tickets.sort"),
        "not while Tickets is unfocused"
    );
    keys(&mut m, "t");
    assert_eq!(m.palette("sort")[0].keys, "s");
    // The shadowed global action shows no key here.
    let sys = m
        .palette("focus system")
        .into_iter()
        .find(|e| e.id.as_str() == "ui.focus.system")
        .unwrap();
    assert_eq!(sys.keys, "");
}

/// A lens that registers one action with one key in one scope.
struct Probe {
    id: &'static str,
    scope: Scope,
    key: &'static str,
    over: bool,
}

impl Lens for Probe {
    fn id(&self) -> &'static str {
        self.id
    }
    fn register(&self, r: &mut Registrar<'_>) -> Result<(), RegistryError> {
        let a = Action::new(&format!("{}.x", self.id), "x").scope(self.scope.clone());
        r.action(if self.over {
            a.override_key(self.key)
        } else {
            a.key(self.key)
        })
    }
}

fn probe(
    id: &'static str,
    scope: Scope,
    key: &'static str,
    over: bool,
) -> Result<(), RegistryError> {
    let mut m = tickets_model();
    let before = m.registry().len();
    let r = m.install(Box::new(Probe {
        id,
        scope,
        key,
        over,
    }));
    if r.is_err() {
        assert_eq!(
            m.registry().len(),
            before,
            "a refused lens leaves nothing behind"
        );
    }
    r
}

#[test]
fn scoped_clashes_need_an_override() {
    // `s` in the lens's own panel without an override: refused (global s).
    assert!(matches!(
        probe("logs", Scope::panel("logs"), "s", false),
        Err(RegistryError::KeyTaken { .. })
    ));
    // With the override it is fine.
    probe("logs", Scope::panel("logs"), "s", true).unwrap();
    // A global K: refused (ui.gem has it). A global J: refused, the viewer
    // uses J without an override.
    assert!(probe("b2", Scope::Global, "K", false).is_err());
    assert!(probe("b3", Scope::Global, "J", false).is_err());
    // A free key in the lens's own panel is fine.
    probe("logs", Scope::panel("logs"), "<", false).unwrap();
}

#[test]
fn lenses_only_bind_in_scopes_they_own() {
    // Another lens's panel, the core's screen, the core's palette overlay,
    // another lens's overlay or screen: all refused.
    for scope in [
        Scope::panel("tickets"),
        Scope::screen("main"),
        Scope::overlay("palette"),
        Scope::overlay("tickets.viewer"),
        Scope::screen("tickets.list"),
        Scope::overlay("logs."),
    ] {
        assert!(
            matches!(
                probe("logs", scope.clone(), "s", true),
                Err(RegistryError::ScopeNotOwned { .. })
            ),
            "{scope}"
        );
    }
    // Its own screen and overlay are fine.
    probe("logs", Scope::screen("logs.feed"), "~", false).unwrap();
    probe("logs", Scope::overlay("logs.detail"), "~", false).unwrap();
}

#[test]
fn protected_keys_cannot_be_taken_by_any_lens() {
    let own = [
        Scope::Global,
        Scope::panel("logs"),
        Scope::screen("logs.feed"),
        Scope::overlay("logs.detail"),
    ];
    for key in [
        "space", "space p", "space q", "?", "cmd-k", ":", "cmd-q", "f",
    ] {
        for scope in &own {
            for over in [false, true] {
                assert!(
                    matches!(
                        probe("logs", scope.clone(), key, over),
                        Err(RegistryError::ProtectedKey(_))
                    ),
                    "{key} in {scope} (override {over})"
                );
            }
        }
    }
    // esc: only inside the lens's own overlay.
    for scope in [Scope::panel("logs"), Scope::screen("logs.feed")] {
        assert!(
            matches!(
                probe("logs", scope.clone(), "esc", true),
                Err(RegistryError::ProtectedKey(_))
            ),
            "esc in {scope}"
        );
    }
    probe("logs", Scope::overlay("logs.detail"), "esc", true).unwrap();
}

#[test]
fn lens_overlays_stay_in_their_namespace_and_go_with_the_lens() {
    struct Opener;
    impl Lens for Opener {
        fn id(&self) -> &'static str {
            "logs"
        }
        fn register(&self, r: &mut Registrar<'_>) -> Result<(), RegistryError> {
            r.action(
                Action::new("logs.detail", "Detail")
                    .scope(Scope::panel("logs"))
                    .key("o"),
            )?;
            r.action(
                Action::new("logs.rogue", "Rogue")
                    .scope(Scope::panel("logs"))
                    .key("p"),
            )
        }
        fn run(&mut self, a: &flynnos_ui_core::ActionId) -> LensOutcome {
            if a.as_str() == "logs.detail" {
                LensOutcome::OpenOverlay("logs.detail".into())
            } else {
                LensOutcome::OpenOverlay("palette".into())
            }
        }
    }
    let mut m = tickets_model();
    m.install(Box::new(Opener)).unwrap();
    keys(&mut m, "l");
    keys(&mut m, "p");
    assert!(m.overlays().is_empty(), "a foreign overlay name is refused");
    assert!(toast(&m).contains("may not open overlay"));
    keys(&mut m, "o");
    keys(&mut m, "o");
    assert_eq!(m.overlays(), ["logs.detail"], "never pushed twice");
    m.uninstall("logs");
    assert!(
        m.overlays().is_empty(),
        "uninstall closes the lens's overlays"
    );
    // Moving focus closes a lens overlay.
    keys(&mut m, "t");
    keys(&mut m, "o");
    assert_eq!(m.overlays(), ["tickets.viewer"]);
    keys(&mut m, "l");
    assert!(m.overlays().is_empty());
}

/// Flynn's decision: `space` stays the leader everywhere, including in
/// Tickets; tickets select with `x` and close as done with `D`.
#[test]
fn space_is_the_leader_and_tickets_select_with_x_and_close_with_d() {
    let mut m = tickets_model();
    keys(&mut m, "t");
    keys(&mut m, "space");
    let Some(OverlayVm::WhichKey { prefix, .. }) = m.view().overlay else {
        panic!("space opens which-key in Tickets too")
    };
    assert_eq!(prefix, "space");
    keys(&mut m, "esc");
    keys(&mut m, "x");
    assert_eq!(toast(&m), "ran tickets.select");
    keys(&mut m, "D");
    assert_eq!(toast(&m), "ran tickets.done");
    keys(&mut m, "X");
    assert!(m.view().toast.is_none(), "X is not bound any more");
    // Outside Tickets neither key does anything.
    keys(&mut m, "l");
    keys(&mut m, "x");
    keys(&mut m, "D");
    assert!(m.view().toast.is_none());
    // No lens can take `space`, even in its own panel with an override.
    assert!(matches!(
        probe("logs", Scope::panel("logs"), "space", true),
        Err(RegistryError::ProtectedKey(_))
    ));
}

#[test]
fn lens_ids_are_checked() {
    struct Named(&'static str);
    impl Lens for Named {
        fn id(&self) -> &'static str {
            self.0
        }
        fn register(&self, _: &mut Registrar<'_>) -> Result<(), RegistryError> {
            Ok(())
        }
    }
    let mut m = Model::new();
    for bad in ["", "ui", "a.b", "a b"] {
        assert!(
            matches!(
                m.install(Box::new(Named(bad))),
                Err(RegistryError::BadLensId(_))
            ),
            "{bad:?}"
        );
    }
    m.install(Box::new(Named("fine"))).unwrap();
    assert!(matches!(
        m.install(Box::new(Named("fine"))),
        Err(RegistryError::DuplicateLens(_))
    ));
}

#[test]
fn zoom_follows_focus() {
    let mut m = main_at(200, 50);
    keys(&mut m, "z");
    assert_eq!(m.zoomed(), Some(PanelId::CLAUDE));
    keys(&mut m, "t");
    assert_eq!(
        m.zoomed(),
        Some(PanelId::TICKETS),
        "panel keys move the zoom"
    );
    keys(&mut m, "ctrl-w h");
    assert_eq!(
        m.zoomed(),
        Some(PanelId::CLAUDE),
        "ctrl-w works while zoomed"
    );
    keys(&mut m, "tab");
    assert_eq!(m.zoomed(), Some(PanelId::TICKETS));
    keys(&mut m, "m");
    assert_eq!(m.zoomed(), Some(PanelId::CLAUDE));
    keys(&mut m, "m");
    assert_eq!(m.zoomed(), None);
    // `t` is `m` for Tickets: full screen, and esc comes back.
    keys(&mut m, "t");
    assert_eq!(m.zoomed(), Some(PanelId::TICKETS));
    assert_eq!(m.focus(), PanelId::TICKETS);
    keys(&mut m, "esc");
    assert_eq!(m.zoomed(), None, "esc leaves the full-screen tickets view");
    keys(&mut m, "space t");
    assert_eq!(m.zoomed(), None, "space t focuses without zooming");
    assert_eq!(m.focus(), PanelId::TICKETS);
}

#[test]
fn cmd_q_quits_from_the_load_screen() {
    let mut m = Model::new();
    assert_eq!(keys(&mut m, "cmd-q"), vec![Effect::Quit]);
    assert!(!m.on_main());
}

#[test]
fn hints_follow_a_resize() {
    let mut m = main_at(200, 50);
    keys(&mut m, "f");
    m.update(Event::Resize { cols: 80, rows: 24 });
    let vm = m.view();
    let rects = m.panel_rects();
    assert_eq!(vm.hints.len(), rects.len());
    for h in &vm.hints {
        let flynnos_ui_core::HintTarget::Panel(p) = h.target else {
            panic!("panel hint")
        };
        let r = rects.iter().find(|(q, _)| *q == p).unwrap().1;
        assert_eq!((h.x, h.y), (r.x + 1, r.y));
    }
}

fn live_terminal() -> TerminalVm {
    TerminalVm {
        title: "arcade".into(),
        lines: vec![vec![Span::new("arcade> ", Role::Accent)]],
        cursor: Some((8, 0)),
        live: true,
        status: "ssh".into(),
    }
}

#[test]
fn the_terminal_asks_the_shell_for_a_session_and_owns_the_keys_while_it_lives() {
    let mut m = main_at(120, 40);
    // open: the shell is asked to start a session
    assert_eq!(keys(&mut m, "cmd-t"), vec![Effect::TerminalOpen]);
    let Some(OverlayVm::Terminal { screen: None, .. }) = m.view().overlay else {
        panic!("a pop-up without a screen yet")
    };
    // no live session yet: keys are the UI's (esc closes and tells the shell)
    assert_eq!(keys(&mut m, "esc"), vec![Effect::TerminalClose]);
    assert!(m.view().overlay.is_none());

    keys(&mut m, "cmd-t");
    m.update(Event::Terminal(Some(live_terminal())));
    let Some(OverlayVm::Terminal {
        screen: Some(t), ..
    }) = m.view().overlay
    else {
        panic!("the session's screen")
    };
    assert!(t.live && t.cursor == Some((8, 0)));
    // live: everything goes to the shell, the leader, esc, `l`, `?` and `:` included
    for k in ["l", "esc", "space", "?", ":", "ctrl-c", "tab", "f"] {
        let kp = KeyPress::parse(k).unwrap();
        assert_eq!(keys(&mut m, k), vec![Effect::TerminalKey(kp)], "{k}");
    }
    assert!(matches!(m.view().overlay, Some(OverlayVm::Terminal { .. })));
    assert_eq!(m.mode(), Mode::Normal);
    // PORTAL's own keys still work
    assert_eq!(keys(&mut m, "cmd-q"), vec![Effect::Quit]);
    assert_eq!(keys(&mut m, "cmd-t"), vec![Effect::TerminalClose]);
    assert!(m.view().overlay.is_none());

    // a session that ended gives the keyboard back
    keys(&mut m, "cmd-t");
    let mut ended = live_terminal();
    ended.live = false;
    ended.status = "session ended".into();
    m.update(Event::Terminal(Some(ended)));
    assert_eq!(keys(&mut m, "esc"), vec![Effect::TerminalClose]);
}

#[test]
fn the_terminal_grid_is_what_the_popup_draws() {
    let (c, r) = flynnos_ui_core::terminal_grid(120, 40);
    let rect = flynnos_ui_core::terminal_rect(120, 40);
    assert_eq!((c, r), (rect.width - 4, rect.height - 2));
    assert!(rect.x + rect.width <= 120 && rect.y + rect.height <= 40);
    // tiny windows still give a usable, in-bounds box
    let rect = flynnos_ui_core::terminal_rect(30, 6);
    assert!(rect.x + rect.width <= 30 && rect.y + rect.height <= 6);
}

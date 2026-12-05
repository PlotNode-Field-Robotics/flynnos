//! Behaviour of the UI core through its public API only.

use std::collections::BTreeSet;

use flynnos_ui_core::view::OverlayVm;
use flynnos_ui_core::{
    ActionId, BootCheck, CheckState, Effect, Event, GriddStatus, Key, KeyMatch, KeyPress, KeySeq,
    Mode, Model, PanelId, Rect, ScreenVm, StubLens,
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
fn footer_hints_match_the_mockup_and_the_keymap() {
    let m = Model::new();
    let footer = m.registry().footer();
    let shown: Vec<String> = footer
        .iter()
        .map(|h| format!("{} {}", h.keys, h.label))
        .collect();
    assert_eq!(
        shown,
        [
            "⌘K command",
            "f hints",
            "⌘` terminal",
            "l logs",
            "t tickets",
            "m claude live",
            "w widgets (none on)",
            "? GEM",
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
    let entry = m.registry().palette("link hints").remove(0);
    assert_eq!(entry.keys, "space f");
    let hint = m
        .registry()
        .footer()
        .into_iter()
        .find(|h| h.id == id)
        .unwrap();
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
    assert_eq!(labels, ["c", "p", "z"]);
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
    keys(&mut m, "cmd-`");
    assert!(matches!(m.view().overlay, Some(OverlayVm::Terminal { .. })));
    keys(&mut m, "cmd-`");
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
    assert_eq!(m.registry().palette("ping")[0].keys, "space s");
    keys(&mut m, "space s");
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
    assert_eq!(m.keymap().get(&KeySeq::parse("space s").unwrap()), None);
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

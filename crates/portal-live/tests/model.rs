//! The lenses inside the real UI model: keys reach the Logs lens, panels fill.

use flynnos_ui_core::{Body, CheckState, Event, KeySeq, Model, PanelId, ScreenVm};
use portal_live::config::{CommandSpec, Connector};
use portal_live::{Live, UiEvent};
use std::time::{Duration, Instant};

fn press(m: &mut Model, keys: &str) {
    for k in KeySeq::parse(keys).unwrap().keys() {
        m.update(Event::Key(*k));
    }
}

fn panel_text(m: &Model, p: PanelId) -> String {
    let ScreenVm::Main(main) = m.view().screen else {
        panic!("not on the main view")
    };
    match &main.panels.iter().find(|x| x.id == p).unwrap().body {
        Body::Text(l) => l
            .iter()
            .map(|l| l.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n"),
        Body::Empty(s) => s.clone(),
        Body::Tail { head, lines } => head
            .iter()
            .chain(lines.iter())
            .map(|l| l.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n"),
        Body::List { .. }
        | Body::Tickets(_)
        | Body::Modal(_)
        | Body::Viewer(_)
        | Body::Doc(_)
        | Body::Roadmap(_) => {
            unreachable!()
        }
    }
}

#[test]
fn logs_lanes_and_level_follow_the_keys() {
    let live = Live::start(Some(Connector {
        name: "arcade".into(),
        label: "fake".into(),
        spawn: CommandSpec {
            program: env!("CARGO_BIN_EXE_fake-arcade").into(),
            args: vec![],
        },
    }));
    let mut m = Model::new();
    for l in live.lenses() {
        m.install(l).unwrap();
    }
    let end = Instant::now() + Duration::from_secs(20);
    let mut ok = 0;
    while Instant::now() < end && ok < 4 {
        ok = 0;
        for e in live.drain() {
            if let UiEvent::Boot(b) = e {
                if b.state == CheckState::Ok
                    && ["recognizer", "tickets", "iotower", "lightcycle"].contains(&b.id.as_str())
                {
                    ok += 1;
                }
                m.update(Event::BootCheck(b));
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    m.update(Event::Resize {
        cols: 160,
        rows: 50,
    });
    m.update(Event::Tick { elapsed_ms: 60_000 });

    press(&mut m, "l"); // focus Logs
    let t = panel_text(&m, PanelId::LOGS);
    assert!(t.contains("[ALL]") && t.contains("usb"), "{t}");
    press(&mut m, "]");
    assert!(panel_text(&m, PanelId::LOGS).contains("[ARCADE]"));
    press(&mut m, "[");
    press(&mut m, "[");
    assert!(
        panel_text(&m, PanelId::LOGS).contains("[USB]"),
        "wraps to the last lane"
    );
    press(&mut m, "e");
    let t = panel_text(&m, PanelId::LOGS);
    assert!(
        t.contains("≥ warn") && t.contains("nothing at ≥ warn in usb"),
        "{t}"
    );

    // the keys belong to the Logs panel: with System focused `]` does nothing to it
    press(&mut m, "s");
    press(&mut m, "]");
    assert!(panel_text(&m, PanelId::LOGS).contains("[USB]"));
    // and the other panels filled from the same link
    assert!(panel_text(&m, PanelId::SYSTEM).contains("CPU"));
    assert!(panel_text(&m, PanelId::TICKETS).contains("COMING UP"));
    assert!(panel_text(&m, PanelId::CLAUDE).contains("turn 41"));
}

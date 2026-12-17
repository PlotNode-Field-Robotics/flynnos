//! The worker against `fake-arcade` over the real stdio transport.

use flynnos_ui_core::{Body, CheckState, GriddStatus, PanelId};
use portal_live::config::{CommandSpec, Connector};
use portal_live::{Link, Live, UiEvent};
use std::time::{Duration, Instant};

const FAKE: &str = env!("CARGO_BIN_EXE_fake-arcade");

fn conn(args: &[&str]) -> Connector {
    Connector {
        name: "arcade".into(),
        label: "fake".into(),
        spawn: CommandSpec {
            program: FAKE.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
        },
    }
}

/// Collects events until `done` says stop or 20 s pass.
fn wait(live: &Live, mut done: impl FnMut(&[UiEvent]) -> bool) -> Vec<UiEvent> {
    let mut all = Vec::new();
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        all.extend(live.drain());
        if done(&all) {
            return all;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out; events so far: {all:?}");
}

fn check_state(events: &[UiEvent], id: &str) -> Option<(CheckState, String)> {
    events.iter().rev().find_map(|e| match e {
        UiEvent::Boot(b) if b.id == id => Some((b.state, b.detail.clone())),
        _ => None,
    })
}

fn text(body: Body) -> String {
    match body {
        Body::Text(lines) => lines
            .iter()
            .map(|l| l.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n"),
        Body::Empty(m) => m,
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

fn system_text(live: &Live) -> String {
    let lens = live.lenses().remove(0);
    text(lens.panel_body(PanelId::SYSTEM).unwrap())
}

#[test]
fn connects_reads_system_and_reports_on_the_load_screen() {
    let live = Live::start(Some(conn(&[])));
    // Pending lines are announced first, so the load screen holds for them.
    let first = live.drain();
    assert!(matches!(
        check_state(&first, "link"),
        Some((CheckState::Pending, _))
    ));
    assert!(matches!(
        check_state(&first, "recognizer"),
        Some((CheckState::Pending, _))
    ));
    let ev = wait(&live, |e| {
        matches!(check_state(e, "recognizer"), Some((CheckState::Ok, _)))
    });
    let (state, detail) = check_state(&ev, "link").unwrap();
    assert_eq!(state, CheckState::Ok);
    assert!(detail.starts_with("fake · "), "{detail}");
    assert!(ev.contains(&UiEvent::Gridd(GriddStatus::Running {
        version: "v0.0.0-fake".into()
    })));
    let (_, d) = check_state(&ev, "recognizer").unwrap();
    assert_eq!(d, "Debian GNU/Linux 13 · aarch64 · up 12d 4h");
    live.shared().read(|s| {
        assert!(matches!(&s.link, Link::Up { server, .. } if server == "flynnos-mcp 0.0.0-fake"));
    });

    let t = system_text(&live);
    for want in [
        "CPU",
        "23%",
        "RAM",
        "3.3/8.0G",
        "DISK",
        "63%",
        "TEMP",
        "58°C",
        "▲ undervolt since boot",
        "0 units",
        "synced",
        "eth0 up · wlan0 up",
        "12d 4h",
        "Debian GNU/Linux 13 · aarch64",
        "updates",
        "7 pending",
        "14h ago · 2026-12-05",
        "2 configured",
        "not built yet",
        "top by CPU",
        "flynnos-mcp",
        "12%",
        "180M",
        "top by RAM",
        "not collected yet:",
    ] {
        assert!(t.contains(want), "missing {want:?} in:\n{t}");
    }
}

#[test]
fn reads_tickets_and_shows_the_summary() {
    let live = Live::start(Some(conn(&[])));
    let ev = wait(&live, |e| {
        matches!(check_state(e, "tickets"), Some((CheckState::Ok, _)))
    });
    let (_, d) = check_state(&ev, "tickets").unwrap();
    assert_eq!(d, "34 open · 2 need Flynn");
    let lens = live.lenses().remove(1);
    let t = text(lens.panel_body(PanelId::TICKETS).unwrap());
    for want in [
        "FLYNN",
        "▲ WAITING ON FLYNN · 2",
        "Pick the new charger",
        "-3d",
        "Solar charger firmwa",
    ] {
        assert!(t.contains(want), "missing {want:?} in:\n{t}");
    }
    // the system lens does not answer for the tickets panel and vice versa
    assert!(
        live.lenses()
            .remove(0)
            .panel_body(PanelId::TICKETS)
            .is_none()
    );
}

#[test]
fn no_connector_says_so_and_does_not_hold_the_load_screen() {
    let live = Live::start(None);
    let ev = live.drain();
    assert!(matches!(
        check_state(&ev, "link"),
        Some((CheckState::Skipped, d)) if d.contains("[connectors.arcade]")
    ));
    assert!(ev.contains(&UiEvent::Gridd(GriddStatus::NotConnected)));
    assert!(system_text(&live).contains("add [connectors.arcade]"));
}

#[test]
fn a_connector_that_cannot_start_fails_fast_and_is_reported() {
    let live = Live::start(Some(Connector {
        name: "arcade".into(),
        label: "nowhere".into(),
        spawn: CommandSpec {
            program: "/no/such/program-for-portal".into(),
            args: vec![],
        },
    }));
    // The other checks stop waiting too; their event can follow the link's,
    // so wait for both.
    let ev = wait(&live, |e| {
        matches!(check_state(e, "link"), Some((CheckState::Failed, _)))
            && matches!(check_state(e, "recognizer"), Some((CheckState::Skipped, _)))
    });
    assert!(matches!(
        check_state(&ev, "recognizer"),
        Some((CheckState::Skipped, _))
    ));
    assert!(system_text(&live).contains("unreachable"));
}

#[test]
fn a_tool_error_fails_the_check_but_keeps_the_link() {
    let live = Live::start(Some(conn(&["--fail-system"])));
    let ev = wait(&live, |e| {
        matches!(check_state(e, "recognizer"), Some((CheckState::Failed, _)))
    });
    let (_, d) = check_state(&ev, "recognizer").unwrap();
    assert!(d.contains("unavailable: system status is off"), "{d}");
    live.shared()
        .read(|s| assert!(matches!(s.link, Link::Up { .. })));
    assert!(system_text(&live).contains("no data · unavailable"));
}

#[test]
fn a_dropped_link_is_marked_then_reconnected() {
    // The fake closes after one tool call; the worker must notice and dial again.
    let live = Live::start(Some(conn(&["--exit-after", "1"])));
    wait(&live, |e| {
        matches!(check_state(e, "recognizer"), Some((CheckState::Ok, _)))
    });
    // First reading stays on screen, marked, while the link is down.
    let end = Instant::now() + Duration::from_secs(20);
    let mut saw_down = false;
    while Instant::now() < end {
        if system_text(&live).contains("link down") {
            saw_down = true;
            assert!(system_text(&live).contains("showing the last reading"));
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(saw_down, "never saw the link-down marker");
    // After the 2 s back-off it is up again with a fresh reading.
    wait(&live, |_| {
        live.shared().read(|s| matches!(s.link, Link::Up { .. }))
            && !system_text(&live).contains("link down")
    });
}

#[test]
fn an_over_long_line_from_the_server_drops_the_link_instead_of_filling_memory() {
    let live = Live::start(Some(conn(&["--huge-reply"])));
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let down = live.shared().read(|s| match &s.link {
            Link::Down { reason } => Some(reason.clone()),
            _ => None,
        });
        if let Some(r) = down {
            assert!(r.contains("too long"), "{r}");
            return;
        }
        assert!(Instant::now() < end, "the link never went down");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn claude_feed_is_read_and_portals_own_calls_are_left_out() {
    let live = Live::start(Some(conn(&[])));
    let ev = wait(&live, |e| {
        matches!(check_state(e, "lightcycle"), Some((CheckState::Ok, _)))
    });
    let (_, d) = check_state(&ev, "lightcycle").unwrap();
    assert_eq!(d, "16 events in the window");
    let lens = live.lenses().remove(3);
    let t = text(lens.panel_body(PanelId::CLAUDE).unwrap());
    assert!(t.contains("turn 41 · plan ✓ 3 ops"), "{t}");
    assert!(
        t.contains("FLIGHT RECORDER") && t.contains("items.apply"),
        "{t}"
    );
    assert!(
        !t.contains("@activity"),
        "PORTAL's own polling shows up:\n{t}"
    );
}

#[test]
fn the_full_tickets_view_is_handed_out_once_when_the_link_is_up() {
    let live = Live::start(Some(conn(&[])));
    assert!(
        live.take_full_tickets().is_none(),
        "not before the link is up"
    );
    wait(&live, |_| {
        live.shared().read(|s| matches!(s.link, Link::Up { .. }))
    });
    assert!(live.take_full_tickets().is_some());
    assert!(live.take_full_tickets().is_none(), "only once");
    assert!(Live::start(None).take_full_tickets().is_none());
}

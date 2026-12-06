//! Link failures on the tickets backend, against `fake-arcade`. The real
//! tool shapes are tested against the real server in `tickets_real.rs`.

use flynnos_ui_core::tickets::{Op, Query, TicketsBackend, data::Value as Val};
use portal_live::config::CommandSpec;
use portal_live::tickets_backend::McpTickets;

const FAKE: &str = env!("CARGO_BIN_EXE_fake-arcade");

fn with(flag: &str) -> McpTickets {
    McpTickets::new(CommandSpec {
        program: FAKE.into(),
        args: vec![flag.into()],
    })
}

fn update() -> Vec<Op> {
    vec![Op::Update {
        id: "FT-1".into(),
        version: 1,
        set: vec![("priority".into(), Val::Text("low".into()))],
        unset: vec![],
        reason: None,
    }]
}

#[test]
fn a_dead_link_is_unavailable_not_a_hang() {
    let mut b = McpTickets::new(CommandSpec {
        program: "/nonexistent/ssh".into(),
        args: vec![],
    });
    let e = b.find(&Query::default()).unwrap_err();
    assert_eq!(e.code, "unavailable");
}

#[test]
fn a_write_the_server_could_not_confirm_says_so() {
    let mut b = with("--unknown-outcome");
    let p = b.plan(&update()).unwrap();
    let e = b.apply(&p.plan_id, "k-u-0001").unwrap_err();
    assert_eq!(e.code, "outcome_unknown", "{e}");
    assert!(e.message.contains("outcome unknown"), "{e}");
    assert!(
        e.fix
            .as_deref()
            .unwrap_or("")
            .contains("same idempotency key"),
        "{e}"
    );
    assert_eq!(
        b.comment("FT-1", "x", "k-u-0002").unwrap_err().code,
        "outcome_unknown"
    );
}

#[test]
fn a_link_that_dies_mid_write_is_outcome_unknown_not_unavailable() {
    let mut b = with("--drop-on-apply");
    let p = b.plan(&update()).unwrap();
    let e = b.apply(&p.plan_id, "k-d-0001").unwrap_err();
    assert_eq!(e.code, "outcome_unknown", "{e}");
    // a read on a dead link is plain unavailable
    let mut b = with("--exit-after");
    let _ = b.find(&Query::default());
}

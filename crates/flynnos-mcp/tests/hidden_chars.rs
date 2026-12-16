//! Hidden characters in text being written (FT-982): NUL and direction
//! overrides nowhere, and no control or zero-width character in a one-line
//! field. Through the MCP surface with the default plugins. Synthetic data
//! only.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

/// 2026-12-05, mid-morning or later in any US zone.
const T0: i64 = 1_796_472_000_000;

fn core() -> (Core<MemStore>, Arc<ManualClock>) {
    let zone = HomeZone::default();
    let plugins = flynnos_mcp::default_plugins(&zone).unwrap();
    let clock = Arc::new(ManualClock::new(T0));
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let c = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    );
    (c, clock)
}

fn who() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "claude".into(),
            session: "s1".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    }
}

/// One query's result (it may hold `error`).
fn plan(c: &Core<MemStore>, fields: Value) -> Value {
    let r = c.call(
        "plan",
        json!({"ops": [{"op": "create", "kind": "task", "fields": fields}]})
            .as_object()
            .cloned(),
        &who(),
    );
    let mut sc = r.structured_content.clone().unwrap_or(Value::Null);
    sc["is_error"] = json!(r.is_error.unwrap_or(false));
    sc
}

#[test]
fn hidden_characters_are_refused() {
    let (c, _) = core();
    for (subject, body) in [
        ("bell \u{7} here", "ok"),
        ("nul \u{0} here", "ok"),
        ("zw\u{200B}sp", "ok"),
        ("\u{202E}gnirts", "ok"),
        ("fine", "nul \u{0} in body"),
        ("fine", "turn \u{202E}around"),
        ("fine", "isolate \u{2066}x\u{2069}"),
    ] {
        let r = plan(&c, json!({"subject": subject, "body": body}));
        assert_eq!(r["is_error"], json!(true), "{subject:?} {body:?}: {r}");
        assert!(r.to_string().contains("hidden character"), "{r}");
    }
    // a body keeps line breaks, tabs and pasted log colour codes; a subject
    // keeps an emoji built with a joiner
    for (subject, body) in [
        ("family \u{1F468}\u{200D}\u{1F469}", "line\nnext\tcol"),
        ("log", "\u{1b}[31merror\u{1b}[0m"),
    ] {
        let r = plan(&c, json!({"subject": subject, "body": body}));
        assert_eq!(r["is_error"], json!(false), "{subject:?} {body:?}: {r}");
    }
}
